//! 网格的绘制：终端颜色换算、按样式分段绘制一行、光标、输入法组字。

use super::*;
use winc_pty::width::{char_width, is_emoji_tail};

use crate::view::editor::ligature_at;
use crate::view::shaped::{self, SHAPED_RUN};

/// 一段文字绘制用的颜色（见 [`Colors::style`]）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Paint {
    /// 文字的颜色：已按最低对比度调整。
    pub(super) fg: Color,
    /// 以颜色拼接图形的字符（见 [`is_shape`]）的颜色：程序指定的字色，不按对比度调整。
    pub(super) shape: Color,
    /// 底色；是默认底色时为 `None`，不必绘制。
    pub(super) bg: Option<Color>,
}

/// 字符 `c` 是否以颜色拼接图形：制表符与方块元素（U+2500–259F）、Powerline 分隔符
/// （U+E0B0–E0D7）。
///
/// 这类字符的字色须与相邻格子的底色完全一致，图形才能与相邻的色块衔接；提高对比度会改变字色，
/// 衔接处出现颜色不同的色块，因此不做对比度调整。
pub(super) fn is_shape(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259f}' | '\u{e0b0}'..='\u{e0d7}')
}

/// 字符 `c` 是否是可向右侧空格借宽的 Unicode 私有区图标（Nerd Font 等），不含拼接图形。
fn is_private_use(c: char) -> bool {
    !is_shape(c)
        && matches!(
            c,
            '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}' | '\u{100000}'..='\u{10fffd}'
        )
}

/// 私有区图标占据 1 格且紧邻的下一格为空格、背景与选区一致时，允许向右侧借用 1 格宽度。
#[allow(clippy::too_many_arguments)]
fn spare_cell(
    c: char,
    w: usize,
    col: usize,
    part_idx: usize,
    after: &str,
    parts: &[Segment<'_>],
    styles: &[Paint],
    marks: &[(usize, usize, Color)],
    cell: f32,
    row_width: f32,
) -> usize {
    if w != 1 || !is_private_use(c) {
        return 0;
    }
    let next = col + 1;
    if (next as f32 + 1.0) * cell > row_width + 0.5 {
        return 0;
    }
    if marks
        .iter()
        .any(|&(s, e, _)| (s..e).contains(&col) != (s..e).contains(&next))
    {
        return 0;
    }
    if let Some((next_ch, _)) = cells(after).find(|&(_, w)| w > 0) {
        return usize::from(next_ch == ' ');
    }
    let current_bg = styles[part_idx].bg;
    if let Some((next_part, next_style)) = parts.get(part_idx + 1).zip(styles.get(part_idx + 1))
        && next_part.start == next
    {
        let clean = next_style.bg == current_bg
            && next_part.style.attrs.underline() == Underline::None
            && !next_part.style.attrs.has(Attrs::STRIKE);
        return usize::from(
            clean
                && cells(next_part.text)
                    .find(|&(_, w)| w > 0)
                    .is_some_and(|(ch, _)| ch == ' '),
        );
    }
    usize::from(current_bg.is_none())
}

/// 把终端的颜色换成界面颜色。
pub(super) struct Colors<'a> {
    /// 绘制用的配色。
    pub(super) p: &'a winc_theme::Palette,
    /// 整屏反色（DECSCNM）。
    pub(super) reverse: bool,
    /// 对比度保护的最低对比度（0 表示关）。
    pub(super) min: f32,
    /// 粗体的前 8 种颜色绘制成亮色（`terminal.boldIsBright`）。
    pub(super) bright: bool,
}

impl Colors<'_> {
    fn default_fg(&self) -> Color {
        if self.reverse {
            self.p.terminal_bg
        } else {
            self.p.terminal_fg
        }
    }

    pub(super) fn default_bg(&self) -> Color {
        if self.reverse {
            self.p.terminal_fg
        } else {
            self.p.terminal_bg
        }
    }

    fn resolve(&self, color: TermColor, default: Color) -> Color {
        match color {
            TermColor::Default => default,
            TermColor::Indexed(i @ 0..=15) => self.p.ansi[usize::from(i)],
            TermColor::Indexed(i) => {
                let [r, g, b] = winc_pty::protocol::Theme::default().color(i);
                rgb(r, g, b)
            }
            TermColor::Rgb(r, g, b) => rgb(r, g, b),
        }
    }

    /// 一段文字绘制用的颜色：反色、淡色、隐藏都算进去。
    pub(super) fn style(&self, style: &Style) -> Paint {
        let attrs = style.attrs;
        let fg = match style.fg {
            TermColor::Indexed(i @ 0..=7) if self.bright && attrs.has(Attrs::BOLD) => {
                TermColor::Indexed(i + 8)
            }
            fg => fg,
        };
        let mut fg = self.resolve(fg, self.default_fg());
        let mut bg = match style.bg {
            TermColor::Default => None,
            color => Some(self.resolve(color, self.default_bg())),
        };
        if attrs.has(Attrs::INVERSE) {
            let back = bg.unwrap_or_else(|| self.default_bg());
            bg = Some(fg);
            fg = back;
        }
        let under = bg.unwrap_or_else(|| self.default_bg());
        if attrs.has(Attrs::DIM) {
            fg = blend(fg, under, 0.5);
        }
        if attrs.has(Attrs::HIDDEN) {
            fg = under;
        }
        let shape = fg;
        if !attrs.has(Attrs::HIDDEN) && !attrs.has(Attrs::DIM) {
            // 淡色是程序有意压低的亮度，不再提高对比度。
            fg = readable(fg, under, self.min);
        }
        Paint { fg, shape, bg }
    }
}

