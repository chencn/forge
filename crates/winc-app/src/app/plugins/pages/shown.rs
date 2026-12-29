//! 页面在一个标签中的显示状态：用户在标签组中的选择，以及显示出来的可聚焦节点。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::item_tree::TreeState;
use super::media::{Anim, Repeat};
use super::tree::{NodeKind, Nodes, PageNode, tabs_key};
use super::{LinkTarget, PageAction, PageEvent, PageState, PluginPage, URL_KEY};
use crate::system::openable_url;

/// 一个页面计入焦点顺序的文字段链接最多的个数。
pub(crate) const MAX_SPAN_LINKS: usize = 64;

/// 由节点范围和链接序号生成焦点键，与实际点击目标分开。
pub(crate) fn link_key(scope: u64, index: usize) -> String {
    format!("{URL_KEY}link:{scope:x}:{index}")
}

/// 焦点键属于当前段落时返回链接的文字段序号。
pub(crate) fn link_index(scope: u64, key: &str) -> Option<usize> {
    let (owner, index) = key
        .strip_prefix(URL_KEY)?
        .strip_prefix("link:")?
        .split_once(':')?;
    if u64::from_str_radix(owner, 16).ok()? != scope {
        return None;
    }
    index.parse().ok()
}

/// 选项或标题的文字的散列，用于核对同一序号上的内容是否换过。
pub(crate) fn text_mark(text: &str) -> u64 {
    winc_typeset::memo_key(|hasher| std::hash::Hash::hash(text, hasher))
}

/// 标签组 `key` 的 `count` 个标题中，文字为 `title` 的标题的标识。插件给了标识的标签组只有一个标题
/// 时，文字变化后仍是同一个标题。
pub(crate) fn title_mark(key: &str, count: usize, title: &str) -> u64 {
    if count == 1 && !key.starts_with(URL_KEY) {
        return 0;
    }
    text_mark(title)
}

type LinkStops = HashMap<u64, Vec<(Arc<str>, Arc<str>)>>;
type DisclosureFold = (Option<usize>, Option<usize>, Instant, f32);

/// 标签组第 `at` 个子节点显示的标题，没有标题时为它的序号。
pub(crate) fn tab_title(titles: &[String], at: usize) -> Cow<'_, str> {
    match titles.get(at).filter(|title| !title.trim().is_empty()) {
        Some(title) => Cow::Borrowed(title),
        None => Cow::Owned((at + 1).to_string()),
    }
}

/// 用户在一个标签组中的选择。
#[derive(Debug, Clone)]
struct TabChoice {
    /// 标签组的焦点键。
    key: Arc<str>,
    /// 选择时插件给出的取值。插件给出别的取值后选择作废。
    base: Option<u16>,
    /// 用户选的子节点，折叠面板可以都不打开。
    value: Option<u16>,
    /// 最近打开过的子节点，键盘在折叠面板上作用于它。
    cursor: u16,
}

/// 一个动画的播放状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnimState {
    /// 正在显示的帧。
    pub frame: usize,
    /// 是否在播放。
    pub playing: bool,
    /// 是否正在倒着播放（往复播放的回程）。
    pub back: bool,
    /// 下一次换帧的时刻，刚开始播放、尚未排定时为 `None`。
    pub next: Option<Instant>,
}

impl AnimState {
    /// 动画 `anim` 刚显示时的状态：停在第一帧，`autoplay` 为真时开始播放。
    pub(crate) fn initial(anim: &Anim) -> Self {
        Self {
            frame: 0,
            playing: anim.autoplay && anim.frames.len() > 1,
            back: false,
            next: None,
        }
    }

    /// 播放一帧：按 `anim` 的重复方式前进，不再重复时停在最后一帧。
    pub(crate) fn advance(&mut self, anim: &Anim) {
        let last = anim.frames.len().saturating_sub(1);
        if last == 0 {
            self.playing = false;
            return;
        }
        let at = self.frame.min(last);
        match (self.back, at) {
            (false, at) if at < last => self.frame = at + 1,
            (false, _) => match anim.repeat {
                Repeat::Loop => self.frame = 0,
                Repeat::Once => self.playing = false,
                Repeat::Reflect => (self.back, self.frame) = (true, last - 1),
            },
            (true, at) if at > 0 => self.frame = at - 1,
            (true, _) => (self.back, self.frame) = (false, 1),
        }
    }

    /// 手动换到前一帧（`back` 为真）或后一帧，到两端时绕到另一端。
    pub(crate) fn step(&mut self, anim: &Anim, back: bool) {
        let count = anim.frames.len().max(1);
        let at = self.frame.min(count - 1);
        self.frame = match back {
            true => (at + count - 1) % count,
            false => (at + 1) % count,
        };
        self.back = false;
        self.next = None;
    }

