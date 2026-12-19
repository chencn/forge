//! Markdown 写作命令的图标：格式工具栏与 `/` 命令列表使用，线条风格同其他图标，约 12×12，
//! 以中心点定位。

use super::*;

/// Markdown 写作命令的图形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritingGlyph {
    Bold,
    Italic,
    Strike,
    Code,
    Highlight,
    Link,
    /// 正文段落（¶）。
    Paragraph,
    /// 标题，带级别（1–6）。
    Heading(u8),
    Bullet,
    Ordered,
    Task,
    Quote,
    Callout,
    Details,
    CodeBlock,
    Math,
    InlineMath,
    Diagram,
    Table,
    Divider,
    Image,
    Contents,
    Date,
    /// 在上方插入块。
    InsertAbove,
    /// 在下方插入块。
    InsertBelow,
}

/// 在 24×24 网格空间里将自定义笔画变换到窗口坐标并绘制。
fn draw_custom(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    extent: f32,
    color: Color,
    clip: Rect,
    build: impl FnOnce(&mut Strokes<16>, &dyn Fn(f32, f32) -> (f32, f32), f32),
) {
    let unit = grid(extent) / cpui_icons::GRID;
    let half = cpui_icons::GRID / 2.0;
    let at = |x: f32, y: f32| (center.0 + (x - half) * unit, center.1 + (y - half) * unit);
    let mut strokes = Strokes::new();
    build(&mut strokes, &at, unit);
    frame.stroke(strokes.as_slice(), STROKE, color, clip);
}

