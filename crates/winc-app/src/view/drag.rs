//! 文件、变更列表和标签拖动时的放置提示与卡片。

use super::*;

/// 拖动文件经过窗口时，为松手后接收该文件的终端面板或编辑区（含标签栏）绘制放置目标底色。
///
/// 底色与文件树中放置目标的颜色相同；拖到文件树上时由文件树标出目标目录。
pub(super) fn draw_file_drop(app: &App, frame: &mut Frame<'_>) {
    let area = match app.file_hover() {
        Some(DropZone::Terminal(group)) => app.terminal_dock_card(app.terminal.group_dock(*group)),
        Some(DropZone::Open(Some(drop))) => {
            let Some(area) = app.drop_area(drop.pane, drop.edge) else {
                return;
            };
            area
        }
        Some(DropZone::Open(None)) => app.editor_card(),
        Some(DropZone::Page(doc, id)) => {
            let Some(area) = app.page_drop_rect(*doc, id) else {
                return;
            };
            frame.rect_clipped(area, RADIUS_ROW, app.palette.drop_target, area);
            return;
        }
        Some(DropZone::Tree(_)) | None => return,
    };
    let area = area.inset(6.0, 6.0);
    frame.rect_clipped(area, RADIUS_ISLAND - 4.0, app.palette.drop_target, area);
}

/// 绘制拖动文件树条目时跟随鼠标的小卡片，位于鼠标右下方，内容为被拖动条目的图标和名称。
///
/// 拖动多项时名称显示为「N 项」，图标取按下的那一项的图标。名称最多占 240 逻辑像素，超出时
/// 从中间截短；该上限取自调参：常见的文件名在 240 逻辑像素内可以完整显示，更长的名称已难以
/// 辨认。卡片宽度按图标与内边距（逻辑像素）算出。
pub(super) fn draw_tree_drag(app: &App, frame: &mut Frame<'_>) {
    let Some(drag) = app.tree_dragging() else {
        return;
    };
    let name = match drag.paths.len() {
        1 => ellipsize(frame, &drag.name, app.fonts.ui, 240.0),
        n => Cow::Owned(t!("workspace-tree-drag-items", count = n)),
    };
    let (card, icon_x, cy) = if drag.folder_reorder.is_some() {
        draw_move_card(app, frame, &name)
    } else {
        draw_drag_card(app, frame, name)
    };
    let p = &*app.palette;
    if drag.kind == EntryKind::Dir {
        icons::folder(frame, (icon_x, (cy - 6.0).round()), false, p.folder, card);
    } else {
        draw_file_icon(frame, app, (icon_x + 1.5, cy), &drag.name, card);
    }
}

/// 绘制变更列表中正在拖动的文件跟随鼠标的小卡片，复用 [`draw_move_card`] 与文件树拖动一致。
pub(super) fn draw_commit_drag(app: &App, frame: &mut Frame<'_>) {
    let Some(drag) = app.commit_dragging() else {
        return;
    };
    let name = match drag.paths.len() {
        1 => ellipsize(frame, &drag.name, app.fonts.ui, 240.0),
        n => Cow::Owned(t!("workspace-tree-drag-items", count = n)),
    };
    let (card, icon_x, cy) = draw_move_card(app, frame, &name);
    draw_file_icon(frame, app, (icon_x + 1.5, cy), &drag.name, card);
}

/// 绘制拖出标签栏的标签跟随鼠标的小卡片，样式同拖动文件树条目时的卡片。
pub(super) fn draw_tab_drag(app: &App, frame: &mut Frame<'_>) {
    let docs = app.tabs_dragged_out();
    let Some(doc) = docs.first().and_then(|id| app.editor.document(*id)) else {
        return;
    };
    let file = doc.name();
    let name = match docs.len() {
        1 => ellipsize(frame, &file, app.fonts.ui, 240.0),
        n => Cow::Owned(t!("workspace-tree-drag-items", count = n)),
    };
    if doc.terminal {
        let (card, icon_x, cy) = draw_move_card(app, frame, &name);
        icons::terminal(frame, (icon_x + 6.0, cy), app.palette.text_muted, card);
    } else if crate::app::plugins::page_input::is_page(doc) {
        let (card, x, cy) = draw_drag_card(app, frame, name);
        app.draw_page_tab_icon(frame, doc, (x + 7.5, cy), app.palette.text_muted, card);
    } else {
        let (card, icon_x, cy) = draw_drag_card(app, frame, name);
        draw_file_icon(frame, app, (icon_x + 1.5, cy), &file, card);
    }
}

/// 在鼠标右下方画拖动时的卡片和名称 `name`（按住 `⌥` 时注明复制），返回卡片、图标的横坐标和
/// 中线。
fn draw_drag_card(app: &App, frame: &mut Frame<'_>, name: Cow<'_, str>) -> (Rect, f32, f32) {
    // 按住 ⌥ 松开时执行复制。
    let name = if app.pointer.modifiers.alt_key() {
        Cow::Owned(t!("workspace-tree-drag-copy", name = name.as_ref()))
    } else {
        name
    };
    draw_move_card(app, frame, &name)
}

/// 在鼠标右下方画拖动时的卡片和名称 `name`，不注明复制；返回值同 [`draw_drag_card`]。
pub(super) fn draw_move_card(app: &App, frame: &mut Frame<'_>, name: &str) -> (Rect, f32, f32) {
    let p = &*app.palette;
    let window = app.layout.window;
    let (x, y) = app.mouse();
    let w = frame.measure(Font::ui(app.fonts.ui), name) + 40.0;
    let card = Rect::new(
        (x + 14.0).min(window.right() - w - 4.0),
        (y + 10.0).min(window.bottom() - TREE_ROW - 4.0),
        w,
        TREE_ROW,
    );
    draw_card(frame, p, card, RADIUS_ROW, p.popup_bg);
    let cy = icon_center_y(app, card, app.fonts.ui);
    let icon_x = card.x + 12.0;
    ui_text(frame, app, icon_x + 18.0, card, name, p.text, card);
    (card, icon_x, cy)
}
