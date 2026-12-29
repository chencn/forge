//! 排版引擎排好的各项的绘制：文字、底色、线条和多边形，Markdown 预览中的图查看和插件页面
//! 共用。图片、链接范围和勾选框由各自的调用方处理，勾选框的外观在这里。

use cpui_render::{Color, Frame, Rect, Stroke};
use winc_typeset::Item;

use winc_theme::Palette;

/// 以 `(left, top)`（窗口坐标）为块的左上角绘制 `items`，跳过与 `clip` 不相交的项。
///
/// 与页面底色 `page` 同色的填充属于页面（连线文字的底色），背景图同样透出。
pub(in crate::view) fn draw_typeset_items<'a>(
    frame: &mut Frame<'_>,
    items: impl IntoIterator<Item = &'a Item>,
    (left, top): (f32, f32),
    page: Color,
    clip: Rect,
) {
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
            } => {
                let r = Rect::new(left + rect.x, top + rect.y, rect.w, rect.h);
                if *color == page {
                    frame.surface_clipped(r, *radius, *color, clip);
                } else {
                    frame.rect_clipped(r, *radius, *color, clip);
                }
            }
            Item::Corners { rect, color, radii } => {
                let r = Rect::new(left + rect.x, top + rect.y, rect.w, rect.h);
                frame.rect_clipped(r, *radii, *color, clip);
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
            _ => {}
        }
    }
}

/// 任务列表的勾选框（逻辑像素）：选中时填强调色并画对勾，未选中时只画一个细边框。
pub(in crate::view) fn draw_check(
    frame: &mut Frame<'_>,
    p: &Palette,
    r: Rect,
    checked: bool,
    clip: Rect,
) {
    if checked {
        frame.rect_clipped(r, 3.0, p.accent, clip);
        let (x, y, w, h) = (r.x, r.y, r.w, r.h);
        let mark = [
            Stroke::Line(x + w * 0.26, y + h * 0.52, x + w * 0.43, y + h * 0.69),
            Stroke::Line(x + w * 0.43, y + h * 0.69, x + w * 0.75, y + h * 0.33),
        ];
        frame.stroke(&mark, 1.5, p.text_on_accent, clip);
    } else {
        frame.rect_clipped(r, 3.0, p.text_muted.alpha(0.6), clip);
        frame.surface_clipped(r.inset(1.0, 1.0), 2.0, p.editor_bg, clip);
    }
}
