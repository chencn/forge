//! 选区、光标和配对的括号。

use super::*;
use crate::app::vim::CaretShape;

/// 返回光标竖线的矩形：宽 2，高为一行。
pub(in crate::view) fn caret_rect(x: f32, y: f32, line_height: f32) -> Rect {
    Rect::new(x, y, 2.0, line_height)
}

/// 返回 `y` 处开始、共 `rows` 段的一行中与 `clip` 相交的段（左闭右开）；`lh` 是行高。
///
/// `y` 为 `f64`：长行的第一段可在屏幕之外数亿像素处，`f32` 分辨不出其中的各段。
pub(super) fn visible_parts(y: f64, rows: usize, clip: Rect, lh: f32) -> Range<usize> {
    let lh = f64::from(lh);
    let first = ((f64::from(clip.y) - y) / lh).floor().max(0.0) as usize;
    let end = ((f64::from(clip.bottom()) - y) / lh).ceil().max(0.0) as usize;
    first.min(rows)..end.min(rows)
}

/// 逐行读取时返回的 `content` 是否可能只是该行的开头部分（读取上限为 [`MAX_LINE_BYTES`]）。
pub(super) fn reads_head_only(content: &str) -> bool {
    cut_by(content, MAX_LINE_BYTES)
}

/// `content` 是否超出一行默认显示的部分：字符数超过 [`MAX_LINE_CHARS`]，或只读到了该行的开头（见
/// [`reads_head_only`]）。
///
/// 这样的行按整行断开时，绘制、定位和缩略图使用行内窗口（`Document::line_window`）。
pub(super) fn exceeds_head(content: &str) -> bool {
    // 字节数不超过 `MAX_LINE_CHARS` 时字符数必然不超过，无需计数。
    reads_head_only(content)
        || (content.len() > MAX_LINE_CHARS && content.chars().nth(MAX_LINE_CHARS).is_some())
}

/// 按 `cap` 字节的上限逐行读取时，返回的 `content` 是否可能只是该行的开头部分。
///
/// 截断处不切开字符，截断后的内容最多比上限少 3 个字节（UTF-8 字符最长 4 字节）。
pub(super) fn cut_by(content: &str, cap: usize) -> bool {
    content.len() + 3 >= cap
}

/// 返回绘制文档 `doc` 时逐行读取的字节上限（字节）。
///
/// `aligned` 表示是否按列对齐；`origin_x`、`right`、`cell` 为第 0 列的 x 坐标、文本区右边缘和列宽。
///
/// 大文件不换行、或换行中可见行 `segments` 均未折行或走行内窗口（`has_long_rows`）时只需读取到
/// 右边缘：每个字符至少占 1 个显示列、最多 4 字节，另留 2 列余量；其余情况返回 `MAX_LINE_BYTES`。横向滚动到各行开头的
/// [`MAX_LINE_CHARS`] 个字符都在左边缘 `left`（每个字符最多占 `tab_width` 或 2 个显示列）之外时，
/// 只读取 [`HEAD_PROBE`] 字节。
pub(super) fn line_read_cap(
    doc: &winc_editor::Document,
    aligned: bool,
    segments: &[Range<usize>],
    (origin_x, right, cell): (f32, f32, f32),
    (left, tab_width): (f32, usize),
) -> usize {
    if aligned {
        return MAX_LINE_BYTES;
    }
    if doc.is_wrapping() {
        let any_wrapped = !doc.is_large()
            || segments
                .iter()
                .flat_map(|r| r.clone())
                .any(|l| doc.rows_of(l) > 1 && !doc.has_long_rows(l));
        if any_wrapped {
            return MAX_LINE_BYTES;
        }
    }
    let rule = doc.cell_rule(tab_width);
    let step = rule.max_step_units();
    let head = (MAX_LINE_CHARS * step) as f32 * (cell / text::SUB as f32);
    if left - origin_x > head {
        return HEAD_PROBE;
    }
    if !doc.is_large() {
        return MAX_LINE_BYTES;
    }
    let cols = ((right - origin_x) / cell).ceil().max(0.0) as usize;
    ((cols + 2) * 4).min(MAX_LINE_BYTES)
}

/// 各行的开头都已滚出屏幕时逐行读取的字节数（字节），见 [`line_read_cap`]。
const HEAD_PROBE: usize = 64;

