//! `tree` 节点：插件给出的树形列表，以及它在一个标签中的展开和选中状态。
//!
//! 各项按显示顺序平铺在一个数组中，每项记录其下各级子项的结尾，收起时整段跳过。

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::super::code::FileMark;
use super::{ButtonImage, NodeKind, PageState, PluginPage};

/// 一个页面中各树形列表合计最多的项数。
pub(crate) const MAX_TREE_ITEMS: usize = 10_000;
/// 树形列表的各项最多嵌套的层数。
pub(crate) const MAX_TREE_DEPTH: usize = 32;
/// 插件在这段时间内给出刚告知它的选中项时，视为对通知的回应，不移回选中。
const ECHO: Duration = Duration::from_secs(1);

/// 名称之前的图标。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum ItemIcon {
    /// 文件名对应的类型图标。
    File(Box<str>),
    /// 文件树的目录图标，随展开状态开合。
    Folder,
    /// 内置图标或插件的 SVG，值为在 [`ItemTree::icons`] 中的序号。
    Image(u16),
}

/// 树形列表中的一项。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct TreeItem {
    /// 在所属列表中唯一的标识，随事件发回插件。
    pub id: Arc<str>,
    /// 名称。
    pub text: Box<str>,
    /// 名称之后的淡色说明，没有时为空串。
    pub detail: Box<str>,
    /// 名称之前的图标。
    pub icon: Option<ItemIcon>,
    /// 右端的状态标记，名称随之着色。
    pub mark: Option<FileMark>,
    /// 右端的计数。
    pub count: Option<u64>,
    /// 悬停时的提示。
    pub tip: Option<Arc<str>>,
    /// 所在的层，从 0 起。
    pub depth: u8,
    /// 上级项的序号。
    pub parent: Option<u32>,
    /// 其下各级子项之后的序号，没有子项时为自身的下一项。
    pub end: u32,
    /// 是否可以展开：有子项，或插件说明子项尚未给出。
    pub expandable: bool,
    /// 插件给出的展开状态，没有给出时为 `None`。显示的状态见 [`TreeState`]。
    pub expanded: Option<bool>,
}

/// 插件给出的树形列表。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ItemTree {
    /// 各项，按全部展开时的显示顺序排列。
    pub items: Arc<[TreeItem]>,
    /// 各项用到的图标，不重复。
    pub icons: Arc<[ButtonImage]>,
    /// 插件给出的选中项的标识，内层为 `None` 时不选中任何项。没有给出时为 `None`。
    pub selected: Option<Option<Arc<str>>>,
}

impl ItemTree {
    /// 返回标识为 `id` 的项的序号。
    pub(crate) fn find(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|item| &*item.id == id)
    }

    /// 第 `at` 项和它的各级上级的标识，从下往上排列。
    fn lineage(&self, at: usize) -> Vec<Arc<str>> {
        let item = |at: usize| self.items.get(at);
        std::iter::successors(item(at), |own| item(own.parent? as usize))
            .map(|own| Arc::clone(&own.id))
            .collect()
    }

    /// 各项的文字（含提示）的字符数，计入页面的文字总量。
    pub(super) fn chars(&self) -> usize {
        let count = |text: &str| text.chars().count();
        (self.items.iter())
            .map(|item| {
                count(&item.text) + count(&item.detail) + item.tip.as_deref().map_or(0, count)
            })
            .sum()
    }

    /// 各项和图标的字节数，计入页面的内存预算。
    pub(super) fn bytes(&self) -> usize {
        let shared = |text: &str| text.len() + 16;
        let items: usize = (self.items.iter())
            .map(|item| {
                let icon = match &item.icon {
                    Some(ItemIcon::File(name)) => name.len(),
                    _ => 0,
                };
                size_of::<TreeItem>()
                    + shared(&item.id)
                    + item.text.len()
                    + item.detail.len()
                    + icon
                    + item.tip.as_deref().map_or(0, shared)
            })
            .sum();
        let selected = self.selected.iter().flatten().map(|id| shared(id));
        items + selected.sum::<usize>() + self.icons.iter().map(ButtonImage::bytes).sum::<usize>()
    }
}

