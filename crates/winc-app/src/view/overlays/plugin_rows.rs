//! 快速打开面板中插件给出的各行：代码插件请用户选择的选项，以及插件来源的候选项。

use super::*;
use crate::app::plugins::pickers::{SourceList, SourceState};

/// 在列表的第一行绘制淡色的说明 `message`，放不下时省略末尾。
fn draw_message(app: &App, frame: &mut Frame<'_>, list: Rect, message: &str) {
    let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
    let x = list.x + PICKER_TEXT_X;
    let message = ellipsize(
        frame,
        message,
        app.fonts.ui,
        (row.right() - 14.0 - x).max(0.0),
    );
    ui_text(frame, app, x, row, &message, app.palette.text_dim, list);
}

/// 绘制一行的文字，其后是淡色的说明。各自附带要标出的字符下标。
fn draw_texts(
    app: &App,
    frame: &mut Frame<'_>,
    (row, clip): (Rect, Rect),
    (label, marked): (&str, &[usize]),
    (detail, detail_marked): (&str, &[usize]),
) {
    let p = &*app.palette;
    let x = row.x + PICKER_TEXT_X;
    let label = ellipsize(
        frame,
        label,
        app.fonts.ui,
        (row.right() - 14.0 - x).max(0.0),
    );
    let x = marked_label(
        frame,
        app,
        app.fonts.ui,
        (x, row),
        &label,
        marked,
        p.text,
        clip,
    );
    let room = (row.right() - 14.0 - x - 12.0).max(0.0);
    if room > 20.0 && !detail.is_empty() {
        let size = app.fonts.ui_small;
        let text = ellipsize(frame, detail, size, room);
        marked_label(
            frame,
            app,
            size,
            (x + 12.0, row),
            &text,
            detail_marked,
            p.text_dim,
            clip,
        );
    }
}

/// 绘制代码插件请用户选择的各项：文字，其后是淡色的说明。
pub(super) fn draw_plugin_pick_rows(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let list = parts.list;
    let Some(pick) = app.overlays.picker.plugin() else {
        return;
    };
    let hits = &app.overlays.picker.hits;
    if hits.is_empty() {
        return draw_message(app, frame, list, t!("plugin-pick-empty"));
    }
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, hits.len()) {
        let Some((label, detail)) = pick.rows.get(hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(list);
        draw_pick_row(app, frame, row, i, clip);
        draw_texts(app, frame, (row, clip), (label, &[]), (detail, &[]));
    }
}

/// 返回输入框右端的文字：来源的标题和列出的项数，还没有列出时为标题和插件名称。最多占输入框
/// 一行 `bar` 的 40%。
pub(super) fn source_hint(
    app: &App,
    frame: &mut Frame<'_>,
    list: &SourceList,
    bar: Rect,
) -> String {
    let title = list.title.as_str();
    let text = match list.state {
        SourceState::Listed => t!(
            "plugin-source-count",
            title = title,
            count = app.overlays.picker.hits.len()
        ),
        _ => t!(
            "plugin-pick-hint",
            title = title,
            name = list.plugin.as_ref()
        ),
    };
    ellipsize(frame, &text, app.fonts.ui_small, bar.w * 0.4).into_owned()
}

/// 绘制插件来源的候选项，标出与输入相符的字符。没有可列的项时写出原因。
pub(super) fn draw_source_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    source: &SourceList,
) {
    let hits = &app.overlays.picker.hits;
    if hits.is_empty() {
        let message = match &source.state {
            SourceState::Loading => t!("plugin-source-loading"),
            SourceState::Stopped(reason) => reason,
            SourceState::Listed if source.items.is_empty() => t!("plugin-source-none"),
            SourceState::Listed => t!("plugin-pick-empty"),
        };
        return draw_message(app, frame, parts.list, message);
    }
    let scroll = drawn_scroll(app.overlays.picker.scroll);
    for i in parts.visible(scroll, hits.len()) {
        let Some(item) = source.items.get(hits[i]) else {
            continue;
        };
        let row = parts.row(i, scroll);
        let clip = row.intersect(parts.list);
        draw_pick_row(app, frame, row, i, clip);
        let (label, detail) = (item.label.as_str(), item.detail.as_str());
        let marked = source.matched(label);
        // 文字中没有命中时，命中在说明中。
        let in_detail = match marked.is_empty() {
            true => source.matched(detail),
            false => Vec::new(),
        };
        draw_texts(
            app,
            frame,
            (row, clip),
            (label, &marked),
            (detail, &in_detail),
        );
    }
}
