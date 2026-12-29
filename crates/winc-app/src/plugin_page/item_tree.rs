//! 树形列表的排版。各行等高，整个列表在布局中只占一行，绘制和定位时按行高换算。

use super::*;
use crate::app::plugins::pages::{ItemTree, PageNode, TreeItem, TreeState};
use winc_theme::TREE_ROW;

/// 树形列表中显示出来的各行。
#[derive(Debug, Clone)]
pub(crate) struct TreeRows {
    /// 列表的内容。
    pub tree: ItemTree,
    /// 各行所示的项的序号。
    shown: Arc<[u32]>,
    /// 是否占满正文列，这样的列表在停靠页面中铺到页面两侧。
    pub full: bool,
}

impl TreeRows {
    /// 按状态 `state` 排出 `tree` 中显示出来的各行。
    pub(super) fn new(tree: &ItemTree, state: Option<&TreeState>, full: bool) -> Self {
        let shown = match state {
            Some(state) => state.shown(tree),
            None => TreeState::default().shown(tree),
        };
        Self {
            tree: tree.clone(),
            shown: shown.into(),
            full,
        }
    }

    /// 全部行的高度（逻辑像素）。
    pub(super) fn height(&self) -> f32 {
        self.shown.len() as f32 * TREE_ROW
    }

    /// 占用的字节数，列表的内容随节点计量。
    pub(super) fn bytes(&self) -> usize {
        size_of_val(&*self.shown)
    }

    /// 从第 `first` 行起依次返回各行的行号和所示的项。
    pub(crate) fn iter_from(&self, first: usize) -> impl Iterator<Item = (usize, &TreeItem)> {
        let rows = self.shown.iter().enumerate().skip(first);
        rows.map(|(row, &at)| (row, &self.tree.items[at as usize]))
    }

    /// 键盘所在行的上沿和高度，相对列表的上沿：选中的行，没有选中时为第一行。列表为空时为 `None`。
    pub(super) fn cursor_box(&self, state: Option<&TreeState>) -> Option<(f32, f32)> {
        let row = state
            .and_then(|state| state.row(&self.tree, &self.shown))
            .unwrap_or(0);
        (row < self.shown.len()).then_some((row as f32 * TREE_ROW, TREE_ROW))
    }

    /// 上沿在 `y` 或更低处的第一行所示的项的标识和这一行的上沿，均相对列表的上沿。
    pub(super) fn first_below(&self, y: f32) -> Option<(Arc<str>, f32)> {
        let (row, item) = self
            .iter_from((y / TREE_ROW).ceil().max(0.0) as usize)
            .next()?;
        Some((Arc::clone(&item.id), row as f32 * TREE_ROW))
    }

    /// 标识为 `id` 的项所在行的上沿，相对列表的上沿。它没有显示出来时为 `None`。
    pub(super) fn top_of(&self, id: &str) -> Option<f32> {
        let (row, _) = self.iter_from(0).find(|(_, item)| &*item.id == id)?;
        Some(row as f32 * TREE_ROW)
    }
}

/// 列表的状态计入所在块的缓存键的部分。
pub(super) fn state_key(node: &PageNode, view: &PageView) -> u64 {
    let state = node.id.as_ref().and_then(|id| view.trees.get(id));
    state.map_or(0, |state| state.revision)
}
