//! 绘制在文件中查找的对话框（标题行、查询、各处匹配和选中处的上下文）和底部面板的「搜索」标签。

use winc_i18n::t;
use winc_syntax::Token;

use super::*;
use crate::app::editor::definition::{Place, Places};
use crate::app::hits::SearchPreview;
use crate::app::workspace::search_dialog::preview::PreviewLines;
use crate::app::workspace::search_dialog::{
    CLOSE_MARK, DialogPart, DialogParts, DockParts, PREVIEW_PAD, SIDE,
};
use crate::app::{Focus, Hover, PICKER_ICON_X, PICKER_ROW, PICKER_TEXT_X};
use crate::view::editor::places::{
    PlacesView, draw_code_from, draw_rows, draw_title, places_count,
};

/// 绘制对话框，与其他对话框一样淡入；关闭后淡出期间绘制最后一帧。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    app.track_card(Card::Search, app.search_dialog.open);
    if !app.search_dialog.open {
        draw_card_ghost(app, frame, Card::Search);
        return;
    }
    let card = app.search_dialog_rect();
    draw_moving_card(app, frame, Card::Search, card, draw_dialog);
}

/// 绘制帧内计算对话框各部件位置（经 `frame.measure` 测量范围分段文案）。
fn dialog_parts(app: &App, frame: &mut Frame<'_>) -> DialogParts {
    let scope_font = Font::ui(app.fonts.ui_small);
    app.search_dialog_parts_with(|label| frame.measure(scope_font, label))
}

/// 绘制搜索结果列表的竖向滚动条。
fn draw_results_scrollbar(app: &mut App, frame: &mut Frame<'_>, list: Rect) {
    let scroll = app.search_dialog.scroll;
    let content = app.search_dialog.hits.len() as f32 * PICKER_ROW;
    draw_scrollbar(
        app,
        frame,
        ScrollArea::SearchResults,
        0,
        list,
        scroll,
        content,
    );
}

