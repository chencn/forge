//! Markdown 预览中的拖动绘制：把手、插入位置框、浮动卡片，以及拖动对正文绘制的影响。

use std::f32::consts::PI;
use std::ops::Range;

use cpui_render::{LineCap, StrokeStyle};

use super::*;
use crate::app::preview::markdown::MarkdownPreview;
use crate::app::preview::markdown::drag::{self, Element, GutterHover, InsertSide, ItemSlide};

/// 浮动卡片在内容左右两侧的留白（逻辑像素，取自调参）：略大于纵向留白 [`drag::CARD_PAD_Y`]，
/// 卡片边缘不贴着文字。
const CARD_PAD_X: f32 = 8.0;
/// 浮动卡片的圆角半径（逻辑像素，取自调参）：圆角在对角线方向只向内收进约 0.3 倍半径，
/// 不切入四周留白以内的内容。
const CARD_RADIUS: f32 = 10.0;
/// 浮动卡片底色的不透明度（取自调参）：卡片下的正文隐约可见，显出卡片浮在正文之上。
const CARD_ALPHA: f32 = 0.94;
/// 开始拖动时浮层和把手的不透明度（取自调参）：抬起过程中升到 1，原位置的内容不被突然盖住。
const DRAGGING_OPACITY: f32 = 0.55;
/// 把手圆点的直径和圆点之间的间距（逻辑像素，取自调参）：两列三行的圆点放进 [`drag::HANDLE`]
/// 宽、[`drag::HANDLE_HEIGHT`] 高的方块后四周仍有留白。
const DOT: f32 = 1.8;
const DOT_GAP: f32 = 3.0;
/// 列表项浮层内容在上下各收进的距离（逻辑像素，取自调参）：相邻项的字形顶部不露进卡片。
const ITEM_INSET: f32 = 2.0;
/// 插入位置框的圆角半径（逻辑像素，取自调参）：框没有留白，略小于浮动卡片的圆角。
const SLOT_RADIUS: f32 = 8.0;
/// 浮动卡片边框和插入位置框虚线的线宽（逻辑像素，取自调参）。
const OUTLINE: f32 = 1.25;
/// 插入位置框虚线一个周期内线段和间隔的长度（逻辑像素，取自调参）；实际长度按整圈放下
/// 整数个周期微调，起点与终点处的线段和间隔不变形。
const DASH: f32 = 4.0;
const DASH_GAP: f32 = 3.0;

/// 一帧中拖动对正文绘制的影响：原位置不绘制的块、让位偏移和被拖动的列表项。
pub(super) struct DragPaint {
    /// 由浮动卡片代替、原位置不绘制的块。
    hidden: Option<usize>,
    /// 各顶层块是否按拖动中或松手时的让位偏移移动。
    blocks_shifted: bool,
    /// 列表项的偏移：（列表所在的块，各项的偏移）。
    slide: Option<(usize, ItemSlide)>,
    /// 被拖动的列表项：（所在的块，原文字节范围（相对顶层块），内容坐标中的上下边缘）。
    item: Option<(usize, Range<usize>, f32, f32)>,
}

impl DragPaint {
    /// 第 `block` 块是否由浮动卡片代替，原位置不绘制。
    pub(super) fn hides(&self, block: usize) -> bool {
        self.hidden == Some(block)
    }

    /// 返回第 `block` 块这一帧的让位偏移（逻辑像素）。
    pub(super) fn block_shift(&self, md: &MarkdownPreview, block: usize) -> f32 {
        if !self.blocks_shifted {
            return 0.0;
        }
        match (&md.drag.session, &md.drag.drop_card) {
            (Some(drag), _) => drag.shift.at(block),
            (None, Some(card)) => card.shift.get(block).copied().unwrap_or(0.0),
            (None, None) => 0.0,
        }
    }

