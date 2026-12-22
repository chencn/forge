//! 应用图标集：lucide 线条图标与自定义 SVG，按 viewBox 路径矢量绘制。
//!
//! 描边和填充的颜色跟随调用方传入的 `color`。

use cpui_render::{Color, FillRule, Frame, LineCap, LineJoin, Path, Rect, StrokeStyle};

/// 用 SVG 路径数据构建 `cpui_render::Path`，同时把 viewBox 坐标缩放到屏幕坐标。
struct Builder {
    path: Path,
    scale: f32,
    ox: f32,
    oy: f32,
}

impl Builder {
    fn new(viewbox: f32, center: (f32, f32), size: f32) -> Self {
        let scale = size / viewbox;
        Builder {
            path: Path::new(),
            scale,
            ox: center.0 - size / 2.0,
            oy: center.1 - size / 2.0,
        }
    }

    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        (self.ox + x * self.scale, self.oy + y * self.scale)
    }

    fn move_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.path.move_to(x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let (x, y) = self.point(x, y);
        self.path.line_to(x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        let (cx, cy) = self.point(cx, cy);
        let (x, y) = self.point(x, y);
        self.path.quad_to(cx, cy, x, y);
    }

    fn cubic_to(&mut self, c1x: f32, c1y: f32, c2x: f32, c2y: f32, x: f32, y: f32) {
        let (c1x, c1y) = self.point(c1x, c1y);
        let (c2x, c2y) = self.point(c2x, c2y);
        let (x, y) = self.point(x, y);
        self.path.cubic_to(c1x, c1y, c2x, c2y, x, y);
    }

    fn close(&mut self) {
        self.path.close();
    }

    fn rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32) {
        let (x, y) = self.point(x, y);
        let rect = Rect::new(x, y, w * self.scale, h * self.scale);
        self.path.rounded_rect(rect, radius * self.scale);
    }

    fn circle(&mut self, cx: f32, cy: f32, radius: f32) {
        let (x, y) = self.point(cx, cy);
        let r = radius * self.scale;
        // 圆从当前子路径另起一段，否则 `Path::arc` 会把上一条路径的终点连到圆周上。
        self.path.move_to(x + r, y);
        self.path.arc((x, y), r, 0.0, std::f32::consts::PI);
        self.path
            .arc((x, y), r, std::f32::consts::PI, 2.0 * std::f32::consts::PI);
    }

    /// 解析 SVG 路径数据（支持 M/L/H/V/C/S/Q/T/A/Z 及小写相对命令）。
    fn parse(&mut self, data: &str) {
        let bytes = data.as_bytes();
        let mut i = 0usize;
        let (mut cx, mut cy) = (0.0f32, 0.0f32);
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        let mut last_ctrl: Option<(f32, f32)> = None;
        let mut last_cmd = '\0';
        let mut cmd = '\0';

        while i < bytes.len() {
            skip_sep(bytes, &mut i);
            if i >= bytes.len() {
                break;
            }
            if bytes[i].is_ascii_alphabetic() {
                cmd = bytes[i] as char;
                i += 1;
            }
            let relative = cmd.is_ascii_lowercase();
            let upper = cmd.to_ascii_uppercase();
            let ox = if relative { cx } else { 0.0 };
            let oy = if relative { cy } else { 0.0 };

            match upper {
                'M' => {
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    cx = ox + x;
                    cy = oy + y;
                    sx = cx;
                    sy = cy;
                    self.move_to(cx, cy);
                    last_ctrl = None;
                    last_cmd = 'M';
                    // 后面的数对按 L/l 继续处理。
                    cmd = if relative { 'l' } else { 'L' };
                }
                'L' => {
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    cx = ox + x;
                    cy = oy + y;
                    self.line_to(cx, cy);
                    last_ctrl = None;
                    last_cmd = 'L';
                }
                'H' => {
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    cx = ox + x;
                    self.line_to(cx, cy);
                    last_ctrl = None;
                    last_cmd = 'L';
                }
                'V' => {
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    cy = oy + y;
                    self.line_to(cx, cy);
                    last_ctrl = None;
                    last_cmd = 'L';
                }
                'C' => {
                    let Some(x1) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y1) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(x2) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y2) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    let (c1x, c1y) = (ox + x1, oy + y1);
                    let (c2x, c2y) = (ox + x2, oy + y2);
                    cx = ox + x;
                    cy = oy + y;
                    self.cubic_to(c1x, c1y, c2x, c2y, cx, cy);
                    last_ctrl = Some((c2x, c2y));
                    last_cmd = 'C';
                }
                'S' => {
                    let Some(x2) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y2) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    let (c1x, c1y) = match (last_cmd, last_ctrl) {
                        ('C' | 'S', Some((px, py))) => (2.0 * cx - px, 2.0 * cy - py),
                        _ => (cx, cy),
                    };
                    let (c2x, c2y) = (ox + x2, oy + y2);
                    cx = ox + x;
                    cy = oy + y;
                    self.cubic_to(c1x, c1y, c2x, c2y, cx, cy);
                    last_ctrl = Some((c2x, c2y));
                    last_cmd = 'S';
                }
                'Q' => {
                    let Some(qx) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(qy) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    let (ccx, ccy) = (ox + qx, oy + qy);
                    cx = ox + x;
                    cy = oy + y;
                    self.quad_to(ccx, ccy, cx, cy);
                    last_ctrl = Some((ccx, ccy));
                    last_cmd = 'Q';
                }
                'T' => {
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    let (ccx, ccy) = match (last_cmd, last_ctrl) {
                        ('Q' | 'T', Some((px, py))) => (2.0 * cx - px, 2.0 * cy - py),
                        _ => (cx, cy),
                    };
                    cx = ox + x;
                    cy = oy + y;
                    self.quad_to(ccx, ccy, cx, cy);
                    last_ctrl = Some((ccx, ccy));
                    last_cmd = 'T';
                }
                'A' => {
                    let Some(rx) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(ry) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(rot) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(large) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(sweep) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(x) = number(bytes, &mut i) else {
                        break;
                    };
                    let Some(y) = number(bytes, &mut i) else {
                        break;
                    };
                    let nx = ox + x;
                    let ny = oy + y;
                    self.arc_to(cx, cy, rx, ry, rot, large != 0.0, sweep != 0.0, nx, ny);
                    cx = nx;
                    cy = ny;
                    last_ctrl = None;
                    last_cmd = 'A';
                }
                'Z' => {
                    self.close();
                    cx = sx;
                    cy = sy;
                    last_ctrl = None;
                    last_cmd = 'Z';
                    cmd = '\0';
                }
                _ => break,
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn arc_to(
        &mut self,
        x0: f32,
        y0: f32,
        rx: f32,
        ry: f32,
        rotation_deg: f32,
        large_arc: bool,
        sweep: bool,
        x1: f32,
        y1: f32,
    ) {
        let rx = rx.abs();
        let ry = ry.abs();
        if rx < 1e-6 || ry < 1e-6 || (x0 - x1).abs() < 1e-6 && (y0 - y1).abs() < 1e-6 {
            self.line_to(x1, y1);
            return;
        }
        let phi = rotation_deg.to_radians();
        let (sin_phi, cos_phi) = phi.sin_cos();
        let dx = (x0 - x1) / 2.0;
        let dy = (y0 - y1) / 2.0;
        let x1p = cos_phi * dx + sin_phi * dy;
        let y1p = -sin_phi * dx + cos_phi * dy;
        let mut rx2 = rx * rx;
        let mut ry2 = ry * ry;
        let lambda = x1p * x1p / rx2 + y1p * y1p / ry2;
        if lambda > 1.0 {
            let s = lambda.sqrt();
            rx2 *= s;
            ry2 *= s;
        }
        let (rx, ry) = (rx2.sqrt(), ry2.sqrt());
        let num = (rx2 * ry2 - rx2 * y1p * y1p - ry2 * x1p * x1p).max(0.0);
        let den = rx2 * y1p * y1p + ry2 * x1p * x1p;
        let coef = if den > 0.0 {
            let sign = if large_arc == sweep { -1.0 } else { 1.0 };
            sign * (num / den).sqrt()
        } else {
            0.0
        };
        let cxp = coef * (rx * y1p / ry);
        let cyp = coef * (-ry * x1p / rx);
        let cx = cos_phi * cxp - sin_phi * cyp + (x0 + x1) / 2.0;
        let cy = sin_phi * cxp + cos_phi * cyp + (y0 + y1) / 2.0;
        let angle = |ux: f32, uy: f32, vx: f32, vy: f32| -> f32 {
            let dot = ux * vx + uy * vy;
            let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
            let mut a = (dot / len).clamp(-1.0, 1.0).acos();
            if ux * vy - uy * vx < 0.0 {
                a = -a;
            }
            a
        };
        let ux = (x1p - cxp) / rx;
        let uy = (y1p - cyp) / ry;
        let vx = (-x1p - cxp) / rx;
        let vy = (-y1p - cyp) / ry;
        let theta1 = angle(1.0, 0.0, ux, uy);
        let mut delta = angle(ux, uy, vx, vy);
        if !sweep && delta > 0.0 {
            delta -= 2.0 * std::f32::consts::PI;
        } else if sweep && delta < 0.0 {
            delta += 2.0 * std::f32::consts::PI;
        }
        let segments = ((delta.abs() / (std::f32::consts::FRAC_PI_2)).ceil() as usize).max(1);
        let step = delta / segments as f32;
        let alpha = 4.0 / 3.0 * (step / 4.0).tan();
        let mut t = theta1;
        for _ in 0..segments {
            let t2 = t + step;
            let (sin1, cos1) = t.sin_cos();
            let (sin2, cos2) = t2.sin_cos();
            let p1 = (cos1, sin1);
            let p2 = (cos2, sin2);
            let c1 = (p1.0 - alpha * p1.1, p1.1 + alpha * p1.0);
            let c2 = (p2.0 + alpha * p2.1, p2.1 - alpha * p2.0);
            let map = |(x, y): (f32, f32)| -> (f32, f32) {
                let xr = rx * x;
                let yr = ry * y;
                (
                    cos_phi * xr - sin_phi * yr + cx,
                    sin_phi * xr + cos_phi * yr + cy,
                )
            };
            let (c1x, c1y) = map(c1);
            let (c2x, c2y) = map(c2);
            let (ex, ey) = map(p2);
            self.cubic_to(c1x, c1y, c2x, c2y, ex, ey);
            t = t2;
        }
    }
}

