//! 制表符（U+2500–U+257F）的矢量绘制：按格子边界对齐物理像素，避免字体字形在相邻格子间出现
//! 缝隙、粗细不均或上下错位。

use super::*;
use cpui_render::Stroke;

/// 制表符一条臂（左、右、上、下）的线型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arm {
    None,
    Light,
    Heavy,
    Double,
}

/// 圆角折线拆分的段数：8 段在单格大小下已足够平滑。
const ARC_STEPS: usize = 8;

/// 在格子 `at` 内绘制制表符 `c`；不是制表符时返回假。
pub(super) fn draw_box_drawing(
    frame: &mut Frame<'_>,
    c: char,
    at: Rect,
    color: Color,
    clip: Rect,
) -> bool {
    if !matches!(c, '\u{2500}'..='\u{257f}') {
        return false;
    }
    let scale = frame.scale().max(1.0);
    // 格子四边取整到物理像素：与相邻格子拼在一起时没有亚像素缝隙。
    let x0 = (at.x * scale).round();
    let y0 = (at.y * scale).round();
    let x1 = (at.right() * scale).round().max(x0 + 1.0);
    let y1 = (at.bottom() * scale).round().max(y0 + 1.0);
    let light = scale.round().max(1.0);
    let heavy = (light * 2.0).min((x1 - x0).min(y1 - y0).max(1.0));
    let cx = ((x0 + x1) * 0.5).floor();
    let cy = ((y0 + y1) * 0.5).floor();

    let fill_px = |frame: &mut Frame<'_>, lx: f32, ty: f32, rx: f32, by: f32| {
        if rx > lx && by > ty {
            let rect = Rect::new(lx / scale, ty / scale, (rx - lx) / scale, (by - ty) / scale);
            frame.rect_clipped(rect, 0.0, color, clip);
        }
    };

    if let Some((horizontal, segments, thick)) = dashed(c) {
        let w = if thick { heavy } else { light };
        let (a0, a1, perp0, perp1) = if horizontal {
            let ty = (cy - (w * 0.5).floor()).max(y0);
            (x0, x1, ty, (ty + w).min(y1))
        } else {
            let lx = (cx - (w * 0.5).floor()).max(x0);
            (y0, y1, lx, (lx + w).min(x1))
        };
        let step = (a1 - a0) / segments as f32;
        let gap = (step * 0.28).max(light).min(step * 0.45);
        for i in 0..segments {
            let s0 = (a0 + i as f32 * step + gap * 0.5).round().max(a0);
            let s1 = (a0 + (i + 1) as f32 * step - gap * 0.5)
                .round()
                .max(s0 + 1.0)
                .min(a1);
            if horizontal {
                fill_px(frame, s0, perp0, s1, perp1);
            } else {
                fill_px(frame, perp0, s0, perp1, s1);
            }
        }
        return true;
    }

    if matches!(c, '\u{256d}'..='\u{2570}') {
        draw_rounded(
            frame,
            c,
            (x0, y0, x1, y1),
            (cx, cy),
            light,
            scale,
            color,
            clip,
        );
        return true;
    }

    if matches!(c, '\u{2571}'..='\u{2573}') {
        let stroke = light / scale;
        let cell_clip = clip.intersect(Rect::new(
            x0 / scale,
            y0 / scale,
            (x1 - x0) / scale,
            (y1 - y0) / scale,
        ));
        let mut lines = Vec::with_capacity(2);
        if matches!(c, '\u{2571}' | '\u{2573}') {
            lines.push(Stroke::Line(x0 / scale, y1 / scale, x1 / scale, y0 / scale));
        }
        if matches!(c, '\u{2572}' | '\u{2573}') {
            lines.push(Stroke::Line(x0 / scale, y0 / scale, x1 / scale, y1 / scale));
        }
        frame.stroke(&lines, stroke, color, cell_clip);
        return true;
    }

    let Some([left, right, up, down]) = arms(c) else {
        return false;
    };

    // 单线/粗线带与双线偏移（物理像素），确保双线在拐角与交叉处严密接合。
    let band = |center: f32, w: f32| {
        let start = center - (w * 0.5).floor();
        (start, start + w)
    };
    let double_gap = ((light * 1.5).round()).max(light);
    let h_sep = double_gap.min(((y1 - y0) * 0.25).floor().max(light));
    let v_sep = double_gap.min(((x1 - x0) * 0.25).floor().max(light));

    let outer_span = |a: Arm, b: Arm, center: f32, sep: f32| -> (f32, f32) {
        if a == Arm::Double || b == Arm::Double {
            (band(center - sep, light).0, band(center + sep, light).1)
        } else {
            let w = match (a, b) {
                (Arm::Heavy, _) | (_, Arm::Heavy) => heavy,
                (Arm::Light, _) | (_, Arm::Light) => light,
                _ => 0.0,
            };
            if w > 0.0 {
                band(center, w)
            } else {
                (center, center)
            }
        }
    };

    let (vx0, vx1) = outer_span(up, down, cx, v_sep);
    let (hy0, hy1) = outer_span(left, right, cy, h_sep);
    let (vl0, vl1) = band(cx - v_sep, light);
    let (vr0, vr1) = band(cx + v_sep, light);
    let (ht0, ht1) = band(cy - h_sep, light);
    let (hb0, hb1) = band(cy + h_sep, light);

    let double_ends = |from_start: bool,
                       near_double: bool,
                       far_double: bool,
                       n0: f32,
                       n1: f32,
                       f0: f32,
                       f1: f32,
                       fallback: f32| {
        match (from_start, near_double, far_double) {
            (true, true, true) => (n1, n1),
            (true, true, false) => (n1, f1),
            (true, false, true) => (f1, n1),
            (true, false, false) => (fallback, fallback),
            (false, true, true) => (f0, f0),
            (false, true, false) => (f0, n0),
            (false, false, true) => (n0, f0),
            (false, false, false) => (fallback, fallback),
        }
    };

    let fill_h_span = |frame: &mut Frame<'_>, arm: Arm, lx: f32, rx: f32| match arm {
        Arm::None => {}
        Arm::Light => {
            let (ty, by) = band(cy, light);
            fill_px(frame, lx, ty, rx, by);
        }
        Arm::Heavy => {
            let (ty, by) = band(cy, heavy);
            fill_px(frame, lx, ty, rx, by);
        }
        Arm::Double => {
            fill_px(frame, lx, ht0, rx, ht1);
            fill_px(frame, lx, hb0, rx, hb1);
        }
    };
    let fill_v_span = |frame: &mut Frame<'_>, arm: Arm, ty: f32, by: f32| match arm {
        Arm::None => {}
        Arm::Light => {
            let (lx, rx) = band(cx, light);
            fill_px(frame, lx, ty, rx, by);
        }
        Arm::Heavy => {
            let (lx, rx) = band(cx, heavy);
            fill_px(frame, lx, ty, rx, by);
        }
        Arm::Double => {
            fill_px(frame, vl0, ty, vl1, by);
            fill_px(frame, vr0, ty, vr1, by);
        }
    };

    // 左右或上下为同线型直线且无垂直交叉时一次画通，避免中心重合。
    if left != Arm::None && left == right && up == Arm::None && down == Arm::None {
        fill_h_span(frame, left, x0, x1);
        return true;
    }
    if up != Arm::None && up == down && left == Arm::None && right == Arm::None {
        fill_v_span(frame, up, y0, y1);
        return true;
    }

    let draw_h = |frame: &mut Frame<'_>, arm: Arm, from_left: bool| {
        let has_perp = up != Arm::None || down != Arm::None;
        let join = if !has_perp {
            cx
        } else if from_left {
            vx1
        } else {
            vx0
        };
        if arm == Arm::Double {
            let (top_end, bot_end) = double_ends(
                from_left,
                up == Arm::Double,
                down == Arm::Double,
                vl0,
                vl1,
                vr0,
                vr1,
                join,
            );
            if from_left {
                fill_px(frame, x0, ht0, top_end, ht1);
                fill_px(frame, x0, hb0, bot_end, hb1);
            } else {
                fill_px(frame, top_end, ht0, x1, ht1);
                fill_px(frame, bot_end, hb0, x1, hb1);
            }
        } else {
            let (lx, rx) = if from_left { (x0, join) } else { (join, x1) };
            fill_h_span(frame, arm, lx, rx);
        }
    };

    let draw_v = |frame: &mut Frame<'_>, arm: Arm, from_top: bool| {
        let has_perp = left != Arm::None || right != Arm::None;
        let join = if !has_perp {
            cy
        } else if from_top {
            hy1
        } else {
            hy0
        };
        if arm == Arm::Double {
            let (left_end, right_end) = double_ends(
                from_top,
                left == Arm::Double,
                right == Arm::Double,
                ht0,
                ht1,
                hb0,
                hb1,
                join,
            );
            if from_top {
                fill_px(frame, vl0, y0, vl1, left_end);
                fill_px(frame, vr0, y0, vr1, right_end);
            } else {
                fill_px(frame, vl0, left_end, vl1, y1);
                fill_px(frame, vr0, right_end, vr1, y1);
            }
        } else {
            let (ty, by) = if from_top { (y0, join) } else { (join, y1) };
            fill_v_span(frame, arm, ty, by);
        }
    };

    draw_h(frame, left, true);
    draw_h(frame, right, false);
    draw_v(frame, up, true);
    draw_v(frame, down, false);
    true
}

