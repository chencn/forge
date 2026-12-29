//! 每个标签只保存初值引用，首次访问时才分配光标、选区和撤销状态。

use super::*;
use std::sync::{
    OnceLock,
    atomic::{AtomicUsize, Ordering},
};

const LIMIT: usize = 128 << 20;

/// 尚未访问的输入框只记录构造参数。
#[derive(Debug, Clone)]
pub(crate) struct Slot {
    /// 节点标识供布局建立索引。
    pub id: String,
    value: Option<Arc<String>>,
    chars: usize,
    multiline: bool,
    min_lines: u8,
    kind: InputKind,
    disabled: bool,
    pub(super) language: Option<Arc<str>>,
    state: OnceLock<Box<PageField>>,
}

impl Slot {
    fn create(&self) -> Box<PageField> {
        Box::new(PageField::new(
            &self.id,
            self.value.as_ref().expect("初值存在"),
            self.chars,
            (self.multiline, self.min_lines),
            self.kind,
            self.disabled,
            self.language.as_ref(),
        ))
    }

    /// 只检查已有状态，不为未编辑的输入框分配空间。
    pub(in crate::app::plugins) fn active(&self) -> Option<&PageField> {
        self.state.get().map(Box::as_ref)
    }

    /// 仅借用已经分配的编辑状态。
    pub(super) fn active_mut(&mut self) -> Option<&mut PageField> {
        self.state.get_mut().map(Box::as_mut)
    }
    /// 取当前文字或尚未编辑的初值长度。
    pub(super) fn count(&self) -> usize {
        self.active().map_or(self.chars, |f| f.chars)
    }
}

impl std::ops::Deref for Slot {
    type Target = PageField;
    fn deref(&self) -> &PageField {
        self.state.get_or_init(|| self.create())
    }
}

impl std::ops::DerefMut for Slot {
    fn deref_mut(&mut self) -> &mut PageField {
        if self.state.get().is_none() {
            let _ = self.state.set(self.create());
        }
        self.value = None;
        self.state.get_mut().expect("输入框已初始化")
    }
}

impl PluginPage {
    /// 核对输入类型，保留同类输入框的当前文字和未访问的初值；返回密码框清空所释放的字符数。
    pub(in crate::app::plugins) fn sync_fields(&mut self) -> usize {
        let PageState::Ready(tree) = &self.state else {
            return 0;
        };
        let mut dropped = 0usize;
        self.inputs.retain_mut(|slot| {
            if let Some(NodeKind::Input {
                kind,
                multiline,
                min_lines,
                language,
                caption,
                ..
            }) = tree.find(&slot.id).map(|node| &node.kind)
                && language.is_some() == slot.language.is_some()
            {
                slot.disabled = caption.disabled;
                slot.language.clone_from(language);
                let min_changed = slot.min_lines != *min_lines;
                slot.min_lines = *min_lines;
                if slot.multiline != *multiline || slot.kind != *kind {
                    let was_password = slot.kind == InputKind::Password;
                    let clear_password = was_password && *kind != InputKind::Password;
                    let prev_chars = slot.count();
                    let input = &mut **slot;
                    let text = if clear_password {
                        Arc::new(String::new())
                    } else if *multiline {
                        input.field.snapshot()
                    } else {
                        Arc::new(input.field.text().replace('\n', " "))
                    };
                    input.kind = *kind;
                    input.field = new_field(text, *multiline, *kind);
                    input.edited();
                    if clear_password {
                        input.chars = 0;
                        slot.chars = 0;
                        dropped += prev_chars;
                    }
                    slot.kind = *kind;
                    slot.multiline = *multiline;
                }
                if let Some(input) = slot.state.get_mut() {
                    input.disabled = caption.disabled;
                    input.language.clone_from(language);
                    if min_changed {
                        input.min_lines = *min_lines;
                        input.edited();
                    }
                }
                return true;
            }
            if self.focus.as_ref() == Some(&slot.id) {
                self.focus = None;
            }
            false
        });
        self.live = self.live.saturating_sub(dropped);
        let mut existing = std::mem::take(&mut self.inputs);
        let ids: HashSet<_> = existing.iter().map(|s| s.id.as_str()).collect();
        let mut added = Vec::new();
        for (id, node) in tree.inputs() {
            if ids.contains(id) {
                continue;
            }
            if let NodeKind::Input {
                value,
                multiline,
                min_lines,
                kind,
                language,
                caption,
                ..
            } = node
            {
                added.push(Slot {
                    id: id.to_owned(),
                    value: Some(value.clone()),
                    chars: tree.initial_chars(id),
                    multiline: *multiline,
                    min_lines: *min_lines,
                    kind: *kind,
                    disabled: caption.disabled,
                    language: language.clone(),
                    state: OnceLock::new(),
                });
            }
        }
        existing.append(&mut added);
        existing.shrink_to_fit();
        self.inputs = existing;
        dropped
    }

