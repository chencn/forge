//! 页面内容先统一校验，再分批写入标签。组字期间仅推迟受影响标签的投递。

use super::*;

use crate::app::plugins::pages::{MAX_NODES, PluginPage, PluginPages};

/// 同一轮读取和续传共用配额，单棵树可独占一轮。
#[derive(Default)]
pub(super) struct Work {
    /// 本轮结束时需要同步的标签。
    pub(super) changed: HashSet<DocumentId>,
    replaying: bool,
    scanned: usize,
    delivered: usize,
    validated: usize,
    replaced: usize,
    bytes: usize,
    pub(super) nodes: usize,
}

impl Work {
    fn deliver(&mut self, bytes: usize, nodes: usize) -> bool {
        if self.delivered >= BATCH
            || self.nodes + nodes > MAX_NODES
            || self.bytes != 0 && self.bytes + bytes > 256 * 1024
        {
            return false;
        }
        self.delivered += 1;
        self.bytes += bytes;
        self.nodes += nodes;
        true
    }
}

/// 组字期间按标签保留操作，消息数和字节数共用一份进程配额。
#[derive(Default)]
pub(in crate::app::plugins::code) struct Parked {
    tabs: BTreeMap<u64, VecDeque<(Operation, usize)>>,
    count: usize,
    bytes: usize,
    /// 等待组字结束后再清理进程保留的页面状态。
    pub(super) exit: Option<Ended>,
}

impl Parked {
    /// 是否已完成所有暂缓投递。
    pub(in crate::app::plugins::code) fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// 是否有已结束组字的标签等待投递。
    pub(super) fn ready(&self, composing: Option<DocumentId>) -> bool {
        self.next(composing).is_some()
    }

    fn next(&self, composing: Option<DocumentId>) -> Option<u64> {
        self.tabs
            .keys()
            .copied()
            .find(|&id| Some(DocumentId(id)) != composing)
    }

    fn push(&mut self, doc: DocumentId, operation: &Operation, bytes: usize) -> bool {
        let (count, limit) = Peer::<Parsed>::INBOX_LIMITS;
        let bytes = match operation {
            Operation::Input { value, single, .. } if !Arc::ptr_eq(value, single) => {
                bytes + single.len()
            }
            _ => bytes,
        };
        if self.count >= count || bytes > limit.saturating_sub(self.bytes) {
            return false;
        }
        self.tabs
            .entry(doc.0)
            .or_default()
            .push_back((operation.clone(), bytes));
        self.count += 1;
        self.bytes += bytes;
        true
    }

    fn pop(&mut self, composing: Option<DocumentId>) -> Option<(u64, Operation, usize)> {
        let id = self.next(composing)?;
        let queue = self.tabs.get_mut(&id)?;
        let (op, bytes) = queue.pop_front()?;
        if queue.is_empty() {
            self.tabs.remove(&id);
        }
        self.count -= 1;
        self.bytes -= bytes;
        Some((id, op, bytes))
    }
}

impl App {
    /// 每轮从可继续的标签中取一条，按该标签的实际内容重新校验。
    pub(super) fn resume_parked(&mut self, plugin: &str, work: &mut Work) {
        let composing = self.composing_page();
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        let Some((id, operation, bytes)) = process.parked.pop(composing) else {
            return;
        };
        let Some(open) = plugins
            .pages
            .get(DocumentId(id))
            .filter(|p| !p.detached() && p.plugin == plugin)
        else {
            return;
        };
        let page = open.page.clone();
        self.flush_page_inputs();
        work.replaying = true;
        self.broadcast(plugin, page, Some(id), operation, bytes, work);
        work.replaying = false;
    }
}

/// 需要按标签顺序分批处理的页面操作。
#[derive(Clone)]
pub(super) enum Operation {
    Render(Arc<PageTree>),
    Update(String, Option<Arc<PageNode>>, bool),
    Title(String),
    Input {
        id: String,
        value: Arc<String>,
        single: Arc<String>,
        found: bool,
    },
}

impl Operation {
    /// 单行和多行输入框分别共享处理后的取值。
    pub(super) fn input(id: String, value: String) -> Self {
        let value = Arc::new(value);
        let single = if value.contains('\n') {
            Arc::new(value.replace('\n', " "))
        } else {
            value.clone()
        };
        Self::Input {
            id,
            value,
            single,
            found: false,
        }
    }
}