/// 绘制打开中的对话框。
///
/// 样式与其他对话框相同：标题行右端是范围、「在底部显示」和关闭按钮，输入框、分段控件和按钮
/// 沿用侧栏搜索、设置和表单对话框的样式，结果列表与跳转到定义的列表相同。
fn draw_dialog(app: &mut App, frame: &mut Frame<'_>) {
    app.load_search_preview();
    let parts = dialog_parts(app, frame);
    let p = &*app.palette;
    let card = parts.card;
    draw_card(frame, p, card, RADIUS_CARD, p.editor_bg);
    let hovered = |app: &App, part| app.pointer.hover == Hover::SearchDialog(part);
    let line = |y: f32| Rect::new(card.x + 1.0, y, card.w - 2.0, 1.0);

    // 标题行：标题、结果统计，右端是范围、「在底部显示」和关闭按钮；标题与输入框的边框左对齐。
    let header = parts.bar;
    let x = card.x + SIDE;
    let title_room = (parts.stop.x - 12.0 - x).max(0.0);
    let title = ellipsize(frame, t!("cmd-find-in-files"), app.fonts.ui, title_room);
    let end = ui_text(frame, app, x, header, &title, p.text, card);
    let (count, count_color) = summary(app);
    let room = (parts.stop.x - 12.0 - end - 10.0).max(0.0);
    let count = ellipsize(frame, &count, app.fonts.ui_small, room);
    ui_text_small(frame, app, end + 10.0, header, &count, count_color, card);
    draw_stop(app, frame, parts.stop, Hover::SearchDialog, card);
    draw_scopes(app, frame, &parts);
    draw_export_buttons(
        app,
        frame,
        (parts.copy_all, parts.open_in_editor),
        Hover::SearchDialog,
        card,
    );
    let dock = parts.dock;
    draw_button(frame, p, dock, card, hovered(app, DialogPart::Dock), false);
    icons::panel(
        frame,
        center(dock),
        app.result_tab_right(None),
        p.text_muted,
        dock,
    );
    let close = parts.close;
    draw_button(
        frame,
        p,
        close,
        card,
        hovered(app, DialogPart::Close),
        false,
    );
    icons::close(frame, center(close), CLOSE_MARK, p.text_muted, close);

    // 查询框：右端是三个开关和「过滤」，过滤打开时下面是文件掩码和「排除」。
    // Vim 的普通模式中按键作用于结果列表：输入框显示为未聚焦。
    let typing = !app.search_dialog_normal();
    let focused = app.focus == Focus::SearchDialog && typing;
    let d = &app.search_dialog;
    let settled = d.due.is_none();
    let error = d.engine.error().is_some() && settled;
    let mask_error = error && d.engine.is_filter_error();
    field_box(
        app,
        frame,
        parts.query_row,
        p.editor_bg,
        focused,
        error && !mask_error,
    );
    let caret = {
        let mut query = std::mem::take(&mut app.search_dialog.query);
        let mut mask = std::mem::take(&mut app.search_dialog.mask);
        let mut exclude = std::mem::take(&mut app.search_dialog.exclude);
        let placeholder = t!("workspace-search-placeholder");
        let mut caret = draw_bar_field(app, frame, parts.query, &mut query, placeholder, focused);
        if parts.mask.h > 0.0 {
            let filters = [
                (
                    parts.mask,
                    parts.mask.right() - 10.0,
                    &mut mask,
                    Focus::SearchMask,
                    t!("workspace-search-include"),
                    t!("workspace-search-include-example"),
                ),
                (
                    parts.exclude,
                    parts.ignored_toggle.x - 2.0,
                    &mut exclude,
                    Focus::SearchExclude,
                    t!("workspace-search-exclude"),
                    t!("workspace-search-exclude-example"),
                ),
            ];
            for (row, right, field, focus, title, example) in filters {
                let focused = app.focus == focus && typing;
                let error = mask_error && !field.text().is_empty();
                field_box(app, frame, row, p.editor_bg, focused, error);
                let end = ui_text_small(frame, app, row.x + 10.0, row, title, p.text_muted, row);
                let area = Rect::new(end + 8.0, row.y, (right - end - 8.0).max(0.0), row.h);
                let c = draw_bar_field(app, frame, area, field, example, focused);
                caret = caret.or(c);
            }
        }
        app.search_dialog.query = query;
        app.search_dialog.mask = mask;
        app.search_dialog.exclude = exclude;
        caret
    };
    if caret.is_some() {
        app.ime.cursor = caret;
    }
    let preview = {
        let app = &*app;
        let d = &app.search_dialog;
        let on = [d.case_sensitive, d.whole_word, d.regex];
        let toggles =
            [0, 1, 2].map(|i| (parts.options[i], on[i], hovered(app, DialogPart::Option(i))));
        draw_search_options(app, frame, toggles, card);
        let filter = parts.mask_toggle;
        draw_button(
            frame,
            p,
            filter,
            card,
            hovered(app, DialogPart::MaskToggle),
            d.mask_on,
        );
        let filled = !d.mask.text().is_empty() || !d.exclude.text().is_empty();
        let active = d.mask_on && (filled || d.include_ignored);
        let color = if active { p.accent } else { p.text_muted };
        icons::filter(frame, center(filter), color, card);
        if parts.mask.h > 0.0 {
            let button = parts.ignored_toggle;
            let on = d.include_ignored;
            draw_button(
                frame,
                p,
                button,
                card,
                hovered(app, DialogPart::Ignored),
                on,
            );
            let color = if on { p.accent } else { p.text_muted };
            icons::ignored_files(frame, center(button), color, card);
        }

        // 各处匹配：与跳转到定义的列表相同；没有结果时在列表和预览的位置居中显示提示。
        let top = parts.list.bar.y;
        frame.rect_clipped(line(top), 0.0, p.separator, card);
        let Some(places) = d.places.as_ref().filter(|_| !d.hits.is_empty()) else {
            let body = Rect::new(card.x, top, card.w, parts.preview.bottom() - top);
            return draw_empty(app, frame, body, true);
        };
        let fade = if d.stale { STALE_ALPHA } else { 1.0 };
        frame.with_opacity(fade, |frame| {
            let hover = match app.pointer.hover {
                Hover::SearchDialog(DialogPart::Row(i)) => Some(i),
                _ => None,
            };
            let view = PlacesView::of(places, &d.hits, d.selected, hover, d.scroll);
            let list = parts.list.list;
            frame.within(list, |frame| draw_rows(app, frame, &parts.list, &view));

            // 预览：标题行与列表的行对齐，是文件图标、文件名和所在目录；下面是选中处周围的代码。
            let head = parts.preview_head;
            frame.rect_clipped(line(head.y), 0.0, p.separator, card);
            let place = places.items.get(d.selected)?;
            let (dir, name) = match place.relative.rsplit_once('/') {
                Some((dir, name)) => (dir, name),
                None => ("", place.relative.as_str()),
            };
            let icon = (
                head.x + PICKER_ICON_X,
                icon_center_y(app, head, app.fonts.ui),
            );
            draw_file_icon(frame, app, icon, name, card);
            let x = head.x + PICKER_TEXT_X;
            let name_room = (head.right() - PICKER_ICON_X - x).max(0.0);
            let name = truncate_end(frame, name, app.fonts.ui, name_room);
            let end = ui_text(frame, app, x, head, &name, p.text, card);
            let room = (head.right() - PICKER_ICON_X - end - 8.0).max(0.0);
            let dir = ellipsize(frame, dir, app.fonts.ui_small, room);
            ui_text_small(frame, app, end + 8.0, head, &dir, p.text_dim, card);
            let lines = d.preview.lines()?;
            frame.within(parts.preview, |frame| {
                let len = d.lens.get(d.selected).copied();
                Some(draw_context(
                    app,
                    frame,
                    parts.preview,
                    lines,
                    (place, len),
                    d.preview.x,
                ))
            })
        })
    };
    draw_results_scrollbar(app, frame, parts.list.list);
    if let Some(preview) = preview {
        frame.within(parts.preview, |frame| draw_preview_bar(app, frame, preview));
    }
}