    /// 只访问已经创建的输入框。
    pub(in crate::app::plugins) fn active_inputs(
        &mut self,
    ) -> impl Iterator<Item = &mut PageField> {
        self.inputs.iter_mut().filter_map(Slot::active_mut)
    }
}

/// 窗口内共享树的引用数和保留额度。
#[derive(Debug, Default)]
pub(in crate::app::plugins) struct Storage {
    trees: HashMap<u64, usize>,
    /// 共享树和各标签输入结构的合计字节数。
    pub(in crate::app::plugins) bytes: usize,
    retired: Arc<AtomicUsize>,
}

impl Storage {
    /// 首次引用一棵树时登记其总用量。
    pub(super) fn attach(&mut self, state: &PageState) {
        if let PageState::Ready(tree) = state {
            let count = self.trees.entry(tree.revision).or_default();
            if *count == 0 {
                self.bytes += tree.metadata_bytes()
            }
            *count += 1;
        }
    }
    /// 最后一个标签放弃引用时归还额度。
    pub(super) fn detach(&mut self, state: &PageState) {
        if let PageState::Ready(tree) = state
            && let Some(count) = self.trees.get_mut(&tree.revision)
        {
            *count -= 1;
            if *count == 0 {
                self.trees.remove(&tree.revision);
                self.bytes -= tree.metadata_bytes();
            }
        }
    }
}

impl PluginPages {
    /// 可用于增加输入文字的字符数。
    pub(in crate::app::plugins) fn field_room(&self) -> usize {
        self.field_room_without_focus()
            .saturating_sub(self.focus_bytes())
            / 4
    }
    fn focus_bytes(&self) -> usize {
        self.focus_owner
            .and_then(|doc| self.get(doc))
            .map_or(0, |page| page.view.focus_bytes())
    }
    pub(super) fn field_room_without_focus(&self) -> usize {
        LIMIT.saturating_sub(self.storage.bytes + self.field_chars * 4)
    }
    /// 共享树只计一次，各标签分别预留控件和可变文字的空间。
    pub(in crate::app::plugins) fn fits(
        &self,
        doc: DocumentId,
        tree: &PageTree,
        chars: usize,
    ) -> bool {
        let Some(page) = self.get(doc) else {
            return false;
        };
        let mut bytes =
            self.storage.bytes + self.focus_bytes() - page.field_bytes + tree.input_bytes();
        if let PageState::Ready(old) = &page.state
            && old.revision != tree.revision
            && self.storage.trees.get(&old.revision) == Some(&1)
        {
            bytes -= old.metadata_bytes();
        }
        if !self.storage.trees.contains_key(&tree.revision) {
            bytes += tree.metadata_bytes();
        }
        bytes + chars * 4 <= LIMIT.max(self.storage.bytes + self.field_chars * 4)
    }
}
impl Storage {
    /// 后台尚未释放的树按数量和字节限制，额度耗尽时留待下一轮投递。
    pub(in crate::app::plugins) fn retirement_full(&self) -> bool {
        self.retired.load(Ordering::Acquire) >= 32 << 20
    }
    /// 后台释放完成后归还队列额度。
    pub(super) fn retire(&self, state: PageState) {
        let PageState::Ready(tree) = state else {
            return;
        };
        self.release(tree.metadata_bytes(), tree);
    }
    pub(in crate::app::plugins) fn release(&self, bytes: usize, item: impl Send + 'static) {
        let charge = bytes.max(512 << 10);
        let counter = self.retired.clone();
        counter.fetch_add(charge, Ordering::Relaxed);
        winc_editor::background::spawn(move || {
            drop(item);
            counter.fetch_sub(charge, Ordering::Release);
        });
    }
}