/// 返回只保留 `len` 个字符之内的断点的 `breaks`。
///
/// 断行结果与绘制的字符不同步（等待重新断行）时，断点可能超出只取了行首部分的字符。
pub(super) fn fit_breaks(
    mut breaks: winc_core::wrap::Breaks,
    len: usize,
) -> winc_core::wrap::Breaks {
    let kept = breaks.starts.partition_point(|&start| start < len);
    breaks.starts.truncate(kept);
    breaks
}

/// 返回第 `line` 行的行末位置（字符偏移）。
///
/// 截断的行只读取了开头的 `shown` 个字符，行末位置需要由下一行的行首推算。
pub(super) fn line_end(
    text: &impl Lines,
    line: usize,
    line_start: usize,
    shown: usize,
    truncated: bool,
) -> usize {
    match truncated {
        false => line_start + shown,
        true if line + 1 < text.line_count() => text.line_start(line + 1) - 1,
        true => text.end_pos(),
    }
}

/// 返回选区 `selection` 涉及的行（左闭右开）。
///
/// 范围以外的行既没有选中的部分，也不影响块的圆角，因此绘制选区时只测量这些行：
/// 有数千个选区时，无需为每个选区测量屏幕上的所有行。
fn selection_lines(text: &impl Lines, selection: Selection) -> Range<usize> {
    text.pos_to_line_col(selection.from()).0..text.pos_to_line_col(selection.to()).0 + 1
}

/// 把行范围 `range` 限制在 `lines` 之内。
fn clamp_lines(range: &Range<usize>, lines: &Range<usize>) -> Range<usize> {
    range.start.max(lines.start)..range.end.min(lines.end)
}

/// 自动换行时一行在屏幕上的各段，同一行上的多个选区共用。
pub(super) struct WrappedLine {
    line: usize,
    /// 该行第一段的顶边。
    y: f64,
    /// 可见段及上下各一段（用于判断圆角）的段号。
    parts: Range<usize>,
    /// 按整行断开的长行只取上述各段。其他行为 `None`，内容在 `chars` 和 `breaks` 中。
    window: Option<Arc<winc_editor::LineWindow>>,
    /// 行首的字符，最多 [`MAX_LINE_CHARS`] 个。
    chars: Vec<char>,
    breaks: winc_core::wrap::Breaks,
    /// 行首的字符是否不是整行。
    truncated: bool,
    /// 窗口（没有窗口时为该行）第一个字符的位置。
    start: usize,
    /// 行末位置。
    end: usize,
}

impl WrappedLine {
    /// 读取第 `line` 行：`y` 是第一段的顶边，`line_start` 是行首位置，`content` 是逐行读取的内容，
    /// `chars` 是可以复用的缓冲区。
    fn read(
        app: &App,
        (line, y): (usize, f64),
        line_start: usize,
        content: &str,
        mut chars: Vec<char>,
    ) -> Self {
        let doc = app.editor.active().expect("调用方保证有当前文档");
        // 按整行断开的长行可达数千段，只取可见段及上下各一段。
        let count = doc.rows_of(line);
        let shown = visible_parts(y, count, app.layout.text, app.fonts.line_height);
        let parts = shown.start.saturating_sub(1)..(shown.end + 1).min(count);
        let window = (count > 1 && exceeds_head(content))
            .then(|| doc.line_window(line, parts.clone()))
            .flatten();
        chars.clear();
        let mut truncated = false;
        let mut breaks = winc_core::wrap::Breaks::default();
        if window.is_none() {
            chars.extend(content.chars().take(MAX_LINE_CHARS + 1));
            truncated = chars.len() > MAX_LINE_CHARS;
            chars.truncate(MAX_LINE_CHARS);
            breaks = fit_breaks(doc.line_breaks(line), chars.len());
        }
        let (start, len) = match &window {
            Some(w) => (line_start + w.col, w.chars.len()),
            None => (line_start, chars.len()),
        };
        Self {
            line,
            y,
            parts,
            window,
            chars,
            breaks,
            truncated,
            start,
            end: line_end(doc.text(), line, start, len, truncated),
        }
    }