/// 在标题行绘制范围的分段控件，样式与设置中的分段控件相同。
fn draw_scopes(app: &App, frame: &mut Frame<'_>, parts: &DialogParts) {
    let p = &*app.palette;
    let (card, d) = (parts.card, &app.search_dialog);
    let selected = d.scope.index();
    let slot = Some(parts.scopes[selected]);
    controls::segment_track(frame, p, parts.track, p.editor_bg, slot, card);
    let labels = crate::app::workspace::search_dialog::search_scope_labels();
    for (i, (rect, label)) in parts.scopes.iter().zip(labels).enumerate() {
        let enabled = match i {
            0 => app.editor.workspace.is_some(),
            1 => d.dir.is_some(),
            2 => d.file_doc.is_some(),
            _ => true,
        };
        let hover = enabled && app.pointer.hover == Hover::SearchDialog(DialogPart::Scope(i));
        if hover && i != selected {
            frame.rect_clipped(*rect, RADIUS_ROW, p.hover, card);
        }
        let color = match (enabled, i == selected || hover) {
            (false, _) => p.text_dim,
            (true, true) => p.text,
            (true, false) => p.text_muted,
        };
        let text = ellipsize(frame, label, app.fonts.ui_small, (rect.w - 4.0).max(0.0));
        let w = frame.measure(Font::ui(app.fonts.ui_small), &text);
        let at = (rect.x + (rect.w - w) / 2.0).round();
        ui_text_small(frame, app, at, *rect, &text, color, *rect);
    }
}

/// 「在辅助栏中显示」按钮的名称：结果标签放进下方还是右侧的辅助栏。
pub(in crate::view) fn dock_name(app: &App) -> &'static str {
    if app.result_tab_right(None) {
        t!("workspace-search-dock-right")
    } else {
        t!("workspace-search-dock-bottom")
    }
}

/// 「在辅助栏中显示」按钮的提示：名称和快捷键 `⌘↩`（Windows、Linux 上为 `Ctrl+↩`）。
fn dock_tip(app: &App) -> String {
    use winc_keymap::{KeyCode, Mods, Os, Stroke};
    let mods = if cfg!(target_os = "macos") {
        Mods::META
    } else {
        Mods::CTRL
    };
    let key = Stroke {
        key: KeyCode::Enter,
        mods,
    }
    .label(Os::CURRENT);
    let name = dock_name(app);
    format!("{name}{}{key}", winc_layout::TIP_KEY)
}