    /// 开始或暂停播放。停在最后一帧的单次播放从头开始。
    pub(crate) fn toggle(&mut self, anim: &Anim) {
        self.playing = !self.playing && anim.frames.len() > 1;
        self.next = None;
        let last = anim.frames.len().saturating_sub(1);
        if self.playing && !self.back && self.frame >= last && anim.repeat == Repeat::Once {
            self.frame = 0;
        }
    }

    /// 到了 `now` 时按需换帧，返回帧是否变了。尚未排定下一次换帧时排定，不换帧。
    pub(crate) fn tick(&mut self, anim: &Anim, now: Instant) -> bool {
        if !self.playing {
            self.next = None;
            return false;
        }
        let dur = Duration::from_millis(u64::from(anim.duration(self.frame)));
        let Some(due) = self.next else {
            self.next = Some(now + dur);
            return false;
        };
        if now < due {
            return false;
        }
        let before = self.frame;
        self.advance(anim);
        let dur = Duration::from_millis(u64::from(anim.duration(self.frame)));
        self.next = self.playing.then(|| {
            if due + dur > now {
                due + dur
            } else {
                now + dur
            }
        });
        self.frame != before || !self.playing
    }
}

/// 滚动容器标识、可见节点标识、该节点为树形列表时其中可见的项，以及相对视口的纵坐标。
type ScrollAnchor = (Option<Arc<str>>, Arc<str>, Option<Arc<str>>, f32);

/// 将键盘交给输入框之前，必须先排出该输入框。
#[derive(Debug, Clone)]
pub(crate) enum Reveal {
    /// 仅定位节点。
    Node(String),
    /// 定位后接收输入，可指定将光标移至开头或末尾。
    Field(String, Option<bool>),
}

impl std::ops::Deref for Reveal {
    type Target = str;
    fn deref(&self) -> &str {
        match self {
            Self::Node(id) | Self::Field(id, _) => id,
        }
    }
}

/// 不同窗格宽度下截短的退出说明。
#[derive(Debug, Clone, Default)]
pub(crate) struct FailureLabels {
    /// 进程退出时的原文。
    pub message: Arc<str>,
    /// 每项记录宽度、字号、缩放比例和截短后的文字。
    pub labels: Vec<([f32; 3], Arc<str>)>,
}

#[derive(Debug, Clone)]
struct FocusIndex {
    revision: u64,
    order: Vec<(Arc<str>, bool)>,
    positions: HashMap<Arc<str>, usize>,
}

/// 页面在一个标签中的显示状态。
#[derive(Debug, Clone, Default)]
pub(crate) struct PageView {
    focus_index: Option<Box<FocusIndex>>,
    /// 启动说明按语言和插件名称复用。
    pub starting: Option<(usize, String, Arc<str>)>,
    /// 进程退出后的说明文字。
    pub failure: Option<Box<FailureLabels>>,
    /// 只读文字的选区，空选区保留单击位置。
    pub selection: Option<Box<super::super::page_input::PageSelection>>,
    /// 上次核对动画状态时的内容版本号。
    anim_revision: u64,
    /// 各动画的播放状态，键为动画的焦点键。
    pub anims: HashMap<Arc<str>, AnimState>,
    /// 各标签组中用户的选择。
    choices: Vec<TabChoice>,
    /// 轻量披露行最近一次开合变化的时间，用于平滑旋转小箭头。
    pub(crate) disclosures: HashMap<(Arc<str>, u16), (bool, Instant)>,
    /// 可折叠容器（`box.open`）的展开收起动画状态（目标展开态、起始时刻、当前展开比例）。
    folds: HashMap<Arc<str>, (bool, Instant, f32)>,
    /// 轻量披露面板（`tabs(kind: "disclosure")`）的内容展开收起动画状态
    /// （目标展开项、动画期间展示的项、起始时刻、当前展开比例）。
    disclosure_folds: HashMap<Arc<str>, DisclosureFold>,
    /// 上次同步折叠动画时的页面内容版本；无动画且版本未变时跳过全树遍历。
    folds_revision: Option<u64>,
    /// 是否有容器或披露面板的折叠动画正在进行。
    folds_animating: bool,
    /// 内容中各树形列表的展开和选中状态，见 [`PluginPage::sync_trees`]。
    pub trees: HashMap<Arc<str>, TreeState>,
    /// 显示状态的版本号，选择或折叠块的开合变化时加一，布局据此判断是否重排。
    pub revision: u64,
    /// 输入框高度或表格滚动位置变化后使上次绘制的命中范围失效。
    pub geometry: u64,
    /// 最近一次本地多行编辑的序号和目标。
    pub edit: (u64, Option<Arc<str>>),
    /// 点过、和原文开合相反的折叠块，见 `winc_typeset::Cx::toggled`。
    pub toggled: HashMap<u64, HashSet<u64>>,
    /// 只登记实际排出的链接，折行的同一链接只有一个焦点。
    pub links: LinkStops,
    /// 比正文列宽的表格的横向滚动位置（逻辑像素），键为表格所在行的标识和表格在其中的序号。
    pub hscroll: HashMap<(u64, u16), f32>,
    /// 紧凑下拉菜单在本地改动后的当前项，宽度按它而不是节点中的取值计算。
    pub picks: HashMap<Arc<str>, Option<u16>>,
    /// 容器的纵向滚动量，跟随末尾的容器只在离开末尾时记录偏移。
    pub offsets: HashMap<Arc<str>, f32>,
    /// 最近一次手动滚动页面或容器的时刻。
    pub(in crate::app) scrolled: Option<Instant>,
    /// 最近一次拖动的滚动条实例。
    pub(in crate::app) dragged: Option<winc_layout::Scrollbar>,
    /// 内容更新前从内向外记录的可见节点。
    pub anchors: Vec<ScrollAnchor>,
    /// 等待新布局完成后定位的节点。
    pub reveal: Option<Reveal>,
    /// 最近报告的页尾状态和下次允许发送的时刻。
    pub(in crate::app::plugins) near_end: Option<(bool, Instant)>,
}