fn skip_sep(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && (bytes[*i].is_ascii_whitespace() || bytes[*i] == b',') {
        *i += 1;
    }
}

fn number(bytes: &[u8], i: &mut usize) -> Option<f32> {
    skip_sep(bytes, i);
    let start = *i;
    if *i < bytes.len() && (bytes[*i] == b'+' || bytes[*i] == b'-') {
        *i += 1;
    }
    let mut digits = false;
    while *i < bytes.len() && bytes[*i].is_ascii_digit() {
        *i += 1;
        digits = true;
    }
    if *i < bytes.len() && bytes[*i] == b'.' {
        *i += 1;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
            digits = true;
        }
    }
    if !digits {
        *i = start;
        return None;
    }
    if *i < bytes.len() && (bytes[*i] == b'e' || bytes[*i] == b'E') {
        let save = *i;
        *i += 1;
        if *i < bytes.len() && (bytes[*i] == b'+' || bytes[*i] == b'-') {
            *i += 1;
        }
        let exp_start = *i;
        while *i < bytes.len() && bytes[*i].is_ascii_digit() {
            *i += 1;
        }
        if *i == exp_start {
            *i = save;
        }
    }
    std::str::from_utf8(&bytes[start..*i]).ok()?.parse().ok()
}

fn stroke(
    frame: &mut Frame<'_>,
    data: &str,
    viewbox: f32,
    center: (f32, f32),
    size: f32,
    stroke_vb: f32,
    color: Color,
    clip: Rect,
) {
    let mut b = Builder::new(viewbox, center, size);
    b.parse(data);
    let style = StrokeStyle::new(stroke_vb * size / viewbox)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

fn fill(
    frame: &mut Frame<'_>,
    data: &str,
    viewbox: f32,
    center: (f32, f32),
    size: f32,
    even_odd: bool,
    color: Color,
    clip: Rect,
) {
    let mut b = Builder::new(viewbox, center, size);
    b.parse(data);
    let rule = if even_odd {
        FillRule::EvenOdd
    } else {
        FillRule::NonZero
    };
    frame.fill_path(&b.path, rule, color, clip);
}

// ---------------------------------------------------------------------------
// 自定义字形（viewBox 20，18px 档）
// ---------------------------------------------------------------------------

/// 工程：一只带提手的文件夹轮廓。
pub fn project(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M10.5199 5.57617L10.7285 5.75H11H17C17.6904 5.75 18.25 6.30964 18.25 7V15.1667C18.25 16.0671 17.553 16.75 16.75 16.75H3.25C2.44705 16.75 1.75 16.0671 1.75 15.1667V4.83333C1.75 3.93294 2.44705 3.25 3.25 3.25H7.63795C7.69643 3.25 7.75307 3.2705 7.798 3.30794L10.5199 5.57617Z",
        20.0,
        center,
        size,
        1.5,
        color,
        clip,
    );
}