    /// 确保 `held` 中是第 `line` 行，`y` 是该行第一段的顶边。
    pub(super) fn hold<'a>(
        held: &'a mut Option<Self>,
        app: &App,
        line: usize,
        y: f64,
    ) -> Option<&'a Self> {
        if held.as_ref().is_none_or(|h| h.line != line) {
            let mut chars = held.take().map_or_else(Vec::new, |h| h.chars);
            let text = app.editor.active().expect("调用方保证有当前文档").text();
            text.visit_lines(line, MAX_LINE_BYTES, |line, line_start, content| {
                let chars = std::mem::take(&mut chars);
                *held = Some(Self::read(app, (line, y), line_start, content, chars));
                ControlFlow::Break(())
            });
        }
        held.as_ref()
    }

    /// 返回（字符，断点，第一段的段号，是否延伸到行尾）。
    fn content(&self) -> (&[char], &winc_core::wrap::Breaks, usize, bool) {
        match self.window.as_deref() {
            Some(w) => (&w.chars, &w.breaks, w.part, w.ends),
            None => (&self.chars, &self.breaks, 0, true),
        }
    }

    /// 返回 `parts` 各段的位置范围（左闭右开），含最后一段时没有上限。
    pub(super) fn shown(&self) -> Range<usize> {
        let (chars, breaks, first_part, ends) = self.content();
        let first = self.parts.start.saturating_sub(first_part);
        let end = self.parts.end.saturating_sub(first_part);
        let from = breaks.start_of(first.min(breaks.rows() - 1));
        let to = match end < breaks.rows() {
            true => self.start + breaks.start_of(end),
            false if ends => usize::MAX,
            false => self.start + chars.len(),
        };
        self.start + from..to
    }

    /// 把选区 `selection` 涉及的各段及上下各一段加入 `rows`：（y，选中部分的 x 范围）。
    fn spans(
        &self,
        app: &App,
        selection: Selection,
        origin_x: f32,
        rows: &mut Vec<(f32, Option<(f32, f32)>)>,
    ) {
        let doc = app.editor.active().expect("调用方保证有当前文档");
        let (chars, breaks, first_part, ends) = self.content();
        let rule = doc.cell_rule(doc.tab_width(app.editor.tab_width));
        // 按窗口读取的长行和截断的行没有内联提示。
        let gaps = match self.window.is_none() && !self.truncated {
            true => doc.inlay_gaps(self.line),
            false => text::Gaps::NONE,
        };
        let len = chars.len();
        let part_at = |pos: usize| first_part + breaks.row_of(pos.saturating_sub(self.start));
        let touched = part_at(selection.from()).saturating_sub(1)..part_at(selection.to()) + 2;
        let parts = touched.start.max(self.parts.start)..touched.end.min(self.parts.end);
        for (whole_part, part) in parts
            .filter_map(|p| Some((p, p.checked_sub(first_part)?)))
            .filter(|&(_, part)| part < breaks.rows())
        {
            let r = breaks.range(part, len);
            let r = r.start.min(len)..r.end.min(len);
            let (a, b) = (self.start + r.start, self.start + r.end);
            let last = ends && part + 1 == breaks.rows();
            // 该段的末尾：最后一段为行尾，其他段到下一段的开头（不含）。
            let end = if last { self.end } else { b };
            let layout = text::RowX::segment(
                &chars[r.clone()],
                breaks.indent_units(part),
                rule,
                gaps,
                r.start,
            );
            let x_at = |pos: usize| {
                app.metrics
                    .text_x(origin_x)
                    .x(layout.x_of(pos.saturating_sub(a)))
            };
            // 最后一段按行尾判断；其他段只检查该段内的字符。
            let covered = if last {
                selection.from() <= end && selection.to() > a
            } else {
                selection.from() < end && selection.to() > a
            };
            let span = covered.then(|| {
                let x0 = x_at(selection.from().max(a));
                let mut x1 = x_at(selection.to().min(end));
                // 选区跨过行尾时多绘制一小截（0.6 个字符宽），表示换行符也被选中。
                if last && selection.to() > end {
                    x1 += app.metrics.cell * 0.6;
                }
                (x0, x1.max(x0 + 1.0))
            });
            let y = self.y + whole_part as f64 * f64::from(app.fonts.line_height);
            rows.push((y as f32, span));
        }
    }
}