/// 绘制圆角制表符（`╭` `╮` `╯` `╰`），两端精确接在相邻 `─` 与 `│` 的中心线上。
#[allow(clippy::too_many_arguments)]
fn draw_rounded(
    frame: &mut Frame<'_>,
    c: char,
    (x0, y0, x1, y1): (f32, f32, f32, f32),
    (cx, cy): (f32, f32),
    light: f32,
    scale: f32,
    color: Color,
    clip: Rect,
) {
    let mid_x = (cx - (light * 0.5).floor() + light * 0.5) / scale;
    let mid_y = (cy - (light * 0.5).floor() + light * 0.5) / scale;
    let (lx, rx, ty, by) = (x0 / scale, x1 / scale, y0 / scale, y1 / scale);
    let r = (rx - mid_x)
        .min(mid_x - lx)
        .min(by - mid_y)
        .min(mid_y - ty)
        .max(0.5);

    let (arc_cx, arc_cy, a0, a1, h_end, v_end) = match c {
        // ╭：下 + 右
        '\u{256d}' => (
            mid_x + r,
            mid_y + r,
            std::f32::consts::PI,
            1.5 * std::f32::consts::PI,
            (rx, mid_y),
            (mid_x, by),
        ),
        // ╮：下 + 左
        '\u{256e}' => (
            mid_x - r,
            mid_y + r,
            1.5 * std::f32::consts::PI,
            2.0 * std::f32::consts::PI,
            (lx, mid_y),
            (mid_x, by),
        ),
        // ╯：上 + 左
        '\u{256f}' => (
            mid_x - r,
            mid_y - r,
            0.0,
            0.5 * std::f32::consts::PI,
            (lx, mid_y),
            (mid_x, ty),
        ),
        // ╰：上 + 右
        _ => (
            mid_x + r,
            mid_y - r,
            0.5 * std::f32::consts::PI,
            std::f32::consts::PI,
            (rx, mid_y),
            (mid_x, ty),
        ),
    };
    let mut points = Vec::with_capacity(ARC_STEPS + 3);
    points.push(v_end);
    for i in 0..=ARC_STEPS {
        let t = i as f32 / ARC_STEPS as f32;
        let a = a0 + (a1 - a0) * t;
        points.push((arc_cx + r * a.cos(), arc_cy + r * a.sin()));
    }
    points.push(h_end);
    // ╭/╯ 的起点在垂直臂、终点在水平臂；╮/╰ 角度递增方向相反，两端对调使折线连续。
    if matches!(c, '\u{256e}' | '\u{2570}') {
        points[0] = h_end;
        *points.last_mut().unwrap() = v_end;
    }
    let strokes: Vec<Stroke> = points
        .windows(2)
        .filter(|pair| pair[0] != pair[1])
        .map(|pair| Stroke::Line(pair[0].0, pair[0].1, pair[1].0, pair[1].1))
        .collect();
    let cell_clip = clip.intersect(Rect::new(lx, ty, rx - lx, by - ty));
    frame.stroke(&strokes, light / scale, color, cell_clip);
}

