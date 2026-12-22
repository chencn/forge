//! 浮层卡片出现、消失的动画：卡片整张存成快照，按不透明度和缩放叠回画面。
//!
//! 出现时卡片以 `origin`（逻辑像素）为中心缩放：从菜单、按钮或名称展开的卡片贴着它的那条边
//! 或那个角长大。图层叠加只能以快照的中心缩放，因此出现途中整张卡片连同其下的画面一起
//! 按整数物理像素平移后绘制，等价于以 `origin` 缩放。消失时用的是关闭前存下的快照，只能以中心缩放。

use super::*;
use crate::app::animation::Clock;

/// 卡片阴影超出卡片矩形的范围（逻辑像素）。
///
/// 由阴影参数决定：模糊半径 16、向下偏移 4、细边框 1 像素，合计 24。
const CARD_SHADOW: f32 = 24.0;

/// 把存下的卡片快照 `shot`（原位于 `rect`）作为一个图层叠加绘制。
///
/// 整张快照按 `fade` 调整不透明度、以中心缩放 `scale`，阴影和细边绘制在缩放后的位置上，与
/// 快照一同淡入淡出。设置浮层、`⌘P` 面板、输入条的出现和消失都用这种方式：逐个图形分别
/// 叠加不透明度时，半透明卡片会透出下层内容和自身边框，边缘模糊。
pub(super) fn blend_card(
    frame: &mut Frame<'_>,
    p: &Palette,
    (rect, shot): (Rect, &cpui_render::Capture),
    radius: f32,
    (fade, scale): (f32, f32),
) {
    let shown = Rect::new(
        rect.x + rect.w * (1.0 - scale) / 2.0,
        rect.y + rect.h * (1.0 - scale) / 2.0,
        rect.w * scale,
        rect.h * scale,
    );
    frame.with_opacity(fade, |frame| {
        draw_card_frame(frame, p, shown, radius * scale)
    });
    frame.blend(shot, radius, fade, scale);
}

/// 返回 `rect` 以 `origin` 缩放 `scale` 时，相对以中心缩放需要平移的整数物理像素。
///
/// 以 `origin` 缩放等于以 `rect` 的中心缩放后再平移 `(1 - scale) * (origin - 中心)`。
fn origin_shift(frame: &Frame<'_>, rect: Rect, (ox, oy): (f32, f32), scale: f32) -> (i32, i32) {
    let k = frame.scale();
    (
        ((1.0 - scale) * (ox - rect.x - rect.w / 2.0) * k).round() as i32,
        ((1.0 - scale) * (oy - rect.y - rect.h / 2.0) * k).round() as i32,
    )
}

/// 绘制出现途中的卡片：先绘制并保存快照 `shot`，再恢复卡片下方（含阴影范围）的画面，之后整张
/// 以 `origin` 为中心淡入并放大。
///
/// 整张画面平移后绘制，快照取自平移后的位置，返回这个位置对应的矩形，淡出时用它。
fn draw_opening(
    app: &mut App,
    frame: &mut Frame<'_>,
    (card, rect, origin): (Card, Rect, (f32, f32)),
    (clock, shot): (Clock, &mut cpui_render::Capture),
    draw: impl FnOnce(&mut App, &mut Frame<'_>),
) -> Rect {
    let mut base = app.card_fx(card).base.take().unwrap_or_default();
    let curve = dialog_curve(true, clock);
    let shift = origin_shift(frame, rect, origin, curve.1);
    let k = frame.scale();
    let all = frame.bounds();
    let clip = (
        0,
        0,
        (all.right() * k).ceil() as i32,
        (all.bottom() * k).ceil() as i32,
    );
    frame.shifted(shift, clip, |frame| {
        frame.capture_into(rect.inset(-CARD_SHADOW, -CARD_SHADOW), &mut base);
        draw(app, frame);
        frame.capture_into(rect, shot);
        frame.restore(&base, Color::hex(0).alpha(0.0));
        blend_card(frame, &app.palette, (rect, &*shot), card.radius(), curve);
    });
    app.card_fx(card).base = Some(base);
    Rect::new(
        rect.x + shift.0 as f32 / k,
        rect.y + shift.1 as f32 / k,
        rect.w,
        rect.h,
    )
}

/// 绘制一张带出现、消失动画的浮层卡片（`⌘P` 面板、输入条）。
///
/// `draw` 绘制卡片内容，卡片位于 `rect`。淡入期间按 [`draw_opening`] 绘制，其余时间每帧也保存
/// 一份快照，关闭后由 [`draw_card_ghost`] 用最后一份快照淡出。开着换页（[`App::turn_card`]）时，
/// 换页之前的快照先在原处淡出，新的一页叠在其上淡入。
pub(super) fn draw_moving_card(
    app: &mut App,
    frame: &mut Frame<'_>,
    card: Card,
    rect: Rect,
    draw: impl FnOnce(&mut App, &mut Frame<'_>),
) {
    // 两份快照复用上一帧的缓冲区：面板打开期间每帧都要保存快照，若每帧新分配数 MB，
    // macOS 的分配器会保留已释放的大块内存，物理内存占用增加数十 MB。
    let mut shot = app
        .card_fx(card)
        .shot
        .take()
        .map(|(_, s)| s)
        .unwrap_or_default();
    let Some((true, clock)) = app.card_fx(card).motion else {
        draw(app, frame);
        frame.capture_into(rect, &mut shot);
        app.card_fx(card).shot = Some((rect, shot));
        return;
    };
    // 换页时旧的一页在新的一页之下淡出。
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let scale = frame.scale();
    if let Some((clock, at, old)) = &app.card_fx(card).turning
        && !clock.done()
        && old.covers(*at, scale)
    {
        let curve = dialog_curve(false, *clock);
        blend_card(frame, p, (*at, old), card.radius(), curve);
    }
    let origin = app.card_origin(card, rect);
    let at = draw_opening(app, frame, (card, rect, origin), (clock, &mut shot), draw);
    app.card_fx(card).shot = Some((at, shot));
}

/// 绘制只有出现动画的卡片（窗口内的菜单），`origin` 是卡片展开的位置。
///
/// 动画结束后直接绘制，不保存快照。
pub(super) fn draw_pop_in(
    app: &mut App,
    frame: &mut Frame<'_>,
    card: Card,
    (rect, origin): (Rect, (f32, f32)),
    draw: impl FnOnce(&mut App, &mut Frame<'_>),
) {
    let Some((true, clock)) = app.card_fx(card).motion else {
        // 动画结束后释放出现时用的快照。
        app.card_fx(card).shot = None;
        draw(app, frame);
        return;
    };
    let mut shot = app
        .card_fx(card)
        .shot
        .take()
        .map(|(_, s)| s)
        .unwrap_or_default();
    let at = draw_opening(app, frame, (card, rect, origin), (clock, &mut shot), draw);
    app.card_fx(card).shot = Some((at, shot));
}

/// 在关闭后的淡出期间绘制卡片，使用最后一帧保存的快照。
///
/// 窗口尺寸或缩放倍数变化后快照与当前画面不再对应，此时不绘制。
pub(super) fn draw_card_ghost(app: &mut App, frame: &mut Frame<'_>, card: Card) {
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let scale = frame.scale();
    if let Some((clock, rect, shot)) = app.card_fx(card).closing()
        && shot.covers(rect, scale)
    {
        let curve = dialog_curve(false, clock);
        blend_card(frame, p, (rect, shot), card.radius(), curve);
    }
}