/// 绘制自动换行时的选区 `selection`：每一段一块，相邻的块连成一片。
///
/// `held` 是上一个选区读取的最后一行，同一行上的下一个选区不再读取。
///
/// # Panics
///
/// `app` 没有当前文档时 panic。
pub(super) fn draw_wrapped_selection(
    app: &App,
    frame: &mut Frame<'_>,
    (selection, underline): (Selection, Option<Color>),
    segments: &[Range<usize>],
    origin_x: f32,
    row_y: &dyn Fn(usize) -> f64,
    held: &mut Option<WrappedLine>,
) {
    let doc = app.editor.active().expect("调用方保证有当前文档");
    let text = doc.text();
    let (clip, lh) = (app.layout.text, app.fonts.line_height);
    // 屏幕上从上到下的每一段：（y，选中部分的 x 范围）。
    let mut rows: Vec<(f32, Option<(f32, f32)>)> = Vec::new();
    let lines = selection_lines(text, selection);
    for range in segments.iter().map(|r| clamp_lines(r, &lines)) {
        if range.len() == 1 {
            let y = row_y(range.start);
            if let Some(line) = WrappedLine::hold(held, app, range.start, y) {
                line.spans(app, selection, origin_x, &mut rows);
            }
            continue;
        }
        if range.is_empty() {
            continue;
        }
        text.visit_lines(range.start, MAX_LINE_BYTES, |line, line_start, content| {
            if line >= range.end {
                return ControlFlow::Break(());
            }
            let chars = held.take().map_or_else(Vec::new, |h| h.chars);
            let read = WrappedLine::read(app, (line, row_y(line)), line_start, content, chars);
            read.spans(app, selection, origin_x, &mut rows);
            *held = Some(read);
            ControlFlow::Continue(())
        });
    }

    let color = selection_color(app);
    let covers = |other: Option<(f32, f32)>, x: f32| {
        other.is_some_and(|(a, b)| a <= x + 0.5 && b >= x - 0.5)
    };
    for (i, &(y, span)) in rows.iter().enumerate() {
        let Some((x0, x1)) = span else { continue };
        if let Some(color) = underline {
            frame.rect_clipped(underline_rect(x0, x1, y, lh), 0.0, color, clip);
            continue;
        }
        let above = i.checked_sub(1).and_then(|j| rows[j].1);
        let below = rows.get(i + 1).and_then(|r| r.1);
        let radius = |covered: bool| if covered { 0.0 } else { RADIUS_SELECTION };
        let radii = [
            radius(covers(above, x0 + 1.0)),
            radius(covers(above, x1 - 1.0)),
            radius(covers(below, x1 - 1.0)),
            radius(covers(below, x0 + 1.0)),
        ];
        frame.rect_clipped(Rect::new(x0, y, x1 - x0, lh), radii, color, clip);
    }
}

/// 返回一行中 `x0` 到 `x1` 一段文字的下划线：线宽 1 逻辑像素，距行底 2 逻辑像素。
pub(in crate::view) fn underline_rect(x0: f32, x1: f32, y: f32, line_height: f32) -> Rect {
    Rect::new(x0, y + line_height - 2.0, x1 - x0, 1.0)
}

/// 返回选区的底色；编辑区没有键盘焦点时使用较淡的 `Palette::selection_inactive`。
fn selection_color(app: &App) -> Color {
    if app.editor_focused() {
        app.palette.selection
    } else {
        app.palette.selection_inactive
    }
}

