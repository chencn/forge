//! 窗口内绘制的菜单（没有系统菜单时，见 `app/input/context_menu/popup.rs`）：一张和其他浮层
//! 同样的卡片，含有选项或开关的菜单在各行左边留出打勾的一列，右边是快捷键或子菜单的箭头。
//! 各级菜单的位置在这里算好，记回菜单里，悬停和点击按它判断。

use super::popover::{edge_above, edge_below, rule_y, text_box};
use super::*;
use crate::app::{
    CHECK_COLUMN, FontSample, FontSamples, GRID_COLS, ICON_COLUMN, MenuIcon, POPUP_PAD, PopupCell,
    PopupLevel, PopupMenu, PopupRow, ProjectAction,
};
use crate::icons::Direction;
use cpui_render::{FillRule, Path};
use zeno::Command;

/// 一行的高度（逻辑像素）。
pub(super) const ROW: f32 = 24.0;
/// 运行配置下拉里一行的高度（逻辑像素）。
const RUN_ROW: f32 = 28.0;
/// 运行配置下拉里分组标题那一行的高度（逻辑像素）：标题上 8、一行 10.5 号字（约 14.7）、
/// 下 2，合计约 24.7。
const SECTION_ROW: f32 = 25.0;
/// 分组标题左右两侧的留白（逻辑像素）。
const SECTION_INSET: f32 = 9.0;
/// 运行配置下拉卡片的左右内边距（逻辑像素，含 1px 描边）。
const RUN_PAD: f32 = 7.0;
/// 运行配置行的左右内边距（逻辑像素）。
const RUN_PAD_X: f32 = 7.0;
/// 运行配置行的类型图标尺寸（逻辑像素）。
const RUN_ICON: f32 = 13.0;
/// 运行配置行里图标与名字的间距（逻辑像素）。
const RUN_GAP: f32 = 8.0;
/// 运行配置行行尾那颗按钮的边长（逻辑像素）。
const RUN_ACTION: f32 = 24.0;
/// 行里的横向间距（逻辑像素）：主按钮与两颗按钮之间都隔 2。
const RUN_STEP: f32 = 2.0;
/// 行尾两颗按钮（▶ / `⋯`）连同中间那道 2 一共占的宽度（逻辑像素）：每行行尾是两颗 24。
const RUN_ACTIONS: f32 = 2.0 * RUN_ACTION + RUN_STEP;
/// 行内容右侧让出的滚动条槽（逻辑像素）：滚动条固定占 10，行因此比列表窄 10。
const RUN_GUTTER: f32 = 10.0;
/// 名字字号占界面字号的比（12.5 / 13）。
const RUN_NAME_EM: f32 = 12.5 / 13.0;
/// 名字最宽多少（逻辑像素），再长就省略号。
const RUN_NAME_MAX: f32 = 210.0;
/// 分组标题字号占界面字号的比（10.5 / 13）。
const RUN_LABEL_EM: f32 = 10.5 / 13.0;
/// 动作条文字按钮的字号占界面字号的比（12 / 13）。
const RUN_FOOT_EM: f32 = 12.0 / 13.0;
/// 运行配置下拉底部动作条占的高度（逻辑像素）：上边距 6、分隔线 1、
/// 下内边距 6、一行 27 高的文字按钮，再加卡片自己的 6+1 下内边距。
const RUN_FOOT: f32 = 47.0;
/// 动作条里一颗文字按钮的高度（逻辑像素，`padding: 5px 8px` 加 12 号字的一行）。
const RUN_FOOT_BTN: f32 = 27.0;
/// 文字按钮左右的内边距（逻辑像素）。
const RUN_FOOT_PAD_X: f32 = 8.0;
/// 文字按钮里图标与文字的间距（逻辑像素）。
const RUN_FOOT_GAP: f32 = 6.0;
/// 动作条里图标尺寸（逻辑像素）。
const RUN_FOOT_ICON: f32 = 13.0;
/// 标题下面还有一行小字时，一行的高度（逻辑像素）。
const ROW_TALL: f32 = 40.0;
/// 分隔线那一行的高度（逻辑像素）。
pub(super) const SEPARATOR: f32 = 9.0;
/// 项目切换器里一行的高度（逻辑像素）。
const PROJECT_ROW: f32 = 28.0;
/// 项目切换器行的左右内边距（逻辑像素）。
const PROJECT_PAD_X: f32 = 9.0;
/// 项目头像的边长（逻辑像素）。
const PROJECT_AVATAR: f32 = 20.0;
/// 项目切换器行内各元素的间距（逻辑像素）。
const PROJECT_GAP: f32 = 9.0;
/// 运行/未保存状态圆点的直径（逻辑像素）。
const PROJECT_DOT: f32 = 6.0;
/// 行尾关闭/移除按钮的边长（逻辑像素）。
const PROJECT_CLOSE: f32 = 20.0;
/// 底部操作行图标尺寸（逻辑像素）。
const PROJECT_ICON: f32 = 14.0;
/// 项目名显示的最大宽度（逻辑像素）：再长就省略号，整张弹层最宽 320。
const PROJECT_NAME_MAX: f32 = 180.0;
/// 项目切换器里说明文字的字号占界面字号的比（12 / 13）。
const PROJECT_NOTE_EM: f32 = 12.0 / 13.0;
/// 顶部固定筛选框连同上下间距占用的高度（逻辑像素）：上 2 + 输入框 28 + 下 6。
const FILTER_H: f32 = 36.0;
/// 输入框自身的高度（逻辑像素）。
const FILTER_INPUT_H: f32 = 28.0;
/// 图标网格单个按钮的宽高（逻辑像素）：正方形，与 [`GRID_GAP`] 一起使行距、列距相等。
pub(super) const GRID_CELL: (f32, f32) = (30.0, 30.0);
/// 图标网格按钮之间的行/列间距（逻辑像素）。
pub(super) const GRID_GAP: f32 = 4.0;
/// 图标网格左右两侧的内边距（逻辑像素）。
pub(super) const GRID_PAD_X: f32 = 12.0;
/// 图标网格上下两侧的内边距（逻辑像素）。
pub(super) const GRID_PAD_Y: f32 = 4.0;
/// 文字右边到快捷键、箭头的最小间距（逻辑像素）。
const KEY_GAP: f32 = 28.0;
/// 右边留白（逻辑像素）。
pub(super) const RIGHT_PAD: f32 = 12.0;
/// 不留打勾一列的菜单中，文字（有图标时为图标列）离左边的距离（逻辑像素，12）：与右边留白
/// [`RIGHT_PAD`] 相同，文字左右对称。
const TEXT_INSET: f32 = RIGHT_PAD;
/// 菜单的最小、最大宽度（逻辑像素）。
const WIDTH: (f32, f32) = (160.0, 420.0);
/// 菜单离窗口边缘至少留出的距离（逻辑像素）。
pub(super) const MARGIN: f32 = 8.0;
/// 行底色左右缩进的距离（逻辑像素）。
pub(super) const ROW_INSET: f32 = 4.0;
/// 分隔线左右缩进的距离（逻辑像素，10）：比行底色再缩进 6，分隔线比悬停的底色短。
pub(super) const SEPARATOR_INSET: f32 = ROW_INSET + 6.0;
/// 选中底色上的文字颜色和次要文字颜色。
pub(super) fn band_ink(p: &Palette) -> (Color, Color) {
    let ink = p.text_on_accent;
    (ink, ink.alpha(ink.a * 0.8))
}