    /// 返回第 `block` 块（上边缘在内容坐标 `top`）中 `item` 这一帧的纵向偏移（逻辑像素）；
    /// `item` 属于被拖动的列表项、由浮动卡片代替时为 `None`。
    pub(super) fn item_offset(
        &self,
        md: &MarkdownPreview,
        block: usize,
        top: f32,
        item: &Item,
    ) -> Option<f32> {
        if let Some((dragged, range, y0, y1)) = &self.item
            && *dragged == block
            && in_dragged_item(item, range, top, *y0, *y1)
        {
            return None;
        }
        match &self.slide {
            Some((slid, slide)) if *slid == block => {
                let (y0, y1) = item.span_y();
                Some(slide.offset(md, top + (y0 + y1) / 2.0))
            }
            _ => Some(0.0),
        }
    }
}

/// 绘制正文之前推进拖动的状态，返回这一帧拖动对正文绘制的影响；没有进行中的拖动、等待中的
/// 浮动卡片和列表项滑动时立即返回 `None`，不做其他计算。
pub(super) fn prepare(app: &mut App) -> Option<DragPaint> {
    let md = &app.preview.markdown;
    if md.drag.session.is_none() && md.drag.drop_card.is_none() && md.drag.item_motion.is_none() {
        return None;
    }
    app.keep_markdown_drag_current();
    // 新排版到达或文档再次修改后，移除松手时保留的浮动卡片。
    if let Some(revision) = app.editor.active().map(|doc| doc.revision) {
        app.preview.markdown.clear_drop_card(revision);
    }
    app.update_markdown_drag_shift();
    // 新的解析和排版到达后才启动列表项滑动，不按旧排版计算新顺序。
    app.start_item_motion();
    let md = &mut app.preview.markdown;
    if md
        .drag
        .item_motion
        .as_ref()
        .is_some_and(drag::ItemMotion::finished)
    {
        md.drag.item_motion = None;
    }
    let md = &app.preview.markdown;
    let motion = md.drag.item_motion.as_ref().map(|motion| motion.block);
    let sliding = motion.and_then(|block| Some((block, md.item_slide(app, block)?)));
    let dragged = md.dragged_element();
    Some(DragPaint {
        hidden: dragged.and_then(|element| match element {
            Element::Block(block) => Some(block),
            Element::Item { .. } => None,
        }),
        blocks_shifted: matches!(dragged, Some(Element::Block(_))),
        slide: sliding.or_else(|| md.drag_item_slide(app)),
        item: md.dragged_item(app),
    })
}

/// 为把手和折叠箭头在正文左侧预留 [`drag::gutter`] 的宽度：仅在左侧留白不足以容纳
/// `floor + gutter` 时才右移正文，并在右边缘超过 `right` 时收窄宽度；宽屏居中后留白
/// 充足时保持正文水平居中不动。返回新的左边缘和宽度（逻辑像素）。
pub(super) fn make_room(
    numbers: f32,
    (left, width): (f32, f32),
    floor: f32,
    right: f32,
) -> (f32, f32) {
    let needed = floor + drag::gutter(numbers);
    let shift = (needed - left).max(0.0);
    let overflow = (left + shift + width - right).max(0.0);
    (left + shift, (width - overflow).max(1.0).floor())
}

/// 悬停在拖动把手或插入块按钮上时，在目标块下方铺一层淡色高亮底色。
pub(super) fn draw_hover_highlight(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let md = &app.preview.markdown;
    if md.drag.session.is_some() || !app.cursor_inside() || md.drag.gutter.is_none() {
        return;
    }
    let Some(element) = md.drag.hover else {
        return;
    };
    let Some(rect) = md.element_highlight_rect(app, element) else {
        return;
    };
    const HIGHLIGHT_PAD_X: f32 = 6.0;
    const HIGHLIGHT_PAD_Y: f32 = 3.0;
    const HIGHLIGHT_RADIUS: f32 = 6.0;
    let highlight = Rect::new(
        rect.x - HIGHLIGHT_PAD_X,
        rect.y - HIGHLIGHT_PAD_Y,
        rect.w + HIGHLIGHT_PAD_X * 2.0,
        rect.h + HIGHLIGHT_PAD_Y * 2.0,
    );
    frame.rect_clipped(
        highlight,
        HIGHLIGHT_RADIUS,
        app.palette.accent.alpha(0.11),
        area,
    );
}

