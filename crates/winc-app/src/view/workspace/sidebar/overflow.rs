//! 文件树中放不下的名称在编辑区上方延续绘制（溢出条）与诊断波浪线。

use super::*;

/// 返回鼠标所在的文件树行在名称放不下时，于编辑区上方继续绘制的那一段：矩形和该行的行号。
///
/// 不需要接续绘制时返回 `None`。
pub(in crate::view) fn tree_overflow(app: &App, frame: &mut Frame<'_>) -> Option<(Rect, usize)> {
    let index = app.overflow_candidate()?;
    let entry = app.editor.workspace.as_ref()?.rows().get(index)?;
    let tree = app.layout.tree;
    // 固定在顶部的目录在固定的位置继续绘制。
    let row = match app.tree_sticky().into_iter().find(|s| s.index == index) {
        Some(sticky) => sticky.rect,
        None => {
            tree_row_slot(
                tree,
                drawn_scroll(app.panels.tree.scroll),
                app.tree_slot_of(index),
                None,
                0.0,
            )
            .0
        }
    };
    if row.y < tree.y || row.bottom() > tree.bottom() {
        return None;
    }
    let shift = -app.panels.tree.scroll_x;
    let end = tree_label_x(row, entry.depth, shift) + label_width(app, frame, entry);

    if !label_overflows(tree, end) {
        return None;
    }

    let right = (end + 8.0).min(app.layout.window.right() - 8.0);
    let rect = Rect::new(tree.right(), row.y + 1.0, right - tree.right(), row.h - 2.0);
    (rect.w > 0.0 && app.mouse().0 < rect.right()).then_some((rect, index))
}

/// 在编辑区上方继续绘制放不下的文件名：底色和文本都与文件树中的那一行连成一体。
pub(in crate::view) fn draw_tree_overflow(app: &App, frame: &mut Frame<'_>) {
    let (Some((rect, index)), Some(ws)) = (app.panels.tree.overflow, &app.editor.workspace) else {
        return;
    };
    let Some(entry) = ws.rows().get(index) else {
        return;
    };
    let view = app.panels.tree.labels.peek(label_key(entry));
    draw_overflow_band(app, frame, (entry, index), rect, view.as_ref(), false);
}

/// 绘制鼠标移开后正在收回的名字：不响应点击，收回到侧栏边缘时消失。
pub(in crate::view) fn draw_tree_overflow_closing(app: &App, frame: &mut Frame<'_>) {
    // 文件树不在显示时不画：动画途中隐藏了侧栏或切换到其他视图。
    if !app.sidebar_open() || app.panels.sidebar.view != SidebarView::Files {
        return;
    }
    let Some(ws) = &app.editor.workspace else {
        return;
    };
    let open = app.panels.tree.overflow.map(|(_, index)| index);
    let tree = app.layout.tree;
    for (key, view) in app.panels.tree.labels.moving_rows() {
        let Some(index) = ws.row_of(&key).filter(|&index| Some(index) != open) else {
            continue;
        };
        let entry = &ws.rows()[index];
        let row = overflow_row(app, index);
        let end = tree_label_x(row, entry.depth, -app.panels.tree.scroll_x) + view.width;
        let right = (end + 8.0).min(app.layout.window.right() - 8.0);
        let rect = Rect::new(tree.right(), row.y + 1.0, right - tree.right(), row.h - 2.0);
        if rect.w > 0.0 {
            draw_overflow_band(app, frame, (entry, index), rect, Some(&view), true);
        }
    }
}

/// 返回第 `index` 行在文件树中的矩形；固定在顶部的目录在固定的位置。
pub(in crate::view) fn overflow_row(app: &App, index: usize) -> Rect {
    let tree = app.layout.tree;
    match app.tree_sticky().into_iter().find(|s| s.index == index) {
        Some(sticky) => sticky.rect,
        None => {
            tree_row_slot(
                tree,
                drawn_scroll(app.panels.tree.scroll),
                app.tree_slot_of(index),
                None,
                0.0,
            )
            .0
        }
    }
}