fn rgb(r: u8, g: u8, b: u8) -> Color {
    Color::hex(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
}

/// `fg` 和 `bg` 按 `t`（`fg` 的比例）调和。
fn blend(fg: Color, bg: Color, t: f32) -> Color {
    let mix = |a: f32, b: f32| a * t + b * (1.0 - t);
    Color {
        r: mix(fg.r, bg.r),
        g: mix(fg.g, bg.g),
        b: mix(fg.b, bg.b),
        a: 1.0,
    }
}

/// 一行里的一段：从第几格到第几格，文字和样式。
pub(super) struct Segment<'a> {
    /// 起始格（从 0 起）。
    pub(super) start: usize,
    /// 结束格（不含）；宽字占两格。
    pub(super) end: usize,
    /// 这一段的文字（`line.text` 中的一段）。
    pub(super) text: &'a str,
    /// 绘制这一段用的颜色与属性。
    style: Style,
}

/// 按样式段把一行切开。
pub(super) fn segments(line: &Line) -> Vec<Segment<'_>> {
    let default = [winc_pty::protocol::Run {
        start: 0,
        style: Style::default(),
    }];
    let runs = if line.runs.is_empty() {
        &default[..]
    } else {
        &line.runs[..]
    };

    let mut out = Vec::with_capacity(runs.len());
    let (mut col, mut byte) = (0, 0);
    let mut chars = cells(&line.text).peekable();
    for (i, run) in runs.iter().enumerate() {
        let until = runs.get(i + 1).map_or(usize::MAX, |r| usize::from(r.start));
        let (start, from) = (col, byte);
        while let Some(&(c, w)) = chars.peek() {
            // 组合字符跟着前一个字，留在这一段里。
            if w > 0 && col >= until {
                break;
            }
            col += w;
            byte += c.len_utf8();
            chars.next();
        }
        out.push(Segment {
            start,
            end: col,
            text: &line.text[from..byte],
            style: run.style,
        });
    }
    out
}