/// 绘制窗口内的菜单（打开着时），并把各级菜单的位置记回菜单。
pub(super) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    app.track_card(Card::Menu, app.popup().is_some());
    let Some(mut popup) = app
        .overlays
        .context_menu
        .as_mut()
        .and_then(|menu| menu.popup.take())
    else {
        return;
    };
    let window = app.layout.window;
    let mut grid_tip: Option<(Rect, String)> = None;
    for l in 0..popup.levels.len() {
        // 项目切换器使用弹层内边距和自定义行，不需要菜单的打勾/图标缩进列。
        let lead = if popup.popover {
            (0.0, 0.0)
        } else {
            lead(&popup, l)
        };
        let filter_h = if popup.search_box { FILTER_H } else { 0.0 };
        let (w, body) = measure(app, frame, &popup.levels[l].rows, lead);
        // 底部动作条常驻：列表滚动，动作条不滚。
        let foot = if l == 0 && !popup.run_footer.is_empty() {
            RUN_FOOT
        } else {
            0.0
        };
        // 运行配置下拉使用 6+1 内边距；项目切换器同样使用弹层内边距。
        let pad = if foot > 0.0 || popup.popover {
            RUN_PAD
        } else {
            POPUP_PAD
        };
        // 正文（两端内边距 + 筛选框 + 各行）与卡片总高：动作条自己带着底部内边距。
        let content = pad + filter_h + body + pad;
        let h_all = if foot > 0.0 {
            pad + filter_h + body + foot
        } else {
            content
        };
        let mut w = if l == 0 { w.max(popup.min_width) } else { w };
        // 动作条里两颗按钮横排，比列表还宽时把卡片撑开。
        if !popup.run_footer.is_empty() {
            let mut fw = pad;
            for (_, label) in &popup.run_footer {
                fw += RUN_FOOT_PAD_X * 2.0
                    + RUN_FOOT_ICON
                    + RUN_FOOT_GAP
                    + frame.measure(Font::ui(app.fonts.ui * RUN_FOOT_EM), label)
                    + 4.0;
            }
            w = w.max(fw + pad);
        }
        // 宽高不超过窗口减去两侧的边距；窗口比两侧边距还小时为 0。
        let w = w.min(window.w - 2.0 * MARGIN).max(0.0);
        let mut h = h_all.min(window.h - 2.0 * MARGIN).max(0.0);
        if l == 0
            && let Some(max) = popup.max_height
        {
            // 运行配置下拉把列表限在 `min(320px, 45vh)` 里滚动，整个气泡因此不会顶到
            // 窗口上下边；底部动作条算在限高之外，永远看得见。
            h = h.min(max).max(foot.min(window.h - 2.0 * MARGIN));
        }
        let (x, y) = if l == 0 {
            let mut y = popup.at.1;
            // 指定了下沿且上方放得下：菜单的下沿落在这条线上。
            let lifted = popup
                .above
                .filter(|edge| content <= edge - window.y - MARGIN);
            if let Some(edge) = lifted {
                y = edge - h;
            } else if let Some((top, bottom)) = popup.line {
                // 附在一行上：放在这一行下方，放不下时放在上方；两边都放不下时放在空间较大的一边，
                // 高度限在这一边内，其余的滚动。从状态栏弹出的菜单因此不遮挡状态栏。
                let below = (window.bottom() - MARGIN - edge_below(bottom)).max(0.0);
                let above = (edge_above(top) - window.y - MARGIN).max(0.0);
                if h_all <= below || h_all > above && below >= above {
                    h = h.min(below);
                    y = edge_below(bottom);
                } else {
                    h = h.min(above);
                    y = edge_above(top) - h;
                }
            } else if y + h > window.bottom() - MARGIN && y - h >= window.y + MARGIN {
                y -= h;
            }
            let x = match popup.text_x {
                Some(text_x) => text_x - lead.0 - lead.1,
                None if popup.right_aligned => popup.at.0 - w,
                None => popup.at.0,
            };
            (x, y)
        } else {
            // 子菜单贴着展开它的那一行，在上一级的右边；放不下时放到左边。
            let parent = &popup.levels[l - 1];
            let row = popup.levels[l]
                .parent
                .and_then(|r| parent.row_rects.get(r))
                .copied()
                .unwrap_or(parent.rect);
            let right = parent.rect.right() - 2.0;
            let x = if right + w <= window.right() - MARGIN {
                right
            } else {
                parent.rect.x - w + 2.0
            };
            (x, row.y - POPUP_PAD)
        };
        // 上界不低于下界：窗口放不下时菜单贴着左上的边距。
        let (left, top) = (window.x + MARGIN, window.y + MARGIN);
        let x = x.clamp(left, (window.right() - MARGIN - w).max(left));
        let y = y.clamp(top, (window.bottom() - MARGIN - h).max(top));
        let filter = if l == 0 && popup.search_box {
            Some(popup.query.clone())
        } else {
            None
        };
        let level = &mut popup.levels[l];
        level.rect = Rect::new(x, y, w, h);
        level.header = if filter.is_some() { filter_h } else { 0.0 };
        // 列表可见区：运行配置下拉的 foot（47）已含卡片底部内边距，普通菜单底部再留 pad。
        // 运行列表贴到底部动作条上沿（其 margin-top 6 在列表之外）。
        let bottom_inset = if foot > 0.0 { foot } else { pad };
        let view_h = (h - pad - level.header - bottom_inset).max(0.0);
        level.view = Rect::new(x, y + pad + level.header, w, view_h);
        // 内容总高按「可见区之外还藏着多少行」记：滚轮处直接用 content - rect.h 限制范围，
        // 和这里用 body - view_h 算出来的一致，滚到底时最后一行能完整露出来。
        level.content = pad + level.header + body + bottom_inset;
        level.scroll = level.scroll.clamp(0.0, (body - view_h).max(0.0));
        let mut top = level.view.y - drawn_scroll(level.scroll);
        // 运行配置下拉的行从卡片内边距里起（列表贴弹层的 6+1），
        // 其余菜单的行还按整张卡片算，文字缩进交给各行自己。
        let (row_x, row_w) = if foot > 0.0 || popup.popover {
            (x + pad, (w - 2.0 * pad).max(0.0))
        } else {
            (x, w)
        };
        level.row_rects = level
            .rows
            .iter()
            .map(|row| {
                let rect = Rect::new(row_x, top, row_w, row_height(row));
                top += rect.h;
                rect
            })
            .collect();
        level.cell_rects.clear();
        let footer = if foot > 0.0 {
            popup.run_footer.clone()
        } else {
            Vec::new()
        };
        if let Some(tip) = draw_level(
            app,
            frame,
            level,
            lead,
            filter.as_deref(),
            &footer,
            foot,
            popup.popover,
            &popup.fonts,
        ) {
            grid_tip = Some(tip);
        }
    }
    if let Some((anchor, label)) = grid_tip {
        tooltip::draw_instant_tip(app, frame, anchor, &label);
    }
    app.load_font_samples(&popup.fonts);
    if let Some(menu) = app.overlays.context_menu.as_mut() {
        menu.popup = Some(popup);
    }
}

