//! 编辑区中语言服务器浮层（悬停说明、签名帮助、诊断卡片、补全说明）共用的间距与分隔线。
//!
//! 数值取自窗口内的菜单：卡片中的一行与菜单中的一行同高、文字缩进相同，单行卡片与单行菜单同高；
//! 底部的操作行就是一行菜单项。卡片与所附的行之间的位置规则见 [`edge_below`]、[`edge_above`]。

use super::popup_menu::{RIGHT_PAD, ROW, SEPARATOR};
use super::*;
use crate::app::POPUP_PAD;

/// 文字左右的内边距（逻辑像素，12）。
///
/// 等于菜单文字到右边缘的距离 `RIGHT_PAD`：底部操作行的文字和快捷键与菜单行的位置相同。
pub(super) const PAD_X: f32 = RIGHT_PAD;

/// 首行文字的中线到卡片上边、末行文字（或底部操作行）的中线到卡片下边的距离（逻辑像素，17）。
///
/// 等于菜单的上下内边距 `POPUP_PAD` 加半个菜单行高 `ROW`：单行卡片与单行菜单同高（34）。
pub(super) const LINE_CENTER: f32 = POPUP_PAD + ROW / 2.0;

/// 两部分之间分隔区的高度（逻辑像素，9），等于菜单中分隔线一行的高度 `SEPARATOR`。
pub(super) const RULE_GAP: f32 = SEPARATOR;

/// 底部操作行的下沿到卡片下边的距离（逻辑像素，5），等于菜单的上下内边距 `POPUP_PAD`。
pub(super) const FOOTER_PAD: f32 = POPUP_PAD;

/// 卡片细边框的宽度（逻辑像素，1），见 `draw_card_frame`：边框画在卡片矩形之外。
pub(super) const EDGE: f32 = 1.0;

/// 返回行高为 `line` 的文字区与卡片上边或下边的距离（逻辑像素），使行的中线距卡片边缘
/// [`LINE_CENTER`]。
pub(super) fn pad_y(line: f32) -> f32 {
    LINE_CENTER - line / 2.0
}

/// 返回附在一行下方的卡片矩形的上沿：卡片的细边框外沿落在该行的下边界 `line_bottom` 上。
///
/// 卡片从下一行的顶边开始遮挡，不切过下一行字形的中部。
pub(super) fn edge_below(line_bottom: f32) -> f32 {
    line_bottom + EDGE
}

/// 返回附在一行上方的卡片矩形的下沿：卡片的细边框外沿落在该行的上边界 `line_top` 上。
pub(super) fn edge_above(line_top: f32) -> f32 {
    line_top - EDGE
}

/// 返回在 `row` 内按界面文字的规则居中（见 `ui_baseline`）的字体 `font` 的字形框：基线以上的
/// 升部与基线以下的降部所占的纵向范围（逻辑像素）。
pub(super) fn text_box(app: &App, frame: &Frame<'_>, row: Rect, font: Font) -> (f32, f32) {
    let metrics = frame.metrics(font);
    let baseline = ui_baseline(app, row, font.size);
    (baseline - metrics.ascent, baseline + metrics.descent)
}

/// 返回线宽 1 逻辑像素的分隔线的上沿：中线位于上一段末行字形框的下沿 `above` 与下一段首行字形框
/// 的上沿 `below` 的正中，按 `scale`（物理像素与逻辑像素之比）对齐物理像素。
pub(super) fn rule_y(above: f32, below: f32, scale: f32) -> f32 {
    (((above + below) / 2.0 - 0.5) * scale).round() / scale
}