/// 绘制指针所指单元的拖动把手，以及拖动中的插入位置框和浮动卡片。
///
/// 把手画在正文左侧的留白中，与单元的第一行对齐（见 [`drag::gutter`]）。插入位置框填在兄弟
/// 单元让出的空位中（见 [`drag::BlockDrag::slot`]）；放置位置不改变顺序时不画。
pub(super) fn draw(app: &App, frame: &mut Frame<'_>, area: Rect) {
    let p = &*app.palette;
    let (_, my) = app.mouse();
    let md = &app.preview.markdown;
    let Some(laid) = md.layout.as_ref() else {
        return;
    };
    if md.drag.session.is_none()
        && app.cursor_inside()
        && let Some(element) = md.drag.hover
        && let Some(rect) = md.handle_rect(app, element)
    {
        match md.drag.gutter {
            Some(GutterHover::Insert(side)) => {
                draw_grip(frame, p, rect, false, area);
                if drag::can_insert(app, element, side) {
                    let button = drag::insert_rect_from_handle(rect, side);
                    draw_insert_plus(frame, p, button, area);
                }
            }
            Some(GutterHover::Handle) => {
                draw_grip(frame, p, rect, true, area);
                for side in [InsertSide::Above, InsertSide::Below] {
                    if drag::can_insert(app, element, side) {
                        let button = drag::insert_rect_from_handle(rect, side);
                        draw_insert_dash(frame, p, button, area);
                    }
                }
            }
            None => {
                draw_grip(frame, p, rect, false, area);
            }
        }
    }
    let Some(drag) = md.drag.session.as_ref() else {
        if let Some(card) = md.drag.drop_card.as_ref() {
            let view = CardView {
                block: card.block,
                left: card.left,
                width: card.width,
                height: card.height,
                offset: card.offset,
                top: card.top,
                item: matches!(card.element, Element::Item { .. }),
            };
            draw_drag_card(frame, p, area, md, laid, view);
        }
        return;
    };
    let origin = area.y + laid.pad - drawn_scroll(md.scroll());
    let lifted = drag.lifted();
    // 先画插入位置框，浮动卡片经过时盖在框上；抬起时淡入。
    let (y, height) = drag.slot();
    if drag.effective && height >= 1.0 {
        let slot = Rect::new(
            laid.left,
            (origin + y).round(),
            laid.width(),
            height.round(),
        );
        frame.with_opacity(lifted, |frame| {
            frame.rect_clipped(slot, SLOT_RADIUS, p.accent.alpha(0.055), area);
            dashed_frame(frame, slot, SLOT_RADIUS, p.accent.alpha(0.65), area);
        });
    }
    let top = drag.card_top(area, my);
    let view = CardView {
        block: drag.block,
        left: drag.left,
        width: drag.width,
        height: drag.height,
        offset: drag.offset,
        top,
        item: matches!(drag.element, Element::Item { .. }),
    };
    // 把手留在左侧留白中，保持按下时相对卡片的高度，不压住行号。
    let grip = Rect::new(
        drag::handle_left(drag.left, app.hits.markdown_numbers).max(area.x),
        top + drag.grab_y.min(drag.height) - drag::HANDLE_HEIGHT / 2.0,
        drag::HANDLE,
        drag::HANDLE_HEIGHT,
    );
    frame.with_opacity(
        DRAGGING_OPACITY + (1.0 - DRAGGING_OPACITY) * lifted,
        |frame| {
            draw_drag_card(frame, p, area, md, laid, view);
            draw_grip(frame, p, grip, false, area);
        },
    );
}

/// 浮动卡片的位置和内容范围（窗口坐标，逻辑像素）。
#[derive(Clone, Copy)]
struct CardView {
    /// 单元所在的顶层块序号。
    block: usize,
    /// 内容的左边缘、宽度和高度。
    left: f32,
    width: f32,
    height: f32,
    /// 单元上边缘相对顶层块上边缘的偏移。
    offset: f32,
    /// 内容的上边缘。
    top: f32,
    /// 单元是否是列表项。
    item: bool,
}