/// 第 `l` 级菜单文字左侧两列的宽度（逻辑像素）：打勾的一列（不留时为 [`TEXT_INSET`]）和整级
/// 共享的图标对齐列（仅全部菜单项均带图标时为 [`ICON_COLUMN`]，否则为 0）。
///
/// 按筛选前的全部行决定：键入文字筛选时各行不左右移动。
fn lead(popup: &PopupMenu, l: usize) -> (f32, f32) {
    let rows = popup.unfiltered(l);
    (check_column(rows), icon_column(rows))
}

/// 打勾那一列的宽度：有一行可以打勾时为 [`CHECK_COLUMN`]，否则为 [`TEXT_INSET`]，见
/// [`can_check`]。
///
/// 只看是否可以打勾，不看当前是否打勾：同一个菜单每次打开时文字的位置相同。
pub(super) fn check_column(rows: &[PopupRow]) -> f32 {
    if rows.iter().any(can_check) {
        CHECK_COLUMN
    } else {
        TEXT_INSET
    }
}

/// 一行是否可以打勾：本级中的选项或开关、目录菜单的一项，以及本级自己带勾选的子菜单行。
///
/// 子菜单内部的可勾选行只在该子菜单（下一级）留出打勾列，不拖累父级菜单。
fn can_check(row: &PopupRow) -> bool {
    match row {
        PopupRow::Item {
            checked, checkable, ..
        } => *checked || *checkable,
        PopupRow::Submenu { checked, .. } => *checked,
        PopupRow::Entry { .. } => true,
        PopupRow::Separator
        | PopupRow::Header(_)
        | PopupRow::Query(_)
        | PopupRow::Grid(_)
        | PopupRow::Section(_)
        | PopupRow::Run(_)
        | PopupRow::Project(_)
        | PopupRow::RecentProject(_)
        | PopupRow::ProjectAction(_)
        | PopupRow::ProjectNote(_) => false,
    }
}

/// 图标网格需要的宽度（固定容纳 `GRID_COLS` 列）。
pub(super) fn grid_width() -> f32 {
    2.0 * GRID_PAD_X
        + GRID_COLS as f32 * GRID_CELL.0
        + (GRID_COLS.saturating_sub(1)) as f32 * GRID_GAP
}

/// 容纳 `count` 个按钮的图标网格需要的高度。
pub(super) fn grid_height_for(count: usize) -> f32 {
    let rows = count.div_ceil(GRID_COLS).max(1) as f32;
    2.0 * GRID_PAD_Y + rows * GRID_CELL.1 + (rows - 1.0) * GRID_GAP
}

/// 图标网格需要的高度。
fn grid_height(cells: &[PopupCell]) -> f32 {
    grid_height_for(cells.len())
}

/// 一级菜单需要的宽度和内容高度（逻辑像素）；`(check, icons)` 分别为打勾列宽和整级对齐图标列宽。
///
/// 宽度向上取整到整数：绘制时按菜单的位置减出文字可用的宽度，舍入误差不会使最宽的一行被截短。
fn measure(
    app: &App,
    frame: &mut Frame<'_>,
    rows: &[PopupRow],
    (check, icons): (f32, f32),
) -> (f32, f32) {
    let size = app.fonts.ui;
    let small = app.fonts.ui_small;
    let mut w: f32 = 0.0;
    let mut h = 0.0;
    for row in rows {
        h += row_height(row);
        let (row_lead, text) = match row {
            PopupRow::Separator => continue,
            PopupRow::Header(title) => (check, frame.measure(Font::ui(small).bold(), title)),
            PopupRow::Grid(_) => {
                w = w.max(grid_width());
                continue;
            }
            PopupRow::Item { label, key, .. } => {
                let title = frame.measure(Font::ui(size), &label.title);
                let subtitle = label
                    .subtitle
                    .as_deref()
                    .map_or(0.0, |s| frame.measure(Font::ui(small), s));
                let key = if key.is_empty() {
                    0.0
                } else {
                    KEY_GAP + frame.measure(Font::ui(small), key)
                };
                (check + row_icon_width(row), title.max(subtitle) + key)
            }
            PopupRow::Submenu { label, .. } => (
                check + row_icon_width(row),
                frame.measure(Font::ui(size), &label.title) + KEY_GAP,
            ),
            PopupRow::Entry { name, dir, .. } => {
                let arrow = if *dir { KEY_GAP } else { 0.0 };
                (
                    check + row_icon_width(row),
                    frame.measure(Font::ui(size), name) + arrow,
                )
            }
            PopupRow::Query(query) => (check + icons, frame.measure(Font::ui(size), query)),
            // 分组标题：左右各 9 的留白，字用界面字的 10.5/13。
            PopupRow::Section(label) => {
                let text = frame.measure(Font::ui(app.fonts.ui * RUN_LABEL_EM), label);
                w = w.max(2.0 * RUN_PAD + SECTION_INSET * 2.0 + text);
                continue;
            }
            // 配置行：图标、名字，行尾两颗按钮（▶ 与 `⋯`）各 24、中间隔 2；
            // 列表右侧还有 10 的滚动条槽，行比列表窄 10。
            PopupRow::Run(run) => {
                let name = frame
                    .measure(Font::ui(app.fonts.ui * RUN_NAME_EM), &run.label)
                    .min(RUN_NAME_MAX);
                w = w.max(
                    2.0 * RUN_PAD
                        + RUN_GUTTER
                        + RUN_PAD_X * 2.0
                        + RUN_ICON
                        + RUN_GAP
                        + name
                        + RUN_STEP
                        + RUN_ACTIONS,
                );
                continue;
            }
            // 项目切换器「已打开」：头像、名字、运行/未保存圆点，行尾关闭按钮。
            PopupRow::Project(project) => {
                let name = frame
                    .measure(Font::ui(size), &project.name)
                    .min(PROJECT_NAME_MAX);
                let dots = (project.running as u8 + project.dirty as u8) as f32;
                let dots_w = dots * (PROJECT_GAP + PROJECT_DOT);
                w = w.max(
                    2.0 * RUN_PAD
                        + PROJECT_PAD_X * 2.0
                        + PROJECT_AVATAR
                        + PROJECT_GAP
                        + name
                        + dots_w
                        + PROJECT_GAP
                        + PROJECT_CLOSE,
                );
                continue;
            }
            // 项目切换器「最近项目」：头像、名字，行尾移除按钮。
            PopupRow::RecentProject(recent) => {
                let name = frame
                    .measure(Font::ui(size), &recent.name)
                    .min(PROJECT_NAME_MAX);
                w = w.max(
                    2.0 * RUN_PAD
                        + PROJECT_PAD_X * 2.0
                        + PROJECT_AVATAR
                        + PROJECT_GAP
                        + name
                        + PROJECT_GAP
                        + PROJECT_CLOSE,
                );
                continue;
            }
            // 底部操作行：14 号图标 + 文字。
            PopupRow::ProjectAction(action) => {
                let text = frame.measure(Font::ui(size), &action.label);
                w = w.max(2.0 * RUN_PAD + PROJECT_PAD_X * 2.0 + PROJECT_ICON + PROJECT_GAP + text);
                continue;
            }
            PopupRow::ProjectNote(note) => {
                let text = frame.measure(Font::ui(app.fonts.ui * PROJECT_NOTE_EM), note);
                w = w.max(2.0 * RUN_PAD + PROJECT_PAD_X * 2.0 + text);
                continue;
            }
        };
        w = w.max(row_lead + text + RIGHT_PAD);
    }
    (w.ceil().clamp(WIDTH.0, WIDTH.1), h)
}

