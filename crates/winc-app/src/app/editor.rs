//! 编辑区的行为：编辑命令、多光标、折叠、粘滞滚动、查找、转到定义、符号、后退前进、书签、
//! 粘贴、格式化、滚动条、提示气泡和磁盘冲突。
//!
//! 每个子模块负责一类命令，由 [`App`] 上对应的方法调用；文档状态保存在 [`App`] 的字段里。

use super::*;

pub(super) mod bookmarks;
pub(crate) mod clipboard;
pub(crate) mod color_picker;
pub(crate) mod compare;
pub(super) mod conflict;
pub(super) mod cursors;
pub(crate) mod definition;
pub(super) mod editing;
pub(super) mod find;
pub(super) mod find_field;
pub(super) mod folding;
pub(super) mod format;
pub(crate) mod hex;
pub(super) mod hint;
mod html_copy;
pub(crate) mod http;
pub(crate) mod links;
pub(super) mod navigation;
pub(super) mod paste;
pub(super) mod scrollbar;
pub(super) mod snippet;
pub(super) mod sticky;
pub(super) mod symbols;

/// 编辑区跨帧复用的缓存和待采用的计算结果。
pub(crate) struct EditorCaches {
    /// 粘滞滚动的计算缓存（按窗格分存）：钉住的行未变化时不重新计算，分栏时不互相覆盖。
    pub(in crate::app) sticky_cache:
        std::collections::HashMap<winc_editor::panes::PaneId, editor::sticky::StickyCache>,
    /// 已完成、待采用的大文件断行结果（见 [`App::poll_wraps`]）。
    pub(in crate::app) wraps: Arc<Mutex<Vec<(DocumentId, winc_editor::WrapResult)>>>,
    /// 与剪贴板、已保存的版本比较的后台结果（见 [`App::poll_compares`]）。
    pub(in crate::app) compares: editor::compare::Comparing,
    /// 缩略图的字形与各窗格的行位图，跨帧复用。
    pub(crate) minimap: std::cell::RefCell<crate::view::MinimapCache>,
    /// 最近一次计算的最大横向滚动量及其依据的条件（见 [`App::text_max_scroll_x`]）。
    pub(in crate::app) max_scroll_x: Option<(editor::editing::MaxScrollKey, f32)>,
    /// 各行的显示宽度，供 [`App::text_max_scroll_x`] 复用。
    pub(in crate::app) line_widths: editor::editing::LineWidths,
    /// 滚动条上标出的选中文字的缓存（按窗格分存）。
    pub(crate) ruler_cache:
        std::collections::HashMap<winc_editor::panes::PaneId, crate::view::RulerCache>,
    /// 光标所在的词在文件中是否不止出现一次（按窗格分存）。
    pub(crate) word_cache:
        std::collections::HashMap<winc_editor::panes::PaneId, crate::view::WordCache>,
    /// 高亮状态是否尚未推算到可见区域，或括号对尚未分析完；为真时需要再绘制一帧。
    pub highlight_pending: bool,
    /// 光标旁括号的配对结果缓存（按窗格分存）。
    pub brace_cache:
        std::collections::HashMap<winc_editor::panes::PaneId, (BraceKey, Option<(usize, usize)>)>,
}

/// 编辑区顶部的输入条：查找条与跳转条。
pub(crate) struct InputBars {
    /// 当前查找的内容、各文档里已找到的匹配和替换状态。
    pub search: Search,
    /// 查找条的界面状态。
    pub find: editor::find::FindBar,
    /// 跳转条（⌃G）的输入；`None` 表示跳转条未打开。
    pub goto_input: Option<TextField>,
    /// 跳转条的当前用途。
    pub prompt_kind: PromptKind,
    /// 「转到行」和快速打开的 `:行` 预览前的滚动位置：（文档，首行位置，横向滚动量）；不在预览
    /// 时为 `None`。
    pub goto_origin: Option<(DocumentId, f64, f32)>,
}

/// 编辑区顶部输入条的当前用途。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    /// 跳转到行（`⌃G`）。
    GoTo,
    /// 十六进制视图里转到偏移（`⌃G`）。
    GoToOffset,
    /// 储藏改动的说明（可为空）。
    Stash,
    /// 储藏这些文件的更改时输入说明。
    StashFiles { root: PathBuf, paths: Vec<PathBuf> },
    /// 分支的新名称；`old` 为当前名称。
    RenameBranch { old: String },
    /// 新建自定义变更列表的名称；`move_paths` 非空时创建后立即将这些文件移入新列表。
    NewChangelist {
        root: PathBuf,
        move_paths: Vec<PathBuf>,
    },
    /// 重命名自定义变更列表。
    RenameChangelist { root: PathBuf, id: u32 },
    /// Vim 模式下查找的模式；`forward` 为真时向后文查找。
    VimSearch { forward: bool },
    /// Vim 模式的命令行。
    VimCommand,
}

impl PromptKind {
    /// 是否为 Vim 模式的命令行或查找：输入条显示在状态栏所在的一行。
    pub fn is_vim(&self) -> bool {
        matches!(self, Self::VimSearch { .. } | Self::VimCommand)
    }

    /// 是否输入一段文字（储藏说明、标签名、分支名）：输入条更宽。
    pub fn takes_text(&self) -> bool {
        matches!(
            self,
            Self::Stash
                | Self::StashFiles { .. }
                | Self::RenameBranch { .. }
                | Self::NewChangelist { .. }
                | Self::RenameChangelist { .. }
        )
    }
}

/// 跳转：位置历史、后台的定义查找和名字旁的提示。
pub(crate) struct Jumps {
    /// 光标所在名字旁边的提示气泡（例如没有找到定义）；没有时为 `None`。
    pub(crate) name_hint: Option<NameHint>,
    /// 「后退」「前进」使用的位置历史。
    pub(in crate::app) navigation: editor::navigation::Navigation,
    /// 正在后台进行的项目内定义查找。
    pub(in crate::app) definitions: Option<editor::definition::DefinitionSearch>,
}
