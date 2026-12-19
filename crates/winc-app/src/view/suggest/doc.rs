//! 补全列表旁的候选说明卡片，沿用悬停说明的排版、着色和排版缓存。

use super::*;
use crate::app::lsp::tip::{TipCard, TipHit, TipSection, TipSource};
use crate::view::tooltip::{draw_tip_rows, finish_tip, tip_layout, tip_span};

/// 说明卡片与补全列表之间的间距（逻辑像素，4），与列表离光标所在行的距离相同。
const GAP: f32 = 4.0;

/// 说明卡片的最大宽度（逻辑像素），等于补全列表的最大宽度，两张卡片并排时宽度相当。
const MAX_W: f32 = WIDTH.1;

/// 说明卡片的最小宽度（逻辑像素，200）。
///
/// 一侧的空间小于此值时改放另一侧，两侧都不足时不显示：更窄时说明逐词折行，难以阅读。
const MIN_W: f32 = 200.0;

/// 说明卡片可以占用的位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Slot {
    /// 是否位于列表右侧。
    pub(super) right: bool,
    /// 列表是否位于光标所在行的下方：在下方时卡片与列表顶边对齐、向下延伸，否则与列表底边
    /// 对齐、向上延伸，都不遮挡光标所在的行。
    pub(super) below: bool,
    /// 卡片的最大宽度和最大高度（逻辑像素）。
    pub(super) max: (f32, f32),
}

/// 返回列表 `list` 旁说明卡片的位置，`caret` 为光标所在的字符区域，`area` 为编辑区。
///
/// 优先放在列表右侧；右侧放不下最大宽度、左侧更宽时放在左侧；两侧都窄于 [`MIN_W`] 时返回
/// `None`。
pub(super) fn slot(list: Rect, caret: Rect, area: Rect) -> Option<Slot> {
    let right_room = area.right() - MARGIN - (list.right() + GAP);
    let left_room = list.x - GAP - (area.x + MARGIN);
    let right = if right_room >= MAX_W || (right_room >= MIN_W && right_room >= left_room) {
        true
    } else if left_room >= MIN_W {
        false
    } else {
        return None;
    };
    let below = list.y >= caret.bottom();
    let height = if below {
        area.bottom() - MARGIN - list.y
    } else {
        list.bottom() - (area.y + MARGIN)
    };
    let width = if right { right_room } else { left_room };
    Some(Slot {
        right,
        below,
        max: (width.min(MAX_W), height),
    })
}

/// 返回宽高为 `size`（逻辑像素）的说明卡片放在 `slot` 时的区域。
pub(super) fn place(slot: Slot, list: Rect, (w, h): (f32, f32)) -> Rect {
    let x = if slot.right {
        list.right() + GAP
    } else {
        list.x - GAP - w
    };
    let y = if slot.below {
        list.y
    } else {
        list.bottom() - h
    };
    Rect::new(x.round(), y.round(), w.round(), h)
}

/// 在补全列表 `list` 旁绘制选中候选的说明卡片，记下卡片的位置；没有说明或放不下时不绘制。
pub(super) fn draw_completion_doc(app: &mut App, frame: &mut Frame<'_>, list: Rect, caret: Rect) {
    let hit = card(app, frame, list, caret);
    app.hits.suggest_doc = hit.map(|hit| hit.zone);
    if let Some(hit) = hit {
        finish_tip(app, frame, hit, ScrollArea::LspDoc);
    }
}

/// 绘制说明卡片并返回其命中范围。卡片的内边距与悬停说明相同：文字左右各 10、上下各 4 逻辑
/// 像素；内容高于可用的高度时在卡片内滚动。
fn card(app: &App, frame: &mut Frame<'_>, list: Rect, caret: Rect) -> Option<TipHit> {
    let (lines, cache) = app.lsp_completion_doc()?;
    let slot = slot(list, caret, app.layout.editor)?;
    let (max_w, max_h) = slot.max;
    let layout = tip_layout(app, cache, frame, lines, max_w, (false, false));
    if layout.rows.is_empty() {
        return None;
    }
    let view_h = layout.height.min((max_h - 8.0).max(0.0));
    let size = ((layout.width + 20.0).min(max_w), 8.0 + view_h);
    let card = place(slot, list, size);
    let view = Rect::new(card.x, card.y + 4.0, card.w, view_h);
    let hit = TipHit {
        card: TipCard::Completion,
        stamp: layout.stamp,
        zone: card,
        view,
        content: layout.height,
        sections: [
            Some(TipSection {
                source: TipSource::Completion,
                x: card.x + 10.0,
                y: 0.0,
            }),
            None,
        ],
    };
    let scroll = app
        .lsp_tip_scroll(hit.card, hit.stamp)
        .min(hit.max_scroll());
    let p = &*app.palette;
    draw_card(frame, p, card, RADIUS_POPUP, p.popup_bg);
    let text = (&*layout, None, false);
    let select = tip_span(app, &hit, 0);
    draw_tip_rows(
        app,
        frame,
        text,
        (card.x + 10.0, view.y - scroll),
        (card, select),
    );
    Some(hit)
}