/// 绘制一行。
///
/// `marks` 是要铺的底色（选区、查找的匹配）：（起始格，结束格，颜色）。
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_line(
    app: &App,
    frame: &mut Frame<'_>,
    colors: &Colors<'_>,
    line: &Line,
    row: Rect,
    baseline: f32,
    marks: &[(usize, usize, Color)],
    clip: Rect,
) {
    let (cell, size) = (app.metrics.terminal_cell, app.fonts.terminal);
    let parts = segments(line);
    let styles: Vec<Paint> = parts.iter().map(|p| colors.style(&p.style)).collect();
    let x_of = |col: usize| row.x + col as f32 * cell;

    for (part, paint) in parts.iter().zip(&styles) {
        if let Some(bg) = paint.bg
            && part.end > part.start
        {
            let rect = Rect::new(
                x_of(part.start),
                row.y,
                (part.end - part.start) as f32 * cell,
                row.h,
            );
            frame.rect_clipped(rect, 0.0, bg, clip);
        }
    }
    for &(start, end, color) in marks {
        // 面板刚变窄、重排好的屏幕还没回来时，选区的起点可能在新的宽度外面：底色最多铺 10000 格，
        // 屏幕宽度远小于这个上限，异常的值不会画到屏幕外。
        let end = end.min(start + 10_000).max(start);
        let rect = Rect::new(x_of(start), row.y, (end - start) as f32 * cell, row.h);
        frame.rect_clipped(rect, 0.0, color, clip);
    }

    let ligatures = app.config.editor_font_ligatures == Some(true);
    let mut chars: Vec<char> = Vec::new();
    for (part_idx, (part, &Paint { fg, shape, .. })) in parts.iter().zip(&styles).enumerate() {
        let attrs = part.style.attrs;
        let mut font = Font::new(TERMINAL_FONT, size);
        if attrs.has(Attrs::BOLD) {
            font = font.bold();
        }
        font.italic = attrs.has(Attrs::ITALIC);
        let mut col = part.start;
        // 前一个占格子的字：所在列和占几格，组合字符画在它上面。
        let mut base: Option<(usize, usize)> = None;
        // 当前字符在 `part.text` 中的字节偏移。emoji 序列随首字符整体绘制；
        // `joined` 之前的字符已经绘制。
        let (mut offset, mut joined) = (0, 0);
        // 当前字符在 `part.text` 中的字符序号。
        let mut index = 0;
        if !attrs.has(Attrs::HIDDEN) {
            if !part.text.is_empty()
                && part.text.bytes().all(|b| (0x20..=0x7e).contains(&b))
                && (!ligatures || !part.text.bytes().any(|b| b.is_ascii_punctuation()))
            {
                frame.cell_ascii_run(
                    font,
                    (x_of(part.start), baseline),
                    cell,
                    part.text,
                    fg,
                    clip,
                );
            } else {
                if ligatures {
                    chars.clear();
                    chars.extend(part.text.chars());
                }
                for (c, w) in cells(part.text) {
                    index += 1;
                    let rest = &part.text[offset..];
                    offset += c.len_utf8();
                    if offset <= joined {
                        col += w;
                        continue;
                    }
                    if w == 0 {
                        if !is_emoji_tail(c) {
                            let at = base.map(|(at, cells)| (x_of(at), cells));
                            draw_mark(frame, (font, cell), (at, x_of(col), baseline), c, fg, clip);
                        }
                        continue;
                    }
                    base = Some((col, w));
                    let at = Rect::new(x_of(col), row.y, w as f32 * cell, row.h);
                    let fg = if is_shape(c) { shape } else { fg };
                    let start = (x_of(col), baseline);
                    // 连字只含单格的 ASCII 符号，字节数、字符数和格数相同，且不越出本段的样式。
                    if ligatures
                        && let Some(end) =
                            ligature_at(&chars, index - 1, (chars.len(), chars.len()))
                    {
                        let len = end - (index - 1);
                        if frame.cell_ligatures(font, start, cell, &rest[..len], fg, clip) {
                            joined = offset - c.len_utf8() + len;
                            base = Some((col + len - 1, 1));
                            col += w;
                            continue;
                        }
                    }
                    if let Some(drawn) =
                        draw_shaped(frame, (font, cell), start, rest, true, fg, clip)
                    {
                        joined = offset - c.len_utf8() + drawn;
                        col += w;
                        continue;
                    }
                    // 序列占其中各字符的格数之和：国旗的两个区域指示符各占一格。
                    let whole = sequence_prefix(rest).filter(|unit| {
                        let span = cells(unit).map(|(_, w)| w).sum();
                        let x = x_of(col);
                        frame.cell_sequence(size, (x, baseline), cell, span, unit, fg, clip)
                    });
                    if let Some(unit) = whole {
                        joined = offset - c.len_utf8() + unit.len();
                    } else if c != ' ' && !draw_cell_graphic(frame, c, at, fg, clip) {
                        let at = (x_of(col), baseline);
                        let spare = spare_cell(
                            c,
                            w,
                            col,
                            part_idx,
                            &part.text[offset..],
                            &parts,
                            &styles,
                            marks,
                            cell,
                            row.w,
                        );
                        let span = cpui_render::CellSpan::new(w).with_spare(spare);
                        frame.cell_char_in(font, at, cell, span, c, fg, clip);
                    }
                    col += w;
                }
            }
        }
        let span = |y: f32, h: f32| {
            Rect::new(
                x_of(part.start),
                y,
                (part.end - part.start) as f32 * cell,
                h,
            )
        };
        let underline = attrs.underline();
        if underline != Underline::None && part.end > part.start {
            let color = match part.style.underline_color {
                TermColor::Default => fg,
                c => colors.resolve(c, fg),
            };
            let (x0, x1) = (x_of(part.start), x_of(part.end));
            draw_underline(frame, underline, (x0, x1), baseline + 2.0, color, clip);
        }
        if attrs.has(Attrs::STRIKE) && part.end > part.start {
            let y = (baseline - app.metrics.terminal.x_height / 2.0).round();
            frame.rect_clipped(span(y, 1.0), 0.0, fg, clip);
        }
    }
}