/// 绘制选区 `selection`：每行一块，跨行时相邻的块相连，只有外露的角绘制为圆角。
///
/// `columns` 是 CSV 按列对齐时各列的位置（调用方每帧取一次）。
///
/// # Panics
///
/// `app` 没有当前文档时 panic。
pub(super) fn draw_selection(
    app: &App,
    frame: &mut Frame<'_>,
    (selection, underline): (Selection, Option<Color>),
    segments: &[Range<usize>],
    columns: Option<&Columns>,
    origin_x: f32,
    row_y: &dyn Fn(usize) -> f32,
) {
    let doc = app.editor.active().expect("调用方保证有当前文档");
    let text = doc.text();
    // 选区在文本区右边缘之外的部分不可见，各行只读取到右边缘（见 `line_read_cap`）。
    let span = (origin_x, app.layout.text.right(), app.metrics.cell);
    let (cell, tab_width, clip) = (
        app.metrics.cell,
        doc.tab_width(app.editor.tab_width),
        app.layout.text,
    );
    let (Some(first), Some(last)) = (segments.first(), segments.last()) else {
        return;
    };

    // 上下各多取一行可见行，用于判断首尾两行的角是否需要圆角。
    let mut ranges = Vec::with_capacity(segments.len() + 2);
    // 第一个显示行之前没有可见行时（它是第 0 个显示行），不取上一行。
    if let Some(row) = doc.row_of(first.start).checked_sub(1) {
        let above = doc.line_of_row(row);
        ranges.push(above..above + 1);
    }
    ranges.extend(segments.iter().cloned());
    let below = doc.folds().visible_from(last.end);
    if below < text.line_count() {
        ranges.push(below..below + 1);
    }
    let cap = line_read_cap(doc, columns.is_some(), &ranges, span, (clip.x, tab_width));

    let mut spans: Vec<(usize, Option<(f32, f32)>)> = Vec::new();
    // CSV 按列对齐时各字符的显示列：各行共用一个缓冲区，只计算到选区在本行的终点为止。
    let mut cells = Vec::new();
    let lines = selection_lines(text, selection);
    for range in ranges.iter().map(|r| clamp_lines(r, &lines)) {
        if range.is_empty() {
            continue;
        }
        text.visit_lines(range.start, cap, |line, line_start, content| {
            if line >= range.end {
                return ControlFlow::Break(());
            }

            let shown = content.chars().take(MAX_LINE_CHARS + 1).count();
            let truncated = shown > MAX_LINE_CHARS || cut_by(content, cap);
            let line_end = line_end(text, line, line_start, shown.min(MAX_LINE_CHARS), truncated);

            let span = (selection.from() <= line_end && selection.to() > line_start).then(|| {
                let slice = RopeSlice::from(content);
                let rule = doc.cell_rule(tab_width);
                if let Some(c) = columns {
                    let to = selection.to().min(line_end) - line_start;
                    c.layout(
                        (slice, doc.open_field(line)),
                        rule.with_advance(text::Advance::GRID),
                        to,
                        &mut cells,
                        None,
                    );
                }
                // 显示整行的超长行：选区可以超出读到的开头部分，按列索引换算。
                let whole = truncated && doc.shows_whole_line(line);
                let x_of = |pos: usize| {
                    let col = pos - line_start;
                    use text::CellLayout;
                    let units = match columns {
                        Some(_) => cells[col.min(cells.len() - 1)] * text::SUB,
                        None if whole => doc.col_to_x(line, col, tab_width),
                        None => {
                            let gaps = if truncated {
                                text::Gaps::NONE
                            } else {
                                doc.inlay_gaps(line)
                            };
                            text::Units { rule, gaps }.col_to_cell(slice, col)
                        }
                    };
                    app.metrics.text_x(origin_x).x(units)
                };
                let x0 = x_of(selection.from().max(line_start));
                let mut x1 = x_of(selection.to().min(line_end));

                // 选区跨过行尾时多绘制一小截（0.6 个字符宽），表示换行符也被选中。
                if selection.to() > line_end {
                    x1 += cell * 0.6;
                }

                (x0, x1)
            });
            spans.push((line, span));
            ControlFlow::Continue(())
        });
    }

    // 某个角被相邻行的选区覆盖时不绘制圆角。
    let color = selection_color(app);
    let covers = |other: Option<(f32, f32)>, x: f32| {
        other.is_some_and(|(a, b)| a <= x + 0.5 && b >= x - 0.5)
    };

    for (i, &(line, span)) in spans.iter().enumerate() {
        let Some((x0, x1)) = span else { continue };

        if !segments.iter().any(|r| r.contains(&line)) {
            continue;
        }
        if let Some(color) = underline {
            let rect = underline_rect(x0, x1, row_y(line), app.fonts.line_height);
            frame.rect_clipped(rect, 0.0, color, clip);
            continue;
        }

        let above = i.checked_sub(1).and_then(|j| spans[j].1);
        let below = spans.get(i + 1).and_then(|s| s.1);
        let radius = |covered: bool| if covered { 0.0 } else { RADIUS_SELECTION };
        let radii = [
            radius(covers(above, x0 + 1.0)),
            radius(covers(above, x1 - 1.0)),
            radius(covers(below, x1 - 1.0)),
            radius(covers(below, x0 + 1.0)),
        ];
        let rect = Rect::new(x0, row_y(line), x1 - x0, app.fonts.line_height);
        frame.rect_clipped(rect, radii, color, clip);
    }
}

/// 组字文字的字符和定点宽度，行内占位和绘制共用一次测量。
pub(super) struct PreeditLayout {
    chars: Vec<char>,
    units: Vec<usize>,
    width: usize,
}

