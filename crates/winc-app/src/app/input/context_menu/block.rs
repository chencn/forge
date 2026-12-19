//! 块把手菜单里的块操作：快捷转换、转换为提示块、剪切、复制、粘贴、删除、上移、下移与插入块。
//!
//! 每一项操作对应菜单里的一条命令（[`MenuCommand::MarkdownBlock`]）：标题、图标与执行的动作都
//! 在这里。块把手菜单全部不显示快捷键。

use winc_i18n::t;
use winc_preview::markdown::Alert;

use super::*;
use crate::app::preview::markdown::BlockTarget;
use crate::app::preview::markdown::drag::{DocStamp, Element, InsertSide, MoveDir};

/// 块把手菜单里的一项操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BlockOp {
    /// 复制这一块的 Markdown 原文。
    Copy,
    /// 剪切这一块。
    Cut,
    /// 把剪贴板的内容粘贴到这一块之下。
    Paste,
    /// 删除这一块。
    Delete,
    /// 向上移动一格。
    MoveUp,
    /// 向下移动一格。
    MoveDown,
    /// 在这一块之上插入新块。
    InsertAbove,
    /// 在这一块之下插入新块。
    InsertBelow,
    /// 把这一块转换成目标类型。
    Convert(BlockTarget),
}

impl BlockOp {
    /// 菜单项的标题（以及顶部网格按钮的悬停说明文字）。
    pub(crate) fn label(self) -> &'static str {
        match self {
            BlockOp::Copy => t!("menu-md-block-copy"),
            BlockOp::Cut => t!("menu-md-block-cut"),
            BlockOp::Paste => t!("menu-md-block-paste"),
            BlockOp::Delete => t!("menu-md-block-delete"),
            BlockOp::MoveUp => t!("menu-md-block-move-up"),
            BlockOp::MoveDown => t!("menu-md-block-move-down"),
            BlockOp::InsertAbove => t!("menu-md-block-insert-above"),
            BlockOp::InsertBelow => t!("menu-md-block-insert-below"),
            BlockOp::Convert(target) => target_label(target),
        }
    }

    /// 菜单项左边的图标。
    pub(crate) fn icon(self) -> Option<MenuIcon> {
        use crate::icons::{Icon, WritingGlyph as G};
        match self {
            BlockOp::Copy => Some(MenuIcon::Stroke(Icon::Copy)),
            BlockOp::Cut => Some(MenuIcon::Stroke(Icon::Scissors)),
            BlockOp::Paste => Some(MenuIcon::Stroke(Icon::Clipboard)),
            BlockOp::Delete => Some(MenuIcon::Stroke(Icon::Trash)),
            BlockOp::MoveUp => Some(MenuIcon::Stroke(Icon::ArrowUp)),
            BlockOp::MoveDown => Some(MenuIcon::Stroke(Icon::ArrowDown)),
            BlockOp::InsertAbove => Some(MenuIcon::Writing(G::InsertAbove)),
            BlockOp::InsertBelow => Some(MenuIcon::Writing(G::InsertBelow)),
            BlockOp::Convert(target) => target_icon(target),
        }
    }
}

/// 转换目标的标题。
fn target_label(target: BlockTarget) -> &'static str {
    match target {
        BlockTarget::Paragraph => t!("menu-md-block-paragraph"),
        BlockTarget::Heading(1) => t!("preview-slash-heading-1"),
        BlockTarget::Heading(2) => t!("preview-slash-heading-2"),
        BlockTarget::Heading(3) => t!("preview-slash-heading-3"),
        BlockTarget::Heading(4) => t!("preview-slash-heading-4"),
        BlockTarget::Heading(5) => t!("preview-slash-heading-5"),
        BlockTarget::Heading(_) => t!("preview-slash-heading-6"),
        BlockTarget::Ordered => t!("preview-slash-ordered"),
        BlockTarget::Bullet => t!("preview-slash-bullet"),
        BlockTarget::Task => t!("preview-slash-task"),
        BlockTarget::Code => t!("preview-slash-code"),
        BlockTarget::Quote => t!("preview-slash-quote"),
        BlockTarget::Callout(alert) => callout_label(alert),
    }
}

/// 「转换为提示块」子菜单中各提示块种类的简洁标题。
fn callout_label(alert: Alert) -> &'static str {
    match alert {
        Alert::Note => t!("menu-md-block-callout-note"),
        Alert::Tip => t!("menu-md-block-callout-tip"),
        Alert::Important => t!("menu-md-block-callout-important"),
        Alert::Warning => t!("menu-md-block-callout-warning"),
        Alert::Caution => t!("menu-md-block-callout-caution"),
    }
}

/// 转换目标的图标：顶部快捷网格全部带图标，提示块子菜单由父级行带提示块图标。
fn target_icon(target: BlockTarget) -> Option<MenuIcon> {
    use crate::icons::WritingGlyph as G;
    Some(match target {
        BlockTarget::Paragraph => MenuIcon::Writing(G::Paragraph),
        BlockTarget::Heading(level) => MenuIcon::Writing(G::Heading(level)),
        BlockTarget::Ordered => MenuIcon::Writing(G::Ordered),
        BlockTarget::Bullet => MenuIcon::Writing(G::Bullet),
        BlockTarget::Task => MenuIcon::Writing(G::Task),
        BlockTarget::Code => MenuIcon::Writing(G::CodeBlock),
        BlockTarget::Quote => MenuIcon::Writing(G::Quote),
        BlockTarget::Callout(_) => return None,
    })
}

/// 子菜单 `items` 里是否有块操作的命令：「转换为提示块」子菜单据此显示提示块图标。
pub(super) fn is_block_menu(items: &[MenuEntry]) -> bool {
    items
        .iter()
        .any(|item| matches!(item, MenuEntry::Item(MenuCommand::MarkdownBlock(_), _)))
}

/// 执行块操作 `command`：`element` 是被点击把手的那个单元。
///
/// `stamp` 是弹出菜单时的文档标识与版本号：菜单打开期间文档被修改过时，块序号可能已经指向
/// 别的块，这时什么都不做。
pub(super) fn run(app: &mut App, command: MenuCommand, element: Element, stamp: DocStamp) {
    if !stamp.is_current(app) {
        return;
    }
    let MenuCommand::MarkdownBlock(op) = command else {
        return;
    };
    match op {
        BlockOp::Copy => {
            app.markdown_block_copy(element);
        }
        BlockOp::Cut => {
            app.markdown_block_cut(element);
        }
        BlockOp::Paste => {
            app.markdown_block_paste(element);
        }
        BlockOp::Delete => {
            app.markdown_block_delete(element);
        }
        BlockOp::MoveUp => {
            app.move_markdown_block(element, MoveDir::Up);
        }
        BlockOp::MoveDown => {
            app.move_markdown_block(element, MoveDir::Down);
        }
        BlockOp::InsertAbove => {
            app.insert_markdown_block(element, InsertSide::Above);
        }
        BlockOp::InsertBelow => {
            app.insert_markdown_block(element, InsertSide::Below);
        }
        BlockOp::Convert(target) => {
            app.markdown_block_convert(element, target);
        }
    }
}