/// 一项的展开状态。
#[derive(Debug, Clone, Copy)]
struct Fold {
    /// 插件上次给出的取值。
    given: Option<bool>,
    /// 是否展开。
    open: bool,
}

/// 树形列表在一个标签中的状态。
///
/// 插件给出的取值与上次不同时才采用，重复给出或不给出时保留用户的选择。
#[derive(Debug, Clone, Default)]
pub(crate) struct TreeState {
    /// 上次核对的各项，内容未变时不再核对。
    items: Option<Arc<[TreeItem]>>,
    /// 插件上次给出的选中项，见 [`ItemTree::selected`]。
    given: Option<Option<Arc<str>>>,
    /// 插件给出的选中项尚未出现在内容中，出现后再选中。
    pending: bool,
    /// 选中项和它的各级上级的标识，从下往上排列，没有选中时为空。
    selected: Vec<Arc<str>>,
    /// 近期告知插件的选中项。
    told: Vec<(Arc<str>, Instant)>,
    /// 可以展开的项和插件给出过取值的项的展开状态。
    folds: HashMap<Arc<str>, Fold>,
    /// 展开状态的版本号，布局据此判断是否重排。
    pub revision: u64,
    /// 上次绘制时列表所在滚动区域的高度（逻辑像素）。
    pub view_h: f32,
}

impl TreeState {
    /// 项 `item` 是否展开着。
    pub(crate) fn is_open(&self, item: &TreeItem) -> bool {
        item.expandable
            && match self.folds.get(&item.id) {
                Some(fold) => fold.open,
                None => item.expanded == Some(true),
            }
    }

    /// 依次返回 `tree` 中显示出来的各项的序号，收起的项的子项不计入。
    pub(crate) fn shown(&self, tree: &ItemTree) -> Vec<u32> {
        let mut rows = Vec::new();
        let mut at = 0;
        while let Some(item) = tree.items.get(at) {
            rows.push(at as u32);
            at = match self.is_open(item) {
                true => at + 1,
                false => item.end as usize,
            };
        }
        rows
    }

    /// 选中项的标识。
    pub(crate) fn selected(&self) -> Option<&Arc<str>> {
        self.selected.first()
    }

    /// 显示出来的项 `item` 是否标为选中：它就是选中项，或选中项在它收起的子项之下。
    pub(crate) fn marks(&self, item: &TreeItem) -> bool {
        self.selected.first() == Some(&item.id)
            || !self.is_open(item) && self.selected.contains(&item.id)
    }

    /// 选中项在显示出来的各行 `rows` 中的位置，它在收起的项之下时为显示出来的最近的上级。
    pub(crate) fn row(&self, tree: &ItemTree, rows: &[u32]) -> Option<usize> {
        self.selected.iter().find_map(|id| {
            rows.iter()
                .position(|&at| tree.items[at as usize].id == *id)
        })
    }

    /// 选中 `tree` 中的第 `at` 项，已经选中时返回 `false`。
    pub(crate) fn select(&mut self, tree: &ItemTree, at: usize) -> bool {
        self.pending = false;
        let path = tree.lineage(at);
        if path.is_empty() || path.first() == self.selected.first() {
            return false;
        }
        self.selected = path;
        self.tell();
        true
    }

    /// 切换项 `item` 的展开状态，返回是否展开。
    pub(crate) fn toggle(&mut self, item: &TreeItem) -> bool {
        let open = !self.is_open(item);
        let given = item.expanded;
        self.folds
            .insert(Arc::clone(&item.id), Fold { given, open });
        self.revision = super::tree::next_revision();
        open
    }