/// 绘制浮动卡片：阴影、边框、底色和内容。
fn draw_drag_card(
    frame: &mut Frame<'_>,
    p: &Palette,
    area: Rect,
    md: &MarkdownPreview,
    laid: &Laid,
    view: CardView,
) {
    let (pad_x, pad_y) = (CARD_PAD_X, drag::CARD_PAD_Y);
    let card = Rect::new(
        view.left - pad_x,
        view.top - pad_y,
        view.width + pad_x * 2.0,
        view.height + pad_y * 2.0,
    );
    frame.shadow(card, CARD_RADIUS, 24.0, 8.0, p.shadow.alpha(0.24), None);
    frame.rect_clipped(card, CARD_RADIUS, p.editor_bg.alpha(CARD_ALPHA), area);
    let Some(entry) = laid.blocks.get(view.block) else {
        return;
    };
    // 列表项浮层只显示该项：块中各项按该项在块中的纵向偏移平移，再裁剪到该项的内容范围。
    let inset = if view.item { ITEM_INSET } else { 0.0 };
    let content = Rect::new(
        view.left,
        view.top + inset,
        view.width,
        (view.height - inset * 2.0).max(1.0),
    );
    let origin = (view.left, view.top - view.offset);
    draw_card_items(frame, p, &md.images, &entry.block.items, origin, content);
    let radius = CARD_RADIUS.min(card.h / 2.0);
    let style = StrokeStyle::new(OUTLINE);
    frame.stroke_rounded(card, radius, style, p.accent.alpha(0.45), area);
}

/// 以 `(left, top)` 为块的左上角绘制浮动卡片中的 `items`，裁剪到 `clip`。
///
/// 只画外观：链接、表格、代码块这类只登记点击范围的项不画，也不登记点击范围。
fn draw_card_items(
    frame: &mut Frame<'_>,
    p: &Palette,
    images: &std::collections::HashMap<std::path::PathBuf, ImageSlot>,
    items: &[Item],
    (left, top): (f32, f32),
    clip: Rect,
) {
    let at = |r: &Rect| Rect::new(left + r.x, top + r.y, r.w, r.h);
    for item in items {
        let (y0, y1) = item.span_y();
        if top + y1 < clip.y || top + y0 > clip.bottom() {
            continue;
        }
        match item {
            Item::Text {
                x,
                baseline,
                text,
                font,
                color,
                ..
            } => {
                text.draw(frame, *font, (left + x, top + baseline), *color, clip);
            }
            Item::Fill {
                rect,
                color,
                radius,
            } => frame.rect_clipped(at(rect), *radius, *color, clip),
            Item::Corners { rect, color, radii } => {
                frame.rect_clipped(at(rect), *radii, *color, clip);
            }
            Item::Path {
                strokes,
                width,
                color,
                ..
            } => {
                let moved: Vec<Stroke> = strokes
                    .iter()
                    .map(|&s| winc_typeset::shift(s, left, top))
                    .collect();
                frame.stroke(&moved, *width, *color, clip);
            }
            Item::Polygon { points, color, .. } => {
                let moved: Vec<(f32, f32)> =
                    points.iter().map(|&(x, y)| (x + left, y + top)).collect();
                frame.polygon(&moved, *color, clip);
            }
            Item::Image { rect, path, .. } => {
                let r = at(rect);
                let scale = frame.scale();
                let size = ((r.w * scale).round() as u32, (r.h * scale).round() as u32);
                if let Some(ImageSlot::Ready { pixels, .. }) = images.get(path)
                    && let Some(px) = pixels.iter().find(|px| (px.width, px.height) == size)
                {
                    frame.pixels((r.x, r.y), px.width, px.height, &px.rgba, clip);
                }
            }
            Item::Check { rect, checked, .. } => draw_check(frame, p, at(rect), *checked, clip),
            _ => {}
        }
    }
}