/// 单行图标占用的宽度：该行自身带图标时为 [`ICON_COLUMN`]，否则为 0。
///
/// 无图标的行不预留图标列，文字直接从打勾列右侧开始，与图标左缘对齐（与 macOS `NSMenu` 一致）。
fn row_icon_width(row: &PopupRow) -> f32 {
    match row {
        PopupRow::Item { icon: Some(_), .. }
        | PopupRow::Submenu { icon: Some(_), .. }
        | PopupRow::Entry { .. }
        | PopupRow::Run(_) => ICON_COLUMN,
        _ => 0.0,
    }
}

/// 整级菜单共享的图标对齐列宽：用于 `PopupRow::Query` 和 [`PopupMenu::text_x`] 对齐。
///
/// 全部菜单项都带图标时返回 [`ICON_COLUMN`]（如目录菜单），混合或无图标菜单返回 0。
fn icon_column(rows: &[PopupRow]) -> f32 {
    let mut has_item = false;
    for row in rows {
        match row {
            PopupRow::Item { icon, .. } | PopupRow::Submenu { icon, .. } => {
                has_item = true;
                if icon.is_none() {
                    return 0.0;
                }
            }
            PopupRow::Entry { .. } => has_item = true,
            PopupRow::Run(_) => has_item = true,
            PopupRow::Separator
            | PopupRow::Header(_)
            | PopupRow::Query(_)
            | PopupRow::Grid(_)
            | PopupRow::Section(_)
            | PopupRow::Project(_)
            | PopupRow::RecentProject(_)
            | PopupRow::ProjectAction(_)
            | PopupRow::ProjectNote(_) => {}
        }
    }
    if has_item { ICON_COLUMN } else { 0.0 }
}

/// 一行的高度。
fn row_height(row: &PopupRow) -> f32 {
    match row {
        PopupRow::Separator => SEPARATOR,
        PopupRow::Header(_) => 22.0,
        PopupRow::Grid(cells) => grid_height(cells),
        PopupRow::Section(_) => SECTION_ROW,
        PopupRow::Run(_) => RUN_ROW,
        PopupRow::Project(_) | PopupRow::RecentProject(_) | PopupRow::ProjectAction(_) => {
            PROJECT_ROW
        }
        PopupRow::ProjectNote(_) => 26.0,
        PopupRow::Item { label, .. } if label.subtitle.is_some() => ROW_TALL,
        _ => ROW,
    }
}

/// 返回第 `i` 行（在 `rect`）的首行或末行文字所在的行和字体：`last` 为真时取末行（带小字的
/// 一行为小字），否则取标题。
fn text_line(app: &App, row: Option<(&PopupRow, &Rect)>, last: bool) -> Option<(Rect, Font)> {
    let (row, rect) = row?;
    match row {
        PopupRow::Separator
        | PopupRow::Header(_)
        | PopupRow::Grid(_)
        | PopupRow::ProjectNote(_) => None,
        PopupRow::Section(_) => Some((
            Rect::new(rect.x, rect.y + 8.0, rect.w, SECTION_ROW - 8.0),
            Font::ui(app.fonts.ui_small),
        )),
        PopupRow::Item { label, .. } if last && label.subtitle.is_some() => {
            let line = Rect::new(rect.x, rect.y + ROW - 6.0, rect.w, ROW - 4.0);
            Some((line, Font::ui(app.fonts.ui_small)))
        }
        PopupRow::Project(_) | PopupRow::RecentProject(_) | PopupRow::ProjectAction(_) => Some((
            Rect::new(rect.x, rect.y, rect.w, PROJECT_ROW),
            Font::ui(app.fonts.ui),
        )),
        _ => Some((
            Rect::new(rect.x, rect.y, rect.w, ROW),
            Font::ui(app.fonts.ui),
        )),
    }
}

/// 返回第 `i` 行分隔线（在 `rect`）的上沿：位于上一行末行文字与下一行标题的字形框之间的正中；
/// 前后不是文字时位于该行的正中。
fn separator_y(app: &App, frame: &Frame<'_>, level: &PopupLevel, i: usize, rect: Rect) -> f32 {
    let at = |i: usize| level.rows.get(i).zip(level.row_rects.get(i));
    let before = i.checked_sub(1).and_then(|i| text_line(app, at(i), true));
    let after = text_line(app, at(i + 1), false);
    let above = before.map_or(rect.y, |(line, font)| text_box(app, frame, line, font).1);
    let below = after.map_or(rect.bottom(), |(line, font)| {
        text_box(app, frame, line, font).0
    });
    rule_y(above, below, frame.scale())
}