    /// 记下选中项已告知插件，不再保留早先的。
    fn tell(&mut self) {
        self.told.retain(|(_, at)| at.elapsed() < ECHO);
        let now = Instant::now();
        self.told
            .extend(self.selected.first().map(|id| (Arc::clone(id), now)));
    }

    /// 按新内容 `tree` 核对状态，返回选中项是否因为已不在内容中而改变。
    ///
    /// 选中项消失后改选仍在的最近的上级，与文件树相同。
    fn sync(&mut self, tree: &ItemTree) -> bool {
        let same = (self.items.as_ref()).is_some_and(|old| Arc::ptr_eq(old, &tree.items));
        if same && tree.selected == self.given {
            return false;
        }
        self.items = Some(Arc::clone(&tree.items));
        self.sync_folds(tree);
        if tree.selected != self.given {
            self.given.clone_from(&tree.selected);
            self.pending =
                (tree.selected.as_ref()).is_some_and(|chosen| !self.echoes(chosen.as_ref()));
        }
        if self.pending
            && let Some(chosen) = &tree.selected
        {
            let at = chosen.as_ref().and_then(|id| tree.find(id));
            if at.is_some() || chosen.is_none() {
                self.pending = false;
                self.selected = at.map_or_else(Vec::new, |at| tree.lineage(at));
                return false;
            }
        }
        let Some(old) = self.selected.first().cloned() else {
            return false;
        };
        // 仍在的项可能换了上级，重新记下它的各级上级。
        let at = self.selected.iter().find_map(|id| tree.find(id));
        self.selected = at.map_or_else(Vec::new, |at| tree.lineage(at));
        let moved = self.selected.first() != Some(&old);
        if moved {
            self.tell();
        }
        moved
    }

    /// 采用插件新给出的展开状态，不再记录已不在内容中的项。
    fn sync_folds(&mut self, tree: &ItemTree) {
        let old = std::mem::take(&mut self.folds);
        let mut changed = false;
        for item in tree.items.iter() {
            let given = item.expanded;
            if !item.expandable && given.is_none() {
                continue;
            }
            let before = old.get(&item.id);
            let open = match before {
                Some(fold) if given.is_none() || given == fold.given => fold.open,
                _ => given == Some(true),
            };
            changed |= before.is_none_or(|fold| fold.open != open);
            self.folds
                .insert(Arc::clone(&item.id), Fold { given, open });
        }
        if changed {
            self.revision = super::tree::next_revision();
        }
    }

    /// 插件给出的选中项 `chosen` 是否只是对近期通知的回应。用户可能已经选中了别的项，此时不移回。
    fn echoes(&self, chosen: Option<&Arc<str>>) -> bool {
        self.told
            .iter()
            .any(|(id, at)| Some(id) == chosen && at.elapsed() < ECHO)
    }
}

impl PluginPage {
    /// 标识为 `id` 的显示出来的树形列表。
    pub(crate) fn item_tree(&self, id: &str) -> Option<&ItemTree> {
        let PageState::Ready(content) = &self.state else {
            return None;
        };
        match &content.visible(id, &self.view)?.kind {
            NodeKind::Tree(tree) => Some(tree),
            _ => None,
        }
    }

    /// 内容变化之后核对各树形列表的状态，返回选中项因此改变的列表和新的选中项。
    pub(crate) fn sync_trees(&mut self) -> Vec<(Arc<str>, Option<Arc<str>>)> {
        let PageState::Ready(content) = &self.state else {
            return Vec::new();
        };
        let mut old = std::mem::take(&mut self.view.trees);
        let mut moved = Vec::new();
        for (id, tree) in content.item_trees() {
            let mut state = old.remove(id).unwrap_or_default();
            if state.sync(tree) {
                moved.push((Arc::clone(id), state.selected().cloned()));
            }
            self.view.trees.insert(Arc::clone(id), state);
        }
        moved
    }
}