/// 返回对话框和底部面板「搜索」标签中悬停处的提示：按钮的名称和快捷键，「目录」是
/// 目录的相对路径。
pub(in crate::view) fn tooltip(app: &App, frame: &mut Frame<'_>) -> Option<(Rect, String)> {
    use winc_keymap::{KeyCode, Mods, Os, Stroke};
    use winc_layout::{SearchButton, TIP_KEY};
    let part = match app.pointer.hover {
        Hover::SearchDock(DialogPart::Option(i)) => {
            let button = [SearchButton::Case, SearchButton::Word, SearchButton::Regex][i];
            return Some((app.docked_parts()?.options[i], button.label()));
        }
        Hover::SearchDock(DialogPart::Stop) => {
            return Some((
                app.docked_parts()?.stop,
                t!("workspace-search-tool-stop").to_owned(),
            ));
        }
        Hover::SearchDock(DialogPart::CopyAll) => {
            return Some((
                app.docked_parts()?.copy_all,
                t!("workspace-search-tool-copy-all").to_owned(),
            ));
        }
        Hover::SearchDock(DialogPart::OpenInEditor) => {
            return Some((
                app.docked_parts()?.open_in_editor,
                t!("workspace-search-tool-open-in-editor").to_owned(),
            ));
        }
        Hover::SearchDialog(part) => part,
        _ => return None,
    };
    let parts = dialog_parts(app, frame);
    let d = &app.search_dialog;
    let stroke = |key, mods| Stroke { key, mods }.label(Os::CURRENT);
    match part {
        DialogPart::Option(i) => {
            let button = [SearchButton::Case, SearchButton::Word, SearchButton::Regex][i];
            Some((parts.options[i], button.label()))
        }
        DialogPart::MaskToggle => {
            let label = if d.mask_on {
                t!("workspace-search-hide-filters")
            } else {
                t!("workspace-search-filter-files")
            };
            Some((parts.mask_toggle, label.to_owned()))
        }
        DialogPart::Ignored => Some((
            parts.ignored_toggle,
            t!("workspace-search-include-ignored").to_owned(),
        )),
        DialogPart::Dock => Some((parts.dock, dock_tip(app))),
        DialogPart::Stop => Some((parts.stop, t!("workspace-search-tool-stop").to_owned())),
        DialogPart::CopyAll => Some((
            parts.copy_all,
            t!("workspace-search-tool-copy-all").to_owned(),
        )),
        DialogPart::OpenInEditor => Some((
            parts.open_in_editor,
            t!("workspace-search-tool-open-in-editor").to_owned(),
        )),
        DialogPart::Close => {
            let key = stroke(KeyCode::Escape, Mods::NONE);
            Some((parts.close, format!("{}{TIP_KEY}{key}", t!("common-close"))))
        }
        DialogPart::Scope(1) => {
            let dir = d.dir.as_ref()?;
            let root = app.editor.root();
            let relative = root.and_then(|root| dir.strip_prefix(root).ok());
            let shown = relative
                .filter(|r| !r.as_os_str().is_empty())
                .unwrap_or(dir);
            Some((parts.scopes[1], shown.display().to_string()))
        }
        DialogPart::Scope(2) => {
            let id = d.file_doc?;
            let doc = app.editor.document(id)?;
            Some((parts.scopes[2], doc.name().into_owned()))
        }
        _ => None,
    }
}

/// 绘制底部面板的「搜索」标签：顶部一行是查询和结果统计，左边是各处匹配，右边是选中处的上下文。
pub(in crate::view) fn draw_dock(app: &mut App, frame: &mut Frame<'_>) {
    let Some(dock) = app.docked_parts() else {
        return;
    };
    app.load_search_preview();
    let card = app.results_card();
    let row = dock.summary;
    match app.search_dialog.places.as_ref() {
        Some(places) if app.search_dialog.pinned.is_some() => {
            draw_pinned_title(app, frame, &dock, places);
        }
        _ => draw_dock_query(app, frame, &dock),
    }
    let preview = {
        let app = &*app;
        let p = &*app.palette;
        let d = &app.search_dialog;
        let line = Rect::new(card.x, row.bottom(), card.w, 1.0);
        frame.rect_clipped(line, 0.0, p.separator, card);

        // 没有结果时在列表和预览的位置居中显示提示。
        let top = dock.summary.bottom();
        let Some(places) = d.places.as_ref().filter(|_| !d.hits.is_empty()) else {
            let body = Rect::new(card.x, top, card.w, card.bottom() - top);
            return draw_empty(app, frame, body, false);
        };
        let fade = if d.stale { STALE_ALPHA } else { 1.0 };
        frame.with_opacity(fade, |frame| {
            let hover = match app.pointer.hover {
                Hover::SearchDock(DialogPart::Row(i)) => Some(i),
                _ => None,
            };
            let view = PlacesView::of(places, &d.hits, d.selected, hover, d.scroll);
            let list = dock.list.list;
            frame.within(list, |frame| draw_rows(app, frame, &dock.list, &view));
            let divider = Rect::new(dock.preview.x, dock.preview.y, 1.0, dock.preview.h);
            frame.rect_clipped(divider, 0.0, p.separator, card);
            let place = places.items.get(d.selected)?;
            let lines = d.preview.lines()?;
            // 第一行与列表的第一行在同一高度上居中。
            let lead =
                crate::app::PICKER_PAD + (crate::app::PICKER_ROW - app.fonts.line_height) / 2.0;
            let area = Rect::new(
                dock.preview.x + 1.0,
                dock.preview.y + lead - PREVIEW_PAD,
                dock.preview.w - 1.0,
                (dock.preview.h - lead).max(0.0),
            );
            frame.within(dock.preview, |frame| {
                let len = d.lens.get(d.selected).copied();
                Some(draw_context(
                    app,
                    frame,
                    area,
                    lines,
                    (place, len),
                    d.preview.x,
                ))
            })
        })
    };
    // 对话框打开时结果列在对话框中，滚动条也画在那里。
    if !app.search_dialog.open {
        draw_results_scrollbar(app, frame, dock.list.list);
    }
    if let Some(preview) = preview {
        frame.within(dock.preview, |frame| draw_preview_bar(app, frame, preview));
    }
}

