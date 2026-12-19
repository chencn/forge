//! 名字旁边的提示气泡：一张小卡片，带一个指向名字的小三角。诊断的说明不用气泡，而是与悬停
//! 说明相同的卡片，见 `card`。
//!
//! 气泡在名字所在行的上方，上方放不下时在下方；出现时向名字那一侧滑出并淡入，消失时原地淡出，
//! 与位置浮窗的过渡一致。

mod card;

use cpui_render::Font;

use super::*;
use crate::app::lsp::tip::TipCard;
use crate::view::popover::EDGE;
use crate::view::tooltip::finish_tip;
use card::draw_diagnostic_card;

/// 单行气泡的高度（逻辑像素）。
const HEIGHT: f32 = 34.0;
/// 多行气泡中每行文字的高度（逻辑像素）。
const LINE_HEIGHT: f32 = 20.0;
/// 文字左右的留白（逻辑像素）。
const PAD: f32 = 14.0;
/// 小三角的高度（逻辑像素），底边宽为它的两倍。
const POINTER: f32 = 6.0;
/// 小三角尖端与名字所在行之间的距离（逻辑像素）。
const GAP: f32 = 2.0;
/// 出现时滑动的距离（逻辑像素）。
const SLIDE: f32 = 3.0;

/// 将提示文字按换行切分并按宽度 `room`（逻辑像素）折行，保留每一行的原有换行位置。
pub(in crate::view) fn hint_lines(
    text: &str,
    room: f32,
    mut measure: impl FnMut(&str) -> f32,
) -> Vec<&str> {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    let mut lines = Vec::new();
    for part in trimmed.split('\n') {
        let part = part.trim_end_matches('\r');
        lines.extend(crate::layout::wrap_text(part, room, &mut measure));
    }
    if lines.is_empty() {
        lines.push("");
    }
    lines
}

/// 绘制名字旁的提示气泡；没有气泡或它挂的文档不是当前文档时不绘制。诊断的气泡是诊断卡片。
pub(in crate::view) fn draw_name_hint(app: &mut App, frame: &mut Frame<'_>) {
    let Some(hint) = &app.jumps.name_hint else {
        return;
    };
    if app.editor.active().map(|d| d.id) != Some(hint.doc) {
        return;
    }
    // 出现：不透明度二次缓出，位置三次缓出；消失：原地淡出，二次缓入。
    let motion = match (hint.fade_in, hint.fade_out) {
        (_, Some(out)) => {
            let t = out.linear();
            (1.0 - t * t, 0.0)
        }
        (Some(fade_in), None) => {
            let t = fade_in.linear();
            (1.0 - (1.0 - t).powi(2), (1.0 - t).powi(3))
        }
        (None, None) => (1.0, 0.0),
    };
    match &hint.card {
        Some(card) => {
            let fix = app.lsp_quick_fix_ready(card);
            let shown = (TipCard::Hint, motion.0);
            let hit = draw_diagnostic_card(app, frame, (card, None, fix), shown, None);
            app.hits.lsp_diagnostic_card = hit.map(|(card, _)| card);
            if let Some((_, tip)) = hit {
                finish_tip(app, frame, tip, ScrollArea::LspHint);
            }
        }
        None => {
            let _placed = draw_hint_card(app, frame, (hint.anchor, hint.text.as_str()), motion);
            #[cfg(test)]
            {
                app.hits.name_hint = _placed;
            }
        }
    }
}

