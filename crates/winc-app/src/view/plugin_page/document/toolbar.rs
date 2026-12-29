//! 批注工具与页面按钮共用主题、悬停提示和焦点轮廓。

use super::*;
use crate::app::plugins::code::views::{Button, SEP_HEIGHT, Toolbar};
use icons::Icon;
use std::f32::consts::TAU;
use std::sync::OnceLock;
use winc_i18n::Locale;

/// 与 [`icons::stroke`] 一致的描边笔宽（逻辑像素）。
const TOOL_STROKE: f32 = 1.25;

fn tip(bar: &Toolbar, b: Button) -> Arc<str> {
    static LABELS: [OnceLock<[Arc<str>; 21]>; Locale::COUNT] =
        [const { OnceLock::new() }; Locale::COUNT];
    let labels = LABELS[winc_i18n::locale().index()].get_or_init(|| {
        [
            Arc::from(t!("plugin-ink-select")),
            Arc::from(t!("plugin-ink-pen")),
            Arc::from(t!("plugin-ink-highlighter")),
            Arc::from(t!("plugin-ink-line")),
            Arc::from(t!("plugin-ink-arrow")),
            Arc::from(t!("plugin-ink-rectangle")),
            Arc::from(t!("plugin-ink-ellipse")),
            Arc::from(t!(
                "plugin-ink-text",
                key = if cfg!(target_os = "macos") {
                    "⌘"
                } else {
                    "Ctrl"
                }
            )),
            Arc::from(t!("plugin-ink-eraser")),
            Arc::from(t!("plugin-ink-colour")),
            Arc::from(t!("plugin-ink-smaller")),
            Arc::from(t!("plugin-ink-larger")),
            Arc::from(t!("plugin-ink-smaller-text")),
            Arc::from(t!("plugin-ink-larger-text")),
            Arc::from(t!("plugin-ink-undo")),
            Arc::from(t!("plugin-ink-redo")),
            Arc::from(t!("plugin-ink-save")),
            Arc::from(t!("plugin-ink-revert")),
            Arc::from(t!("plugin-view-zoom-out")),
            Arc::from(t!("plugin-view-zoom-reset")),
            Arc::from(t!("plugin-view-zoom-in")),
        ]
    });
    let text = bar.tools[bar.active].kind == "text";
    let at = match b {
        Button::Tool(i) => {
            let tool = &bar.tools[i];
            if let Some(title) = &tool.title {
                return title.clone();
            }
            match tool.kind {
                "select" => 0,
                "pen" => 1,
                "highlighter" => 2,
                "line" => 3,
                "arrow" => 4,
                "rectangle" => 5,
                "ellipse" => 6,
                "text" => 7,
                _ => 8,
            }
        }
        Button::Colour => 9,
        Button::Smaller => {
            if text {
                12
            } else {
                10
            }
        }
        Button::Larger => {
            if text {
                13
            } else {
                11
            }
        }
        Button::Undo => 14,
        Button::Redo => 15,
        Button::Save => 16,
        Button::Revert => 17,
        Button::ZoomOut => 18,
        Button::ZoomReset => 19,
        Button::ZoomIn => 20,
    };
    labels[at].clone()
}