/// 整形绘制 `text` 开头需要整形的一段文字（见 [`shaped::draw_shaped_run`]），返回绘制的字节数；
/// 开头只有一个不需要整形的字符时不绘制，返回 `None`。`whole` 为假时只画第一个字形簇。
pub(super) fn draw_shaped(
    frame: &mut Frame<'_>,
    font: (Font, f32),
    at: (f32, f32),
    text: &str,
    whole: bool,
    color: Color,
    clip: Rect,
) -> Option<usize> {
    let mut chars = text.char_indices();
    let (_, first) = chars.next()?;
    let (mut end, mut count, mut more) = (first.len_utf8(), 1, false);
    for (at, c) in chars.take_while(|&(_, c)| shaped::joins(c)) {
        if count == SHAPED_RUN {
            more = true;
            break;
        }
        (end, count) = (at + c.len_utf8(), count + 1);
    }
    if count == 1 && !winc_core::text::shaping::needs_shaping(first) {
        return None;
    }
    let run = &text[..end];
    let drawn =
        shaped::draw_shaped_run(frame, font, at, run, char_width, (whole, more), color, clip);
    (drawn > 0).then_some(drawn)
}

/// `text` 以多字符的 emoji 序列开头时返回该序列，否则返回 `None`。
fn sequence_prefix(text: &str) -> Option<&str> {
    let mut chars = text.chars();
    let (first, next) = (chars.next()?, chars.next()?);
    if !winc_emoji::may_join(first, next) {
        return None;
    }
    let len = winc_emoji::sequence_len(text.chars());
    let end = text
        .char_indices()
        .nth(len)
        .map_or(text.len(), |(at, _)| at);
    (len > 1).then(|| &text[..end])
}

/// 绘制组合字符（重音符号），它不占格子。
///
/// 字形不占宽度时（多数字体），原点放在所附的字结束处（`end`）、不做居中，与编辑区的画法相同：字形
/// 自带向左的偏移，落在前一个字上。有的等宽字体给组合字符一整格的宽度、字形画在这一格里：那就和
/// 前一个字（`base`：左边和占几格）画在同一格里。
fn draw_mark(
    frame: &mut Frame<'_>,
    (font, cell): (Font, f32),
    (base, end, baseline): (Option<(f32, usize)>, f32, f32),
    c: char,
    color: Color,
    clip: Rect,
) {
    let mut buf = [0; 4];
    let advance = frame.measure(font, c.encode_utf8(&mut buf));
    let (x, cells) = match base {
        Some(base) if advance > 0.0 => base,
        _ => (end, 0),
    };
    frame.cell_char(font, (x, baseline), cell, cells, c, color, clip);
}

/// 把方块元素（U+2580–259F）拆成矩形，依次交给 `part`；其他字符返回假。
///
/// 每个矩形是占格子的比例（左，上，右，下）和不透明度。浅、中、深阴影的不透明度取 Unicode 字符表
/// 标注的 25%、50%、75%。
pub(super) fn block_parts(c: char, mut part: impl FnMut([f32; 4], f32)) -> bool {
    const UPPER_LEFT: [f32; 4] = [0.0, 0.0, 0.5, 0.5];
    const UPPER_RIGHT: [f32; 4] = [0.5, 0.0, 1.0, 0.5];
    const LOWER_LEFT: [f32; 4] = [0.0, 0.5, 0.5, 1.0];
    const LOWER_RIGHT: [f32; 4] = [0.5, 0.5, 1.0, 1.0];
    const FULL: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    let eighths = |n: u32| n as f32 / 8.0;
    let code = u32::from(c);
    let quadrants: &[[f32; 4]] = match c {
        '\u{2580}' => &[[0.0, 0.0, 1.0, 0.5]],
        '\u{2581}'..='\u{2588}' => {
            part([0.0, 1.0 - eighths(code - 0x2580), 1.0, 1.0], 1.0);
            return true;
        }
        '\u{2589}'..='\u{258F}' => {
            part([0.0, 0.0, eighths(0x2590 - code), 1.0], 1.0);
            return true;
        }
        '\u{2590}' => &[[0.5, 0.0, 1.0, 1.0]],
        '\u{2591}'..='\u{2593}' => {
            part(FULL, (code - 0x2590) as f32 * 0.25);
            return true;
        }
        '\u{2594}' => &[[0.0, 0.0, 1.0, 0.125]],
        '\u{2595}' => &[[0.875, 0.0, 1.0, 1.0]],
        '\u{2596}' => &[LOWER_LEFT],
        '\u{2597}' => &[LOWER_RIGHT],
        '\u{2598}' => &[UPPER_LEFT],
        '\u{2599}' => &[UPPER_LEFT, LOWER_LEFT, LOWER_RIGHT],
        '\u{259A}' => &[UPPER_LEFT, LOWER_RIGHT],
        '\u{259B}' => &[UPPER_LEFT, UPPER_RIGHT, LOWER_LEFT],
        '\u{259C}' => &[UPPER_LEFT, UPPER_RIGHT, LOWER_RIGHT],
        '\u{259D}' => &[UPPER_RIGHT],
        '\u{259E}' => &[UPPER_RIGHT, LOWER_LEFT],
        '\u{259F}' => &[UPPER_RIGHT, LOWER_LEFT, LOWER_RIGHT],
        _ => return false,
    };
    for &quadrant in quadrants {
        part(quadrant, 1.0);
    }
    true
}