/// 页面中的一个标签组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TabsInfo {
    /// 插件给出的标识，有时选择变化发给插件。
    pub id: Option<Arc<str>>,
    /// 是否为折叠面板。
    pub accordion: bool,
    /// 插件给出的打开的子节点。
    pub rendered: Option<u16>,
    /// 子节点数。
    pub count: usize,
}

impl PageView {
    /// 推进页面内所有可折叠容器与轻量披露面板的展开收起动画，返回是否仍有动画进行中。
    pub(crate) fn sync_folds(&mut self, tree: &super::PageTree) -> bool {
        if !self.folds_animating && self.folds_revision == Some(tree.revision) {
            return false;
        }
        const DURATION: f32 = 0.15;
        let now = Instant::now();
        let settled = now.checked_sub(Duration::from_secs(1)).unwrap_or(now);
        let mut animating = false;
        let mut path = Vec::new();
        let mut changed = false;

        fn step_fold(started: Instant, now: Instant, opening: bool) -> (f32, bool) {
            let raw =
                (now.saturating_duration_since(started).as_secs_f32() / DURATION).clamp(0.0, 1.0);
            let eased = 1.0 - (1.0 - raw).powi(3);
            let next = if opening { eased } else { 1.0 - eased };
            (next, raw < 1.0)
        }

        fn walk(
            view: &mut PageView,
            nodes: &Nodes,
            path: &mut Vec<u16>,
            now: Instant,
            settled: Instant,
            animating: &mut bool,
            changed: &mut bool,
        ) {
            for (at, node) in nodes.iter().enumerate() {
                path.push(at as u16);
                match &node.kind {
                    NodeKind::Box {
                        open,
                        rail,
                        children,
                        ..
                    } => {
                        if let Some(id) = node
                            .id
                            .as_ref()
                            .filter(|id| *rail || !*open || view.folds.contains_key(*id))
                        {
                            let target = if *open { 1.0 } else { 0.0 };
                            if view.folds.len() >= 192 && !view.folds.contains_key(id) {
                                view.folds.retain(|_, (_, _, t)| *t > 0.0 && *t < 1.0);
                            }
                            let entry = view
                                .folds
                                .entry(Arc::clone(id))
                                .or_insert((*open, settled, target));
                            if entry.0 != *open {
                                entry.0 = *open;
                                entry.1 = now;
                            }
                            let (next, active) = step_fold(entry.1, now, *open);
                            if (next - entry.2).abs() > 0.0005 {
                                entry.2 = next;
                                *changed = true;
                            }
                            *animating |= active;
                        }
                        walk(view, children, path, now, settled, animating, changed);
                    }
                    NodeKind::Tabs {
                        accordion: true,
                        subtle: true,
                        selected,
                        children,
                        ..
                    } => {
                        let key: Arc<str> = Arc::from(&*tabs_key(node.id.as_ref(), path));
                        let open = view.open_child(&key, true, *selected, children.len());
                        let init_t = if open.is_some() { 1.0 } else { 0.0 };
                        if view.disclosure_folds.len() >= 128
                            && !view.disclosure_folds.contains_key(&key)
                        {
                            view.disclosure_folds
                                .retain(|_, (_, _, _, t)| *t > 0.0 && *t < 1.0);
                        }
                        let entry = view
                            .disclosure_folds
                            .entry(key)
                            .or_insert((open, open, settled, init_t));
                        if entry.0 != open {
                            if open.is_some() {
                                entry.1 = open;
                            }
                            entry.0 = open;
                            entry.2 = now;
                        }
                        let (next, active) = step_fold(entry.2, now, open.is_some());
                        if !active && open.is_none() {
                            entry.1 = None;
                        }
                        if (next - entry.3).abs() > 0.0005 {
                            entry.3 = next;
                            *changed = true;
                        }
                        *animating |= active;
                        if let Some(shown) = entry.1
                            && shown < children.len()
                        {
                            path.push(shown as u16);
                            walk(
                                view,
                                children[shown].children(),
                                path,
                                now,
                                settled,
                                animating,
                                changed,
                            );
                            path.pop();
                        }
                    }
                    NodeKind::Tabs {
                        accordion,
                        selected,
                        children,
                        ..
                    } => {
                        let key = tabs_key(node.id.as_ref(), path);
                        if let Some(at) =
                            view.open_child(&key, *accordion, *selected, children.len())
                            && at < children.len()
                        {
                            path.push(at as u16);
                            walk(
                                view,
                                children[at].children(),
                                path,
                                now,
                                settled,
                                animating,
                                changed,
                            );
                            path.pop();
                        }
                    }
                    _ => {}
                }
                path.pop();
            }
        }

        walk(
            self,
            &tree.roots,
            &mut path,
            now,
            settled,
            &mut animating,
            &mut changed,
        );
        if changed {
            self.revision += 1;
        }
        self.folds_revision = Some(tree.revision);
        self.folds_animating = animating;
        animating
    }

