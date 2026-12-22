//! 设置卡片标题行的几何：关闭按钮放在哪一端。

use super::*;

/// 关闭按钮距卡片边缘的距离（逻辑像素）。
const HEADER_INSET: f32 = 12.0;
/// 标题栏按钮与相邻控件之间的距离（逻辑像素）。
const CONTROL_GAP: f32 = 8.0;
/// 分类栏搜索框距卡片边缘的距离（逻辑像素）。
const SEARCH_INSET: f32 = 8.0;

/// 返回标题行、关闭按钮和分类栏搜索框的左边缘；`card` 是整张卡片，`right` 是标题行所在的右栏。
///
/// `close_on_left` 为真时关闭按钮在卡片的左上角（桌面把窗口的关闭按钮放在左边时），分类栏的
/// 搜索框让到它右边；否则关闭按钮在标题行的右端，与卡片的右边缘相隔 [`HEADER_INSET`]。
pub(super) fn parts(
    card: Rect,
    right: Rect,
    close_on_left: bool,
    view: &SettingsView<'_>,
) -> (Rect, Rect, f32) {
    if view.standalone {
        let header_h = if cfg!(target_os = "macos") {
            SETTINGS_STANDALONE_HEADER
        } else {
            SETTINGS_HEADER
        };
        let mut header = Rect::new(right.x, right.y, right.w, header_h.min(right.h));
        if view.controls.w > 0.0 {
            header.w = (view.controls.x - CONTROL_GAP - header.x).max(0.0);
        }
        return (header, Rect::default(), card.x + 10.0);
    }
    let header = Rect::new(right.x, right.y, right.w, SETTINGS_HEADER.min(right.h));
    let y = header.y + (header.h - BUTTON) / 2.0;
    let close = if close_on_left {
        Rect::new(card.x + HEADER_INSET, y, BUTTON, BUTTON)
    } else {
        Rect::new(header.right() - HEADER_INSET - BUTTON, y, BUTTON, BUTTON)
    };
    let search_x = if close_on_left {
        close.right() + CONTROL_GAP
    } else {
        card.x + SEARCH_INSET
    };
    (header, close, search_x)
}

/// 标题行右端控件（搜索框、工具按钮）可用的右边界：有右侧关闭按钮时止于其左侧，
/// 独立窗口右端有窗口按钮时 `header` 已止于其左侧，其余情况留出内边距。
pub(super) fn controls_right(header: Rect, close: Rect, right_edge: f32) -> f32 {
    if close.w > 0.0 && close.x >= header.x {
        close.x - CONTROL_GAP
    } else if header.right() < right_edge {
        header.right()
    } else {
        header.right() - HEADER_INSET
    }
}