/// 按矢量方式绘制制表符、方块元素或 Powerline 分隔符；普通文字字符返回假。
fn draw_cell_graphic(frame: &mut Frame<'_>, c: char, at: Rect, color: Color, clip: Rect) -> bool {
    super::box_drawing::draw_box_drawing(frame, c, at, color, clip)
        || draw_block_element(frame, c, at, color, clip)
        || super::powerline::draw_powerline(frame, c, at, color, clip)
}

/// 在格子 `at` 内绘制方块元素 `c`，相邻格子之间没有缝隙；其他字符不绘制并返回假。
///
/// 字体的字形通常低于行高，直接绘制时上下两行之间会露出底色。
fn draw_block_element(frame: &mut Frame<'_>, c: char, at: Rect, color: Color, clip: Rect) -> bool {
    block_parts(c, |[left, top, right, bottom], opacity| {
        let rect = Rect::new(
            at.x + left * at.w,
            at.y + top * at.h,
            (right - left) * at.w,
            (bottom - top) * at.h,
        );
        frame.rect_clipped(rect, 0.0, color.alpha(opacity), clip);
    })
}

/// 在 `x0..x1`（逻辑像素）、上沿为 `y` 处绘制样式为 `underline` 的下划线，线宽 1 逻辑像素。
///
/// 点线每 2 像素一点，虚线画 3 像素、空 2 像素，波浪线见 [`draw_curly_underline`]。
fn draw_underline(
    frame: &mut Frame<'_>,
    underline: Underline,
    (x0, x1): (f32, f32),
    y: f32,
    color: Color,
    clip: Rect,
) {
    let line = |frame: &mut Frame<'_>, from: f32, to: f32, y: f32| {
        frame.rect_clipped(Rect::new(from, y, to.min(x1) - from, 1.0), 0.0, color, clip);
    };
    // 只画落在裁剪范围内的部分：一行可能很宽，点线、虚线逐段绘制。
    let start = x0.max(clip.x);
    let end = x1.min(clip.right());
    let steps = |period: f32| {
        let first = x0 + ((start - x0) / period).floor() * period;
        (0..)
            .map(move |i| first + i as f32 * period)
            .take_while(move |&x| x < end)
    };
    match underline {
        Underline::None => {}
        Underline::Single => line(frame, x0, x1, y),
        Underline::Double => {
            line(frame, x0, x1, y);
            line(frame, x0, x1, y + 2.0);
        }
        Underline::Dotted => steps(2.0).for_each(|x| line(frame, x, x + 1.0, y)),
        Underline::Dashed => steps(5.0).for_each(|x| line(frame, x, x + 3.0, y)),
        Underline::Curly => draw_curly_underline(frame, (x0, x1), y, color, clip),
    }
}

/// 第 `col` 格上的字占几格（光标遮住宽字符时绘制成两格宽）。
pub(super) fn width_at(line: &Line, col: usize) -> usize {
    let mut at = 0;
    for (_, w) in cells(&line.text) {
        if w == 0 {
            continue;
        }
        if at == col {
            return w;
        }
        at += w;
        if at > col {
            break;
        }
    }
    1
}