/// 绘制底部面板「搜索」标签的顶部一行，与快速打开的输入行相同：放大镜、查询，右端是结果统计和
/// 搜索选项。
fn draw_dock_query(app: &mut App, frame: &mut Frame<'_>, dock: &DockParts) {
    let card = app.results_card();
    let row = dock.summary;
    let glass = (
        row.x + PICKER_ICON_X + icons::FILE_WIDTH / 2.0,
        row.y + row.h / 2.0,
    );
    icons::magnifier(frame, glass, app.palette.text_dim, card);
    let (summary, color) = summary(app);
    let summary_room = (dock.query.w - 48.0).max(0.0);
    let summary = ellipsize(frame, &summary, app.fonts.ui_small, summary_room);
    let summary_w = frame.measure(Font::ui(app.fonts.ui_small), &summary);
    let room = (dock.query.w - summary_w - 16.0).max(0.0);
    let area = Rect::new(dock.query.x, row.y, room, row.h);
    let focused = app.docked_query_focused();
    let mut query = std::mem::take(&mut app.search_dialog.query);
    let placeholder = t!("workspace-search-placeholder");
    let caret = draw_bar_field(app, frame, area, &mut query, placeholder, focused);
    app.search_dialog.query = query;
    if focused && caret.is_some() {
        app.ime.cursor = caret;
    }
    let d = &app.search_dialog;
    if summary_room > 0.0 && !summary.is_empty() {
        let x = (dock.query.right() - summary_w).max(dock.query.x);
        ui_text_small(frame, app, x, row, &summary, color, card);
    }
    let on = [d.case_sensitive, d.whole_word, d.regex];
    let hovered = |i| app.pointer.hover == Hover::SearchDock(DialogPart::Option(i));
    let toggles = [0, 1, 2].map(|i| (dock.options[i], on[i], hovered(i)));
    draw_search_options(app, frame, toggles, card);
    draw_stop(app, frame, dock.stop, Hover::SearchDock, card);
    frame.rect_clipped(dock.actions_divider, 0.0, app.palette.separator, card);
    draw_dock_actions(app, frame, dock, card);
}

/// 绘制底部面板结果标签右端的「复制全部匹配行」和「在编辑器中打开结果」按钮。
fn draw_dock_actions(app: &App, frame: &mut Frame<'_>, dock: &DockParts, clip: Rect) {
    draw_export_buttons(
        app,
        frame,
        (dock.copy_all, dock.open_in_editor),
        Hover::SearchDock,
        clip,
    );
}

/// 搜索途中绘制「停止搜索」按钮，供浮动对话框与底部结果标签共用。
fn draw_stop(
    app: &App,
    frame: &mut Frame<'_>,
    rect: Rect,
    hover_for: fn(DialogPart) -> Hover,
    clip: Rect,
) {
    if rect.w == 0.0 {
        return;
    }
    let p = &*app.palette;
    let hovered = app.pointer.hover == hover_for(DialogPart::Stop);
    draw_button(frame, p, rect, clip, hovered, false);
    icons::stop(frame, center(rect), p.text_muted, clip);
}

/// 绘制「复制全部匹配行」和「在编辑器中打开结果」两个按钮，供浮动对话框与底部结果标签共用。
fn draw_export_buttons(
    app: &App,
    frame: &mut Frame<'_>,
    (copy_all, open_in_editor): (Rect, Rect),
    hover_for: fn(DialogPart) -> Hover,
    clip: Rect,
) {
    let p = &*app.palette;
    let enabled = app.docked_has_results();
    let hovered = |part| enabled && app.pointer.hover == hover_for(part);
    let color = if enabled { p.text_muted } else { p.text_dim };
    draw_button(
        frame,
        p,
        copy_all,
        clip,
        hovered(DialogPart::CopyAll),
        false,
    );
    icons::copy(frame, center(copy_all), color, clip);
    draw_button(
        frame,
        p,
        open_in_editor,
        clip,
        hovered(DialogPart::OpenInEditor),
        false,
    );
    icons::open_file(frame, center(open_in_editor), color, clip);
}