    /// 返回带标识容器 `id` 当前的展开比例（0.0 = 完全收起，1.0 = 完全展开）。
    pub(crate) fn fold_factor(&self, id: Option<&Arc<str>>, open: bool) -> f32 {
        id.and_then(|id| self.folds.get(id))
            .map_or(if open { 1.0 } else { 0.0 }, |&(_, _, t)| t)
    }

    /// 返回轻量披露面板 `key` 当前需要绘制的子节点索引及展开比例（含收起过渡期间）。
    pub(crate) fn disclosure_panel(&self, key: &str, open: Option<usize>) -> Option<(usize, f32)> {
        if let Some(&(_, shown, _, t)) = self.disclosure_folds.get(key) {
            return shown.filter(|_| t > 0.0).map(|at| (at, t));
        }
        open.map(|at| (at, 1.0))
    }

    /// 按本地取值 `patches` 更新紧凑下拉菜单的当前项，有变化时使布局失效。
    pub(crate) fn sync_picks(&mut self, patches: &HashMap<Arc<str>, super::controls::Widget>) {
        use super::controls::Widget;
        let compact = |widget: &Widget| match widget {
            Widget::Select {
                compact: true,
                selected,
                ..
            } => Some(selected.first().copied()),
            _ => None,
        };
        let count = patches.values().filter(|w| compact(w).is_some()).count();
        let same = count == self.picks.len()
            && patches
                .iter()
                .all(|(id, w)| compact(w).is_none_or(|pick| self.picks.get(id) == Some(&pick)));
        if !same {
            self.picks = patches
                .iter()
                .filter_map(|(id, w)| Some((id.clone(), compact(w)?)))
                .collect();
            self.revision += 1;
        }
    }

    /// 焦点顺序和反向索引共用节点标识。
    pub(super) fn focus_bytes(&self) -> usize {
        self.focus_index.as_ref().map_or(0, |idx| {
            idx.order.capacity() * 32 + idx.positions.capacity() * 48 + idx.order.len() * 64
        })
    }
    /// 排版链接或页面内容改变时清除焦点顺序。
    pub(crate) fn clear_focus_index(&mut self) {
        self.focus_index = None;
    }
    /// 按当前内容高度计算容器的实际偏移。
    pub(crate) fn offset(&self, id: &str, max: f32, end: bool) -> f32 {
        self.offsets
            .get(id)
            .copied()
            .unwrap_or(if end { max } else { 0.0 })
            .clamp(0.0, max)
    }

    fn store_offset(&mut self, id: &Arc<str>, offset: f32, max: f32, end: bool) {
        if end && offset == max {
            self.offsets.remove(id);
        } else if let Some(old) = self.offsets.get_mut(id) {
            *old = offset;
        } else if end || offset > 0.0 {
            self.offsets.insert(id.clone(), offset);
        }
    }

    /// 到达末尾时恢复跟随，偏移变化后使旧命中范围失效。
    pub(crate) fn set_offset(&mut self, id: &Arc<str>, offset: f32, max: f32, end: bool) {
        if self.offset(id, max, end) != offset {
            self.geometry += 1;
        }
        self.store_offset(id, offset, max, end);
    }

    /// 绘制同步视口时保存偏移，不使当前帧已登记的命中范围失效。
    pub(crate) fn sync_offset(&mut self, id: &Arc<str>, offset: f32, max: f32, end: bool) {
        self.store_offset(id, offset, max, end);
    }

    /// 焦点键为 `key` 的标签组打开的子节点：用户的选择仍有效时按选择，否则按插件给出的取值
    /// `rendered`。标签组总有一个打开的子节点，超出范围时打开最后一个。
    pub(crate) fn open_child(
        &self,
        key: &str,
        accordion: bool,
        rendered: Option<u16>,
        count: usize,
    ) -> Option<usize> {
        let chosen = match self.choice(key) {
            Some(choice) if choice.base == rendered => choice.value,
            _ => rendered,
        };
        match accordion {
            true => chosen.map(usize::from).filter(|&at| at < count),
            false => (count > 0).then(|| usize::from(chosen.unwrap_or(0)).min(count - 1)),
        }
    }