type Group = (Arc<PageTree>, Vec<DocumentId>);

/// 校验阶段只记录目标和用量，全部通过后才发布。
pub(in crate::app::plugins::code) struct Broadcast {
    page: String,
    tab: Option<u64>,
    range: std::ops::RangeInclusive<u64>,
    end: u64,
    operation: Operation,
    bytes: usize,
    waiting: Vec<DocumentId>,
    groups: Vec<Group>,
    indices: HashMap<u64, usize>,
    targets: usize,
    credit: usize,
    refused: bool,
    retained: usize,
    added: usize,
    ready: Option<Delivery>,
    checked: bool,
}

struct Delivery {
    tree: Arc<PageTree>,
    docs: Vec<DocumentId>,
    previous: Option<u64>,
    root: Option<Arc<str>>,
    removal: Option<(String, usize, usize, bool)>,
    fields: bool,
    discard_media: bool,
}

impl Broadcast {
    /// 分批更新尚未决定是否移除子项，选择事件要等对应页面完成校验。
    pub(in crate::app::plugins) fn removing_from(&self, doc: Option<DocumentId>) -> bool {
        matches!(self.operation, Operation::Update(_, None, _))
            && doc.is_some_and(|id| id.0 <= self.end && self.tab.is_none_or(|tab| tab == id.0))
    }

    pub(in crate::app::plugins) fn removing(&self, open: &PluginPage) -> bool {
        open.page == self.page
            && self.removing_from(Some(open.doc))
            && matches!(&self.operation, Operation::Update(id, None, _) if matches!(
                &open.state, PageState::Ready(tree) if tree.contains(id)))
    }

    /// 按旧版本分组，共用同一内容的标签只校验一次。
    fn validate(
        &mut self,
        plugin: &str,
        pages: &PluginPages,
        open: &PluginPage,
        work: &mut Work,
    ) -> Result<bool, ()> {
        let old = match &open.state {
            PageState::Ready(tree) => Some(tree),
            _ => None,
        };
        match &mut self.operation {
            Operation::Render(tree) => {
                let ready = self.ready.get_or_insert_with(|| Delivery {
                    tree: tree.clone(),
                    docs: Vec::new(),
                    previous: None,
                    root: None,
                    removal: None,
                    fields: true,
                    discard_media: false,
                });
                if let Some(old) = old
                    && old.hash() == tree.hash()
                    && Arc::ptr_eq(&ready.tree, tree)
                {
                    ready.tree = old.clone();
                }
                ready.docs.push(open.doc);
                self.added = if pages.references(plugin, ready.tree.revision) == 0 {
                    tree.image_bytes()
                } else {
                    0
                };
            }
            Operation::Update(id, node, _) => {
                let Some(tree) = old.filter(|tree| tree.contains(id)) else {
                    return Ok(true);
                };
                let index = match self.indices.entry(tree.revision) {
                    std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        let cost = node.as_deref().map_or(1, PageNode::nodes);
                        if work.validated + cost > MAX_NODES {
                            return Ok(false);
                        }
                        work.validated += cost;
                        self.added += tree.check_update(id, node.as_deref()).map_err(|_| ())?;
                        let index = self.groups.len();
                        entry.insert(index);
                        self.groups.push((tree.clone(), Vec::new()));
                        index
                    }
                };
                self.groups[index].1.push(open.doc);
            }
            _ => return Ok(true),
        }
        // 只有单标签独占的旧树能与新树同时结算，跨批次投递期间两棵树都可能存活。
        self.targets += 1;
        if let Some(tree) = old
            && pages.references(plugin, tree.revision) == 1
        {
            self.credit = tree.image_bytes();
        }
        Ok(true)
    }

    /// 按组创建新树，旧树在各标签完成切换前仍可读取。
    fn prepare(&mut self, work: &mut Work) {
        let Operation::Update(id, node, wide) = &mut self.operation else {
            return;
        };
        let Some((tree, _)) = self.groups.last() else {
            return;
        };
        let cost = node
            .as_deref()
            .map_or(MAX_NODES, PageNode::nodes)
            .max(tree.find(id).map_or(1, PageNode::nodes));
        let bytes = tree.copy_budget(id, node.as_deref());
        if work.replaced + cost > MAX_NODES || work.bytes != 0 && work.bytes + bytes > 256 * 1024 {
            return;
        }
        work.replaced += cost;
        work.bytes += bytes;
        let Some((mut tree, docs)) = self.groups.pop() else {
            return;
        };
        let id = id.as_str();
        let previous = tree.revision;
        let discard_media = tree.find(id).is_some_and(PageNode::has_images);
        let fields = tree.find(id).is_some_and(PageNode::has_inputs)
            || node.as_deref().is_some_and(PageNode::has_inputs);
        let removal = node.is_none().then(|| tree.tab_removal(id)).flatten();
        let root = node
            .as_ref()
            .and_then(|n| n.id.clone())
            .filter(|own| !tree.contains(own) || tree.under(id, own))
            .unwrap_or_else(|| Arc::from(id));
        let result = Arc::make_mut(&mut tree).publish(id, node.clone());
        debug_assert!(result.is_ok());
        Arc::make_mut(&mut tree).wide |= *wide;
        self.ready = Some(Delivery {
            tree,
            docs,
            previous: Some(previous),
            root: Some(root),
            removal,
            fields,
            discard_media,
        });
    }
}