/// 绘制一级菜单：卡片、图标网格、各行的悬停底色、勾、文字、快捷键和子菜单箭头。`(check, icons)`
/// 分别为打勾列宽和整级对齐图标列宽（普通行仅在自身有图标时缩进 [`ICON_COLUMN`]）。悬停在图标
/// 网格按钮上时返回其提示锚点与标题。
fn draw_level(
    app: &App,
    frame: &mut Frame<'_>,
    level: &mut PopupLevel,
    (check, icons): (f32, f32),
    filter: Option<&str>,
    footer: &[(u8, String)],
    foot: f32,
    popover: bool,
    fonts: &FontSamples,
) -> Option<(Rect, String)> {
    let p = &*app.palette;
    let card = level.rect;
    // 运行配置下拉使用 6+1 内边距；项目切换器同样使用弹层内边距。
    let pad = if foot > 0.0 || popover {
        RUN_PAD
    } else {
        POPUP_PAD
    };
    draw_card(frame, p, card, RADIUS_POPUP, p.popup_bg);
    if let Some(query) = filter {
        // 筛选框上下留白 2、2、6，输入框高 28。
        let field = Rect::new(
            card.x + pad + 2.0,
            card.y + pad + 2.0,
            (card.w - 2.0 * (pad + 2.0)).max(0.0),
            FILTER_INPUT_H,
        );
        let card_clip = card.inset(0.0, 1.0);
        frame.rect_clipped(field, RADIUS_ROW, p.border, card_clip);
        frame.rect_clipped(
            field.inset(1.0, 1.0),
            (RADIUS_ROW - 1.0).max(0.0),
            p.group_bg,
            card_clip,
        );
        let text_rect = Rect::new(field.x + 8.0, field.y, (field.w - 16.0).max(0.0), field.h);
        if query.is_empty() {
            ui_text(
                frame,
                app,
                text_rect.x,
                text_rect,
                &winc_i18n::t!("terminal-run-menu-filter"),
                p.text_muted,
                card_clip,
            );
        } else {
            let shown = ellipsize(frame, query, app.fonts.ui, text_rect.w);
            ui_text(
                frame,
                app,
                text_rect.x,
                text_rect,
                &shown,
                p.text,
                card_clip,
            );
        }
    }
    // 列表可见区由布局阶段算好：运行配置下拉止于底栏上沿，普通菜单四周留 pad。
    let clip = level.view;
    let mut grid_tip: Option<(Rect, String)> = None;
    let mut cell_rects = Vec::new();
    let mut action_rects = Vec::new();
    let mut menu_rects = Vec::new();
    let mut close_rects = Vec::new();
    for (i, (row, rect)) in level.rows.iter().zip(&level.row_rects).enumerate() {
        if rect.bottom() < clip.y || rect.y > clip.bottom() {
            continue;
        }
        let (title, subtitle, icon, checked, enabled, danger, key, submenu) = match row {
            PopupRow::Header(title) => {
                let font = Font::ui(app.fonts.ui_small).bold();
                let x = rect.x + check;
                let base = ui_baseline(app, *rect, app.fonts.ui_small);
                frame.text(font, (x, base), title, p.text_dim, clip);
                continue;
            }
            PopupRow::Separator => {
                let y = separator_y(app, frame, level, i, *rect);
                // 弹层里的分隔线左右缩进 4；其余菜单缩进 10。
                let inset = if popover { 4.0 } else { SEPARATOR_INSET };
                let width = rect.w - 2.0 * inset;
                let line = Rect::new(rect.x + inset, y, width, 1.0);
                frame.rect_clipped(line, 0.0, p.separator, clip);
                continue;
            }
            // 分组标题：10.5 号字、弱色、左缩进 9。
            PopupRow::Section(text) => {
                let line = Rect::new(rect.x, rect.y + 8.0, rect.w, SECTION_ROW - 8.0);
                label(
                    frame,
                    app,
                    app.fonts.ui * RUN_LABEL_EM,
                    (rect.x + SECTION_INSET, line),
                    text,
                    p.text_dim,
                    clip,
                );
                continue;
            }
            // 配置行：类型图标（带类型色）、名字；悬停或选中的那条铺底色，
            // 行尾是固定的两颗 24 见方按钮（▶/■ 与 `⋯`），列表右侧还剩 10 的滚动条槽。
            PopupRow::Run(run) => {
                let row = Rect::new(rect.x, rect.y, (rect.w - RUN_GUTTER).max(0.0), rect.h);
                let hovered = level.hover == Some(i);
                let shown = hovered || run.selected || run.running;
                // 铺底色的是 `.run-row-main` 那颗按钮：从行首到两颗按钮之前（含 2 的间距）。
                if hovered || run.selected {
                    let band = Rect::new(
                        row.x,
                        row.y,
                        (row.w - RUN_STEP - RUN_ACTIONS).max(0.0),
                        row.h,
                    );
                    // 主区域悬停时铺主色 16% 底，选中时铺活动项底色（浅色 #DDDFE4 / 深色 #40434A，
                    // 不是编辑器选区那种蓝）。
                    let fill = if hovered {
                        p.accent.alpha(p.accent.a * 0.16)
                    } else {
                        crate::theme::bg_active(p)
                    };
                    frame.rect_clipped(band, RADIUS_ROW, fill, clip);
                }
                let cy = row.y + row.h / 2.0;
                let icon_center = (row.x + RUN_PAD_X + RUN_ICON / 2.0, cy);
                // Java 配置有主类源文件时画 Java 类型图标，其余按运行类型。
                let mut drew_java = false;
                if let Some(path) = &run.java_file {
                    drew_java = icons::draw_java_file_icon(
                        frame,
                        icon_center,
                        RUN_ICON,
                        path,
                        p.dark,
                        clip,
                    );
                }
                if !drew_java {
                    icons::forge::run_kind(
                        frame,
                        icon_center,
                        RUN_ICON,
                        run.kind,
                        run_icon_color(app, run.kind),
                        clip,
                    );
                }
                let ink = if run.enabled { p.text } else { p.text_dim };
                let run_rect = Rect::new(
                    row.right() - RUN_ACTIONS,
                    row.y + (row.h - RUN_ACTION) / 2.0,
                    RUN_ACTION,
                    RUN_ACTION,
                );
                let more_rect =
                    Rect::new(row.right() - RUN_ACTION, run_rect.y, RUN_ACTION, RUN_ACTION);
                let mouse = app.mouse();
                // 行尾按钮（▶ / ■）与 `⋯` 使用次文字色，悬停时铺底色并改用主文字色。
                // 图标是 lucide 的 Play（11，空心圆角三角）与 Square（10，空心方块），不是实心图形。
                let action_ink = if run.enabled {
                    forge_secondary(p)
                } else {
                    forge_secondary(p).alpha(forge_secondary(p).a * 0.25)
                };
                if shown {
                    let hovered_run = run_rect.contains(mouse.0, mouse.1);
                    if hovered_run {
                        frame.rect_clipped(run_rect, RADIUS_ROW, p.hover, clip);
                    }
                    let color = if hovered_run { p.text } else { action_ink };
                    let at = (run_rect.x + run_rect.w / 2.0, cy);
                    if run.running {
                        icons::forge::stop_outline(frame, at, 10.0, color, clip);
                    } else {
                        icons::forge::play_outline(frame, at, 11.0, color, clip);
                    }
                    action_rects.push((i, run.running, run_rect));
                }
                // `⋯`（lucide `MoreVertical` size=12）：位置上一直留着，显不显示跟上面那颗一致。
                if shown {
                    let hovered_more = more_rect.contains(mouse.0, mouse.1);
                    if hovered_more {
                        frame.rect_clipped(more_rect, RADIUS_ROW, p.hover, clip);
                        menu_rects.push((i, more_rect));
                    }
                    icons::forge::more_vertical(
                        frame,
                        (more_rect.x + more_rect.w / 2.0, cy),
                        12.0,
                        if hovered_more { p.text } else { action_ink },
                        clip,
                    );
                }
                let text_x = row.x + RUN_PAD_X + RUN_ICON + RUN_GAP;
                let room = (run_rect.x - RUN_STEP - RUN_PAD_X - text_x).max(0.0);
                let size = app.fonts.ui * RUN_NAME_EM;
                let title = ellipsize(frame, &run.label, size, room.min(RUN_NAME_MAX));
                let line = Rect::new(row.x, row.y, row.w, row.h);
                label(frame, app, size, (text_x, line), &title, ink, clip);
                continue;
            }
            PopupRow::Project(project) => {
                let hovered = level.hover == Some(i);
                let mouse = app.mouse();
                let cy = rect.y + rect.h / 2.0;
                // 悬停时铺主色 16% 底并用主色字。
                if hovered {
                    let fill = p.accent.alpha(p.accent.a * 0.16);
                    frame.rect_clipped(*rect, RADIUS_ROW, fill, clip);
                }
                let avatar = Rect::new(
                    rect.x + PROJECT_PAD_X,
                    (cy - PROJECT_AVATAR / 2.0).round(),
                    PROJECT_AVATAR,
                    PROJECT_AVATAR,
                );
                let root = project.root.to_string_lossy();
                avatar::draw_avatar(app, frame, avatar, &project.name, &root, clip);
                // 行尾按钮 20 见方、右移 3，只在行悬停时显示。
                let close_rect = Rect::new(
                    rect.right() - PROJECT_PAD_X + 3.0 - PROJECT_CLOSE,
                    (cy - PROJECT_CLOSE / 2.0).round(),
                    PROJECT_CLOSE,
                    PROJECT_CLOSE,
                );
                let dots = (project.running as u8 + project.dirty as u8) as f32;
                let dots_w = dots * (PROJECT_GAP + PROJECT_DOT);
                let text_x = avatar.right() + PROJECT_GAP;
                let room = (close_rect.x - PROJECT_GAP - dots_w - text_x).max(0.0);
                let name = ellipsize(
                    frame,
                    &project.name,
                    app.fonts.ui,
                    room.min(PROJECT_NAME_MAX),
                );
                let ink = if hovered { p.accent } else { p.text };
                let tx = label(frame, app, app.fonts.ui, (text_x, *rect), &name, ink, clip);
                let mut dx = tx;
                if project.running {
                    dx += PROJECT_GAP;
                    let dot = Rect::new(
                        dx.round(),
                        (cy - PROJECT_DOT / 2.0).round(),
                        PROJECT_DOT,
                        PROJECT_DOT,
                    );
                    frame.rect_clipped(dot, PROJECT_DOT / 2.0, p.git_added, clip);
                    dx += PROJECT_DOT;
                }
                if project.dirty {
                    dx += PROJECT_GAP;
                    let dot = Rect::new(
                        dx.round(),
                        (cy - PROJECT_DOT / 2.0).round(),
                        PROJECT_DOT,
                        PROJECT_DOT,
                    );
                    frame.rect_clipped(dot, PROJECT_DOT / 2.0, p.accent, clip);
                }
                if hovered {
                    let close_hover = close_rect.contains(mouse.0, mouse.1);
                    if close_hover {
                        frame.rect_clipped(
                            close_rect,
                            RADIUS_ROW,
                            crate::theme::bg_active(p),
                            clip,
                        );
                    }
                    let close_ink = if close_hover {
                        p.text
                    } else {
                        p.text_muted.alpha(p.text_muted.a * 0.72)
                    };
                    icons::forge::x(
                        frame,
                        (close_rect.x + close_rect.w / 2.0, cy),
                        12.0,
                        close_ink,
                        clip,
                    );
                    close_rects.push((i, close_rect));
                }
                continue;
            }
            PopupRow::RecentProject(recent) => {
                let hovered = level.hover == Some(i);
                let mouse = app.mouse();
                let cy = rect.y + rect.h / 2.0;
                if hovered {
                    let fill = p.accent.alpha(p.accent.a * 0.16);
                    frame.rect_clipped(*rect, RADIUS_ROW, fill, clip);
                }
                let avatar = Rect::new(
                    rect.x + PROJECT_PAD_X,
                    (cy - PROJECT_AVATAR / 2.0).round(),
                    PROJECT_AVATAR,
                    PROJECT_AVATAR,
                );
                let path = recent.path.to_string_lossy();
                avatar::draw_avatar(app, frame, avatar, &recent.name, &path, clip);
                let close_rect = Rect::new(
                    rect.right() - PROJECT_PAD_X + 3.0 - PROJECT_CLOSE,
                    (cy - PROJECT_CLOSE / 2.0).round(),
                    PROJECT_CLOSE,
                    PROJECT_CLOSE,
                );
                let text_x = avatar.right() + PROJECT_GAP;
                let room = (close_rect.x - PROJECT_GAP - text_x).max(0.0);
                let name = ellipsize(
                    frame,
                    &recent.name,
                    app.fonts.ui,
                    room.min(PROJECT_NAME_MAX),
                );
                let ink = if hovered { p.accent } else { p.text };
                label(frame, app, app.fonts.ui, (text_x, *rect), &name, ink, clip);
                if hovered {
                    let close_hover = close_rect.contains(mouse.0, mouse.1);
                    if close_hover {
                        frame.rect_clipped(
                            close_rect,
                            RADIUS_ROW,
                            crate::theme::bg_active(p),
                            clip,
                        );
                    }
                    let close_ink = if close_hover {
                        p.text
                    } else {
                        p.text_muted.alpha(p.text_muted.a * 0.72)
                    };
                    icons::forge::x(
                        frame,
                        (close_rect.x + close_rect.w / 2.0, cy),
                        12.0,
                        close_ink,
                        clip,
                    );
                    close_rects.push((i, close_rect));
                }
                continue;
            }
            // 底部操作行：14 号图标、间距 9、文字，悬停铺主色 16% 底并用主色字。
            PopupRow::ProjectAction(action) => {
                let hovered = level.hover == Some(i);
                if hovered {
                    let fill = p.accent.alpha(p.accent.a * 0.16);
                    frame.rect_clipped(*rect, RADIUS_ROW, fill, clip);
                }
                let cy = rect.y + rect.h / 2.0;
                let icon_center = (rect.x + PROJECT_PAD_X + PROJECT_ICON / 2.0, cy);
                let ink = if hovered { p.accent } else { p.text };
                match action.action {
                    ProjectAction::AddFolder => {
                        icons::forge::folder_plus(frame, icon_center, PROJECT_ICON, ink, clip);
                    }
                    ProjectAction::CloseProject => {
                        icons::forge::x(frame, icon_center, PROJECT_ICON, ink, clip);
                    }
                    ProjectAction::More => {
                        icons::forge::more_vertical(frame, icon_center, PROJECT_ICON, ink, clip);
                    }
                }
                let text_x = rect.x + PROJECT_PAD_X + PROJECT_ICON + PROJECT_GAP;
                label(
                    frame,
                    app,
                    app.fonts.ui,
                    (text_x, *rect),
                    &action.label,
                    ink,
                    clip,
                );
                continue;
            }
            // 说明文字：上下 6、左右 9，12 号弱色字。
            PopupRow::ProjectNote(note) => {
                let line = Rect::new(rect.x, rect.y + 2.0, rect.w, (rect.h - 4.0).max(0.0));
                label(
                    frame,
                    app,
                    app.fonts.ui * PROJECT_NOTE_EM,
                    (rect.x + PROJECT_PAD_X, line),
                    note,
                    p.text_muted,
                    clip,
                );
                continue;
            }
            PopupRow::Grid(cells) => {
                let inner_w = GRID_COLS as f32 * GRID_CELL.0
                    + (GRID_COLS.saturating_sub(1)) as f32 * GRID_GAP;
                let start_x = rect.x + ((rect.w - inner_w) / 2.0).max(GRID_PAD_X);
                let start_y = rect.y + GRID_PAD_Y;
                for (ci, cell) in cells.iter().enumerate() {
                    let col = ci % GRID_COLS;
                    let r = ci / GRID_COLS;
                    let cx = start_x + col as f32 * (GRID_CELL.0 + GRID_GAP);
                    let cy = start_y + r as f32 * (GRID_CELL.1 + GRID_GAP);
                    let cell_rect = Rect::new(cx.round(), cy.round(), GRID_CELL.0, GRID_CELL.1);
                    cell_rects.push((i, ci, cell_rect));
                    let cell_hovered = level.hover == Some(i) && level.hover_cell == Some(ci);
                    let tint = if cell_hovered {
                        frame.rect_clipped(cell_rect, RADIUS_ROW, p.accent_fill, clip);
                        p.text_on_accent
                    } else if cell.checked {
                        let fill = p.accent.alpha(p.accent.a * 0.16);
                        frame.rect_clipped(cell_rect, RADIUS_ROW, fill, clip);
                        p.accent
                    } else {
                        p.text_muted
                    };
                    if let Some(icon) = cell.icon {
                        let (iw, ih) = icon.size();
                        let at = (
                            cell_rect.x + (cell_rect.w - iw) / 2.0,
                            cell_rect.y + (cell_rect.h - ih) / 2.0,
                        );
                        app.draw_menu_icon_tinted(frame, icon, at, Some(tint), clip);
                    }
                    if cell_hovered {
                        grid_tip = Some((cell_rect, cell.label.title.clone()));
                    }
                }
                continue;
            }
            PopupRow::Item {
                label,
                icon,
                key,
                enabled,
                checked,
                danger,
                ..
            } => (
                label.title.as_str(),
                label.subtitle.as_deref(),
                *icon,
                *checked,
                *enabled,
                *danger,
                key.as_str(),
                false,
            ),
            PopupRow::Submenu {
                label,
                icon,
                checked,
                ..
            } => (
                label.title.as_str(),
                None,
                *icon,
                *checked,
                true,
                false,
                "",
                true,
            ),
            PopupRow::Entry {
                name, dir, checked, ..
            } => {
                let icon = if *dir {
                    MenuIcon::Folder
                } else {
                    app.file_menu_icon(name)
                };
                (
                    name.as_str(),
                    None,
                    Some(icon),
                    *checked,
                    true,
                    false,
                    "",
                    *dir,
                )
            }
            // 键入的文字：搜索图标放在打勾的一列，不留这一列时放在右端；文字与各行的名称对齐，
            // 下面一条分隔线。
            PopupRow::Query(query) => {
                let title_row = Rect::new(rect.x, rect.y, rect.w, ROW);
                let cy = icon_center_y(app, title_row, app.fonts.ui);
                let icon_x = match check == CHECK_COLUMN {
                    true => rect.x + 13.0,
                    false => rect.right() - RIGHT_PAD - 4.0,
                };
                icons::search(frame, (icon_x, cy), 0.75, p.text_muted, clip);
                let text_x = rect.x + check + icons;
                ui_text(frame, app, text_x, title_row, query, p.text, clip);
                let width = rect.w - 2.0 * SEPARATOR_INSET;
                let line = Rect::new(rect.x + SEPARATOR_INSET, rect.bottom() - 1.0, width, 1.0);
                frame.rect_clipped(line, 0.0, p.separator, clip);
                continue;
            }
        };
        let hovered = level.hover == Some(i);
        if hovered {
            let band = rect.inset(ROW_INSET, 1.0);
            let fill = if danger { p.error } else { p.accent_fill };
            frame.rect_clipped(band, RADIUS_ROW, fill, clip);
        }
        let (ink, dim, icon_tint) = if hovered {
            let (ink, dim) = band_ink(p);
            (ink, dim, Some(ink))
        } else if danger && enabled {
            (p.error, p.error, Some(p.error))
        } else if enabled {
            (p.text, p.text_dim, None)
        } else {
            (p.text_dim, p.text_dim, Some(p.text_dim))
        };
        let title_row = Rect::new(rect.x, rect.y, rect.w, ROW);
        if checked {
            let cy = icon_center_y(app, title_row, app.fonts.ui);
            icons::check(frame, (rect.x + 13.0, cy), 9.0, ink, clip);
        }
        if let Some(icon) = icon {
            let (w, h) = icon.size();
            let cy = icon_center_y(app, title_row, app.fonts.ui);
            let at = (rect.x + check + (ICON_COLUMN - 6.0 - w) / 2.0, cy - h / 2.0);
            app.draw_menu_icon_tinted(frame, icon, at, icon_tint, clip);
        }
        let text_x = rect.x + check + if icon.is_some() { ICON_COLUMN } else { 0.0 };
        let right = rect.right() - RIGHT_PAD;
        let mut room = right - text_x;
        if !key.is_empty() {
            let w = frame.measure(Font::ui(app.fonts.ui_small), key);
            ui_text_small(frame, app, right - w, title_row, key, dim, clip);
            room -= w + KEY_GAP / 2.0;
        }
        if submenu {
            let cy = icon_center_y(app, title_row, app.fonts.ui);
            icons::chevron(frame, (right - 3.0, cy), 6.0, Direction::Right, dim, clip);
            room -= KEY_GAP / 2.0;
        }
        let sample = match row {
            PopupRow::Item { font: true, .. } if hovered => fonts.get(title),
            _ => None,
        };
        if let Some(sample) = sample {
            let at = (text_x, ui_baseline(app, title_row, app.fonts.ui));
            let path = sample_path(&sample, at, app.fonts.ui, room.max(0.0));
            let row = title_row.intersect(clip);
            frame.fill_path(&path, FillRule::NonZero, ink, row);
        } else {
            let title = ellipsize(frame, title, app.fonts.ui, room.max(0.0));
            ui_text(frame, app, text_x, title_row, &title, ink, clip);
        }
        if let Some(subtitle) = subtitle {
            let line = Rect::new(rect.x, rect.y + ROW - 6.0, rect.w, ROW - 4.0);
            let subtitle = ellipsize(frame, subtitle, app.fonts.ui_small, room.max(0.0));
            ui_text_small(frame, app, text_x, line, &subtitle, dim, clip);
        }
    }
    level.cell_rects = cell_rects;
    level.action_rects = action_rects;
    level.menu_rects = menu_rects;
    level.close_rects = close_rects;
    level.footer_rects = draw_run_footer(app, frame, card, footer, foot);
    grid_tip
}