    /// 键盘在标签组 `key` 上作用的子节点：打开的子节点，都没有打开时为最近打开过的那个。
    pub(crate) fn cursor(&self, key: &str, info: &TabsInfo) -> usize {
        let open = self.open_child(key, info.accordion, info.rendered, info.count);
        open.unwrap_or(self.last_open(key))
            .min(info.count.saturating_sub(1))
    }

    /// 标签组 `key` 中用户最近打开过的子节点，没有选择过时为 0。
    pub(crate) fn last_open(&self, key: &str) -> usize {
        self.choice(key)
            .map_or(0, |choice| usize::from(choice.cursor))
    }

    /// 记下用户在标签组 `key` 中选了 `value`，此时插件给出的取值为 `rendered`。
    pub(crate) fn choose(&mut self, key: &str, rendered: Option<u16>, value: Option<u16>) {
        let at = match self.choices.iter().position(|choice| &*choice.key == key) {
            Some(at) => at,
            None => {
                self.choices.push(TabChoice {
                    key: Arc::from(key),
                    base: rendered,
                    value,
                    cursor: 0,
                });
                self.choices.len() - 1
            }
        };
        let choice = &mut self.choices[at];
        choice.base = rendered;
        choice.value = value;
        if let Some(value) = value {
            choice.cursor = value;
        }
        self.folds_revision = None;
        self.revision += 1;
    }

    /// 仅复制可见性检查所需的选择，按移除后的序号判断组字位置。
    pub(in crate::app::plugins) fn after_removal(
        &self,
        removal: &(String, usize, usize, bool),
    ) -> Self {
        let mut view = Self {
            choices: self.choices.clone(),
            ..Self::default()
        };
        view.removed(removal);
        view
    }

    /// 同步标签移除后的基准值、选择和键盘位置。
    pub(in crate::app::plugins) fn removed(
        &mut self,
        (key, at, count, accordion): &(String, usize, usize, bool),
    ) {
        if let Some(choice) = self.choices.iter_mut().find(|choice| &*choice.key == key) {
            let shift = |value| super::after_removal(value, *at, *count, *accordion);
            choice.base = shift(choice.base);
            choice.value = shift(choice.value);
            choice.cursor =
                super::after_removal(Some(choice.cursor), *at, *count, false).unwrap_or(0);
            self.revision += 1;
        }
    }

    /// 翻转折叠块 `id` 的开合。
    pub(crate) fn toggle(&mut self, scope: u64, id: u64) {
        let ids = self.toggled.entry(scope).or_default();
        if !ids.remove(&id) {
            ids.insert(id);
        }
        if ids.is_empty() {
            self.toggled.remove(&scope);
        }
        self.revision += 1;
    }

    /// 标签组 `key` 中用户的选择。
    fn choice(&self, key: &str) -> Option<&TabChoice> {
        self.choices.iter().find(|choice| &*choice.key == key)
    }
}

impl PluginPage {
    /// 内容变化之后去掉已经作废的选择：标签组已不在内容中，或插件给出了别的取值。
    pub(crate) fn sync_view(&mut self) {
        let PageState::Ready(tree) = &self.state else {
            return;
        };
        if self.view.anim_revision != tree.revision {
            self.view.offsets.retain(|id, _| {
                matches!(
                    tree.scroll_box(id).map(|node| &node.kind),
                    Some(NodeKind::DocumentView(_))
                        | Some(NodeKind::Box {
                            max_height: Some(_),
                            ..
                        })
                        | Some(NodeKind::Box { grow: true, .. })
                )
            });
        }
        if !self.view.toggled.is_empty() || !self.view.links.is_empty() {
            let mut live = HashSet::new();
            collect_scopes(&tree.roots, &mut Vec::new(), &mut live);
            self.view.toggled.retain(|scope, _| live.contains(scope));
            self.view.links.retain(|scope, _| live.contains(scope));
        }
        if self.view.anim_revision != tree.revision && !self.view.anims.is_empty() {
            let mut alive = HashSet::new();
            each_anim(&tree.roots, &mut Vec::new(), None, &mut |key, anim| {
                if let Some(state) = self.view.anims.get_mut(key) {
                    state.frame = state.frame.min(anim.frames.len() - 1);
                    state.back &= anim.repeat == Repeat::Reflect;
                    state.playing &= anim.frames.len() > 1;
                    alive.insert(key.to_owned());
                }
            });
            self.view.anims.retain(|key, _| alive.contains(&**key));
        }
        self.view.anim_revision = tree.revision;
        if self.view.choices.is_empty() {
            return;
        }
        let mut alive = HashMap::new();
        each_tabs(&tree.roots, &mut Vec::new(), &mut |key, info| {
            alive.insert(Arc::<str>::from(key), info.rendered);
        });
        let before = self.view.choices.len();
        (self.view.choices).retain(|choice| alive.get(&choice.key) == Some(&choice.base));
        if self.view.choices.len() != before {
            self.view.revision += 1;
        }
    }