/// 绘制写作命令的图标 `glyph`，中心在 `(cx, cy)`。
pub fn writing(
    frame: &mut Frame<'_>,
    center: (f32, f32),
    glyph: WritingGlyph,
    color: Color,
    clip: Rect,
) {
    let icon = match glyph {
        WritingGlyph::Paragraph => {
            draw_custom(frame, center, 12.0, color, clip, |s, at, unit| {
                let line = |s: &mut Strokes<16>, a: (f32, f32), b: (f32, f32)| {
                    let ((x0, y0), (x1, y1)) = (at(a.0, a.1), at(b.0, b.1));
                    s.push(Stroke::Line(x0, y0, x1, y1));
                };
                // 段落标记 ¶：两道竖线、上下两道横线与左侧半圆弧（24×24 网格）。
                line(s, (13.0, 4.0), (13.0, 20.0));
                line(s, (17.0, 4.0), (17.0, 20.0));
                line(s, (9.5, 4.0), (19.0, 4.0));
                line(s, (9.5, 13.0), (13.0, 13.0));
                let (ax, ay) = at(9.5, 8.5);
                s.push(Stroke::Arc(ax, ay, 4.5 * unit, FRAC_PI_2, 3.0 * FRAC_PI_2));
            });
            return;
        }
        WritingGlyph::Heading(4) => {
            draw_custom(frame, center, 12.0, color, clip, |s, at, _unit| {
                let line = |s: &mut Strokes<16>, a: (f32, f32), b: (f32, f32)| {
                    let ((x0, y0), (x1, y1)) = (at(a.0, a.1), at(b.0, b.1));
                    s.push(Stroke::Line(x0, y0, x1, y1));
                };
                // H（与 Heading1..3 完全一致）
                line(s, (3.75, 3.75), (3.75, 20.25));
                line(s, (11.25, 3.75), (11.25, 20.25));
                line(s, (3.75, 12.0), (11.25, 12.0));
                // 4（x = 15.75..20.625, y = 11.25..20.25）
                line(s, (19.5, 11.25), (15.75, 17.25));
                line(s, (15.75, 17.25), (20.625, 17.25));
                line(s, (19.5, 11.25), (19.5, 20.25));
            });
            return;
        }
        WritingGlyph::Heading(5) => {
            draw_custom(frame, center, 12.0, color, clip, |s, at, unit| {
                let line = |s: &mut Strokes<16>, a: (f32, f32), b: (f32, f32)| {
                    let ((x0, y0), (x1, y1)) = (at(a.0, a.1), at(b.0, b.1));
                    s.push(Stroke::Line(x0, y0, x1, y1));
                };
                // H（与 Heading1..3 完全一致）
                line(s, (3.75, 3.75), (3.75, 20.25));
                line(s, (11.25, 3.75), (11.25, 20.25));
                line(s, (3.75, 12.0), (11.25, 12.0));
                // 5（x = 15.75..20.625, y = 11.25..20.25）
                line(s, (20.25, 11.25), (16.125, 11.25));
                line(s, (16.125, 11.25), (16.125, 15.25));
                line(s, (16.125, 15.25), (18.0, 15.25));
                let (ax, ay) = at(18.0, 17.75);
                s.push(Stroke::Arc(ax, ay, 2.5 * unit, -FRAC_PI_2, FRAC_PI_2));
                line(s, (18.0, 20.25), (15.75, 20.25));
            });
            return;
        }
        WritingGlyph::Heading(6) => {
            draw_custom(frame, center, 12.0, color, clip, |s, at, unit| {
                let line = |s: &mut Strokes<16>, a: (f32, f32), b: (f32, f32)| {
                    let ((x0, y0), (x1, y1)) = (at(a.0, a.1), at(b.0, b.1));
                    s.push(Stroke::Line(x0, y0, x1, y1));
                };
                // H（与 Heading1..3 完全一致）
                line(s, (3.75, 3.75), (3.75, 20.25));
                line(s, (11.25, 3.75), (11.25, 20.25));
                line(s, (3.75, 12.0), (11.25, 12.0));
                // 6（x = 15.5..20.5, y = 11.25..20.25）：下方的圆环与从圆环左侧伸向右上的笔画。
                let (ax, ay) = at(18.0, 17.75);
                s.push(Stroke::Arc(ax, ay, 2.5 * unit, 0.0, 2.0 * PI));
                line(s, (15.5, 17.75), (19.0, 11.25));
            });
            return;
        }
        WritingGlyph::InsertAbove => {
            draw_custom(frame, center, 12.0, color, clip, |s, at, _unit| {
                let line = |s: &mut Strokes<16>, a: (f32, f32), b: (f32, f32)| {
                    let ((x0, y0), (x1, y1)) = (at(a.0, a.1), at(b.0, b.1));
                    s.push(Stroke::Line(x0, y0, x1, y1));
                };
                // 顶部横线 + 下方加号
                line(s, (4.5, 4.5), (19.5, 4.5));
                line(s, (7.5, 14.75), (16.5, 14.75));
                line(s, (12.0, 10.25), (12.0, 19.25));
            });
            return;
        }
        WritingGlyph::InsertBelow => {
            draw_custom(frame, center, 12.0, color, clip, |s, at, _unit| {
                let line = |s: &mut Strokes<16>, a: (f32, f32), b: (f32, f32)| {
                    let ((x0, y0), (x1, y1)) = (at(a.0, a.1), at(b.0, b.1));
                    s.push(Stroke::Line(x0, y0, x1, y1));
                };
                // 上方加号 + 底部横线
                line(s, (7.5, 9.25), (16.5, 9.25));
                line(s, (12.0, 4.75), (12.0, 13.75));
                line(s, (4.5, 19.5), (19.5, 19.5));
            });
            return;
        }
        WritingGlyph::Bold => Icon::Bold,
        WritingGlyph::Italic => Icon::Italic,
        WritingGlyph::Strike => Icon::Strikethrough,
        WritingGlyph::Code | WritingGlyph::CodeBlock => Icon::Code,
        WritingGlyph::Highlight => Icon::Highlight,
        WritingGlyph::Link => Icon::Link,
        WritingGlyph::Heading(0 | 1) => Icon::Heading1,
        WritingGlyph::Heading(2) => Icon::Heading2,
        // 更深的级别共用三级的图标。
        WritingGlyph::Heading(_) => Icon::Heading3,
        WritingGlyph::Bullet => Icon::List,
        WritingGlyph::Ordered => Icon::ListOrdered,
        WritingGlyph::Task => Icon::SquareCheck,
        WritingGlyph::Quote => Icon::Quote,
        WritingGlyph::Callout => Icon::Callout,
        WritingGlyph::Details => Icon::Details,
        WritingGlyph::Math => Icon::Sigma,
        WritingGlyph::InlineMath => Icon::InlineMath,
        WritingGlyph::Diagram => Icon::Diagram,
        WritingGlyph::Table => Icon::Table,
        WritingGlyph::Divider => Icon::Divider,
        WritingGlyph::Image => Icon::Image,
        WritingGlyph::Contents => Icon::TableOfContents,
        WritingGlyph::Date => Icon::Calendar,
    };
    // 与文件图标、列表视图共用的图形按各自的设计稿对齐，其余约 12 逻辑像素见方。
    let extent = match glyph {
        WritingGlyph::Bullet => 13.5,
        WritingGlyph::Image => 12.5,
        WritingGlyph::Table => 12.9,
        _ => 12.0,
    };
    draw(frame, icon, center, extent, STROKE, color, clip);
}