impl App {
    /// 只向广播开始时已经打开的标签投递。
    pub(super) fn broadcast(
        &mut self,
        plugin: &str,
        page: String,
        tab: Option<u64>,
        operation: Operation,
        bytes: usize,
        work: &mut Work,
    ) {
        let Some(plugins) = &self.plugins else { return };
        let end = tab
            .or_else(|| plugins.pages.tabs(plugin, &page)?.last().copied())
            .unwrap_or(0);
        let task = Broadcast {
            page,
            tab,
            range: tab.unwrap_or(0)..=end,
            end,
            operation,
            bytes,
            waiting: Vec::new(),
            groups: Vec::new(),
            indices: HashMap::new(),
            targets: 0,
            credit: 0,
            refused: false,
            retained: plugins.pages.retained_bytes(plugin),
            added: 0,
            ready: None,
            checked: false,
        };
        self.publish_pages(plugin, task, work);
    }

    /// 先完成校验，再写入本轮可处理的标签，未完成的任务由进程保留。
    pub(super) fn publish_pages(
        &mut self,
        plugin: &str,
        mut broadcast: Broadcast,
        work: &mut Work,
    ) {
        let composing = self.composing_page();
        let draining = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|process| process.phase == Phase::Draining);
        let mut redraw = false;
        let mut overflow = false;
        while !broadcast.checked {
            let Some(plugins) = &mut self.plugins else {
                return;
            };
            let pages = &mut plugins.pages;
            let next = (!broadcast.range.is_empty())
                .then(|| {
                    pages
                        .tabs(plugin, &broadcast.page)
                        .and_then(|ids| ids.range(broadcast.range.clone()).next().copied())
                })
                .flatten();
            let Some(at) = next else {
                match &broadcast.operation {
                    Operation::Update(id, _, _)
                        if broadcast.groups.is_empty() && broadcast.waiting.is_empty() =>
                    {
                        let text = t!(
                            "plugin-log-code-update-missing",
                            id = id,
                            page = broadcast.page.as_str()
                        );
                        return self.code_log(plugin, &text);
                    }
                    Operation::Input {
                        id, found: false, ..
                    } if broadcast.waiting.is_empty() => {
                        let text = t!(
                            "plugin-log-code-no-input",
                            id = id,
                            page = broadcast.page.as_str()
                        );
                        return self.code_log(plugin, &text);
                    }
                    _ => {}
                }
                let available = plugins
                    .code
                    .running
                    .get(plugin)
                    .map_or(assets::MAX_ASSETS, |p| p.assets.available());
                let credit = if broadcast.targets == 1 {
                    broadcast.credit
                } else {
                    0
                };
                if broadcast.added != 0 && broadcast.added + broadcast.retained > available + credit
                {
                    return self.code_log(
                        plugin,
                        &t!(
                            "plugin-log-code-page-images",
                            page = broadcast.page.as_str()
                        ),
                    );
                }
                if let Some(process) = plugins.code.running.get_mut(plugin) {
                    for doc in broadcast.waiting.drain(..) {
                        overflow |=
                            !process
                                .parked
                                .push(doc, &broadcast.operation, broadcast.bytes);
                    }
                }
                broadcast.checked = true;
                break;
            };
            if work.scanned >= BATCH {
                break;
            }
            work.scanned += 1;
            let doc = DocumentId(at);
            let mut window = pages.field_chars;
            let room = pages.field_room();
            let ignore = composing == Some(doc)
                && matches!(&broadcast.operation, Operation::Input { id, .. }
                    if pages.get(doc).is_some_and(|p| p.focus.as_ref() == Some(id)));
            if !ignore
                && !work.replaying
                && !matches!(broadcast.operation, Operation::Title(_))
                && plugins
                    .code
                    .running
                    .get(plugin)
                    .is_some_and(|p| p.parked.tabs.contains_key(&at))
            {
                broadcast.waiting.push(doc);
            } else if let Some(open) = pages.get_mut(doc).filter(|p| !p.detached()) {
                match &mut broadcast.operation {
                    Operation::Input {
                        id,
                        value,
                        single,
                        found,
                    } => {
                        if !work.deliver(value.len(), 0) {
                            break;
                        }
                        if composing == Some(doc) && open.focus.as_deref() == Some(id)
                            || draining
                                && open
                                    .inputs
                                    .iter()
                                    .filter_map(|s| s.active())
                                    .any(|f| f.local && f.id == *id)
                        {
                            *found = true;
                        } else if let Some(accepted) =
                            open.set_input(id, value, single, &mut window, room)
                        {
                            *found = true;
                            if accepted && let Some(process) = plugins.code.running.get_mut(plugin)
                            {
                                process.files.replaced(doc, id);
                            }
                            pages.field_chars = window;
                            broadcast.refused |= !accepted;
                            redraw |= accepted;
                        }
                    }
                    Operation::Title(title) => {
                        if !work.deliver(0, 0) {
                            break;
                        }
                        if let Some(index) = self.editor.page_index(doc) {
                            let title = if title.is_empty() {
                                let file = open.file.clone();
                                self.code_page_title(plugin, &broadcast.page, file.as_deref())
                            } else {
                                title.clone()
                            };
                            let current = &mut self.editor.documents[index].title;
                            if current.as_ref() != Some(&title) {
                                *current = Some(title);
                                redraw = true;
                            }
                        }
                    }
                    _ => {
                        if let Some(open) = pages.get(doc) {
                            match broadcast.validate(plugin, pages, open, work) {
                                Ok(true) => {}
                                Ok(false) => break,
                                Err(()) => {
                                    return self.code_log_dropped(plugin, &broadcast.page, 1);
                                }
                            }
                        }
                    }
                }
            }
            broadcast.range = at + 1..=broadcast.end;
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let pages = &mut plugins.pages;
        'publish: while broadcast.checked && work.delivered < BATCH {
            if !pages.advance_assets(plugin, &mut work.nodes) {
                break;
            }
            if broadcast.ready.is_none() {
                broadcast.prepare(work);
            }
            let Some(delivery) = &mut broadcast.ready else {
                break;
            };
            let tree = &delivery.tree;
            while let Some(&doc) = delivery.docs.last() {
                let previous = pages.get(doc).and_then(|page| match &page.state {
                    PageState::Ready(old) => Some(old.nodes()),
                    _ => None,
                });
                if pages.storage.retirement_full()
                    || !work.deliver(
                        if delivery.fields {
                            tree.input_bytes()
                        } else {
                            0
                        },
                        tree.nodes().max(previous.unwrap_or(0)),
                    )
                {
                    break 'publish;
                }
                delivery.docs.pop();
                let window = pages.field_chars;
                let Some(open) = pages.get_mut(doc).filter(|p| !p.detached()) else {
                    continue;
                };
                if plugins
                    .code
                    .views
                    .as_ref()
                    .is_some_and(|views| views.protected(doc, tree))
                {
                    broadcast.refused = true;
                    continue;
                }
                // 移除前面的标签会改变序号，先按新位置确认输入框是否仍然可见。
                if composing == Some(doc)
                    && (!open.keeps_input(tree, delivery.removal.as_ref())
                        || matches!((&broadcast.operation, &open.state),
                        (Operation::Update(id, _, _), PageState::Ready(old))
                        if open.focus.as_deref().is_some_and(|focus| focus != id && old.under(id, focus))))
                {
                    if let Some(process) = plugins.code.running.get_mut(plugin) {
                        overflow |=
                            !process
                                .parked
                                .push(doc, &broadcast.operation, broadcast.bytes);
                    }
                    continue;
                }
                // 进程退出后，队列中的输入未必已写入管道。
                if draining
                    && delivery.fields
                    && open
                        .inputs
                        .iter()
                        .filter_map(|s| s.active())
                        .any(|field| field.local && !field.compatible(tree))
                {
                    continue;
                }
                let Some(total) = open.field_budget(tree, window) else {
                    broadcast.refused = true;
                    continue;
                };
                if !pages.fits(doc, tree, total) {
                    broadcast.refused = true;
                    continue;
                }
                let Some(open) = pages.get_mut(doc) else {
                    continue;
                };
                if !plugins.timers.accepts(open, tree, delivery.root.as_deref()) {
                    broadcast.refused = true;
                    continue;
                }
                if delivery.previous.is_none() {
                    open.view.near_end = None;
                }
                if let Some(previous) = delivery.previous {
                    if matches!(&open.state, PageState::Ready(old) if old.revision != previous) {
                        continue;
                    }
                } else if matches!(&open.state, PageState::Ready(old) if Arc::ptr_eq(old, tree)) {
                    redraw = true;
                    if !open.controls.patches.is_empty() {
                        work.changed.insert(doc);
                    }
                    open.controls.rendered(tree, None);
                    plugins.timers.sync_play(open);
                    continue;
                }
                if delivery.discard_media
                    || (delivery.previous.is_none()
                        && matches!(&open.state, PageState::Ready(old) if old.image_bytes() != 0 || old.animated))
                {
                    if let Some(layout) = self.preview.pages.current(doc) {
                        layout.remember(&mut open.view, open.scroll, open.focus.as_deref());
                    }
                    self.preview.pages.replace_media(doc, tree);
                }
                let change = match &broadcast.operation {
                    Operation::Update(id, node, _) => {
                        Some((id.as_str(), node.as_ref().and(delivery.root.as_deref())))
                    }
                    _ => None,
                };
                if let Some(process) = plugins.code.running.get_mut(plugin) {
                    process
                        .files
                        .replacing(open, tree, delivery.removal.as_ref());
                }
                if let Some(removal) = &delivery.removal {
                    pages.removed(doc, removal);
                }
                pages.field_chars = total;
                let Some(open) = pages.install(doc, PageState::Ready(tree.clone()), change) else {
                    continue;
                };
                if let Some(views) = &mut plugins.code.views {
                    views.reconcile(open)
                }
                if let Some(removal) = &delivery.removal {
                    open.view.removed(removal);
                }
                open.controls.rendered(tree, delivery.root.as_deref());
                let dropped = if delivery.fields {
                    open.live = total + open.live - window;
                    open.sync_fields()
                } else {
                    0
                };
                if let Some(process) = plugins.code.running.get_mut(plugin) {
                    process.files.reconcile(open);
                }
                plugins.timers.sync_play(open);
                pages.field_chars = pages.field_chars.saturating_sub(dropped);
                work.changed.insert(doc);
                if !pages.advance_assets(plugin, &mut work.nodes) {
                    break 'publish;
                }
            }
            if delivery.docs.is_empty() {
                broadcast.ready = None;
            }
        }
        if !broadcast.checked || broadcast.ready.is_some() || !broadcast.groups.is_empty() {
            if let Some(process) = plugins.code.running.get_mut(plugin) {
                process.broadcast = Some(Box::new(broadcast));
            }
        } else if broadcast.refused {
            self.code_log(
                plugin,
                &t!(
                    "plugin-log-code-page-budget",
                    page = broadcast.page.as_str()
                ),
            );
        }
        if overflow {
            self.code_log(plugin, t!("plugin-log-code-composition-full"));
        }
        if redraw {
            self.request_redraw();
        }
    }
}