/// 虚线制表符：（是否水平，段数，是否粗线）。
fn dashed(c: char) -> Option<(bool, usize, bool)> {
    Some(match c {
        '\u{2504}' => (true, 3, false),
        '\u{2505}' => (true, 3, true),
        '\u{2506}' => (false, 3, false),
        '\u{2507}' => (false, 3, true),
        '\u{2508}' => (true, 4, false),
        '\u{2509}' => (true, 4, true),
        '\u{250a}' => (false, 4, false),
        '\u{250b}' => (false, 4, true),
        '\u{254c}' => (true, 2, false),
        '\u{254d}' => (true, 2, true),
        '\u{254e}' => (false, 2, false),
        '\u{254f}' => (false, 2, true),
        _ => return None,
    })
}

/// 返回正交制表符的四条臂 `[左, 右, 上, 下]`。
fn arms(c: char) -> Option<[Arm; 4]> {
    use Arm::{Double as D, Heavy as H, Light as L, None as N};
    Some(match c {
        '\u{2500}' => [L, L, N, N], // ─
        '\u{2501}' => [H, H, N, N], // ━
        '\u{2502}' => [N, N, L, L], // │
        '\u{2503}' => [N, N, H, H], // ┃
        '\u{250c}' => [N, L, N, L], // ┌
        '\u{250d}' => [N, H, N, L], // ┍
        '\u{250e}' => [N, L, N, H], // ┎
        '\u{250f}' => [N, H, N, H], // ┏
        '\u{2510}' => [L, N, N, L], // ┐
        '\u{2511}' => [H, N, N, L], // ┑
        '\u{2512}' => [L, N, N, H], // ┒
        '\u{2513}' => [H, N, N, H], // ┓
        '\u{2514}' => [N, L, L, N], // └
        '\u{2515}' => [N, H, L, N], // ┕
        '\u{2516}' => [N, L, H, N], // ┖
        '\u{2517}' => [N, H, H, N], // ┗
        '\u{2518}' => [L, N, L, N], // ┘
        '\u{2519}' => [H, N, L, N], // ┙
        '\u{251a}' => [L, N, H, N], // ┚
        '\u{251b}' => [H, N, H, N], // ┛
        '\u{251c}' => [N, L, L, L], // ├
        '\u{251d}' => [N, H, L, L], // ┝
        '\u{251e}' => [N, L, H, L], // ┞
        '\u{251f}' => [N, L, L, H], // ┟
        '\u{2520}' => [N, L, H, H], // ┠
        '\u{2521}' => [N, H, H, L], // ┡
        '\u{2522}' => [N, H, L, H], // ┢
        '\u{2523}' => [N, H, H, H], // ┣
        '\u{2524}' => [L, N, L, L], // ┤
        '\u{2525}' => [H, N, L, L], // ┥
        '\u{2526}' => [L, N, H, L], // ┦
        '\u{2527}' => [L, N, L, H], // ┧
        '\u{2528}' => [L, N, H, H], // ┨
        '\u{2529}' => [H, N, H, L], // ┩
        '\u{252a}' => [H, N, L, H], // ┪
        '\u{252b}' => [H, N, H, H], // ┫
        '\u{252c}' => [L, L, N, L], // ┬
        '\u{252d}' => [H, L, N, L], // ┭
        '\u{252e}' => [L, H, N, L], // ┮
        '\u{252f}' => [H, H, N, L], // ┯
        '\u{2530}' => [L, L, N, H], // ┰
        '\u{2531}' => [H, L, N, H], // ┱
        '\u{2532}' => [L, H, N, H], // ┲
        '\u{2533}' => [H, H, N, H], // ┳
        '\u{2534}' => [L, L, L, N], // ┴
        '\u{2535}' => [H, L, L, N], // ┵
        '\u{2536}' => [L, H, L, N], // ┶
        '\u{2537}' => [H, H, L, N], // ┷
        '\u{2538}' => [L, L, H, N], // ┸
        '\u{2539}' => [H, L, H, N], // ┹
        '\u{253a}' => [L, H, H, N], // ┺
        '\u{253b}' => [H, H, H, N], // ┻
        '\u{253c}' => [L, L, L, L], // ┼
        '\u{253d}' => [H, L, L, L], // ┽
        '\u{253e}' => [L, H, L, L], // ┾
        '\u{253f}' => [H, H, L, L], // ┿
        '\u{2540}' => [L, L, H, L], // ╀
        '\u{2541}' => [L, L, L, H], // ╁
        '\u{2542}' => [L, L, H, H], // ╂
        '\u{2543}' => [H, L, H, L], // ╃
        '\u{2544}' => [L, H, H, L], // ╄
        '\u{2545}' => [H, L, L, H], // ╅
        '\u{2546}' => [L, H, L, H], // ╆
        '\u{2547}' => [H, H, H, L], // ╇
        '\u{2548}' => [H, H, L, H], // ╈
        '\u{2549}' => [H, L, H, H], // ╉
        '\u{254a}' => [L, H, H, H], // ╊
        '\u{254b}' => [H, H, H, H], // ╋
        '\u{2550}' => [D, D, N, N], // ═
        '\u{2551}' => [N, N, D, D], // ║
        '\u{2552}' => [N, D, N, L], // ╒
        '\u{2553}' => [N, L, N, D], // ╓
        '\u{2554}' => [N, D, N, D], // ╔
        '\u{2555}' => [D, N, N, L], // ╕
        '\u{2556}' => [L, N, N, D], // ╖
        '\u{2557}' => [D, N, N, D], // ╗
        '\u{2558}' => [N, D, L, N], // ╘
        '\u{2559}' => [N, L, D, N], // ╙
        '\u{255a}' => [N, D, D, N], // ╚
        '\u{255b}' => [D, N, L, N], // ╛
        '\u{255c}' => [L, N, D, N], // ╜
        '\u{255d}' => [D, N, D, N], // ╝
        '\u{255e}' => [N, D, L, L], // ╞
        '\u{255f}' => [N, L, D, D], // ╟
        '\u{2560}' => [N, D, D, D], // ╠
        '\u{2561}' => [D, N, L, L], // ╡
        '\u{2562}' => [L, N, D, D], // ╢
        '\u{2563}' => [D, N, D, D], // ╣
        '\u{2564}' => [D, D, N, L], // ╤
        '\u{2565}' => [L, L, N, D], // ╥
        '\u{2566}' => [D, D, N, D], // ╦
        '\u{2567}' => [D, D, L, N], // ╧
        '\u{2568}' => [L, L, D, N], // ╨
        '\u{2569}' => [D, D, D, N], // ╩
        '\u{256a}' => [D, D, L, L], // ╪
        '\u{256b}' => [L, L, D, D], // ╫
        '\u{256c}' => [D, D, D, D], // ╬
        '\u{2574}' => [L, N, N, N], // ╴
        '\u{2575}' => [N, N, L, N], // ╵
        '\u{2576}' => [N, L, N, N], // ╶
        '\u{2577}' => [N, N, N, L], // ╷
        '\u{2578}' => [H, N, N, N], // ╸
        '\u{2579}' => [N, N, H, N], // ╹
        '\u{257a}' => [N, H, N, N], // ╺
        '\u{257b}' => [N, N, N, H], // ╻
        '\u{257c}' => [L, H, N, N], // ╼
        '\u{257d}' => [N, N, L, H], // ╽
        '\u{257e}' => [H, L, N, N], // ╾
        '\u{257f}' => [N, N, H, L], // ╿
        _ => return None,
    })
}
