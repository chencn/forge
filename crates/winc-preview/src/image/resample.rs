//! 缩小幅度不足一半时使用的滤波：可分离的 Catmull-Rom，按缩小倍数加宽。
//!
//! 每个新像素取它周围一片原像素的加权和，权重按每个新像素各自归一化，落在图外的原像素不参与。
//! 颜色乘不透明度之后再滤波，最后除回，透明边缘不会出现深色或亮色的边。

use std::thread;

use super::{PARALLEL_MIN, Pixels};

/// 一个新像素在一条轴上用到的原像素：起点和个数，权重在 [`Axis::weights`] 中。
#[derive(Clone, Copy)]
struct Tap {
    start: usize,
    len: usize,
}

/// 一条轴上全部新像素的取样：每个新像素占 `stride` 个权重，只有前 `len` 个有效。
struct Axis {
    taps: Vec<Tap>,
    stride: usize,
    weights: Vec<f32>,
}

/// 滤波核的半宽，单位为新像素间距。
const REACH: f64 = 2.0;

/// Catmull-Rom 核（a = -0.5）在 `x` 处的值。
fn kernel(x: f64) -> f64 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

impl Axis {
    /// 把 `from` 个原像素缩成 `to` 个新像素的取样。两者相等时每个新像素原样取同一位置的原像素。
    fn new(from: usize, to: usize) -> Self {
        let scale = from as f64 / to as f64;
        let reach = REACH * scale.max(1.0);
        // 第 `i` 个新像素的中心（原像素坐标）和有效的原像素范围（含两端）。
        let window = |i: usize| {
            let center = (i as f64 + 0.5) * scale - 0.5;
            let lo = (center - reach).ceil().max(0.0) as usize;
            let hi = ((center + reach).floor() as usize).min(from - 1);
            (center, lo, hi)
        };
        let taps: Vec<Tap> = (0..to)
            .map(|i| {
                let (_, lo, hi) = window(i);
                Tap {
                    start: lo,
                    len: hi + 1 - lo,
                }
            })
            .collect();
        let stride = taps.iter().map(|t| t.len).max().unwrap_or(1);
        let mut weights = vec![0.0; to * stride];
        for (i, (tap, row)) in taps
            .iter()
            .zip(weights.chunks_exact_mut(stride))
            .enumerate()
        {
            let (center, ..) = window(i);
            let at = |k: usize| kernel((tap.start as f64 + k as f64 - center) / scale.max(1.0));
            let sum: f64 = (0..tap.len).map(at).sum();
            for (k, w) in row[..tap.len].iter_mut().enumerate() {
                *w = (at(k) / sum) as f32;
            }
        }
        Self {
            taps,
            stride,
            weights,
        }
    }

    /// 新像素 `i` 的权重，与 `taps[i]` 指向的原像素一一对应。
    fn weights(&self, i: usize) -> &[f32] {
        &self.weights[i * self.stride..i * self.stride + self.taps[i].len]
    }

    /// 沿这条轴滤波一行预乘的像素 `line`，结果写入 `out`。
    fn filter(&self, line: &[[f32; 4]], out: &mut [[f32; 4]]) {
        for (i, (px, tap)) in out.iter_mut().zip(&self.taps).enumerate() {
            let mut sum = [0.0f32; 4];
            for (w, p) in self
                .weights(i)
                .iter()
                .zip(&line[tap.start..tap.start + tap.len])
            {
                for (s, c) in sum.iter_mut().zip(p) {
                    *s += w * c;
                }
            }
            *px = sum;
        }
    }
}

/// 缩小到 `width` × `height` 像素并返回。不满足下面的条件时返回 `None`，调用方改用平均的缩小。
///
/// 条件：两边都不大于原图、不是两边都相等，且都大于原图的一半。缩小得更多时，平均已经够用，也
/// 更快。没有缩小的一边的像素原样保留。
pub(super) fn downscaled(src: &Pixels, width: u32, height: u32) -> Option<Pixels> {
    let (w, h) = (width.max(1) as usize, height.max(1) as usize);
    let (sw, sh) = (src.width as usize, src.height as usize);
    if w > sw || h > sh || (w, h) == (sw, sh) || w * 2 <= sw || h * 2 <= sh {
        return None;
    }
    let (columns, lines) = (Axis::new(sw, w), Axis::new(sh, h));
    let mut rgba = vec![0u8; w * h * 4];
    let threads = if sw * sh < PARALLEL_MIN {
        1
    } else {
        thread::available_parallelism().map_or(1, |n| n.get().min(8))
    };
    let rows_each = h.div_ceil(threads);
    thread::scope(|scope| {
        for (i, chunk) in rgba.chunks_mut(rows_each * w * 4).enumerate() {
            let (columns, lines) = (&columns, &lines);
            let mut job = move || rows(src, (columns, lines), i * rows_each, chunk);
            if threads == 1 {
                job();
            } else {
                scope.spawn(job);
            }
        }
    });
    Some(Pixels {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}

/// 计算结果中从第 `first` 行开始的若干行，填满 `out`。
///
/// 先沿横向滤波用到的原像素行，只留纵向取样窗口内的几行，再沿纵向滤波成新的一行。
fn rows(src: &Pixels, (columns, lines): (&Axis, &Axis), first: usize, out: &mut [u8]) {
    let sw = src.width as usize;
    let w = columns.taps.len();
    let mut premultiplied = vec![[0.0f32; 4]; sw];
    let mut ring = vec![[0.0f32; 4]; lines.stride * w];
    let mut sum = vec![[0.0f32; 4]; w];
    let mut next = lines.taps[first].start;
    for (row, line) in out.chunks_exact_mut(w * 4).enumerate() {
        let tap = lines.taps[first + row];
        for r in next.max(tap.start)..tap.start + tap.len {
            let source = &src.rgba[r * sw * 4..(r + 1) * sw * 4];
            for (p, q) in premultiplied.iter_mut().zip(source.as_chunks::<4>().0) {
                let a = f32::from(q[3]);
                *p = [
                    f32::from(q[0]) * a / 255.0,
                    f32::from(q[1]) * a / 255.0,
                    f32::from(q[2]) * a / 255.0,
                    a,
                ];
            }
            let slot = r % lines.stride;
            columns.filter(&premultiplied, &mut ring[slot * w..(slot + 1) * w]);
        }
        next = tap.start + tap.len;
        sum.fill([0.0; 4]);
        for (k, weight) in lines.weights(first + row).iter().enumerate() {
            let slot = (tap.start + k) % lines.stride;
            for (s, p) in sum.iter_mut().zip(&ring[slot * w..(slot + 1) * w]) {
                for (s, c) in s.iter_mut().zip(p) {
                    *s += weight * c;
                }
            }
        }
        for (px, s) in line.as_chunks_mut::<4>().0.iter_mut().zip(&sum) {
            *px = encode(*s);
        }
    }
}

/// 把滤波后预乘的 RGBA 还原成不预乘的 8 位像素：不透明度限制在 0..=255，预乘的颜色不超过它。
fn encode([r, g, b, a]: [f32; 4]) -> [u8; 4] {
    let alpha = a.clamp(0.0, 255.0);
    let a8 = alpha.round() as u8;
    if a8 == 0 {
        return [0; 4];
    }
    let color = |c: f32| (c.clamp(0.0, alpha) * 255.0 / alpha).round().min(255.0) as u8;
    [color(r), color(g), color(b), a8]
}