impl PreeditLayout {
    pub(super) fn new(app: &App, text: &str, tab_width: usize) -> Self {
        let chars: Vec<_> = text.chars().collect();
        let rule = text::CellRule::plain(tab_width).with_advance(app.metrics.advance);
        let units = loose_units(&chars, rule);
        let width = units.iter().sum();
        Self {
            chars,
            units,
            width,
        }
    }

    pub(super) fn cells(&self) -> usize {
        self.width.div_ceil(text::SUB)
    }
}

/// 绘制光标，或输入法正在组字的文本及其中的光标；返回输入法候选框应对齐的矩形。
///
/// `reserved` 是行内已预留位置的组字排版。未预留时先铺一层编辑区底色。
pub(super) fn draw_caret(
    app: &App,
    frame: &mut Frame<'_>,
    x: f32,
    reserved: Option<&PreeditLayout>,
    y: f32,
    baseline: f32,
    clip: Rect,
) -> Rect {
    let p = &*app.palette;
    let cell = app.metrics.cell;
    let preedit = app.preedit_at(Focus::Editor);

    if preedit.is_empty() {
        caret_bar(app, frame, x, y, clip);
        return caret_rect(x, y, app.fonts.line_height);
    }

    let overlay;
    let PreeditLayout {
        chars,
        units,
        width,
    } = match reserved {
        Some(layout) => layout,
        None => {
            overlay = PreeditLayout::new(app, preedit, app.editor.active_tab_width());
            &overlay
        }
    };
    let axis = app.metrics.text_x(x);
    let width = axis.x(*width) - x;
    if reserved.is_none() {
        frame.surface_clipped(
            Rect::new(x, y, width, app.fonts.line_height),
            0.0,
            p.editor_bg,
            clip,
        );
    }
    let mut offset = 0;
    let mut joined = 0;
    for (col, &step) in units.iter().enumerate() {
        let left = axis.x(offset);
        offset += step;
        if col >= joined {
            let font = (Font::mono(app.fonts.code), cell, axis.x(offset) - left);
            joined =
                col + draw_grid_char(frame, font, (left, baseline), (chars, col), p.text, clip);
        }
    }

    frame.rect_clipped(
        Rect::new(x, baseline + 3.0, width, 1.0),
        0.0,
        p.accent,
        clip,
    );
    let at = app.preedit_cursor(preedit).map(|byte| {
        let count = preedit[..byte].chars().count();
        axis.x(units[..count].iter().sum())
    });
    if let Some(at) = at {
        caret_bar(app, frame, at, y, clip);
    }
    caret_rect(at.unwrap_or(axis.x(offset)), y, app.fonts.line_height)
}

/// 返回按格排列的组字文字 `text` 中输入法光标的横坐标（[`App::preedit_cursor`]）：`cells` 是
/// 各字所占的格数，`x` 是组字文字的左边缘，`cell` 是一格的宽度。没有光标时为 `None`。
pub(in crate::view) fn preedit_cursor_x(
    app: &App,
    text: &str,
    cells: &[usize],
    x: f32,
    cell: f32,
) -> Option<f32> {
    let before = text[..app.preedit_cursor(text)?].chars().count();
    Some(x + cells[..before].iter().sum::<usize>() as f32 * cell)
}

