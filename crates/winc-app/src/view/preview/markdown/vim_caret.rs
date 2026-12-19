//! 可编辑的 Markdown 预览中 Vim 模式的光标：普通与可视模式为实心块，等待动作与替换模式为横线，
//! 编辑区没有键盘焦点时为空心块，与源代码编辑区相同。

use super::*;
use crate::app::preview::markdown::laid::font_at;
use crate::app::vim::CaretShape;

/// 在预览中绘制 Vim 模式的光标，覆盖原文第 `pos` 个字符（字符偏移）的显示宽度；返回输入法
/// 候选框应对齐的矩形。`origin` 是内容坐标的原点（窗口坐标）。
///
/// 光标位于行尾或折行处、找不到下一个字符时，宽度取行高的一半。找不到光标位置时返回 `None`。
pub(super) fn draw(
    app: &App,
    frame: &mut Frame<'_>,
    origin: (f32, f32),
    pos: usize,
    shape: CaretShape,
    clip: Rect,
) -> Option<Rect> {
    let p = &*app.palette;
    let laid = app.preview.markdown.layout.as_ref()?;
    let doc = app.editor.active()?;
    let rope = doc.text().rope()?;
    let pos = pos.min(rope.len_chars());
    let next = winc_core::movement::next_grapheme(doc.text(), pos);
    let (source, after) = (rope.char_to_byte(pos), rope.char_to_byte(next));
    let (x, y, h) = laid.caret_point(source)?;
    let width = match laid.caret_point(after) {
        Some((x2, y2, _)) if next > pos && (y2 - y).abs() < 0.5 && x2 > x => x2 - x,
        _ => h / 2.0,
    };
    let block = Rect::new(
        (origin.0 + x).round(),
        origin.1 + y,
        width.round().max(1.0),
        h,
    );
    match shape {
        CaretShape::Hollow => {
            for edge in [
                Rect::new(block.x, block.y, block.w, 1.0),
                Rect::new(block.x, block.bottom() - 1.0, block.w, 1.0),
                Rect::new(block.x, block.y, 1.0, block.h),
                Rect::new(block.right() - 1.0, block.y, 1.0, block.h),
            ] {
                frame.rect_clipped(edge, 0.0, p.caret, clip);
            }
        }
        CaretShape::Underline if app.blink.visible => {
            let line = Rect::new(block.x, block.bottom() - 2.0, block.w, 2.0);
            frame.rect_clipped(line, 0.0, p.caret, clip);
        }
        CaretShape::Block if app.blink.visible => {
            frame.rect_clipped(block, 1.0, p.caret, clip);
            // 块下的字用背景色重画；字体与行高的关系见 [`line_box`]。
            let under: String = rope.slice(pos..next).chars().collect();
            if let Some(font) = font_at(laid, source)
                && !under.trim().is_empty()
            {
                let baseline = block.y + font.size * 1.05;
                frame.text(font, (block.x, baseline), &under, p.editor_bg, clip);
            }
        }
        CaretShape::Underline | CaretShape::Block => {}
    }
    Some(block)
}
