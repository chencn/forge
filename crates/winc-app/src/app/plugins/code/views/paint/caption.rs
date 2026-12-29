//! 正在输入的文字批注按完成后的字号、颜色和折行绘制，确认时文字位置不变。

use super::*;
use crate::field::FieldView;
use std::borrow::Cow;

/// 光标的宽度（逻辑像素）。
const CARET: f32 = 1.5;
/// 选区的不透明度，选区下的页面和选中的文字均可辨认。
const SELECTION: f32 = 0.4;

/// 文字批注的字体和行内尺寸。
pub(super) struct Lettering {
    pub font: Font,
    pub ascent: f32,
    /// 字形的高度。
    pub height: f32,
    /// 相邻两行的间距。
    pub line: f32,
}

impl Lettering {
    /// `size` 为当前缩放下的字号（逻辑像素）。
    pub fn new(frame: &mut Frame<'_>, size: f32) -> Self {
        let font = Font::ui(size.min(512.));
        let metrics = frame.metrics(font);
        let height = metrics.ascent + metrics.descent;
        Self {
            font,
            ascent: metrics.ascent,
            height,
            line: height.max(size * 1.2),
        }
    }
}

/// 把段落 `paragraph` 按 `width` 折行，依次交出每行的字节范围，`line` 返回 `false` 时停止。
///
/// 折行处的空格不属于任何一行。全部交出时返回 `true`。
pub(super) fn wrap(
    frame: &mut Frame<'_>,
    font: Font,
    paragraph: &str,
    width: f32,
    mut line: impl FnMut(&mut Frame<'_>, std::ops::Range<usize>) -> bool,
) -> bool {
    // `split` 和 `word` 为本行最后一个可断开处和最后一个词边界（字节偏移，横坐标）。
    let (mut start, mut x) = (0, 0.);
    let (mut split, mut word) = ((0, 0.), (0, 0.));
    let mut previous = ' ';
    for (i, unit) in paragraph.grapheme_indices(true) {
        if i < start {
            continue;
        }
        let current = unit.chars().next().unwrap_or(' ');
        let step: f32 = unit.chars().map(|ch| frame.advance(font, ch)).sum();
        if i > start && !OPENING.contains(previous) && !CLOSING.contains(current) {
            split = (i, x);
            if !(previous.is_ascii_alphanumeric() && current.is_ascii_alphanumeric()) {
                word = split;
            }
        }
        previous = current;
        if x + step > width && i > start {
            let fits = |at: &(usize, f32)| at.0 > start && x + step - at.1 <= width;
            let (end, cut) = [word, split].into_iter().find(fits).unwrap_or((i, x));
            if !line(frame, start..end) {
                return false;
            }
            let rest = &paragraph[end..];
            let spaces = rest.len() - rest.trim_start_matches(' ').len();
            start = end + spaces;
            if start > i {
                x = 0.;
                continue;
            }
            // 新行的横坐标从行首算起，留在新行内的断点随之平移。
            let gone = cut + spaces as f32 * frame.advance(font, ' ');
            x -= gone;
            split.1 -= gone;
        }
        x += step;
    }
    start > 0 && start == paragraph.len() || line(frame, start..paragraph.len())
}

/// 输入框的折行结果，文字、宽度和字号均未改变时沿用。
#[derive(Default)]
pub(in crate::app::plugins::code::views) struct Layout {
    /// 折行的文字，组字中的文字插在光标处。
    text: String,
    /// 组字中的文字的起点和长度。
    composing: (usize, usize),
    /// 折行的宽度、字号和像素比例。
    size: (f32, f32, f32),
    /// 各行的字节范围，不含折行处的空格。
    lines: Vec<std::ops::Range<usize>>,
    /// 组字中的文字内各个边界的字节偏移、行号和横坐标。
    marked: Vec<(usize, u32, f32)>,
}

impl Layout {
    /// 折行并把各个字素边界的位置写入 `view`，供点击、拖选和上下移动。
    fn measure(&mut self, frame: &mut Frame<'_>, font: Font, view: &mut FieldView) {
        self.lines.clear();
        self.marked.clear();
        view.stops.clear();
        view.rows.clear();
        view.ends.clear();
        let width = self.size.0;
        let (caret, len) = self.composing;
        let mut base = 0;
        for paragraph in self.text.split('\n') {
            let first = self.lines.len();
            wrap(frame, font, paragraph, width, |_, range| {
                self.lines.push(base + range.start..base + range.end);
                true
            });
            let end = base + paragraph.len();
            for row in first..self.lines.len() {
                let line = self.lines[row].clone();
                let next = self.lines.get(row + 1).map_or(end, |next| next.start);
                let shown = &self.text[line.start..next];
                let chars: Vec<char> = shown.chars().collect();
                let mut advances = frame.advances(font, &chars).into_iter();
                let mut x = 0.;
                let mut place = |pos: usize, x: f32| {
                    // 折行处的空格超出文本框，光标停在右边缘。
                    let (row, x) = (row as u32, x.min(width));
                    if pos >= caret && pos <= caret + len {
                        self.marked.push((pos, row, x));
                    }
                    if pos <= caret || pos > caret + len {
                        let pos = if pos <= caret { pos } else { pos - len };
                        view.stops.push((pos, x));
                        view.rows.push(row);
                    }
                };
                for (at, unit) in shown.grapheme_indices(true) {
                    place(line.start + at, x);
                    x += advances.by_ref().take(unit.chars().count()).sum::<f32>();
                }
                if row + 1 == self.lines.len() {
                    place(end, x);
                } else if next <= caret || next > caret + len {
                    let pos = if next <= caret { next } else { next - len };
                    view.ends.push((row as u32, pos, x.min(width)));
                }
            }
            base = end + 1;
        }
        view.laid_rows = self.lines.len() as u32;
    }

    /// 组字中的文字内 `pos` 处的行号和横坐标。
    fn place(&self, pos: usize) -> (u32, f32) {
        let i = self.marked.partition_point(|m| m.0 < pos);
        let found = self.marked.get(i).or(self.marked.last());
        found.map_or((0, 0.), |m| (m.1, m.2))
    }
}

impl annotations::Caption {
    /// 在批注的矩形 `r` 内绘制输入中的文字、选区和光标，`size` 为当前缩放下的字号。
    ///
    /// 不填底色，文字与页面的对比和完成后相同。`active` 表示有键盘焦点，`background` 表示绘制
    /// 的是后台窗格，不更新输入框的滚动位置和命中区域。
    pub(super) fn draw(
        &mut self,
        app: &mut App,
        frame: &mut Frame<'_>,
        (r, clip): (Rect, Rect),
        size: f32,
        (active, background): (bool, bool),
    ) {
        let look = Lettering::new(frame, size);
        let field = &mut self.input.field;
        let saved = background.then(|| std::mem::take(&mut field.view));
        let preedit = if active {
            app.ime.field_preedit.as_str()
        } else {
            ""
        };
        let caret = field.caret();
        let text = if preedit.is_empty() {
            Cow::Borrowed(field.text())
        } else {
            let (before, after) = field.text().split_at(caret);
            Cow::Owned(format!("{before}{preedit}{after}"))
        };
        // 没有组字时折行与光标位置无关。
        let composing = if preedit.is_empty() {
            (text.len(), 0)
        } else {
            (caret, preedit.len())
        };
        let mut other = Layout::default();
        let layout = if background {
            &mut other
        } else {
            &mut self.layout
        };
        let measure = (r.w, size, frame.scale());
        if layout.size != measure
            || layout.composing != composing
            || layout.text != *text
            || field.view.rows.is_empty()
        {
            layout.text = text.into_owned();
            layout.composing = composing;
            layout.size = measure;
            layout.measure(frame, look.font, &mut field.view);
        }

        // 文本框不足一行高时仍完整显示光标所在的行。
        let area = Rect::new(r.x, r.y, r.w, r.h.max(look.line));
        let cursor = app.preedit_cursor(preedit).unwrap_or(preedit.len());
        let (row, x) = if preedit.is_empty() {
            field.caret_place().unwrap_or_default()
        } else {
            layout.place(caret + cursor)
        };
        let view = &mut field.view;
        let follow = Some((caret, layout.text.len()));
        if view.follow != follow {
            let top = row as f32 * look.line;
            view.scroll = view.scroll.max(top + look.line - area.h).min(top);
        }
        let max = (layout.lines.len() as f32 * look.line - area.h).max(0.);
        view.scroll = view.scroll.clamp(0., max);
        view.follow = follow;
        view.area = area;
        view.origin = area.x;
        view.top = area.y - view.scroll;
        view.line_height = look.line;
        let top = view.top;
        let band = |row: u32| top + row as f32 * look.line;

        let accent = app.palette.accent;
        outline(frame, r.inset(-3., -3.), accent, clip);
        let clip = clip.intersect(Rect::new(area.x - 3., area.y, area.w + 6., area.h));
        let inner = clip.intersect(area);
        let (from, to) = field.selection();
        let selecting = from != to && preedit.is_empty();
        let ink = Color::hex(self.mark.rgb);
        let first = (field.view.scroll / look.line) as usize;
        for (row, line) in layout.lines.iter().enumerate().skip(first) {
            let y = band(row as u32);
            if y >= clip.bottom() {
                break;
            }
            let next = (layout.lines.get(row + 1)).map_or(layout.text.len() + 1, |next| next.start);
            if selecting && from < next && to > line.start {
                let at = |pos: usize| {
                    let place = field.view.row_and_x(pos);
                    place.filter(|p| p.0 == row as u32).map(|p| p.1)
                };
                let left = at(from.max(line.start)).unwrap_or(0.);
                let end = if to < next { at(to) } else { None };
                // 选区延续到下一行时画到本行末尾之后，表示换行处也被选中。
                let right = end.unwrap_or_else(|| {
                    let mut ends = field.view.ends.iter();
                    let folded = ends.find(|e| e.0 == row as u32).map(|e| e.2);
                    at(line.end).or(folded).unwrap_or(area.w) + 6.
                });
                let rect = Rect::new(area.x + left, y, (right - left).max(2.), look.line);
                frame.rect_clipped(rect, 0., app.palette.selection.alpha(SELECTION), inner);
            }
            frame.text(
                look.font,
                (area.x, y + look.ascent),
                &layout.text[line.clone()],
                ink.alpha(self.mark.opacity as f32),
                inner,
            );
        }
        if !preedit.is_empty() {
            let (a, b) = (layout.place(caret), layout.place(caret + preedit.len()));
            for row in a.0..=b.0 {
                let left = if row == a.0 { a.1 } else { 0. };
                let right = if row == b.0 { b.1 } else { area.w };
                let y = band(row) + look.height;
                let rect = Rect::new(area.x + left, y - 1., right - left, 1.);
                frame.rect_clipped(rect, 0., accent, inner);
            }
        }
        let y = band(row);
        if active && !selecting {
            // 光标与文字同色，在页面上与文字一样清楚。
            let rect = Rect::new(area.x + x - CARET / 2., y, CARET, look.height);
            app.note_blink_rect(rect.intersect(clip));
            if app.blink.visible {
                frame.rect_clipped(rect, 0., ink, clip);
            }
        }
        if let Some(saved) = saved {
            self.input.field.view = saved;
        } else if active {
            app.ime.cursor = Some(Rect::new(area.x + x, y, 2., look.height));
        }
    }
}