    /// 焦点键为 `key` 的标签组，内容中没有时返回 `None`。
    pub(crate) fn tabs_info(&self, key: &str) -> Option<TabsInfo> {
        let PageState::Ready(tree) = &self.state else {
            return None;
        };
        let mut found = None;
        each_tabs(&tree.roots, &mut Vec::new(), &mut |other, info| {
            if found.is_none() && other == key {
                found = Some(info);
            }
        });
        found
    }

    /// 当前可见子树中是否包含范围标识为 `scope` 的排版块（用于校验旧 `<details>` 命中）。
    pub(crate) fn has_visible_scope(&self, scope: u64) -> bool {
        let PageState::Ready(tree) = &self.state else {
            return false;
        };
        any_node(
            &tree.roots,
            &mut Vec::new(),
            Some(&self.view),
            &mut |node, path| {
                matches!(node.kind, NodeKind::Typeset(_)) && node.scope(path) == scope
            },
        )
    }

    /// 当前可见子树中是否仍包含目标地址为 `url` 的链接。
    pub(crate) fn has_visible_url(&self, url: &str) -> bool {
        let PageState::Ready(tree) = &self.state else {
            return false;
        };
        any_node(
            &tree.roots,
            &mut Vec::new(),
            Some(&self.view),
            &mut |node, path| {
                match &node.kind {
                NodeKind::Link { url: Some(u), .. } => u == url,
                NodeKind::Rich(rich) => node
                    .linked
                    .iter()
                    .any(|&i| matches!(&rich.spans[i].style.link, Some(LinkTarget::Url(u)) if &**u == url)),
                NodeKind::Typeset(_) => self
                    .view
                    .links
                    .get(&node.scope(path))
                    .is_some_and(|links| links.iter().any(|(_, u)| &**u == url)),
                _ => false,
            }
            },
        )
    }

    /// 标签组 `key` 显示出来时，返回第 `at` 个标题的标识。
    pub(crate) fn tab_mark(&self, key: &str, at: u16) -> Option<u64> {
        let PageState::Ready(tree) = &self.state else {
            return None;
        };
        let mut found = None;
        any_node(
            &tree.roots,
            &mut Vec::new(),
            Some(&self.view),
            &mut |node, path| {
                let NodeKind::Tabs {
                    titles, children, ..
                } = &node.kind
                else {
                    return false;
                };
                if tabs_key(node.id.as_ref(), path) != key {
                    return false;
                }
                let (at, count) = (usize::from(at), children.len());
                found = (at < count).then(|| title_mark(key, count, &tab_title(titles, at)));
                true
            },
        );
        found
    }

    /// 焦点键为 `key` 的显示出来的动画。
    pub(crate) fn anim_of(&self, key: &str) -> Option<Anim> {
        let PageState::Ready(tree) = &self.state else {
            return None;
        };
        if !tree.animated {
            return None;
        }
        let mut found = None;
        each_anim(
            &tree.roots,
            &mut Vec::new(),
            Some(&self.view),
            &mut |other, anim| {
                if other == key {
                    found = Some(anim.clone());
                }
            },
        );
        found
    }

    /// 按可见顺序循环定位，返回目标以及起点和终点是否为输入框。
    pub(in crate::app::plugins) fn focus_stops(
        &mut self,
        back: bool,
    ) -> Option<(String, bool, bool)> {
        let PageState::Ready(_) = &self.state else {
            return None;
        };
        if self
            .view
            .focus_index
            .as_ref()
            .is_none_or(|index| index.revision != self.view.revision)
        {
            let order: Vec<_> = self
                .stops(None)
                .into_iter()
                .map(|(k, a)| (k, a == PageAction::Field))
                .collect();
            let positions = order
                .iter()
                .enumerate()
                .map(|(i, (key, _))| (key.clone(), i))
                .collect();
            self.view.focus_index = Some(Box::new(FocusIndex {
                revision: self.view.revision,
                order,
                positions,
            }));
        }
        let index = self.view.focus_index.as_ref()?;
        let count = index.order.len();
        if count == 0 {
            return None;
        }
        let current = self
            .focus
            .as_ref()
            .and_then(|k| index.positions.get(k.as_str()))
            .copied();
        let next = if back {
            (current.unwrap_or(0) + count - 1) % count
        } else {
            current.map_or(0, |i| (i + 1) % count)
        };
        let (key, lands) = &index.order[next];
        Some((
            key.to_string(),
            current.is_some_and(|i| index.order[i].1),
            *lands,
        ))
    }

