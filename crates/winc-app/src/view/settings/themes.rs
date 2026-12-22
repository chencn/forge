//! 设置中的主题与图标网格及配色缩略图。

use winc_layout::{ICON_MARGIN, icon_thumb, icon_tile, theme_thumb, theme_tile};

use super::*;

/// 绘制浅色或深色主题的格子：每个主题一张小窗口缩略图（用它自己的配色绘制），下方是名称。
///
/// 选定的格子外圈是 2 像素的强调色，和缩略图之间隔一圈组底色；悬停的外圈是一道淡边。
/// 在缩略图 `body`（圆角 `radius`）外画选中或悬停外圈：外扩 `outer` 像素，内侧隔 1 像素组底色。
#[allow(clippy::too_many_arguments)]
fn draw_tile_ring(
    frame: &mut Frame<'_>,
    p: &Palette,
    body: Rect,
    radius: f32,
    outer: f32,
    selected: bool,
    hovered: bool,
    clip: Rect,
) {
    let ring = if selected {
        Some(p.accent)
    } else if hovered {
        Some(p.text_dim)
    } else {
        None
    };
    if let Some(ring) = ring {
        frame.rect_clipped(body.inset(-outer, -outer), radius + outer, ring, clip);
        frame.rect_clipped(body.inset(-1.0, -1.0), radius + 1.0, p.group_bg, clip);
    }
}

/// 在格子 `tile` 的缩略图 `thumb` 下方水平居中绘制截断后的名称。
fn draw_tile_label(
    app: &App,
    frame: &mut Frame<'_>,
    tile: Rect,
    thumb: Rect,
    text: &str,
    selected: bool,
    clip: Rect,
) {
    let p = &*app.palette;
    let name = Rect::new(tile.x, thumb.bottom() + 4.0, tile.w, tile.h - thumb.h - 4.0);
    let color = if selected { p.text } else { p.text_muted };
    let label = truncate_end(frame, text, app.fonts.ui_small, name.w);
    let w = frame.measure(Font::ui(app.fonts.ui_small), &label);
    let x = (name.x + (name.w - w) / 2.0).round();
    ui_text_small(frame, app, x, name, &label, color, name.intersect(clip));
}

pub(super) fn draw_theme_grid(app: &App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let p = &*app.palette;
    let dark = row.setting == Setting::DarkTheme;
    let chosen = app.theme_slot(dark);
    for (i, theme) in app.appearance.themes.list(dark).iter().enumerate() {
        let tile = theme_tile(row.control, i);
        if tile.inset(-2.5, -2.5).intersect(clip).h <= 0.0 {
            continue;
        }
        let thumb = theme_thumb(tile);
        let selected = chosen == i;
        let hovered = app.settings.hover == Some(SettingsPart::NamedTheme(dark, i));
        draw_tile_ring(frame, p, thumb, THUMB_RADIUS, 2.5, selected, hovered, clip);
        mini_window(frame, &theme.palette, thumb, clip);
        // 缩略图自带一圈很淡的边，和组底色相近的缩略图（深色放在深色上）也有清楚的轮廓。
        outline(frame, p.popup_border, thumb, THUMB_RADIUS, clip);
        draw_tile_label(app, frame, tile, thumb, theme.name(), selected, clip);
    }
}

/// 绘制应用图标的各个款式：每个款式一个图标，下方是名称。
///
/// 图标按当前缩放从款式的 SVG 渲染，与屏幕像素一一对应，留存到关闭设置。选定的款式外圈是
/// 2 像素的强调色，和图标之间隔一圈组底色；悬停的外圈是一道淡边。
pub(super) fn draw_icon_grid(app: &mut App, frame: &mut Frame<'_>, row: &SettingRow, clip: Rect) {
    let palette = std::sync::Arc::clone(&app.palette);
    let chosen = app.app_icon();
    for (i, icon) in winc_config::AppIcon::ALL.into_iter().enumerate() {
        let tile = icon_tile(row.control, i);
        if tile.inset(-3.0, -3.0).intersect(clip).h <= 0.0 {
            continue;
        }
        let thumb = icon_thumb(tile);
        let size = (thumb.w * frame.scale()).round() as u32;
        let selected = chosen == icon;
        let hovered = app.settings.hover == Some(SettingsPart::AppIcon(icon));
        // 图标四周有透明边，圆环贴着可见的底板画。
        let margin = thumb.w * ICON_MARGIN;
        let body = thumb.inset(margin, margin);
        let radius = body.w * 222.0 / 920.0;
        draw_tile_ring(frame, &palette, body, radius, 3.0, selected, hovered, clip);
        frame.pixels(
            (thumb.x, thumb.y),
            size,
            size,
            app.icon_thumb(i, size),
            clip,
        );
        draw_tile_label(
            app,
            frame,
            tile,
            thumb,
            winc_layout::app_icon_label(icon),
            selected,
            clip,
        );
    }
}

/// 主题缩略图的圆角半径（逻辑像素）。
const THUMB_RADIUS: f32 = 6.0;