/// 绘制从位置浮窗放进底部面板的条目的顶部一行：标题与位置浮窗的标题行相同，右端是数量与导出按钮。
fn draw_pinned_title(app: &App, frame: &mut Frame<'_>, dock: &DockParts, places: &Places) {
    let row = dock.summary;
    let card = app.results_card();
    draw_dock_actions(app, frame, dock, card);
    let count = places_count(places);
    let count_w = frame.measure(Font::ui(app.fonts.ui_small), &count);
    let count_x = dock.copy_all.x - 10.0 - count_w;
    ui_text_small(frame, app, count_x, row, &count, app.palette.text_dim, row);
    let clip = Rect::new(row.x, row.y, (count_x - 16.0 - row.x).max(0.0), row.h);
    draw_title(app, frame, row, places, clip);
}

/// 在 `area` 中居中绘制没有结果时的提示：没有查询时是一句说明和几个按键，查过没有匹配时是
/// 「没有匹配」，搜索途中和查询有误时不绘制。列出的书签都已移除时是「此工作区中暂无书签」。
/// `dialog` 为真时按键中有「在底部显示」。
fn draw_empty(app: &App, frame: &mut Frame<'_>, area: Rect, dialog: bool) {
    use winc_keymap::{KeyCode, Mods, Os, Stroke};
    let p = &*app.palette;
    let d = &app.search_dialog;
    let searching = d.engine.is_running() || d.due.is_some();
    // 查询有误时标题行已经显示错误，这里不再说「没有匹配」。
    let failed = d.engine.error().is_some();
    let message = if d.pinned.is_some() {
        t!("editor-bookmark-none-workspace")
    } else if d.query.text().is_empty() {
        t!("workspace-search-empty")
    } else if !searching && !failed && d.engine.remote_failed() {
        t!("workspace-search-remote-failed")
    } else if !searching && !failed && d.engine.is_truncated() {
        t!("workspace-search-stopped")
    } else if !searching && !failed {
        t!("editor-places-no-match")
    } else {
        return;
    };
    let hints = d.pinned.is_none() && d.query.text().is_empty();
    let line_h = 24.0;
    let block_h = if hints { line_h * 2.0 + 8.0 } else { line_h };
    let top = (area.y + (area.h - block_h) / 2.0).round();
    let row = Rect::new(area.x, top, area.w, line_h);
    let w = frame.measure(Font::ui(app.fonts.ui), message);
    ui_text(
        frame,
        app,
        (area.x + (area.w - w) / 2.0).round(),
        row,
        message,
        p.text_dim,
        area,
    );
    if !hints {
        return;
    }

    // 第二行：按键和它的作用，键帽与开始页上的相同。
    let primary = if cfg!(target_os = "macos") {
        Mods::META
    } else {
        Mods::CTRL
    };
    let key = |key, mods| Stroke { key, mods }.label(Os::CURRENT);
    let up_down = format!(
        "{}{}",
        key(KeyCode::Up, Mods::NONE),
        key(KeyCode::Down, Mods::NONE)
    );
    let mut items = vec![
        (up_down, t!("workspace-search-hint-select")),
        (
            key(KeyCode::Enter, Mods::NONE),
            t!("workspace-search-hint-open"),
        ),
    ];
    if dialog {
        items.push((key(KeyCode::Enter, primary), dock_name(app)));
    }
    let size = app.fonts.ui_small;
    let widths: Vec<(f32, f32)> = (items.iter())
        .map(|(k, label)| {
            (
                frame.measure(Font::ui(size), k) + 12.0,
                frame.measure(Font::ui(size), label),
            )
        })
        .collect();
    let total =
        widths.iter().map(|(k, l)| k + 6.0 + l).sum::<f32>() + 20.0 * (items.len() - 1) as f32;
    let row = Rect::new(area.x, row.bottom() + 8.0, area.w, line_h);
    let mut x = (area.x + (area.w - total) / 2.0).round();
    for ((k, label), (key_w, label_w)) in items.iter().zip(widths) {
        let chip = Rect::new(x, (row.y + (row.h - 20.0) / 2.0).round(), key_w, 20.0);
        frame.rect_clipped(chip, RADIUS_ROW, p.selected_inactive, area);
        ui_text_small(frame, app, chip.x + 6.0, chip, k, p.text_muted, area);
        x = chip.right() + 6.0;
        ui_text_small(frame, app, x, row, label, p.text_dim, area);
        x += label_w + 20.0;
    }
}