/// 沿 `rect` 的圆角边框画一圈虚线。
///
/// 线段两端是圆头，画出的长度扣除线宽，看到的线段和间隔接近 [`DASH`]、[`DASH_GAP`]；周期按整圈
/// 放下整数个微调。
fn dashed_frame(frame: &mut Frame<'_>, rect: Rect, radius: f32, color: Color, clip: Rect) {
    let radius = radius.min(rect.w / 2.0).min(rect.h / 2.0).max(0.0);
    let total = 2.0 * (rect.w + rect.h - 4.0 * radius) + 2.0 * PI * radius;
    let period = total / (total / (DASH + DASH_GAP)).round().max(1.0);
    let dash = period * DASH / (DASH + DASH_GAP) - OUTLINE;
    let dashes = [dash, period - dash];
    let style = StrokeStyle::new(OUTLINE)
        .cap(LineCap::Round)
        .dash(&dashes, 0.0);
    frame.stroke_rounded(rect, radius, style, color, clip);
}

/// 在 `rect` 中绘制拖动把手：两列三行的圆点；指针在把手上时铺一层悬停底色。
fn draw_grip(frame: &mut Frame<'_>, p: &Palette, rect: Rect, over: bool, clip: Rect) {
    if over {
        // 底色比方块小一圈，不与右侧的折叠箭头连在一起。
        frame.rect_clipped(rect.inset(1.0, 1.0), 4.0, p.hover, clip);
    }
    let color = if over { p.text } else { p.text_muted };
    let x = rect.x + (rect.w - (2.0 * DOT + DOT_GAP)) / 2.0;
    let y = rect.y + (rect.h - (3.0 * DOT + 2.0 * DOT_GAP)) / 2.0;
    for row in 0..3 {
        for col in 0..2 {
            let step = DOT + DOT_GAP;
            let dot = Rect::new(x + col as f32 * step, y + row as f32 * step, DOT, DOT);
            frame.rect_clipped(dot, DOT / 2.0, color, clip);
        }
    }
}

/// 在 `rect` 中绘制未悬停的插入块提示：一条短横线，指针悬停在拖动把手上时显示在把手上下方。
fn draw_insert_dash(frame: &mut Frame<'_>, p: &Palette, rect: Rect, clip: Rect) {
    const DASH_W: f32 = 8.0;
    const DASH_H: f32 = 1.5;
    let bar = Rect::new(
        rect.x + (rect.w - DASH_W) / 2.0,
        rect.y + (rect.h - DASH_H) / 2.0,
        DASH_W,
        DASH_H,
    );
    frame.rect_clipped(bar, DASH_H / 2.0, p.text_muted.alpha(0.65), clip);
}

/// 在 `rect` 中绘制悬停状态的插入块图标：水平与竖直交叉的加号。
fn draw_insert_plus(frame: &mut Frame<'_>, p: &Palette, rect: Rect, clip: Rect) {
    const ARM: f32 = 4.0;
    const THICKNESS: f32 = 1.5;
    let cx = rect.x + rect.w / 2.0;
    let cy = rect.y + rect.h / 2.0;
    let horiz = Rect::new(cx - ARM, cy - THICKNESS / 2.0, ARM * 2.0, THICKNESS);
    let vert = Rect::new(cx - THICKNESS / 2.0, cy - ARM, THICKNESS, ARM * 2.0);
    frame.rect_clipped(horiz, THICKNESS / 2.0, p.text, clip);
    frame.rect_clipped(vert, THICKNESS / 2.0, p.text, clip);
}

/// `item` 是否属于正在拖动的列表项：有原文位置的项按原文范围 `range` 判断；列表记号、勾选框
/// 等没有原文位置的项按中线是否落在该项的上下边缘 `dragged_top..dragged_bottom` 之间判断。
fn in_dragged_item(
    item: &Item,
    range: &Range<usize>,
    block_top: f32,
    dragged_top: f32,
    dragged_bottom: f32,
) -> bool {
    let source = match item {
        Item::Text {
            span: Some(span), ..
        } => span.source.map(|source| source as usize),
        Item::Image {
            at: Some((_, source)),
            ..
        } => Some(*source as usize),
        _ => None,
    };
    if let Some(source) = source {
        return range.contains(&source);
    }
    let (top, bottom) = item.span_y();
    let mid = block_top + (top + bottom) * 0.5;
    mid >= dragged_top && mid < dragged_bottom
}