/// 提交：一条主干穿过一枚节点。
pub fn commit(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    fill(
        frame,
        "M19.25 9.25C19.6642 9.25 20 9.58579 20 10C20 10.4142 19.6642 10.75 19.25 10.75L13.9298 10.75C13.5787 12.6006 11.9528 14 10 14C8.04721 14 6.42125 12.6006 6.0702 10.75L0.75 10.75C0.335787 10.75 -1.92951e-07 10.4142 -1.74846e-07 10C-1.5674e-07 9.58579 0.335787 9.25 0.75 9.25L6.0702 9.25C6.42125 7.39935 8.04721 6 10 6C11.9528 6 13.5787 7.39935 13.9298 9.25L19.25 9.25ZM10 12.5C11.3807 12.5 12.5 11.3807 12.5 10C12.5 8.61929 11.3807 7.5 10 7.5C8.61929 7.5 7.5 8.61929 7.5 10C7.5 11.3807 8.61929 12.5 10 12.5Z",
        20.0,
        center,
        size,
        true,
        color,
        clip,
    );
}

/// 版本控制：三枚节点接成的分支图。
pub fn vcs(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    fill(
        frame,
        "M7.5 4.5C7.5 5.60457 6.60457 6.5 5.5 6.5C4.39543 6.5 3.5 5.60457 3.5 4.5C3.5 3.39543 4.39543 2.5 5.5 2.5C6.60457 2.5 7.5 3.39543 7.5 4.5ZM9 4.5C9 6.17556 7.82259 7.57612 6.25 7.91946L6.25 13.25H9.5C10.2092 13.25 10.7035 13.2496 11.0904 13.2232C11.4706 13.1973 11.692 13.1487 11.861 13.0787C12.4124 12.8504 12.8504 12.4124 13.0787 11.861C13.1487 11.692 13.1973 11.4706 13.2232 11.0904C13.244 10.7848 13.2487 10.4121 13.2497 9.91939C11.6773 9.57594 10.5 8.17546 10.5 6.5C10.5 4.567 12.067 3 14 3C15.933 3 17.5 4.567 17.5 6.5C17.5 8.17565 16.3225 9.57626 14.7498 9.91951C14.7488 10.4185 14.7439 10.8379 14.7197 11.1925C14.6886 11.6491 14.6229 12.0528 14.4645 12.4351C14.0839 13.3539 13.3539 14.0839 12.4351 14.4645C12.0528 14.6229 11.6491 14.6886 11.1925 14.7197C10.7485 14.75 10.203 14.75 9.52664 14.75H9.5H6.25V18C6.25 18.4142 5.91421 18.75 5.5 18.75C5.08579 18.75 4.75 18.4142 4.75 18L4.75 7.91946C3.17741 7.57612 2 6.17556 2 4.5C2 2.567 3.567 1 5.5 1C7.433 1 9 2.567 9 4.5ZM16 6.5C16 7.60457 15.1046 8.5 14 8.5C12.8954 8.5 12 7.60457 12 6.5C12 5.39543 12.8954 4.5 14 4.5C15.1046 4.5 16 5.39543 16 6.5Z",
        20.0,
        center,
        size,
        true,
        color,
        clip,
    );
}