/// 返回底栏的结果统计和颜色：「3 个文件中有 12 个结果」，或搜索中、出错的状态。
fn summary(app: &App) -> (String, Color) {
    let p = &*app.palette;
    let d = &app.search_dialog;
    let engine = &d.engine;
    let pending = d.due.is_some();
    if let Some(error) = engine.error().filter(|_| !pending) {
        return (error.to_owned(), p.error);
    }
    if d.query.text().is_empty() {
        return (String::new(), p.text_dim);
    }
    let searching = engine.is_running() || pending;
    if searching && engine.total() == 0 {
        let text = match engine.scanned() {
            0 => t!("workspace-search-searching").to_owned(),
            files => t!("workspace-search-searching-scanned", files = files),
        };
        return (text, p.text_dim);
    }
    let more = if engine.is_truncated() || engine.gave_up() || engine.remote_failed() {
        "+"
    } else {
        ""
    };
    let (files, total) = (engine.results.len(), engine.total());
    let text = if searching {
        t!(
            "workspace-search-summary-searching",
            files = files,
            total = total,
            more = more
        )
    } else {
        t!(
            "workspace-search-summary",
            files = files,
            total = total,
            more = more
        )
    };
    (text, p.text_muted)
}

/// 在预览区 `area` 中绘制选中处周围的几行：左侧是行号，选中的一行铺底色、匹配铺琥珀色底；
/// 返回代码区域的几何，横向滚动和滑块用（见 [`SearchPreview`]）。
///
/// `len` 是匹配的字符数。各行共用横向滚动量 `scroll`，为 `None` 时使选中行的匹配可见。
pub(in crate::view) fn draw_context(
    app: &App,
    frame: &mut Frame<'_>,
    area: Rect,
    preview: PreviewLines<'_>,
    (place, len): (&Place, Option<usize>),
    scroll: Option<f32>,
) -> SearchPreview {
    let PreviewLines {
        at,
        first,
        lines,
        tokens,
    } = preview;
    let p = &*app.palette;
    let line_h = app.fonts.line_height;
    let top = area.y + PREVIEW_PAD;
    // 取来的行可能多于这里放得下的行数：从中取一段，让选中的一行在完整露出的几行里居中；同
    // 编辑区一样，最后一行放不下时露出一部分（由调用方裁掉），底下不留成段的空白。
    let room = (area.h - 2.0 * PREVIEW_PAD) / line_h;
    let (whole, fit) = (
        room.floor().max(1.0) as usize,
        room.ceil().max(1.0) as usize,
    );
    let skip = (at.saturating_sub(first))
        .saturating_sub(whole / 2)
        .min(lines.len().saturating_sub(whole));
    let lines = &lines[..lines.len().min(skip + fit)];
    let (first, lines) = (first + skip, &lines[skip..]);
    let (size, cell) = (app.fonts.code, app.metrics.cell);
    let digits = (first + lines.len()).max(1).to_string().len();
    // 行号等宽、靠右；代码与列表中的文件名对齐，行号太宽时右移。
    let code_x = (area.x + PICKER_TEXT_X).max(area.x + 24.0 + digits as f32 * cell);
    let gutter = code_x - 12.0;
    let code = Rect::new(
        code_x,
        area.y,
        (area.right() - 12.0 - code_x).max(0.0),
        area.h,
    );
    // 最长的一行刚好露出时的滚动量；行尾多留一格。各行的 Tab 按 4 格计，同绘制。
    let cells = |text: &str| {
        app.metrics.text_x(0.0).x(winc_core::text::text_units(
            text.replace('\t', "    ").chars(),
            0,
            winc_core::text::CellRule::plain(4).with_advance(app.metrics.advance),
        ))
    };
    let widest = lines.iter().map(|text| cells(text)).fold(0.0, f32::max);
    let max = (widest + cell - code.w).max(0.0);
    // 没有滚过时露出选中行的匹配：匹配的末尾超出时，让它停在右边缘之内四格处。
    let shown = (at.checked_sub(first)).and_then(|k| lines.get(k));
    let mark = shown.and_then(|text| line_marks(text, place, len).into_iter().next());
    let auto = match (shown, mark) {
        (Some(text), Some(mark)) => {
            let end: String = text.replace('\t', "    ").chars().take(mark.end).collect();
            (cells(&end) + 4.0 * cell - code.w).max(0.0)
        }
        _ => 0.0,
    };
    let scroll = scroll.unwrap_or(auto).clamp(0.0, max);
    let (ascent, descent) = (app.metrics.mono.ascent, app.metrics.mono.descent);
    for (k, text) in lines.iter().enumerate() {
        let n = first + k;
        let row = Rect::new(area.x, top + k as f32 * line_h, area.w, line_h);
        let current = n == at;
        if current {
            frame.rect_clipped(row.inset(6.0, 0.0), RADIUS_ROW, p.selected_inactive, area);
        }
        let number = (n + 1).to_string();
        let x = gutter - number.len() as f32 * cell;
        let baseline = (row.y + (row.h - (ascent + descent)) / 2.0 + ascent).round();
        let color = if current { p.text_muted } else { p.text_dim };
        frame.text(Font::mono(size), (x, baseline), &number, color, area);
        let marks = if current {
            line_marks(text, place, len)
        } else {
            Vec::new()
        };
        let line = Place {
            path: place.path.clone(),
            relative: place.relative.clone(),
            line: n,
            col: None,
            protocol_range: None,
            preview: text.replace('\t', "    "),
            marks,
        };
        let row_code = Rect::new(code.x, row.y, code.w, row.h);
        let mut tabs = text
            .chars()
            .enumerate()
            .filter_map(|(col, ch)| (ch == '\t').then_some(col))
            .peekable();
        let mut extra = 0;
        let mut shown = |col| {
            while tabs.next_if(|&tab| tab < col).is_some() {
                extra += 3;
            }
            col + extra
        };
        let spans: Vec<_> = tokens[skip + k]
            .iter()
            .map(|token| Token {
                start: shown(token.start),
                end: shown(token.end),
                kind: token.kind,
            })
            .collect();
        frame.within(area, |frame| {
            draw_code_from(app, frame, &line, (row_code, Some(scroll)), 1.0, &spans)
        });
    }
    SearchPreview {
        area: code,
        scroll,
        max,
    }
}