/// 绘制 Vim 模式的光标：覆盖字符 `c` 的块、字符下方的横线，或空心的块。
///
/// `(x, y, width)` 是字符的位置与宽度，`baseline` 是所在行的基线，
/// `under` 是光标所在的行和列（行尾之后为 `None`）。光标位于 emoji 序列上时块覆盖整个序列。
/// 实心块之下的字符用背景色重绘；实心块与横线随光标闪烁，空心块不闪烁。
pub(in crate::view) fn draw_modal_caret(
    app: &App,
    frame: &mut Frame<'_>,
    (x, y, width): (f32, f32, f32),
    under: Option<(&[char], usize)>,
    baseline: f32,
    shape: CaretShape,
    clip: Rect,
) {
    let p = &*app.palette;
    let cell = app.metrics.cell;
    let under = under.filter(|&(chars, col)| col < chars.len());
    // 光标位于 emoji 序列上时块覆盖整个序列，否则取调用方给出的宽度。
    let width = under.map_or(width, |(chars, col)| {
        let len = winc_emoji::sequence_len(chars[col..].iter().copied());
        let span = text::sequence_cells(chars[col..col + len].iter().copied(), 0, 1);
        if len > 1 && span > 0 {
            span as f32 * cell
        } else {
            width
        }
    });
    let block = Rect::new(x, y, width.max(1.0), app.fonts.line_height);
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
        CaretShape::Underline => {
            let line = Rect::new(block.x, block.bottom() - 2.0, block.w, 2.0);
            app.note_blink_rect(line.intersect(clip));
            if app.blink.visible {
                frame.rect_clipped(line, 0.0, p.caret, clip);
            }
        }
        CaretShape::Block => {
            app.note_blink_rect(block.intersect(clip));
            if app.blink.visible {
                frame.rect_clipped(block, 1.0, p.caret, clip);
                if let Some((chars, col)) = under {
                    let c = chars[col];
                    if app.render_control_characters()
                        && let Some(label) = text::control_label(c)
                    {
                        draw_control_label(app, frame, (x, y, width), label, p.editor_bg, clip);
                    } else if !c.is_whitespace() && !c.is_control() {
                        let font = (Font::mono(app.fonts.code), cell, width);
                        let at = (x, baseline);
                        draw_grid_cluster(frame, font, at, (chars, col), p.editor_bg, clip);
                    }
                }
            }
        }
    }
}

/// 绘制可编辑文字中的主光标，形状取自 [`App::styled_caret`]；返回输入法候选框应对齐的矩形。
///
/// `(x, y, width)` 与 `under` 见 [`draw_modal_caret`]；输入法组字时按 [`draw_caret`] 绘制。
pub(in crate::view) fn draw_text_caret(
    app: &App,
    frame: &mut Frame<'_>,
    (x, y, width): (f32, f32, f32),
    under: Option<(&[char], usize)>,
    baseline: f32,
    clip: Rect,
) -> Rect {
    match app.styled_caret() {
        Some(shape) if app.preedit_at(Focus::Editor).is_empty() => {
            draw_modal_caret(app, frame, (x, y, width), under, baseline, shape, clip);
            caret_rect(x, y, app.fonts.line_height)
        }
        _ => draw_caret(app, frame, x, None, y, baseline, clip),
    }
}

/// 绘制可编辑文字中主光标以外的光标，形状取自 [`App::styled_caret`]；参数见 [`draw_text_caret`]。
pub(in crate::view) fn draw_extra_caret(
    app: &App,
    frame: &mut Frame<'_>,
    (x, y, width): (f32, f32, f32),
    under: Option<(&[char], usize)>,
    baseline: f32,
    clip: Rect,
) {
    match app.styled_caret() {
        Some(shape) => draw_modal_caret(app, frame, (x, y, width), under, baseline, shape, clip),
        None => caret_bar(app, frame, x, y, clip),
    }
}

/// 在一行的顶边 `y` 处、横坐标 `x` 绘制一道光标竖线；处于闪烁周期的熄灭阶段时不绘制。
pub(in crate::view) fn caret_bar(app: &App, frame: &mut Frame<'_>, x: f32, y: f32, clip: Rect) {
    let bar = Rect::new(
        app.metrics.text_x(x).x(0),
        y + 1.0,
        2.0,
        app.fonts.line_height - 2.0,
    );
    app.note_blink_rect(bar.intersect(clip));
    if app.blink.visible {
        frame.rect_clipped(bar, 1.0, app.palette.caret, clip);
    }
}

/// 返回光标旁括号及与之配对的括号的位置；没有时返回 `None`。
///
/// 结果按（文档、版本号、光标位置）缓存：在大文件中向前查找需要读取多行，光标不动时无需每帧重算。
pub(super) fn matching_brace(app: &mut App, index: usize) -> Option<(usize, usize)> {
    let doc = &mut app.editor.documents[index];
    let key = BraceKey {
        doc: doc.id,
        revision: doc.revision,
        head: doc.selection.head,
        syntax: doc.highlighter.syntax_revision(),
    };

    let pane = app.editor.panes.focused;
    if let Some(&(cached, found)) = app.caches.brace_cache.get(&pane)
        && cached == key
    {
        return found;
    }

    let found = doc.matching_bracket(BRACE_SCAN_LIMIT);
    app.caches.brace_cache.insert(pane, (key, found));
    found
}