/// 光标：焦点在终端时按 [`App::terminal_cursor`] 的形状绘制实心的（方块里的字反色重绘），
/// 不在时绘制空心方块；各形状只占字体的上升部和下降部，不含行距。
///
/// 整屏反色时光标用默认字色，光标色和反色后的底色可能相近。
pub(super) fn draw_cursor(
    app: &App,
    frame: &mut Frame<'_>,
    colors: &Colors<'_>,
    tab: &TermTab,
    at: Rect,
    focused: bool,
    clip: Rect,
) {
    use winc_pty::protocol::CursorShape;

    let (caret, ink) = if colors.reverse {
        (colors.default_fg(), colors.default_bg())
    } else {
        (colors.p.terminal_cursor, colors.p.terminal_cursor_text)
    };
    let (ascent, descent) = (app.metrics.terminal.ascent, app.metrics.terminal.descent);
    let baseline = baseline_in(at, ascent, descent);
    let top = (baseline - ascent).round().clamp(at.y, at.bottom());
    let bottom = (baseline + descent).round().clamp(top, at.bottom());
    let body = Rect::new(at.x, top, at.w, bottom - top);
    if body.h == 0.0 {
        return;
    }
    if !focused {
        let mut edge = |r: Rect| frame.rect_clipped(r, 0.0, caret, clip);
        let thickness = body.h.min(1.0);
        edge(Rect::new(body.x, body.y, body.w, thickness));
        edge(Rect::new(body.x, bottom - thickness, body.w, thickness));
        edge(Rect::new(body.x, body.y, 1.0, body.h));
        edge(Rect::new(body.right() - 1.0, body.y, 1.0, body.h));
        return;
    }
    let (shape, blink) = app.terminal_cursor(tab.cursor);
    if !app.blink.visible && blink {
        return;
    }
    match shape {
        CursorShape::Bar => {
            frame.rect_clipped(Rect::new(body.x, body.y, 2.0, body.h), 0.0, caret, clip);
        }
        CursorShape::Underline => {
            let thickness = body.h.min(2.0);
            frame.rect_clipped(
                Rect::new(body.x, bottom - thickness, body.w, thickness),
                0.0,
                caret,
                clip,
            );
        }
        CursorShape::Block => {
            frame.rect_clipped(body, 0.0, caret, clip);
            // 方块内的字用底色重绘，样式和组合字符与网格相同，被光标覆盖后仍然可见。
            let row = tab.rows.get(usize::from(tab.cursor.row));
            if let Some(cluster) =
                row.and_then(|line| cluster_at(line, usize::from(tab.cursor.col)))
            {
                let ink_clip = clip.intersect(Rect::new(clip.x, body.y, clip.w, body.h));
                draw_cluster(app, frame, &cluster, at, ink, ink_clip);
            }
        }
    }
}

/// 一格上的字：基本字符、所附的组合字符和样式。
pub(super) struct Cluster {
    /// 占格子的字符。
    pub(super) base: char,
    /// 所附的组合字符。
    pub(super) marks: Vec<char>,
    /// 基本字符和连入它的 emoji 序列的其余字符；不是序列时只有基本字符。
    pub(super) text: String,
    /// 这一格的样式。
    pub(super) style: Style,
}

/// 返回第 `col` 格上的字；落在宽字符的后半格或空白处时返回 `None`。
pub(super) fn cluster_at(line: &Line, col: usize) -> Option<Cluster> {
    let parts = segments(line);
    let part = parts.iter().find(|p| p.start <= col && col < p.end)?;
    let mut at = part.start;
    let mut found: Option<Cluster> = None;
    for (c, w) in cells(part.text) {
        match (&mut found, w) {
            (Some(cluster), 0) if !is_emoji_tail(c) => cluster.marks.push(c),
            (Some(cluster), 0) => cluster.text.push(c),
            (None, 0) => {}
            (Some(_), _) => break,
            (None, _) if at == col => {
                found = Some(Cluster {
                    base: c,
                    marks: Vec::new(),
                    text: c.to_string(),
                    style: part.style,
                });
            }
            (None, _) => at += w,
        }
    }
    found.filter(|cluster| cluster.base != ' ')
}

/// 在格子 `at` 里按样式绘制 `cluster`，颜色统一用 `color`（块光标里的字）。
fn draw_cluster(
    app: &App,
    frame: &mut Frame<'_>,
    cluster: &Cluster,
    at: Rect,
    color: Color,
    clip: Rect,
) {
    let attrs = cluster.style.attrs;
    if attrs.has(Attrs::HIDDEN) || draw_cell_graphic(frame, cluster.base, at, color, clip) {
        return;
    }
    let (cell, size) = (app.metrics.terminal_cell, app.fonts.terminal);
    let mut font = Font::new(TERMINAL_FONT, size);
    font.italic = attrs.has(Attrs::ITALIC);
    let cells = ((at.w / cell).round() as usize).max(1);
    let baseline = baseline_in(
        at,
        app.metrics.terminal.ascent,
        app.metrics.terminal.descent,
    );
    if let Some(unit) = sequence_prefix(&cluster.text)
        && frame.cell_sequence(size, (at.x, baseline), cell, cells, unit, color, clip)
    {
        return;
    }
    let text: String = std::iter::once(cluster.base)
        .chain(cluster.marks.iter().copied())
        .collect();
    if draw_shaped(
        frame,
        (font, cell),
        (at.x, baseline),
        &text,
        true,
        color,
        clip,
    )
    .is_some()
    {
        return;
    }
    frame.cell_char(
        font,
        (at.x, baseline),
        cell,
        cells,
        cluster.base,
        color,
        clip,
    );
    if attrs.has(Attrs::BOLD) {
        let x = at.x + 1.0 / frame.scale().max(1.0);
        frame.cell_char(font, (x, baseline), cell, cells, cluster.base, color, clip);
    }
    for &mark in &cluster.marks {
        draw_mark(
            frame,
            (font, cell),
            (Some((at.x, cells)), at.right(), baseline),
            mark,
            color,
            clip,
        );
    }
}