/// 在预览区的底边绘制代码的横向滑块：样式与其他滚动条相同，平时隐藏，滚动时显示。
fn draw_preview_bar(app: &mut App, frame: &mut Frame<'_>, preview: SearchPreview) {
    let track = preview.area;
    let thumb = winc_layout::hscrollbar_thumb(track, preview.scroll, track.w + preview.max);
    let owner = app.search_dialog.selected as u64;
    let look = app.scrollbar_look(
        ScrollArea::SearchPreview,
        owner,
        preview.scroll,
        thumb.map(|_| track),
    );
    if let Some(thumb) = thumb {
        crate::view::draw_thumb(frame, &app.palette, thumb, look);
    }
    app.hits.search_preview = Some(preview);
}

/// 选中处的匹配在预览的一行 `text`（整行原文）里的范围（字符偏移，制表符按换成的四个空格算）。
///
/// 知道匹配在整行里的列（`place.col`）和长度时按它算：列表里的文字去掉了行首空白、过长时截去
/// 了两端，其中的范围不能直接用。不知道时按列表里的范围加上缩进。
fn line_marks(text: &str, place: &Place, len: Option<usize>) -> Vec<std::ops::Range<usize>> {
    // 第 `col` 个字符之前的制表符各多占三格。
    let shown = |col: usize| col + 3 * text.chars().take(col).filter(|&c| c == '\t').count();
    if let (Some(col), Some(len)) = (place.col, len) {
        return std::iter::once(shown(col)..shown(col + len)).collect();
    }
    let indent = text.chars().take_while(|c| c.is_whitespace()).count();
    let shift = |r: &std::ops::Range<usize>| r.start + indent..r.end + indent;
    place.marks.iter().map(shift).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归：长行在列表里截去了开头（「…」之后才是匹配），预览按整行里的列标出匹配，不按列表
    /// 里截过的位置；匹配之前的制表符各多占三格。
    #[test]
    fn the_preview_marks_the_match_in_the_whole_line() {
        let text = "\t<!-- What does this change, and why? Link the issue, for example \"Fixes #123\". -->";
        let col = text.find("123").unwrap();
        let place = Place {
            path: "a.md".into(),
            relative: "a.md".into(),
            line: 5,
            col: Some(col),
            protocol_range: None,
            preview: "…ue, for example \"Fixes #123\". -->".into(),
            marks: std::iter::once(25..28).collect(),
        };
        let marks = line_marks(text, &place, Some(3));
        let shown = text.replace('\t', "    ");
        let found: String = shown.chars().skip(marks[0].start).take(3).collect();
        assert_eq!(found, "123");
    }
}