/// 绘制指针所指第 `index` 个诊断的卡片，指针所指名字的说明合并在诊断之后；记录卡片的位置。
pub(in crate::view) fn draw_pointer_card(app: &mut App, frame: &mut Frame<'_>, index: usize) {
    let diff_anchor = (app.editor.active().is_some_and(|d| d.diff.is_some())
        || app.combined_active())
    .then(|| app.hits.lsp_diagnostics.get(index).map(|hit| hit.rect))
    .flatten();
    let drawn = app.lsp_pointer_card(index).and_then(|card| {
        let fix = app.lsp_quick_fix_ready(&card);
        let hover = app.lsp_pointer_hover();
        let shown = (TipCard::Diagnostic, app.tooltip_opacity());
        draw_diagnostic_card(app, frame, (&card, hover, fix), shown, diff_anchor)
    });
    let hit = drawn.map(|(card, _)| card);
    app.hits.lsp_card = hit.map(|hit| hit.zone);
    app.hits.lsp_diagnostic_card = hit;
    app.lsp_note_pointer_card(hit.map(|hit| hit.zone));
    if let Some((_, tip)) = drawn {
        finish_tip(app, frame, tip, ScrollArea::LspTip);
    }
}

/// 气泡在编辑区中的位置：所挂字符的横坐标、所在行的上沿、编辑区和卡片的最大宽度（逻辑像素）。
struct Bubble {
    /// 所挂字符的横坐标。
    name_x: f32,
    /// 所挂字符所在行的上沿。
    top: f32,
    /// 编辑区。
    editor: Rect,
    /// 卡片的最大宽度。
    max_w: f32,
}

/// 放好的气泡：卡片和小三角（逻辑像素）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Placed {
    /// 卡片的矩形，不含细边框。
    card: Rect,
    /// 小三角尖端的横坐标，取整到逻辑像素。
    tip_x: f32,
    /// 卡片是否在名字所在行的上方。
    above: bool,
}

impl Placed {
    /// 小三角尖端（细边框的外沿）的位置：离卡片边缘 [`POINTER`]。
    fn tip(&self) -> (f32, f32) {
        match self.above {
            true => (self.tip_x, self.card.bottom() + POINTER),
            false => (self.tip_x, self.card.y - POINTER),
        }
    }
}

impl Bubble {
    /// 返回挂在当前文档字符偏移 `anchor` 处的气泡；该位置不在屏幕上（包括编辑区被铺满的终端
    /// 面板遮住）时返回 `None`。`min_w` 为卡片至少需要的宽度。
    fn at(app: &App, anchor: usize, min_w: f32) -> Option<Self> {
        if app.overlay_area() != app.layout.editor {
            return None;
        }
        let editor = app.layout.editor;
        let line_h = app.fonts.line_height;
        let (name_x, top) = app
            .anchor_point(anchor)
            .filter(|&(_, y)| y >= editor.y && y + line_h <= editor.bottom())?;
        let max_w = TOOLTIP_MAX_WIDTH.min((editor.w - SCROLLBAR_HIT - 16.0).max(min_w));
        Some(Self {
            name_x,
            top,
            editor,
            max_w,
        })
    }

    /// 放置宽 `w`、高 `h` 的卡片。
    ///
    /// 卡片在名字所在行的上方，上方放不下时在下方，小三角的尖端离该行 [`GAP`]；`away` 是出现时
    /// 尚未滑过的比例（0 到 1）。
    fn place(&self, app: &App, (w, h): (f32, f32), away: f32) -> Placed {
        let (editor, line_h) = (self.editor, app.fonts.line_height);
        let right = editor.right() - SCROLLBAR_HIT - 8.0;
        let x = (self.name_x - 20.0)
            .min(right - w)
            .max(editor.x + 8.0)
            .round();
        let above = self.top - GAP - POINTER - h >= editor.y + 4.0;
        let y = if above {
            self.top - GAP - POINTER - h
        } else {
            self.top + line_h + GAP + POINTER
        };
        let toward_name = if above { 1.0 } else { -1.0 };
        let card = Rect::new(x, (y + toward_name * SLIDE * away).round(), w, h);
        let tip_x = (self.name_x + 6.0)
            .clamp(card.x + 16.0, (card.right() - 16.0).max(card.x + 16.0))
            .round();
        Placed { card, tip_x, above }
    }
}