/// 绘制一个示意用的小窗口，用来预览一套配色：按主窗口的布局等比缩小，窗框底色上左边一张
/// 侧栏卡片、右边一张编辑区卡片；侧栏是几行文件名（一行选中），编辑区顶上一个当前标签，
/// 下面几行行号和带语法颜色的代码，其中一行是当前行、一行是新增的（铺差异的底色）。
fn mini_window(frame: &mut Frame<'_>, p: &Palette, rect: Rect, clip: Rect) {
    // 一行文字的粗细和行距按缩略图的高度定：缩略图按 66 逻辑像素高设计，`unit` 是一个设计单位
    // 的高度。
    let unit = rect.h / 66.0;
    let bar = (2.0 * unit).max(1.5);
    let pitch = 6.5 * unit;
    let pad = (4.0 * unit).round();
    let radius = 3.0 * unit;
    let line = |frame: &mut Frame<'_>, x: f32, y: f32, w: f32, color: Color| {
        frame.rect_clipped(Rect::new(x, y, w, bar), bar / 2.0, color, clip);
    };

    frame.rect_clipped(rect, THUMB_RADIUS, p.frame_bg, clip);
    let top = (8.0 * unit).round();
    let inner = Rect::new(
        rect.x + pad,
        rect.y + top,
        rect.w - pad * 2.0,
        rect.h - top - pad,
    );
    let side_w = (inner.w * 0.3).round();
    let side = Rect::new(inner.x, inner.y, side_w, inner.h);
    let editor = Rect::new(
        side.right() + pad,
        inner.y,
        inner.right() - side.right() - pad,
        inner.h,
    );
    frame.rect_clipped(side, radius, p.sidebar_bg, clip);
    frame.rect_clipped(editor, radius, p.editor_bg, clip);

    // 窗框顶上左边三个小圆点（窗口按钮的位置），用最淡的字色。
    for i in 0..3 {
        let d = 2.5 * unit;
        let dot = Rect::new(
            rect.x + pad + 1.0 + i as f32 * 4.5 * unit,
            rect.y + 3.0 * unit,
            d,
            d,
        );
        frame.rect_clipped(dot, d / 2.0, p.text_dim.alpha(0.6), clip);
    }

    // 文件树：第三行是选中的行，一行是改动的文件（Git 的修改色）。
    let rows: [(f32, Color); 6] = [
        (0.55, p.text_muted),
        (0.7, p.text_muted),
        (0.6, p.text),
        (0.75, p.git_modified),
        (0.5, p.text_muted),
        (0.65, p.git_added),
    ];
    for (i, (w, color)) in rows.into_iter().enumerate() {
        let y = side.y + 5.0 * unit + i as f32 * pitch;
        if i == 2 {
            let back = Rect::new(side.x + 2.0, y - 2.0 * unit, side.w - 4.0, bar + 4.0 * unit);
            frame.rect_clipped(back, 1.5 * unit, p.selected, clip);
        }
        let indent = if i == 0 { 0.0 } else { 3.0 * unit };
        line(
            frame,
            side.x + 4.0 * unit + indent,
            y,
            (side.w - 10.0 * unit) * w,
            color,
        );
    }

    // 标签栏：一个当前标签（主题的底色和细边）。
    let tab = Rect::new(
        editor.x + 3.0 * unit,
        editor.y + 3.0 * unit,
        (editor.w * 0.34).round(),
        7.0 * unit,
    );
    frame.rect_clipped(tab, 2.0 * unit, p.tab_edge, clip);
    frame.rect_clipped(tab.inset(0.5, 0.5), 2.0 * unit, p.tab_fill, clip);
    line(
        frame,
        tab.x + 3.0 * unit,
        tab.y + (tab.h - bar) / 2.0,
        tab.w - 6.0 * unit,
        p.text,
    );

    // 代码：行号一列，右边是几行有语法颜色的代码。第三行是当前行，第五行是新增的行。
    let gutter = editor.x + 4.0 * unit;
    let x0 = editor.x + 12.0 * unit;
    let room = editor.right() - 4.0 * unit - x0;
    let code: [(f32, &[(Color, f32)]); 6] = [
        (0.0, &[(p.syntax_comment, 0.55)]),
        (
            0.0,
            &[
                (p.syntax_keyword, 0.14),
                (p.syntax_function, 0.28),
                (p.syntax_text, 0.08),
            ],
        ),
        (
            0.1,
            &[
                (p.syntax_keyword, 0.1),
                (p.syntax_text, 0.12),
                (p.syntax_string, 0.32),
            ],
        ),
        (0.1, &[(p.syntax_property, 0.16), (p.syntax_builtin, 0.2)]),
        (0.1, &[(p.syntax_function, 0.2), (p.syntax_number, 0.08)]),
        (0.0, &[(p.syntax_text, 0.06)]),
    ];
    for (i, (indent, parts)) in code.into_iter().enumerate() {
        let y = tab.bottom() + 5.0 * unit + i as f32 * pitch;
        let band = Rect::new(editor.x, y - 2.0 * unit, editor.w, bar + 4.0 * unit);
        let number = if i == 2 {
            frame.rect_clipped(band, 0.0, p.current_line, clip);
            p.gutter_text_current
        } else if i == 4 {
            frame.rect_clipped(band, 0.0, p.diff_added.line, clip);
            let mark = Rect::new(gutter + 4.0 * unit, band.y, 1.0 * unit, band.h);
            frame.rect_clipped(mark, 0.0, p.diff_added.mark, clip);
            p.gutter_text
        } else {
            p.gutter_text
        };
        line(frame, gutter, y, 3.0 * unit, number);
        let mut x = x0 + indent * room;
        for &(color, w) in parts {
            let w = (w * room).round();
            line(frame, x, y, w, color);
            x += w + 2.0 * unit;
        }
    }
}