/// 返回组字文字的左边：从光标处 `x` 写到 `right` 外时整段左移。
///
/// 超过可用宽度时左端移出可见范围，保留正在输入的结尾。
pub(super) fn preedit_x(x: f32, text: &str, cell: f32, right: f32) -> f32 {
    let chars: Vec<char> = text.chars().collect();
    let cells = crate::view::editor::loose_cells(&chars, 1);
    x.min(right - cells.iter().sum::<usize>() as f32 * cell)
}

/// 输入法组字中的文字：绘制在 [`preedit_x`] 处，带强调色的下划线，遮住下面的格子；其中有
/// 输入法的光标时一并绘制，返回光标的横坐标。
pub(super) fn draw_preedit(
    app: &App,
    frame: &mut Frame<'_>,
    (x, y): (f32, f32),
    baseline: f32,
    clip: Rect,
) -> Option<f32> {
    let p = &*app.palette;
    let cell = app.metrics.terminal_cell;
    let preedit = app.preedit_at(Focus::Terminal);
    let chars: Vec<char> = preedit.chars().collect();
    let cells = crate::view::editor::loose_cells(&chars, 1);
    let width = cells.iter().sum::<usize>() as f32 * cell;
    frame.surface_clipped(
        Rect::new(x, y, width, app.fonts.terminal_line_height),
        0.0,
        p.terminal_bg,
        clip,
    );
    let mut px = x;
    let font = (Font::new(TERMINAL_FONT, app.fonts.terminal), cell);
    // emoji 序列随首字符整体绘制；`joined` 之前的字符已经绘制。
    let mut joined = 0;
    for (col, &width) in cells.iter().enumerate() {
        if col >= joined {
            let at = (px, baseline);
            let drawn = crate::view::editor::draw_grid_char;
            joined = col
                + drawn(
                    frame,
                    (font.0, cell, width as f32 * cell),
                    at,
                    (&chars, col),
                    p.terminal_preedit,
                    clip,
                );
        }
        px += width as f32 * cell;
    }
    frame.rect_clipped(
        Rect::new(x, baseline + 3.0, width, 1.0),
        0.0,
        p.accent,
        clip,
    );
    let at = crate::view::editor::preedit_cursor_x(app, preedit, &cells, x, cell)?;
    if app.blink.visible {
        let lh = app.fonts.terminal_line_height;
        let bar = Rect::new(at.round(), y + 1.0, 2.0, lh - 2.0);
        frame.rect_clipped(bar, 1.0, p.terminal_cursor, clip);
    }
    Some(at)
}