/// 画运行配置下拉底部的动作条：一条分隔线加横排的文字按钮。
///
/// 返回各按钮的矩形，供点击判定；动作号沿用 [`PopupMenu::run_footer`]。
fn draw_run_footer(
    app: &App,
    frame: &mut Frame<'_>,
    card: Rect,
    footer: &[(u8, String)],
    foot: f32,
) -> Vec<(u8, Rect)> {
    if footer.is_empty() || foot <= 0.0 {
        return Vec::new();
    }
    let p = &*app.palette;
    let card_clip = card.inset(0.0, 1.0);
    let top = card.bottom() - foot;
    // 上边距 6px + 1px 分隔线。
    let line_y = top + 6.0;
    frame.rect_clipped(
        Rect::new(
            card.x + RUN_PAD,
            line_y,
            (card.w - 2.0 * RUN_PAD).max(0.0),
            1.0,
        ),
        0.0,
        p.separator,
        card_clip,
    );
    let btn_y = line_y + 1.0 + 6.0;
    let mouse = app.mouse();
    let mut x = card.x + RUN_PAD;
    let mut rects = Vec::with_capacity(footer.len());
    let font = app.fonts.ui * RUN_FOOT_EM;
    for (action, text) in footer {
        // 文字按钮是 12 号字，比行里的配置名（12.5）略小。
        let text_w = frame.measure(Font::ui(font), text);
        let w = RUN_FOOT_PAD_X * 2.0 + RUN_FOOT_ICON + RUN_FOOT_GAP + text_w;
        let rect = Rect::new(x, btn_y, w, RUN_FOOT_BTN);
        let hovered = rect.contains(mouse.0, mouse.1);
        if hovered {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, card_clip);
        }
        let ink = if hovered { p.text } else { p.text_muted };
        let cy = rect.y + rect.h / 2.0;
        let icon_center = (rect.x + RUN_FOOT_PAD_X + RUN_FOOT_ICON / 2.0, cy);
        // 扳手 / 环形箭头使用 13 号 lucide 图标（24 网格、2 号笔宽）。
        match action {
            0 => crate::icons::forge::wrench(frame, icon_center, RUN_FOOT_ICON, ink, card_clip),
            _ => crate::icons::forge::refresh_cw(frame, icon_center, RUN_FOOT_ICON, ink, card_clip),
        }
        let text_x = rect.x + RUN_FOOT_PAD_X + RUN_FOOT_ICON + RUN_FOOT_GAP;
        label(
            frame,
            app,
            font,
            (text_x, Rect::new(text_x, rect.y, text_w + 1.0, rect.h)),
            text,
            ink,
            card_clip,
        );
        rects.push((*action, rect));
        x = rect.right() + 4.0;
    }
    rects
}