/// 在当前文档的字符偏移 `anchor` 处绘制一张提示气泡，返回卡片的位置和小三角尖端的位置。
///
/// 气泡在该位置所在行的上方，上方放不下时在下方，不遮挡这一行。`motion` 是不透明度和出现时
/// 尚未滑过的比例（0 到 1）。位置不在屏幕上时不绘制。
pub(in crate::view) fn draw_hint_card(
    app: &App,
    frame: &mut Frame<'_>,
    (anchor, text): (usize, &str),
    (opacity, away): (f32, f32),
) -> Option<(Rect, (f32, f32))> {
    let bubble = Bubble::at(app, anchor, 2.0 * PAD + 1.0)?;
    let p = &*app.palette;
    let font = Font::ui(app.fonts.ui);
    let room = (bubble.max_w - 2.0 * PAD).max(1.0);
    let mut lines = hint_lines(text, room, |piece| frame.measure(font, piece));
    let pad_y = (HEIGHT - LINE_HEIGHT) / 2.0;
    let max_lines = (((bubble.editor.h / 2.0) - 2.0 * pad_y) / LINE_HEIGHT)
        .floor()
        .max(1.0) as usize;
    lines.truncate(max_lines);
    let text_w = lines
        .iter()
        .map(|line| frame.measure(font, line))
        .fold(0.0, f32::max);
    let w = (text_w + 2.0 * PAD).min(bubble.max_w);
    let h = HEIGHT + LINE_HEIGHT * lines.len().saturating_sub(1) as f32;
    let placed = bubble.place(app, (w, h), away);
    let card = placed.card;

    frame.with_opacity(opacity, |frame| {
        draw_bubble(frame, p, placed);
        for (i, line) in lines.iter().enumerate() {
            let row = Rect::new(
                card.x,
                card.y + pad_y + LINE_HEIGHT * i as f32,
                card.w,
                LINE_HEIGHT,
            );
            ui_text(frame, app, card.x + PAD, row, line, p.text, card);
        }
    });
    Some((card, placed.tip()))
}

/// 绘制气泡：卡片的阴影、细边框和底色，以及与卡片连成一体、高 [`POINTER`] 的小三角。
///
/// 小三角的细边框与卡片的细边框同宽、同样叠在卡片底色上，在两者相接处连续；三角的底边遮住
/// 卡片在那一段的边框。阴影只画卡片：渲染器的阴影只接受圆角矩形，且多层阴影按透明度叠加，
/// 无法得到两者合起来的轮廓的阴影；三角不另画阴影，不在卡片的阴影上叠出一块深色。
fn draw_bubble(frame: &mut Frame<'_>, p: &Palette, placed: Placed) {
    let card = placed.card;
    let (tip_x, tip_y) = placed.tip();
    draw_card_frame(frame, p, card, RADIUS_POPUP);
    // 卡片边缘指向尖端的方向；`height` 为尖端（细边框的外沿）到卡片边缘的距离。
    let (edge, dir) = match placed.above {
        true => (card.bottom(), 1.0),
        false => (card.y, -1.0),
    };
    let height = POINTER;
    // 两侧的细边框垂直于斜边宽 `EDGE`，水平方向宽 `shift`；外轮廓的尖端离卡片边缘 `height`。
    let slope = (POINTER + EDGE * (1.0 + (POINTER / height).powi(2)).sqrt()) / height;
    let shift = EDGE * (1.0 + slope * slope).sqrt();
    let half = (height - EDGE) * slope;
    let base = edge + dir * EDGE;
    let outline = [(tip_x, tip_y), (tip_x + half, base), (tip_x - half, base)];
    frame.polygon(&outline, p.popup_bg, frame.bounds());
    frame.polygon(&outline, p.popup_border, frame.bounds());
    frame.rounded(card, RADIUS_POPUP, p.popup_bg);
    let tip = tip_y - dir * shift / slope;
    let half = height * slope - shift;
    let inside = edge - dir * EDGE;
    let fill = [
        (tip_x, tip),
        (tip_x + half, edge),
        (tip_x + half, inside),
        (tip_x - half, inside),
        (tip_x - half, edge),
    ];
    frame.polygon(&fill, p.popup_bg, frame.bounds());
}