/// 在 `rect` 中绘制第 `index` 行超出侧栏的部分，按 `view` 的当前宽度露出。
///
/// `closing` 为真时显示收回途中的旧内容，否则显示这一行的完整名字。
fn draw_overflow_band(
    app: &App,
    frame: &mut Frame<'_>,
    (entry, index): (&Entry, usize),
    rect: Rect,
    view: Option<&LabelView>,
    closing: bool,
) {
    let Some(ws) = &app.editor.workspace else {
        return;
    };
    let p = &*app.palette;
    let tree = app.layout.tree;
    let row = Rect::new(tree.x, rect.y - 1.0, tree.w, rect.h + 2.0);
    if row.y < tree.y || row.bottom() > tree.bottom() {
        return;
    }
    let x = tree_label_x(row, entry.depth, -app.panels.tree.scroll_x);
    // 命中范围按完整宽度计算，绘制时才按当前宽度露出：过渡途中鼠标移过去不会落空。
    let right = view.map_or(rect.right(), |v| rect.right().min(x + v.width + 8.0));
    if right <= rect.x {
        return;
    }
    // 这一行在最上层：底色从滚动条的范围起，滚动条只被这一行的高度挡住，上下两段仍然显示。
    let left = tree.right() - SCROLLBAR_HIT;
    let rect = Rect::new(left, rect.y, right - left, rect.h);
    let clip = Rect::new(rect.x, tree.y, rect.w, tree.h);
    let radii = [0.0, RADIUS_ROW, RADIUS_ROW, 0.0];
    let selected = ws.is_selected(index);
    let focused = app.focus == Focus::Tree;

    // 底层先垫一层侧栏底色，再叠半透明的当前文件、选中色，使颜色与文件树中的那一段一致。
    frame.rect_clipped(rect, radii, p.sidebar_bg, clip);
    if !selected && shows_current(app, entry) {
        frame.rect_clipped(rect, radii, p.current_file, clip);
    }

    // 收回时与侧栏内的那一段用同一个底色，一起淡出，两段不割裂。
    let tint = match view.filter(|_| closing) {
        Some(view) => retracting_color(p, selected, focused, view.progress),
        None => row_color(p, selected, focused, true),
    };
    if let Some(color) = tint {
        frame.rect_clipped(rect, radii, color, clip);
    }

    let color = tree_entry_color(app, entry);
    if let Some(view) = view.filter(|view| closing && !view.old.is_empty()) {
        // 收回中的内容：相同的前缀不淡，其余随过渡淡出。
        let step = chain_step(app, frame);
        let separator = color.alpha(color.a * CHAIN_SEPARATOR);
        let mut at = x;
        for (k, name) in view.old.iter().enumerate() {
            let alpha = if k < view.common { 1.0 } else { view.old_alpha };
            let width = frame.measure(Font::ui(app.fonts.ui), name);
            ui_text(
                frame,
                app,
                at,
                row,
                name,
                color.alpha(color.a * alpha),
                clip,
            );
            if k + 1 < view.old.len() {
                let bar = separator.alpha(separator.a * alpha);
                ui_text(frame, app, at + width + CHAIN_GAP, row, "/", bar, clip);
            }
            at += width + step;
        }
        return;
    }
    if let Some(view) = view {
        draw_old_label(app, frame, (x, row), view, color, clip);
    }
    let mut end = x;
    if entry.chain().is_empty() {
        end = ui_text(frame, app, x, row, &entry.label(), color, clip);
    } else {
        draw_chain(
            app,
            frame,
            entry,
            (x, row, None, view),
            (color, selected),
            clip,
            |_, r, _| end = r,
        );
    }
    draw_tree_diag_wave(app, frame, entry, (x, end), row, clip);
}

/// 含 Error / Warning 诊断的文件或目录在名称 `x0..x1` 下方绘制对应颜色波浪线（正文行与悬停溢出条共用）。
pub(super) fn draw_tree_diag_wave(
    app: &App,
    frame: &mut Frame<'_>,
    entry: &Entry,
    span: (f32, f32),
    row: Rect,
    clip: Rect,
) {
    super::diagnostics::draw_diag_wave(
        &app.palette,
        frame,
        app.tree_diagnostic_severity(&entry.path),
        span,
        row,
        clip,
    );
}

/// 返回名字收回途中这一行的底色：选中的行不变，其余是悬停的底色随进度 `progress` 淡出。
pub(in crate::view) fn retracting_color(
    p: &Palette,
    selected: bool,
    focused: bool,
    progress: f32,
) -> Option<Color> {
    row_color(p, selected, focused, false).or_else(|| {
        row_color(p, selected, focused, true).map(|color| color.alpha(color.a * (1.0 - progress)))
    })
}