/// 字体名 `sample` 以字号 `size` 显示、基线左端在 `(x, y)` 处的轮廓。宽度超过 `room` 时缩小字号，
/// 名称始终完整显示。
fn sample_path(sample: &FontSample, (x, y): (f32, f32), size: f32, room: f32) -> Path {
    let size = size.min(room / sample.width.max(f32::EPSILON));
    let at = |p: zeno::Point| (x + p.x * size, y + p.y * size);
    let mut path = Path::new();
    for command in &sample.outline {
        match *command {
            Command::MoveTo(p) => {
                let (x, y) = at(p);
                path.move_to(x, y);
            }
            Command::LineTo(p) => {
                let (x, y) = at(p);
                path.line_to(x, y);
            }
            Command::QuadTo(a, p) => {
                let ((cx, cy), (x, y)) = (at(a), at(p));
                path.quad_to(cx, cy, x, y);
            }
            Command::CurveTo(a, b, p) => {
                let (a, b, p) = (at(a), at(b), at(p));
                path.cubic_to(a.0, a.1, b.0, b.1, p.0, p.1);
            }
            Command::Close => {
                path.close();
            }
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::MenuLabel;

    fn item(icon: Option<MenuIcon>) -> PopupRow {
        PopupRow::Item {
            label: MenuLabel {
                title: "Item".to_owned(),
                subtitle: None,
                tooltip: None,
            },
            icon,
            key: String::new(),
            enabled: true,
            checked: false,
            checkable: false,
            danger: false,
            tag: 1,
            font: false,
        }
    }

    #[test]
    fn iconless_rows_do_not_reserve_icon_column_in_mixed_menus() {
        let with_icon = item(Some(MenuIcon::Folder));
        let without_icon = item(None);
        assert_eq!(row_icon_width(&with_icon), ICON_COLUMN);
        assert_eq!(row_icon_width(&without_icon), 0.0);

        let mixed = [with_icon, PopupRow::Separator, without_icon];
        assert_eq!(icon_column(&mixed), 0.0);

        let all_icons = [item(Some(MenuIcon::Folder)), item(Some(MenuIcon::Folders))];
        assert_eq!(icon_column(&all_icons), ICON_COLUMN);
    }
}