/// 绘制终端内联图片（Kitty 图形协议）。
///
/// `below_text` 为真时只画 `z < 0` 的图片（位于文字下方），为假时只画 `z >= 0` 的图片（位于文字上方）。
pub(super) fn draw_images(
    frame: &mut Frame<'_>,
    tab: &TermTab,
    grid: Rect,
    clip: Rect,
    (cell, lh): (f32, f32),
    (first, origin): (u64, f32),
    below_text: bool,
) {
    let alt = tab.modes.has(Modes::ALT_SCREEN);
    let scale = frame.scale().max(1.0);
    for (placement, img) in tab.images.iter_visible(alt, below_text) {
        let anchor = if placement.alt {
            tab.history.1 + placement.line
        } else {
            placement.line
        };
        let display_row = tab.display_of(anchor);
        if matches!(tab.row_at(display_row), Some(ViewRow::Fold(..))) {
            continue;
        }
        let x = grid.x + f32::from(placement.col) * cell + f32::from(placement.cell_x) / scale;
        let y = origin
            + (display_row as i64 - first as i64) as f32 * lh
            + f32::from(placement.cell_y) / scale;
        let box_w = f32::from(placement.cols.max(1)) * cell;
        let box_h = f32::from(placement.rows.max(1)) * lh;

        let (orig_w, orig_h) = img.original;
        let sx = placement.src_x.min(orig_w);
        let sy = placement.src_y.min(orig_h);
        let sw = if placement.src_w > 0 {
            placement.src_w.min(orig_w.saturating_sub(sx))
        } else {
            orig_w.saturating_sub(sx)
        };
        let sh = if placement.src_h > 0 {
            placement.src_h.min(orig_h.saturating_sub(sy))
        } else {
            orig_h.saturating_sub(sy)
        };
        if sw == 0 || sh == 0 {
            continue;
        }

        // 显式指定了 `c`/`r` 时在占格矩形内等比缩放；未指定时按 1:1 物理像素绘制（不放大模糊小图）。
        let (draw_w, draw_h) = if placement.fit_cells {
            let aspect = sw as f32 / sh as f32;
            if box_w / box_h > aspect {
                (box_h * aspect, box_h)
            } else {
                (box_w, box_w / aspect)
            }
        } else {
            let nat_w = sw as f32 / scale;
            let nat_h = sh as f32 / scale;
            if nat_w <= box_w && nat_h <= box_h {
                (nat_w, nat_h)
            } else {
                let s = (box_w / nat_w).min(box_h / nat_h);
                (nat_w * s, nat_h * s)
            }
        };
        let rect = Rect::new(x, y, draw_w, draw_h);
        let visible = rect.intersect(clip);
        if visible.w <= 0.0 || visible.h <= 0.0 {
            continue;
        }

        let px = &img.pixels;
        let full_source = sx == 0 && sy == 0 && sw == orig_w && sh == orig_h;
        if full_source {
            let phys_w = (rect.w * scale).round().max(1.0) as u32;
            let phys_h = (rect.h * scale).round().max(1.0) as u32;
            img.blit_scaled(phys_w, phys_h, |src| {
                if phys_w == src.width && phys_h == src.height {
                    frame.pixels((rect.x, rect.y), src.width, src.height, &src.rgba, clip);
                } else {
                    frame.pixels_scaled(rect, src.width, src.height, &src.rgba, clip);
                }
            });
        } else {
            let map = |v: u32, orig: u32, cur: u32| -> u32 {
                if orig == 0 {
                    0
                } else {
                    ((u64::from(v) * u64::from(cur)) / u64::from(orig)) as u32
                }
            };
            let cx = map(sx, orig_w, px.width).min(px.width.saturating_sub(1));
            let cy = map(sy, orig_h, px.height).min(px.height.saturating_sub(1));
            let cw = map(sw, orig_w, px.width)
                .max(1)
                .min(px.width.saturating_sub(cx));
            let ch = map(sh, orig_h, px.height)
                .max(1)
                .min(px.height.saturating_sub(cy));
            let stride = px.width as usize * 4;
            let mut crop = Vec::with_capacity(cw as usize * ch as usize * 4);
            for row_i in cy..cy + ch {
                let start = row_i as usize * stride + cx as usize * 4;
                crop.extend_from_slice(&px.rgba[start..start + cw as usize * 4]);
            }
            frame.pixels_scaled(rect, cw, ch, &crop, clip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winc_pty::Style;

    fn paint(bg: Option<Color>) -> Paint {
        Paint {
            fg: Color::hex(0xffffff),
            shape: Color::hex(0xffffff),
            bg,
        }
    }

    #[test]
    fn pua_icons_borrow_only_compatible_trailing_space() {
        let icon = '\u{f179}'; // Nerd Font Apple icon
        let style = Style::default();
        let seg = |start, end, text, style| Segment {
            start,
            end,
            text,
            style,
        };

        // 1. Same segment with trailing space -> borrows 1 cell.
        let parts = [seg(0, 2, "\u{f179} ", style)];
        let styles = [paint(None)];
        assert_eq!(
            spare_cell(icon, 1, 0, 0, " ", &parts, &styles, &[], 10.0, 100.0),
            1
        );

        // 2. Non-space next char -> does not borrow.
        let parts_tight = [seg(0, 2, "\u{f179}a", style)];
        assert_eq!(
            spare_cell(icon, 1, 0, 0, "a", &parts_tight, &styles, &[], 10.0, 100.0),
            0
        );

        // 3. Next segment starts with space & same bg -> borrows; different bg -> does not.
        let parts_split = [seg(0, 1, "\u{f179}", style), seg(1, 2, " ", style)];
        assert_eq!(
            spare_cell(
                icon,
                1,
                0,
                0,
                "",
                &parts_split,
                &[paint(None), paint(None)],
                &[],
                10.0,
                100.0,
            ),
            1
        );
        assert_eq!(
            spare_cell(
                icon,
                1,
                0,
                0,
                "",
                &parts_split,
                &[paint(None), paint(Some(Color::hex(0x222222)))],
                &[],
                10.0,
                100.0,
            ),
            0
        );

        // 4. Selection mark boundary between col 0 and col 1 -> does not borrow.
        let mark = [(1, 2, Color::hex(0x336699))];
        assert_eq!(
            spare_cell(icon, 1, 0, 0, " ", &parts, &styles, &mark, 10.0, 100.0),
            0
        );

        // 5. Powerline shape and last column of row -> do not borrow.
        assert_eq!(
            spare_cell('\u{e0b0}', 1, 0, 0, " ", &parts, &styles, &[], 10.0, 100.0),
            0
        );
        assert_eq!(
            spare_cell(icon, 1, 0, 0, " ", &parts, &styles, &[], 10.0, 10.0),
            0
        );
    }
}
