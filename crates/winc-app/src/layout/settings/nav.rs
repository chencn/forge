//! 设置浮层左侧的分类栏：顶部固定的搜索框，以及其下方可以单独滚动的分类列表。

use super::*;

/// 分类栏中各部分的位置。
pub(super) struct NavParts {
    /// 顶部的搜索框，与右侧标题行垂直居中对齐。
    pub(super) search: Rect,
    /// 分类列表可滚动的区域，在搜索框下方。
    pub(super) list: Rect,
    /// 限制到有效范围内的滚动量。
    pub(super) scroll: f32,
    /// 最大滚动量；分类放得下时为 0。
    pub(super) max_scroll: f32,
    /// 各分类及其位置（已减去滚动量）。
    pub(super) pages: Vec<(SettingsPage, Rect)>,
}

impl NavParts {
    /// 计算分类栏 `nav` 中各部分的位置：搜索框的左边缘在 `search_x`（关闭按钮在左上角时让到它
    /// 右边），列表滚动到 `scroll`，`share` 返回每一页的显示比例（模块开关时按比例收放，为 0 时
    /// 不列出）。
    pub(super) fn compute(
        nav: Rect,
        search_x: f32,
        nav_top: f32,
        scroll: f32,
        share: impl Fn(SettingsPage) -> f32,
    ) -> Self {
        let row_inset = if nav_top > 0.0 { 10.0 } else { 8.0 };
        let search_y = if nav_top > 0.0 {
            nav.y + nav_top
        } else {
            nav.y + (SETTINGS_HEADER - SETTINGS_CONTROL_H) / 2.0
        };
        let search = Rect::new(
            search_x,
            search_y,
            (nav.right() - row_inset - search_x).max(0.0),
            SETTINGS_CONTROL_H,
        );
        let top = (search.bottom() + 4.0).min(nav.bottom());
        let list = Rect::new(nav.x, top, nav.w, (nav.bottom() - top - 4.0).max(0.0));
        let mut y = search.bottom() + if nav_top > 0.0 { 10.0 } else { 8.0 };
        let mut pages: Vec<_> = SettingsPage::ALL
            .into_iter()
            .filter_map(|page| {
                let share = share(page);
                let row = Rect::new(
                    nav.x + row_inset,
                    y,
                    (nav.w - 2.0 * row_inset).max(0.0),
                    SETTINGS_NAV_ROW * share,
                );
                y += (SETTINGS_NAV_ROW + SETTINGS_NAV_GAP) * share;
                (share > 0.0).then_some((page, row))
            })
            .collect();
        let max_scroll = (pages.last()).map_or(0.0, |(_, row)| {
            (row.bottom() + 4.0 - list.bottom()).max(0.0)
        });
        let scroll = scroll.clamp(0.0, max_scroll);
        // 能滚动时各项右侧让出滚动条的位置。
        let inset = if max_scroll > 0.0 {
            SCROLLBAR_HIT - 8.0
        } else {
            0.0
        };
        for (_, row) in &mut pages {
            row.y -= crate::layout::drawn_scroll(scroll);
            row.w = (row.w - inset).max(0.0);
        }
        NavParts {
            search,
            list,
            scroll,
            max_scroll,
            pages,
        }
    }
}
