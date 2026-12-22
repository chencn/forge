//! 调试面板和行号栏的图标：单步执行的三种方式和断点。

use super::*;

/// 断点圆点的直径（逻辑像素）。
const BREAKPOINT: f32 = 10.0;

/// 绘制断点：`verified` 为真时是实心圆点，否则是圆环，表示适配器没有接受。
pub fn breakpoint(
    frame: &mut Frame<'_>,
    (cx, cy): (f32, f32),
    verified: bool,
    color: Color,
    clip: Rect,
) {
    let r = BREAKPOINT / 2.0;
    if verified {
        let dot = Rect::new(cx - r, cy - r, BREAKPOINT, BREAKPOINT);
        frame.rect_clipped(dot, r, color, clip);
    } else {
        let ring = Stroke::Arc(cx, cy, r - STROKE / 2.0, 0.0, 2.0 * PI);
        frame.stroke(&[ring], STROKE, color, clip);
    }
}

/// 绘制表示当前位置的小圆点，直径 4 逻辑像素。
fn spot(frame: &mut Frame<'_>, (cx, cy): (f32, f32), color: Color, clip: Rect) {
    frame.rect_clipped(Rect::new(cx - 2.0, cy - 2.0, 4.0, 4.0), 2.0, color, clip);
}

/// 绘制单步跳过：越过圆点的弧形箭头。
pub fn step_over(frame: &mut Frame<'_>, (cx, cy): (f32, f32), color: Color, clip: Rect) {
    let strokes = [
        Stroke::Arc(cx, cy + 1.0, 5.0, PI, 2.0 * PI - 0.35),
        Stroke::Line(cx + 5.2, cy - 4.2, cx + 5.2, cy - 0.4),
        Stroke::Line(cx + 1.6, cy - 0.4, cx + 5.2, cy - 0.4),
    ];
    frame.stroke(&strokes, STROKE, color, clip);
    spot(frame, (cx, cy + 4.0), color, clip);
}

/// 绘制单步进入：指向圆点的向下箭头。
pub fn step_into(frame: &mut Frame<'_>, (cx, cy): (f32, f32), color: Color, clip: Rect) {
    let strokes = [
        Stroke::Line(cx, cy - 6.0, cx, cy + 0.5),
        Stroke::Line(cx - 3.0, cy - 2.5, cx, cy + 0.5),
        Stroke::Line(cx + 3.0, cy - 2.5, cx, cy + 0.5),
    ];
    frame.stroke(&strokes, STROKE, color, clip);
    spot(frame, (cx, cy + 4.5), color, clip);
}

/// 绘制单步跳出：离开圆点的向上箭头。
pub fn step_out(frame: &mut Frame<'_>, (cx, cy): (f32, f32), color: Color, clip: Rect) {
    let strokes = [
        Stroke::Line(cx, cy - 6.0, cx, cy + 0.5),
        Stroke::Line(cx - 3.0, cy - 3.0, cx, cy - 6.0),
        Stroke::Line(cx + 3.0, cy - 3.0, cx, cy - 6.0),
    ];
    frame.stroke(&strokes, STROKE, color, clip);
    spot(frame, (cx, cy + 4.5), color, clip);
}