    /// 等待附件期间节点可能被替换、隐藏或禁用。富文本链接和图片热点没有独立的节点。
    pub(in crate::app::plugins) fn accepts_action(&self, event: &PageEvent) -> bool {
        let PageState::Ready(tree) = &self.state else {
            return false;
        };
        match event {
            PageEvent::Activate(id) => tree
                .visible(id, &self.view)
                .is_some_and(|n| n.kind.activatable()),
            PageEvent::ClickItem { id, item } | PageEvent::Expand { id, item, .. } => self
                .item_tree(id)
                .is_some_and(|items| items.find(item).is_some()),
            PageEvent::Click(id) if tree.contains(id) => {
                matches!(self.action_of(id), Some(PageAction::Click(_)))
                    || tree
                        .visible(id, &self.view)
                        .is_some_and(|n| n.kind.clickable())
            }
            PageEvent::Click(id) => any_node(
                &tree.roots,
                &mut Vec::new(),
                Some(&self.view),
                &mut |node, _| {
                    match &node.kind {
                    NodeKind::Media(media) => media.hotspots.iter().any(|spot| spot.id.as_deref() == Some(id)),
                    NodeKind::Code { action: Some(action), .. } => &*action.id == id,
                    NodeKind::Rich(rich) => node.linked.iter().any(|&i| {
                        matches!(&rich.spans[i].style.link, Some(LinkTarget::Click(key)) if &**key == id)
                    }),
                    _ => false,
                }
                },
            ),
            _ => true,
        }
    }

    /// 指定焦点时只构造与之相符的动作。
    pub(super) fn stops(&self, target: Option<&str>) -> Vec<(Arc<str>, PageAction)> {
        let PageState::Ready(tree) = &self.state else {
            return Vec::new();
        };
        let mut stops = Stops {
            target,
            view: &self.view,
            list: Vec::new(),
            links: 0,
        };
        let mut path = Vec::new();
        for (at, node) in tree.roots.iter().enumerate() {
            path.push(at as u16);
            stops.visit(node, &mut path);
            path.pop();
        }
        stops.list
    }
}

fn collect_scopes(nodes: &Nodes, path: &mut Vec<u16>, out: &mut HashSet<u64>) {
    for (i, node) in nodes.iter().enumerate() {
        path.push(i as u16);
        if matches!(node.kind, NodeKind::Typeset(_)) {
            out.insert(node.scope(path));
        }
        collect_scopes(node.children(), path, out);
        path.pop();
    }
}

/// 收集可聚焦节点时的状态。
struct Stops<'a> {
    target: Option<&'a str>,
    /// 页面的显示状态。
    view: &'a PageView,
    /// 已收集的焦点。
    list: Vec<(Arc<str>, PageAction)>,
    /// 已收集的文字段链接数。
    links: usize,
}

impl Stops<'_> {
    /// 收集位置 `path` 上的节点 `node` 及其显示出来的子节点中的焦点。
    fn visit(&mut self, node: &PageNode, path: &mut Vec<u16>) {
        if self.target.is_some()
            && (!self.list.is_empty()
                || matches!(
                    node.kind,
                    NodeKind::Button { .. }
                        | NodeKind::Link { url: None, .. }
                        | NodeKind::Input { .. }
                        | NodeKind::Control(..)
                        | NodeKind::Tree(_)
                        | NodeKind::Canvas(_)
                ))
        {
            return;
        }
        if self.target.is_none()
            && node.kind.activatable()
            && let Some(id) = &node.id
        {
            self.list.push((id.clone(), PageAction::Activate));
        }
        match &node.kind {
            NodeKind::Button {
                disabled: false, ..
            }
            | NodeKind::Link { url: None, .. } => {
                if let Some(id) = &node.id {
                    self.list
                        .push((id.clone(), PageAction::Click(id.to_string())));
                }
            }
            NodeKind::Input { caption, .. } if !caption.disabled => {
                if let Some(id) = &node.id {
                    self.list.push((id.clone(), PageAction::Field));
                }
            }
            NodeKind::Control(caption, widget) if !caption.disabled => {
                if let Some(id) = &node.id {
                    self.list.push((id.clone(), PageAction::Control));
                    if widget.range() {
                        self.list.push((
                            format!("{id}{}", super::controls::HIGH).into(),
                            PageAction::Control,
                        ));
                    }
                }
            }
            NodeKind::Canvas(_) => {
                if let Some(id) = &node.id {
                    self.list.push((id.clone(), PageAction::Canvas));
                }
            }
            NodeKind::Tree(tree) if !tree.items.is_empty() => {
                if let Some(id) = &node.id {
                    self.list.push((id.clone(), PageAction::Tree));
                }
            }
            NodeKind::Anim(_) => {
                let key = tabs_key(node.id.as_ref(), path);
                if self.target.is_none_or(|wanted| key == wanted) {
                    self.list.push((
                        node.id.clone().unwrap_or_else(|| Arc::from(key.as_ref())),
                        PageAction::Anim,
                    ));
                }
            }
            NodeKind::Link { url: Some(url), .. }
                if self
                    .target
                    .is_none_or(|key| link_index(node.scope(path), key) == Some(0)) =>
            {
                self.list.push((
                    link_key(node.scope(path), 0).into(),
                    PageAction::Open(url.clone()),
                ))
            }
            NodeKind::Rich(rich) => {
                for &i in &node.linked {
                    let Some(target) = &rich.spans[i].style.link else {
                        continue;
                    };
                    if self.links >= MAX_SPAN_LINKS {
                        break;
                    }
                    self.links += 1;
                    if self
                        .target
                        .is_some_and(|key| link_index(node.scope(path), key) != Some(i))
                    {
                        continue;
                    }
                    let action = match target {
                        LinkTarget::Url(url) => PageAction::Open(url.to_string()),
                        LinkTarget::Click(id) => PageAction::Click(id.to_string()),
                    };
                    self.list
                        .push((link_key(node.scope(path), i).into(), action));
                }
            }
            NodeKind::Typeset(_) => {
                if let Some(links) = self.view.links.get(&node.scope(path)) {
                    for (key, url) in links {
                        if self.links >= MAX_SPAN_LINKS {
                            break;
                        }
                        self.links += 1;
                        if self.target.is_some_and(|wanted| wanted != &**key) {
                            continue;
                        }
                        let action = if openable_url(url) {
                            PageAction::Open(url.to_string())
                        } else {
                            PageAction::ClickUrl(url.to_string())
                        };
                        self.list.push((Arc::clone(key), action));
                    }
                }
            }
            NodeKind::Tabs {
                accordion,
                selected,
                children,
                ..
            } => {
                let key = tabs_key(node.id.as_ref(), path);
                let open = self
                    .view
                    .open_child(&key, *accordion, *selected, children.len());
                if self.target.is_none_or(|wanted| key == wanted) {
                    self.list.push((
                        node.id.clone().unwrap_or_else(|| Arc::from(key.as_ref())),
                        PageAction::Tabs,
                    ));
                }
                if let Some(at) = open {
                    path.push(at as u16);
                    self.visit(&children[at], path);
                    path.pop();
                }
            }
            NodeKind::Box { open, children, .. } => {
                if !*open {
                    return;
                }
                for (at, child) in children.iter().enumerate() {
                    path.push(at as u16);
                    self.visit(child, path);
                    path.pop();
                }
            }
            _ => {}
        }
    }
}

