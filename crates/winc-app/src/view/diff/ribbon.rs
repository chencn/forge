//! 并排差异与三栏合并中连接两侧改动的带子。

use super::*;

/// 每个物理像素列内沿横向取样的次数：陡的边线在横向上也按覆盖面积着色。
const SAMPLES: usize = 4;

/// 在 `area` 内绘制一条带子：左端为 `left` 的上下沿，右端为 `right` 的上下沿，中间按 S 形曲线
/// 过渡。
///
/// 按物理像素逐列绘制底色和上下沿各一条粗 1 逻辑像素的边线，只占一部分的像素按覆盖面积调淡，
/// 任何缩放倍数下斜边都没有台阶。抗锯齿笔画按像素计算距离，大块曲线每帧需要一到两毫秒；逐列
/// 矩形在滚动时每帧的绘制开销较小。只处理 `clip` 内的像素行：几千行的改动块远超出屏幕。
pub(in crate::view) fn draw_ribbon(
    frame: &mut Frame<'_>,
    area: Rect,
    left: (f32, f32),
    right: (f32, f32),
    shade: DiffShade,
    clip: Rect,
) {
    let scale = frame.scale();
    let step = 1.0 / scale;
    let start = (area.x * scale).round() / scale;
    let columns = (area.w * scale).round().max(1.0) as usize;
    let width = columns as f32 * step;
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    // 曲线在 `t` 处的高度，以及垂直于曲线粗 1 逻辑像素的边线在竖直方向上的半高。
    let edge = |from: f32, to: f32, t: f32| {
        let slope = (to - from) * 6.0 * t * (1.0 - t) / width;
        (from + (to - from) * ease(t), 0.5 * slope.hypot(1.0))
    };
    for k in 0..columns {
        let x = start + k as f32 * step;
        let t = |i: usize| (k as f32 + (i as f32 + 0.5) / SAMPLES as f32) / columns as f32;
        let top: [_; SAMPLES] = std::array::from_fn(|i| edge(left.0, right.0, t(i)));
        let bottom: [_; SAMPLES] = std::array::from_fn(|i| edge(left.1, right.1, t(i)));
        let fill = std::array::from_fn(|i| (top[i].0, bottom[i].0));
        let band = |(y, half): (f32, f32)| (y - half, y + half);
        for (spans, color) in [
            (fill, shade.line),
            (top.map(band), shade.edge),
            (bottom.map(band), shade.edge),
        ] {
            coverage(spans, scale, (clip.y, clip.bottom()), |y, h, part| {
                let color = color.alpha(color.a * part);
                frame.rect_clipped(Rect::new(x, y, step, h), 0.0, color, clip);
            });
        }
    }
}

/// 把一个像素列中各取样位置的纵向范围 `spans`（逻辑像素）在 `visible` 范围内换成按物理像素
/// 对齐的几段，依次交给 `emit`（起点，高度，覆盖比例）。被全部取样完整覆盖的中间部分合为一段，
/// 其余逐像素给出。
fn coverage(
    spans: [(f32, f32); SAMPLES],
    scale: f32,
    visible: (f32, f32),
    mut emit: impl FnMut(f32, f32, f32),
) {
    let spans = spans.map(|(a, b)| (a * scale, (b * scale).max(a * scale)));
    let fold = |init: f32, f: fn(f32, f32) -> f32, side: fn((f32, f32)) -> f32| {
        spans.into_iter().map(side).fold(init, f)
    };
    let (top, bottom) = ((visible.0 * scale).floor(), (visible.1 * scale).ceil());
    let first = fold(f32::MAX, f32::min, |s| s.0).floor().max(top);
    let last = fold(f32::MIN, f32::max, |s| s.1).ceil().min(bottom);
    let inner = fold(f32::MIN, f32::max, |s| s.0).ceil().max(first);
    let outer = fold(f32::MAX, f32::min, |s| s.1).floor().min(last);
    let mut row = first;
    while row < last {
        if row == inner && outer > inner {
            emit(inner / scale, (outer - inner) / scale, 1.0);
            row = outer;
            continue;
        }
        let covered: f32 = (spans.iter())
            .map(|&(a, b)| (b.min(row + 1.0) - a.max(row)).max(0.0))
            .sum();
        if covered > 0.0 {
            emit(row / scale, 1.0 / scale, covered / SAMPLES as f32);
        }
        row += 1.0;
    }
}