/// 统一 12×12 线性描边风格，所有绘图与视图图标共用 `TOOL_STROKE` 笔宽与视觉重心。
fn symbol(
    app: &App,
    frame: &mut Frame<'_>,
    (bar, b): (&Toolbar, Button),
    rect: Rect,
    c: Color,
    (enabled, hover): (bool, bool),
    clip: Rect,
) {
    let (x, y) = center(rect);
    let icon = match b {
        Button::Tool(i) => {
            let tool = &bar.tools[i];
            if tool.icon.as_ref().is_some_and(|icon| {
                super::super::draw_coloured_icon(app, frame, icon, c, clip, |_| (x, y))
            }) {
                return;
            }
            match tool.kind {
                "pen" => Icon::Edit,
                "highlighter" => {
                    // 斜角平头荧光笔轮廓 + 底部高亮短线，与画笔、橡皮同风格。
                    let strokes = [
                        Stroke::Line(x - 1.5, y + 3.5, x + 3.5, y - 1.5),
                        Stroke::Line(x + 3.5, y - 1.5, x + 1.0, y - 4.0),
                        Stroke::Line(x + 1.0, y - 4.0, x - 4.0, y + 1.0),
                        Stroke::Line(x - 4.0, y + 1.0, x - 1.5, y + 3.5),
                        Stroke::Line(x - 4.0, y + 1.0, x - 5.0, y + 4.0),
                        Stroke::Line(x - 5.0, y + 4.0, x - 1.5, y + 3.5),
                        Stroke::Line(x - 4.5, y + 5.2, x + 4.5, y + 5.2),
                    ];
                    return frame.stroke(&strokes, TOOL_STROKE, c, clip);
                }
                "line" => {
                    return frame.stroke(
                        &[Stroke::Line(x - 4.5, y + 4.5, x + 4.5, y - 4.5)],
                        TOOL_STROKE,
                        c,
                        clip,
                    );
                }
                "arrow" => {
                    let strokes = [
                        Stroke::Line(x - 4.5, y + 4.5, x + 4.5, y - 4.5),
                        Stroke::Line(x + 0.5, y - 4.5, x + 4.5, y - 4.5),
                        Stroke::Line(x + 4.5, y - 4.5, x + 4.5, y - 0.5),
                    ];
                    return frame.stroke(&strokes, TOOL_STROKE, c, clip);
                }
                "rectangle" => {
                    // 10×9 轻微圆角矩形描边，与椭圆光学尺寸一致。
                    let (hw, hh, r) = (5.0, 4.2, 1.2);
                    let strokes = [
                        Stroke::Line(x - hw + r, y - hh, x + hw - r, y - hh),
                        Stroke::Arc(x + hw - r, y - hh + r, r, -TAU / 4., 0.),
                        Stroke::Line(x + hw, y - hh + r, x + hw, y + hh - r),
                        Stroke::Arc(x + hw - r, y + hh - r, r, 0., TAU / 4.),
                        Stroke::Line(x + hw - r, y + hh, x - hw + r, y + hh),
                        Stroke::Arc(x - hw + r, y + hh - r, r, TAU / 4., TAU / 2.),
                        Stroke::Line(x - hw, y + hh - r, x - hw, y - hh + r),
                        Stroke::Arc(x - hw + r, y - hh + r, r, TAU / 2., TAU * 0.75),
                    ];
                    return frame.stroke(&strokes, TOOL_STROKE, c, clip);
                }
                "ellipse" => {
                    return frame.stroke(&[Stroke::Arc(x, y, 4.8, 0.0, TAU)], TOOL_STROKE, c, clip);
                }
                "text" => {
                    // 极简单线衬线 T，笔宽与周围图标一致。
                    let strokes = [
                        Stroke::Line(x - 4.5, y - 3.2, x - 4.5, y - 4.5),
                        Stroke::Line(x - 4.5, y - 4.5, x + 4.5, y - 4.5),
                        Stroke::Line(x + 4.5, y - 4.5, x + 4.5, y - 3.2),
                        Stroke::Line(x, y - 4.5, x, y + 4.5),
                        Stroke::Line(x - 2.2, y + 4.5, x + 2.2, y + 4.5),
                    ];
                    return frame.stroke(&strokes, TOOL_STROKE, c, clip);
                }
                "eraser" => Icon::Eraser,
                _ => {
                    // 1.25px 线性描边选择光标，替代实心多边形以统一线条风格。
                    let strokes = [
                        Stroke::Line(x - 3.5, y - 5.0, x - 3.5, y + 4.2),
                        Stroke::Line(x - 3.5, y + 4.2, x - 0.8, y + 1.8),
                        Stroke::Line(x - 0.8, y + 1.8, x + 1.2, y + 5.2),
                        Stroke::Line(x + 1.2, y + 5.2, x + 2.7, y + 4.4),
                        Stroke::Line(x + 2.7, y + 4.4, x + 0.8, y + 1.2),
                        Stroke::Line(x + 0.8, y + 1.2, x + 4.2, y + 0.8),
                        Stroke::Line(x + 4.2, y + 0.8, x - 3.5, y - 5.0),
                    ];
                    return frame.stroke(&strokes, TOOL_STROKE, c, clip);
                }
            }
        }
        Button::Colour => {
            // 12px 实心色点 + 1px 细腻描边环，视觉重量与 12px 线性图标一致。
            let p = &app.palette;
            let ring = if hover {
                p.accent
            } else if enabled {
                p.border
            } else {
                p.border.alpha(0.5)
            };
            let swatch =
                Color::hex(bar.tools[bar.active].rgb).alpha(if enabled { 1.0 } else { 0.4 });
            frame.rect_clipped(Rect::new(x - 6., y - 6., 12., 12.), 6., swatch, clip);
            frame.stroke(&[Stroke::Arc(x, y, 6.0, 0.0, TAU)], 1.0, ring, clip);
            return;
        }
        Button::Smaller => {
            let (cx, cy) = (x.round(), y.round());
            return frame.stroke(
                &[Stroke::Line(cx - 4.5, cy, cx + 4.5, cy)],
                TOOL_STROKE,
                c,
                clip,
            );
        }
        Button::Larger => {
            let (cx, cy) = (x.round(), y.round());
            return frame.stroke(
                &[
                    Stroke::Line(cx - 4.5, cy, cx + 4.5, cy),
                    Stroke::Line(cx, cy - 4.5, cx, cy + 4.5),
                ],
                TOOL_STROKE,
                c,
                clip,
            );
        }
        Button::Undo => Icon::Undo,
        Button::Redo => Icon::Redo,
        Button::Save => Icon::Save,
        Button::Revert => Icon::RotateCcw,
        Button::ZoomOut => Icon::ZoomOut,
        Button::ZoomIn => Icon::ZoomIn,
        Button::ZoomReset => {
            let color = if hover {
                app.palette.accent
            } else {
                app.palette.text
            };
            let w = frame.measure(Font::ui(app.fonts.ui_small), &bar.level);
            ui_text_small(
                frame,
                app,
                (x - w / 2.).round(),
                rect,
                &bar.level,
                color,
                clip,
            );
            return;
        }
    };
    icons::stroke(frame, icon, (x, y), c, clip)
}

pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    (doc, id, keyboard): (DocumentId, &Arc<str>, bool),
    (view, bar): (u64, Toolbar),
    area: Rect,
    clip: Rect,
) -> Rect {
    let layout = bar.layout(area);
    let h = layout.height;
    let p = app.palette.clone();
    frame.rect_clipped(Rect::new(area.x, area.y, area.w, h), 0., p.editor_bg, clip);
    frame.rect_clipped(
        Rect::new(area.x, area.y + h - 1., area.w, 1.),
        0.,
        p.separator,
        clip,
    );
    for &(sx, sy) in &layout.separators {
        frame.rect_clipped(Rect::new(sx, sy, 1., SEP_HEIGHT), 0., p.separator, clip);
    }
    if let Some(sr) = layout.size_rect {
        let hit = sr.intersect(clip);
        if hit.w > 0. && hit.h > 0. {
            let label = bar.size_label();
            let color = if bar.enabled(Button::Smaller) || bar.enabled(Button::Larger) {
                p.text
            } else {
                p.text_muted.alpha(0.4)
            };
            let w = frame.measure(Font::ui(app.fonts.ui_small), &label);
            ui_text_small(
                frame,
                app,
                (sr.x + (sr.w - w) * 0.5).round(),
                sr,
                &label,
                color,
                hit,
            );
        }
    }
    if let (Some(pr), Some(page)) = (layout.page_rect, &bar.page) {
        let hit = pr.intersect(clip);
        if hit.w > 0. && hit.h > 0. {
            let w = frame.measure(Font::ui(app.fonts.ui_small), page);
            ui_text_small(
                frame,
                app,
                (pr.x + (pr.w - w) * 0.5).round(),
                pr,
                page,
                p.text_muted,
                hit,
            );
        }
    }
    let stamp = app.page_hit_stamp(doc);
    for (i, (b, rect)) in bar.buttons().zip(layout.buttons).enumerate() {
        let hit = rect.intersect(clip);
        if hit.w <= 0. || hit.h <= 0. {
            continue;
        }
        let enabled = bar.enabled(b);
        let hover = enabled && app.pointer.hover == Hover::PluginPage(app.hits.plugin_page.len());
        let on = b == Button::Tool(bar.active) || b == Button::Revert && bar.confirm.is_some();
        draw_toggle(frame, &p, rect.inset(1., 1.), clip, hover, on);
        let colour = if !enabled {
            p.text_muted.alpha(0.4)
        } else if on {
            p.accent
        } else if hover {
            p.text
        } else {
            p.text_muted
        };
        symbol(app, frame, (&bar, b), rect, colour, (enabled, hover), hit);
        if keyboard && bar.focus == Some(i) {
            crate::view::dialog::focus_outline(
                frame,
                rect.inset(1., 1.),
                RADIUS_ROW,
                p.accent,
                clip,
            )
        }
        app.hits.plugin_page.push((
            hit,
            PageHit {
                stamp,
                doc,
                id: id.clone(),
                url: None,
                kind: if enabled {
                    HitKind::Ink(view, b)
                } else {
                    HitKind::Inert
                },
                tip: Some(tip(&bar, b)),
            },
        ))
    }
    Rect::new(area.x, area.y + h, area.w, (area.h - h).max(0.))
}