/// 按文档顺序对 `nodes` 中的每个动画调用 `f`，传入焦点键和动画。`path` 为 `nodes` 所在的位置。
/// 给出显示状态 `view` 时只访问显示出来的：标签组只进入打开的子节点。
fn each_anim(
    nodes: &Nodes,
    path: &mut Vec<u16>,
    view: Option<&PageView>,
    f: &mut dyn FnMut(&str, &Anim),
) {
    any_node(nodes, path, view, &mut |node, path| {
        if let NodeKind::Anim(anim) = &node.kind {
            f(&tabs_key(node.id.as_ref(), path), anim);
        }
        false
    });
}

/// 沿节点路径查找，给出显示状态时只访问标签组中展开的分支。
fn any_node(
    nodes: &Nodes,
    path: &mut Vec<u16>,
    view: Option<&PageView>,
    test: &mut dyn FnMut(&PageNode, &[u16]) -> bool,
) -> bool {
    nodes.iter().enumerate().any(|(i, node)| {
        path.push(i as u16);
        let found = visit_node(node, path, view, test);
        path.pop();
        found
    })
}

fn visit_node(
    node: &PageNode,
    path: &mut Vec<u16>,
    view: Option<&PageView>,
    test: &mut dyn FnMut(&PageNode, &[u16]) -> bool,
) -> bool {
    if test(node, path) {
        return true;
    }
    if let (
        NodeKind::Tabs {
            accordion,
            selected,
            children,
            ..
        },
        Some(view),
    ) = (&node.kind, view)
    {
        let key = tabs_key(node.id.as_ref(), path);
        return view
            .open_child(&key, *accordion, *selected, children.len())
            .is_some_and(|open| {
                path.push(open as u16);
                let found = visit_node(&children[open], path, Some(view), test);
                path.pop();
                found
            });
    }
    any_node(node.children(), path, view, test)
}

/// 按文档顺序对 `nodes` 中的每个标签组（含未显示的）调用 `f`，传入焦点键和信息。`path` 为
/// `nodes` 所在的位置。
fn each_tabs(nodes: &Nodes, path: &mut Vec<u16>, f: &mut dyn FnMut(&str, TabsInfo)) {
    for (at, node) in nodes.iter().enumerate() {
        path.push(at as u16);
        if let NodeKind::Tabs {
            accordion,
            selected,
            children,
            ..
        } = &node.kind
        {
            let info = TabsInfo {
                id: node.id.clone(),
                accordion: *accordion,
                rendered: *selected,
                count: children.len(),
            };
            f(&tabs_key(node.id.as_ref(), path), info);
        }
        each_tabs(node.children(), path, f);
        path.pop();
    }
}