/// 搜索：一圈镜片接一根手柄。
pub fn search(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    fill(
        frame,
        "M14.5 9C14.5 12.0376 12.0376 14.5 9 14.5C5.96243 14.5 3.5 12.0376 3.5 9C3.5 5.96243 5.96243 3.5 9 3.5C12.0376 3.5 14.5 5.96243 14.5 9ZM13.3584 14.478C12.1625 15.4307 10.6478 16 9 16C5.13401 16 2 12.866 2 9C2 5.13401 5.13401 2 9 2C12.866 2 16 5.13401 16 9C16 10.6478 15.4307 12.1625 14.478 13.3584C14.5086 13.3812 14.5379 13.4065 14.5657 13.4343L18.5657 17.4343C18.8781 17.7467 18.8781 18.2533 18.5657 18.5657C18.2533 18.8781 17.7467 18.8781 17.4343 18.5657L13.4343 14.5657C13.4065 14.5379 13.3812 14.5086 13.3584 14.478Z",
        20.0,
        center,
        size,
        true,
        color,
        clip,
    );
}

// ---------------------------------------------------------------------------
// lucide 线条图标（viewBox 24，描边 2）
// ---------------------------------------------------------------------------

/// 侧栏开关（lucide `PanelLeft`）。
pub fn panel_left(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(24.0, center, size);
    b.rounded_rect(3.0, 3.0, 18.0, 18.0, 2.0);
    b.parse("M9 3v18");
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 活动栏终端（lucide `SquareTerminal`）。
pub fn square_terminal(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    let mut b = Builder::new(24.0, center, size);
    b.rounded_rect(3.0, 3.0, 18.0, 18.0, 2.0);
    b.parse("M7 11l2-2-2-2M11 13h4");
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 运行配置选择器的终端图标（lucide `Terminal`）。
pub fn terminal(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M4 17l6-6-6-6M12 19h8",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 活动栏运行（lucide `Play`，空心圆角三角；路径取 lucide-react 1.52.0 原文）。
pub fn play_outline(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    stroke(
        frame,
        "M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 设置（lucide `Settings`，lucide-react 1.52.0）。
pub fn settings(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(24.0, center, size);
    b.parse("M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915");
    b.circle(12.0, 12.0, 3.0);
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 齿轮（lucide `Cog`），Maven 工具窗「生命周期」分组用。
///
/// 与 [`settings`] 的圆角齿轮不同：这是圆圈加十二根短辐条。
pub fn cog(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(24.0, center, size);
    b.parse(
        "M11 10.27L7 3.34M11 13.73L7 20.66M12 22v-2M12 2v2M14 12h8M17 20.66l-1-1.73M17 3.34l-1 1.73M2 12h2M20.66 17l-1.73-1M20.66 7l-1.73 1M3.34 17l1.73-1M3.34 7l1.73 1",
    );
    b.circle(12.0, 12.0, 2.0);
    b.circle(12.0, 12.0, 8.0);
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 下拉箭头（lucide `ChevronDown`）。
pub fn chevron_down(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    stroke(frame, "M6 9l6 6 6-6", 24.0, center, size, 2.0, color, clip);
}

/// 右向箭头（lucide `ChevronRight`）。
pub fn chevron_right(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    stroke(frame, "m9 18 6-6-6-6", 24.0, center, size, 2.0, color, clip);
}

/// 向上箭头（lucide `ArrowUp`，lucide-react 1.52.0；终端/运行查找条）。
pub fn arrow_up(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "m5 12 7-7 7 7M12 19V5",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 向下箭头（lucide `ArrowDown`，lucide-react 1.52.0；终端/运行查找条）。
pub fn arrow_down(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M12 5v14M19 12l-7 7-7-7",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 分支（lucide `GitBranch`，lucide-react 1.52.0）。
pub fn git_branch(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(24.0, center, size);
    b.parse("M15 6a9 9 0 0 0-9 9V3");
    b.circle(18.0, 6.0, 3.0);
    b.circle(6.0, 18.0, 3.0);
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 新建文件（lucide `FilePlus`，lucide-react 1.52.0）。
pub fn file_plus(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2zM14 2v5a1 1 0 0 0 1 1h5M9 15h6M12 18v-6",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 新建目录（lucide `FolderPlus`）。
pub fn folder_plus(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M12 10v6M9 13h6M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 刷新（lucide `RefreshCw`）。
pub fn refresh_cw(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8M21 3v5h-5M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16M8 16H3v5",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 扳手（lucide `Wrench`），运行配置下拉底部「编辑程序配置」用。
pub fn wrench(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 更多（lucide `MoreVertical`，三个圆点）。
///
/// lucide 里是 `r=1` 的圆加 `stroke-width:2` 的描边，涂满后外沿是半径 2 的圆点。
pub fn more_vertical(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    let mut b = Builder::new(24.0, center, size);
    b.circle(12.0, 5.0, 2.0);
    b.circle(12.0, 12.0, 2.0);
    b.circle(12.0, 19.0, 2.0);
    frame.fill_path(&b.path, FillRule::NonZero, color, clip);
}

/// 历史 / 日志（lucide `History`）。
pub fn history(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5M12 7v5l4 2",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

// ---------------------------------------------------------------------------
// Java / expui 风格实心图标
// ---------------------------------------------------------------------------

/// 运行按钮的实心绿三角，viewBox 16。
pub fn run_solid(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    fill(
        frame,
        "M13.5 7.13397C14.1667 7.51888 14.1667 8.48112 13.5 8.86602L4.5 14.0622C3.83333 14.4471 3 13.966 3 13.1962L3 2.80385C3 2.03405 3.83333 1.55292 4.5 1.93782L13.5 7.13397Z",
        16.0,
        center,
        size,
        false,
        color,
        clip,
    );
}

/// 重跑按钮的实心图标，viewBox 16：箭头与环形外圈同色。
pub fn rerun_solid(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    rerun_two(frame, center, size, color, color, clip);
}

/// 重跑图标的两色版本：箭头与环形外圈分开上色，箭头绿、外圈灰。
pub fn rerun_two(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    arrow: Color,
    arc: Color,
    clip: Rect,
) {
    fill(
        frame,
        "M10 9.50217C10 9.10959 10.4317 8.87015 10.7647 9.07801L14.7667 11.5758C15.0804 11.7716 15.0804 12.2284 14.7667 12.4242L10.7647 14.922C10.4317 15.1299 10 14.8904 10 14.4978V9.50217Z",
        16.0,
        center,
        size,
        false,
        arrow,
        clip,
    );
    fill(
        frame,
        "M14 1.5C14 1.22386 13.7761 1 13.5 1C13.2239 1 13 1.22386 13 1.5V4.68235C11.9256 3.06631 10.0877 2 8 2C4.68629 2 2 4.68629 2 8C2 11.3137 4.68629 14 8 14V13C5.23858 13 3 10.7614 3 8C3 5.23858 5.23858 3 8 3C9.63527 3 11.0878 3.78495 12.0005 5H9.5C9.22386 5 9 5.22386 9 5.5C9 5.77614 9.22386 6 9.5 6H14V1.5Z",
        16.0,
        center,
        size,
        true,
        arc,
        clip,
    );
}

/// 滚动到末尾，viewBox 16：左侧三横线 + 向下箭头。
pub fn scroll_to_end(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    stroke(
        frame,
        "M1.5 3.5H5.5M1.5 8H5.5M1.5 12.5H14.5",
        16.0,
        center,
        size,
        1.0,
        color,
        clip,
    );
    fill(
        frame,
        "M11.5 3C11.7761 3 12 3.22386 12 3.5L12 9.29291L14.1465 7.14646C14.3417 6.95119 14.6583 6.9512 14.8536 7.14646C15.0488 7.34172 15.0488 7.65831 14.8536 7.85357L11.8536 10.8536C11.6583 11.0488 11.3417 11.0488 11.1464 10.8536L8.14648 7.85356C7.95121 7.6583 7.95122 7.34172 8.14648 7.14646C8.34174 6.9512 8.65832 6.9512 8.85358 7.14646L11 9.29289L11 3.5C11 3.22386 11.2239 3 11.5 3Z",
        16.0,
        center,
        size,
        true,
        color,
        clip,
    );
}

/// 停止按钮的实心圆角方块，viewBox 16。
pub fn stop_solid(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(16.0, center, size);
    b.rounded_rect(2.5, 2.5, 11.0, 11.0, 1.5);
    frame.fill_path(&b.path, FillRule::NonZero, color, clip);
}

/// 停止按钮的空心方块（lucide `Square`，lucide-react 1.52.0）。
pub fn stop_outline(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    stroke(
        frame,
        "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 停止方块的实心灰版本，停用状态使用 `fill: currentColor`。
pub fn stop_filled(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let data = "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2Z";
    fill(frame, data, 24.0, center, size, false, color, clip);
    stroke(frame, data, 24.0, center, size, 2.0, color, clip);
}

/// 运行面板工具栏的查找图标（lucide `Search`）。
pub fn search_lucide(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    let mut b = Builder::new(24.0, center, size);
    b.parse("m21 21-4.34-4.34");
    b.circle(11.0, 11.0, 8.0);
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 加号（lucide `Plus`）。
pub fn plus(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M5 12h14M12 5v14",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 减号（lucide `Minus`）。
pub fn minus(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(frame, "M5 12h14", 24.0, center, size, 2.0, color, clip);
}

/// 关闭（lucide `X`）。
pub fn x(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M18 6 6 18M6 6l12 12",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 作为页签显示 / 最大化（lucide `Maximize2`）。
pub fn maximize_2(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M15 3h6v6M21 3l-7 7M3 21l7-7M9 21H3v-6",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 还原（lucide `Minimize2`）。
pub fn minimize_2(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "m14 10 7-7M20 10h-6V4M3 21l7-7M4 14h6v6",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 移回底部面板（lucide `PanelBottom`）。
pub fn panel_bottom(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    let mut b = Builder::new(24.0, center, size);
    b.rounded_rect(3.0, 3.0, 18.0, 18.0, 2.0);
    b.parse("M3 15h18");
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 面板在右侧（lucide `PanelRight`）。
pub fn panel_right(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(24.0, center, size);
    b.rounded_rect(3.0, 3.0, 18.0, 18.0, 2.0);
    b.parse("M15 3v18");
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 左右拆分（lucide `Columns2`，终端标题行拆分按钮）。
pub fn columns_2(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(24.0, center, size);
    b.rounded_rect(3.0, 3.0, 18.0, 18.0, 2.0);
    b.parse("M12 3v18");
    let style = StrokeStyle::new(2.0 * size / 24.0)
        .cap(LineCap::Round)
        .join(LineJoin::Round);
    frame.stroke_path(&b.path, style, color, clip);
}

/// 全部展开，viewBox 16，1.5 描边。
pub fn expand_all(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M4.5 5.5L8 2L11.5 5.5M4.5 10.5L8 14L11.5 10.5",
        16.0,
        center,
        size,
        1.5,
        color,
        clip,
    );
}

// ---------------------------------------------------------------------------
// 工程树头部的自定义图标（viewBox 16，填充或 1.5 描边）
// ---------------------------------------------------------------------------

/// 定位。
pub fn locate(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    fill(
        frame,
        "M8.5 5V2.02054C11.4149 2.26101 13.739 4.5851 13.9795 7.5H11C10.7239 7.5 10.5 7.72386 10.5 8C10.5 8.27614 10.7239 8.5 11 8.5H13.9795C13.739 11.4149 11.4149 13.739 8.5 13.9795V11C8.5 10.7239 8.27614 10.5 8 10.5C7.72386 10.5 7.5 10.7239 7.5 11V13.9795C4.5851 13.739 2.26101 11.4149 2.02054 8.5H5C5.27614 8.5 5.5 8.27614 5.5 8C5.5 7.72386 5.27614 7.5 5 7.5H2.02054C2.26101 4.5851 4.5851 2.26101 7.5 2.02054V5C7.5 5.27614 7.72386 5.5 8 5.5C8.27614 5.5 8.5 5.27614 8.5 5ZM1 8C1 4.13401 4.13401 1 8 1C11.866 1 15 4.13401 15 8C15 11.866 11.866 15 8 15C4.13401 15 1 11.866 1 8Z",
        16.0,
        center,
        size,
        true,
        color,
        clip,
    );
}

/// 全部折叠。
pub fn collapse_all(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    color: Color,
    clip: Rect,
) {
    stroke(
        frame,
        "M4.5 2.5L8 6L11.5 2.5M4.5 13.5L8 10L11.5 13.5",
        16.0,
        center,
        size,
        1.5,
        color,
        clip,
    );
}
// ---------------------------------------------------------------------------
// 运行配置类型图标
// ---------------------------------------------------------------------------

/// 按运行类型画图标：形状区分 24 种类型，颜色由调用方按类型传入。
///
/// 22 种使用 lucide 路径（24 网格、2 号笔宽），Maven 使用品牌字形，
/// Spring 使用 lucide 的 `Leaf`。
pub fn run_kind(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    size: f32,
    kind: crate::app::terminal::run::RunIconKind,
    color: Color,
    clip: Rect,
) {
    use crate::app::terminal::run::RunIconKind;
    let d = match kind {
        // lucide `Leaf`。
        RunIconKind::Spring => SPRING,
        RunIconKind::Npm => NPM,
        RunIconKind::Java => JAVA,
        // Maven 使用工具窗里的品牌字形，不另画字母 M。
        // Maven 图标按 13 号尺寸绘制，不额外放大。
        RunIconKind::Maven => return maven_size(frame, center, size, color, clip),
        RunIconKind::Gradle => GRADLE,
        RunIconKind::Go => GO,
        RunIconKind::Wails => WAILS,
        RunIconKind::Rust => RUST,
        RunIconKind::Python => PYTHON,
        RunIconKind::DotNet => DOTNET,
        RunIconKind::Clojure => CLOJURE,
        RunIconKind::Cpp => CPP,
        RunIconKind::Dart => DART,
        RunIconKind::Deno => DENO,
        RunIconKind::Elixir => ELIXIR,
        RunIconKind::Haskell => HASKELL,
        RunIconKind::Julia => JULIA,
        RunIconKind::Lua => LUA,
        RunIconKind::Php => PHP,
        RunIconKind::Ruby => RUBY,
        RunIconKind::Scala => SCALA,
        RunIconKind::Swift => SWIFT,
        RunIconKind::Zig => ZIG,
        RunIconKind::Shell => SHELL,
    };
    stroke(frame, d, 24.0, center, size, 2.0, color, clip);
}

// lucide 各图标的路径数据（24 网格）。多条子路径拼在一起，每条前补 `M0 0`：各条路径
// 各自从原点起算，拼进一条路径时相对命令的起点才不会跑到上一条的终点去。
// spring=Leaf npm=Package java=Coffee maven=MavenIcon
// gradle=Flame go=CircleDot wails=Monitor rust=Cog python=FileCode dotnet=Hexagon
// clojure=Braces cpp=Cpu dart=Smartphone deno=Waves elixir=Droplets haskell=Scroll
// julia=LineChart lua=Moon php=SquareCode ruby=Gem scala=Sigma swift=Bird zig=Zap shell=Terminal
const SPRING: &str = "M0 0M11 20a10 10 0 0 0 10-10 25.9 25.9 0 0 0-1.04-7.281 1 1 0 0 0-1.755-.325C15.833 5.5 13 5.5 9.8 6.1A7 7 0 0 0 11 20M0 0M2 21a5 5 0 0 1 2.911-4.544C7.613 15.212 8.351 15.24 11 13";
const NPM: &str = "M0 0M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73zM0 0M12 22V12M0 0M3.29 7L12 12L20.71 7M0 0m7.5 4.27 9 5.15";
const JAVA: &str = "M0 0M10 2v2M0 0M14 2v2M0 0M16 8a1 1 0 0 1 1 1v8a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1h14a4 4 0 1 1 0 8h-1M0 0M6 2v2";
const GRADLE: &str = "M0 0M12 3q1 4 4 6.5t3 5.5a1 1 0 0 1-14 0 5 5 0 0 1 1-3 1 1 0 0 0 5 0c0-2-1.5-3-1.5-5q0-2 2.5-4";
const GO: &str =
    "M0 0M13 12A1 1 0 1 1 11 12A1 1 0 1 1 13 12M0 0M22 12A10 10 0 1 1 2 12A10 10 0 1 1 22 12";
const WAILS: &str = "M0 0M4 3H20A2 2 0 0 1 22 5V15A2 2 0 0 1 20 17H4A2 2 0 0 1 2 15V5A2 2 0 0 1 4 3ZM0 0M8 21L16 21M0 0M12 17L12 21";
const RUST: &str = "M0 0M11 10.27 7 3.34M0 0m11 13.73-4 6.93M0 0M12 22v-2M0 0M12 2v2M0 0M14 12h8M0 0m17 20.66-1-1.73M0 0m17 3.34-1 1.73M0 0M2 12h2M0 0m20.66 17-1.73-1M0 0m20.66 7-1.73 1M0 0m3.34 17 1.73-1M0 0m3.34 7 1.73 1M0 0M14 12A2 2 0 1 1 10 12A2 2 0 1 1 14 12M0 0M20 12A8 8 0 1 1 4 12A8 8 0 1 1 20 12";
const PYTHON: &str = "M0 0M6 22a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.704.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2zM0 0M14 2v5a1 1 0 0 0 1 1h5M0 0M10 12.5 8 15l2 2.5M0 0m14 12.5 2 2.5-2 2.5";
const DOTNET: &str = "M0 0M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16";
const CLOJURE: &str = "M0 0M8 3H7a2 2 0 0 0-2 2v5a2 2 0 0 1-2 2 2 2 0 0 1 2 2v5c0 1.1.9 2 2 2h1M0 0M16 21h1a2 2 0 0 0 2-2v-5c0-1.1.9-2 2-2a2 2 0 0 1-2-2V5a2 2 0 0 0-2-2h-1";
const CPP: &str = "M0 0M12 20v2M0 0M12 2v2M0 0M17 20v2M0 0M17 2v2M0 0M2 12h2M0 0M2 17h2M0 0M2 7h2M0 0M20 12h2M0 0M20 17h2M0 0M20 7h2M0 0M7 20v2M0 0M7 2v2M0 0M6 4H18A2 2 0 0 1 20 6V18A2 2 0 0 1 18 20H6A2 2 0 0 1 4 18V6A2 2 0 0 1 6 4ZM0 0M9 8H15A1 1 0 0 1 16 9V15A1 1 0 0 1 15 16H9A1 1 0 0 1 8 15V9A1 1 0 0 1 9 8Z";
const DART: &str =
    "M0 0M7 2H17A2 2 0 0 1 19 4V20A2 2 0 0 1 17 22H7A2 2 0 0 1 5 20V4A2 2 0 0 1 7 2ZM0 0M12 18h.01";
const DENO: &str =
    "M0 0M2 12q2.5 2 5 0t5 0 5 0 5 0M0 0M2 19q2.5 2 5 0t5 0 5 0 5 0M0 0M2 5q2.5 2 5 0t5 0 5 0 5 0";
const ELIXIR: &str = "M0 0M7 16.3c2.2 0 4-1.83 4-4.05 0-1.16-.57-2.26-1.71-3.19S7.29 6.75 7 5.3c-.29 1.45-1.14 2.84-2.29 3.76S3 11.1 3 12.25c0 2.22 1.8 4.05 4 4.05M0 0M12.56 6.6A11 11 0 0 0 14 3.02c.5 2.5 2 4.9 4 6.5s3 3.5 3 5.5a6.98 6.98 0 0 1-11.91 4.97";
const HASKELL: &str = "M0 0M19 17V5a2 2 0 0 0-2-2H4M0 0M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3";
const JULIA: &str = "M0 0M3 3v16a2 2 0 0 0 2 2h16M0 0m19 9-5 5-4-4-3 3";
const LUA: &str = "M0 0M20.985 12.486a9 9 0 1 1-9.473-9.472c.405-.022.617.46.402.803a6 6 0 0 0 8.268 8.268c.344-.215.825-.004.803.401";
const PHP: &str = "M0 0m10 9-3 3 3 3M0 0m14 15 3-3-3-3M0 0M5 3H19A2 2 0 0 1 21 5V19A2 2 0 0 1 19 21H5A2 2 0 0 1 3 19V5A2 2 0 0 1 5 3Z";
const RUBY: &str = "M0 0M10.5 3 8 9l4 13 4-13-2.5-6M0 0M17 3a2 2 0 0 1 1.6.8l3 4a2 2 0 0 1 .013 2.382l-7.99 10.986a2 2 0 0 1-3.247 0l-7.99-10.986A2 2 0 0 1 2.4 7.8l2.998-3.997A2 2 0 0 1 7 3zM0 0M2 9h20";
const SCALA: &str = "M0 0M18 7V5a1 1 0 0 0-1-1H6.5a.5.5 0 0 0-.4.8l4.5 6a2 2 0 0 1 0 2.4l-4.5 6a.5.5 0 0 0 .4.8H17a1 1 0 0 0 1-1v-2";
const SWIFT: &str = "M0 0M16 7h.01M0 0M3.4 18H12a8 8 0 0 0 8-8V7a4 4 0 0 0-7.28-2.3L2 20M0 0m20 7 2 .5-2 .5M0 0M10 18v3M0 0M14 17.75V21M0 0M7 18a6 6 0 0 0 3.84-10.61";
const ZIG: &str = "M0 0M15.914 4a1.5 1.5 0 0 0-2.474-1.561l-9 9A1.5 1.5 0 0 0 5.5 14h4.002a.5.5 0 0 1 .471.666L8.086 20a1.5 1.5 0 0 0 2.475 1.56l9-9A1.5 1.5 0 0 0 18.5 10h-3.997a.5.5 0 0 1-.472-.667z";
const SHELL: &str = "M0 0M12 19h8M0 0m4 17 6-6-6-6";

/// Maven 品牌图标，16 网格，填充绘制。
pub fn maven(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let mut b = Builder::new(16.0, center, size);
    b.parse("M13.1621 3.20095C15.2238 3.20095 15.582 4.93562 15.2238 6.49867L13.8964 12.5115C13.801 12.9438 13.3555 13.2206 12.9015 13.1297C12.4476 13.0388 12.1569 12.6146 12.2524 12.1823L13.5034 6.49867C14.0739 4.02014 10.839 4.32583 9.52649 6.16628L8.11076 12.5159C8.0153 12.9482 7.56989 13.2251 7.1159 13.1342C7.09727 13.1304 7.07892 13.1261 7.06087 13.1213C6.6287 13.015 6.35674 12.6025 6.44951 12.1823L7.7054 6.4947C7.96685 5.37561 7.42991 4.82527 6.65007 4.72885C5.72182 4.6293 4.4504 5.17572 3.74084 6.17069L3.7399 6.16398L3.73837 6.16628L2.31807 12.522C2.22161 12.9542 1.77556 13.2301 1.32178 13.1382C0.867995 13.0464 0.578324 12.6215 0.674778 12.1894L2.5029 3.99827C2.59936 3.5661 3.04541 3.29022 3.49919 3.38208C4.01496 3.48649 4.22722 3.95949 4.12783 4.41318C5.07731 3.66511 6.18382 3.13659 7.44866 3.20608C8.6834 3.2309 9.28702 3.89438 9.48446 4.76224C10.6229 3.78903 11.5848 3.20095 13.1621 3.20095Z");
    frame.fill_path(&b.path, FillRule::NonZero, color, clip);
}

/// 字形在 16 网格里实际占的墨迹（左、上、右、下）。
const MAVEN_INK: (f32, f32, f32, f32) = (0.67, 3.13, 15.58, 13.22);

/// 按墨迹高度 `ink` 画 Maven 品牌字形，并把墨迹居中到 `center`。
///
/// 同一条路径直接按 `size` 画时墨迹只有 `size` 的一半多一点，排在描边的图标旁边既小又偏左上；
/// 这一版按墨迹缩放、平移，和状态栏、运行配置下拉里其他图标等重、同一条中线。
pub fn maven_ink(frame: &mut Frame<'_>, center: (f32, f32), ink: f32, color: Color, clip: Rect) {
    let (left, top, right, bottom) = MAVEN_INK;
    let h = bottom - top;
    let size = ink * 16.0 / h.max(1.0);
    let k = size / 16.0;
    let at = (
        center.0 + (8.0 - (left + right) / 2.0) * k,
        center.1 + (8.0 - (top + bottom) / 2.0) * k,
    );
    maven(frame, at, size, color, clip);
}

/// 按调用处给定的 SVG 尺寸画 Maven 品牌字形。
///
/// 该字形在 16 的网格里纵向只占 3.13..13.22（约 63%），按 14 号 SVG 绘制时墨迹约 8.8 高。
pub fn maven_size(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    let (_, top, _, bottom) = MAVEN_INK;
    maven_ink(frame, center, size * (bottom - top) / 16.0, color, clip);
}

/// 文件夹图标（Lucide `folder`）。
pub fn folder(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 包图标（Lucide `package`，lucide-react 1.52.0）。
pub fn package(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M11 21.73a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73zM12 22V12M3.29 7L12 12L20.71 7M7.5 4.27l9 5.15",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}

/// 列表树图标（Lucide `list-tree`，lucide-react 1.52.0）：Maven 工具窗工具栏的「全部折叠」。
pub fn list_tree(frame: &mut Frame<'_>, center: (f32, f32), size: f32, color: Color, clip: Rect) {
    stroke(
        frame,
        "M8 5h13M13 12h8M13 19h8M3 10a2 2 0 0 0 2 2h3M3 5v12a2 2 0 0 0 2 2h3",
        24.0,
        center,
        size,
        2.0,
        color,
        clip,
    );
}
