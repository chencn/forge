//! 字形：按语法着色绘制一行文字，以及自动换行的分段与显示列的计算。

use winc_config::RenderWhitespace;

use super::*;
use crate::view::shaped::{self, SHAPED_RUN};

/// 标出删除位置：在 `(x, y)` 所在的行间分界上绘制一个朝右的小三角，`lit` 为真时尺寸大一号。
pub(super) fn draw_deleted_mark(
    frame: &mut Frame<'_>,
    (x, y): (f32, f32),
    color: Color,
    lit: bool,
    clip: Rect,
) {
    let half = if lit { 6.0 } else { 5.0 };
    for i in 0..half as usize {
        let h = (half - i as f32) * 2.0;
        let column = Rect::new(x + i as f32, y - h / 2.0, 1.0, h);
        frame.rect_clipped(column, 0.0, color, clip);
    }
}

/// 返回代码中 `kind` 类文字的等宽字体，按设置为注释使用斜体。
pub(in crate::view) fn token_font(kind: TokenKind, size: f32, italic_comments: bool) -> Font {
    let mut font = Font::mono(size);
    font.italic = italic_comments && kind == TokenKind::Comment;
    font
}

/// 按升序且互不重叠的列范围 `faded` 判断各列是否变淡；列须按升序查询。
struct Fade<'a> {
    /// 变淡的列范围。
    ranges: &'a [Range<usize>],
    /// 第一个终点在已查询的列之后的范围。
    next: usize,
}

impl<'a> Fade<'a> {
    /// 创建从第 0 列开始查询的状态。
    fn new(ranges: &'a [Range<usize>]) -> Self {
        Self { ranges, next: 0 }
    }

    /// 返回第 `col` 列是否变淡，以及与第 `col` 列状态相同的一段的终点（不含）。
    fn at(&mut self, col: usize) -> (bool, usize) {
        while self.ranges.get(self.next).is_some_and(|r| r.end <= col) {
            self.next += 1;
        }
        match self.ranges.get(self.next) {
            Some(r) if r.start <= col => (true, r.end),
            Some(r) => (false, r.start),
            None => (false, usize::MAX),
        }
    }
}

/// 按升序排列的彩虹括号列与颜色；列须按升序查询。
struct BracketColor<'a> {
    entries: &'a [(usize, Color)],
    next: usize,
}

impl<'a> BracketColor<'a> {
    fn new(entries: &'a [(usize, Color)]) -> Self {
        Self { entries, next: 0 }
    }

    /// 返回第 `col` 列的彩虹括号颜色（若有），以及下一处括号颜色变化的列（用于限制连字边界）。
    fn at(&mut self, col: usize) -> (Option<Color>, usize) {
        while self.entries.get(self.next).is_some_and(|&(c, _)| c < col) {
            self.next += 1;
        }
        match self.entries.get(self.next) {
            Some(&(c, color)) if c == col => (Some(color), col + 1),
            Some(&(c, _)) => (None, c),
            None => (None, usize::MAX),
        }
    }
}

/// 控制字符标签的字号与代码字号之比（取自调参）：2 至 3 个大写字母能居中落在对应列宽内，
/// 两侧仍留出底色的边距。
const CONTROL_SCALE: f32 = 0.72;

/// 控制字符标签底色的上下内缩（逻辑像素），与内联提示和折叠小块相同。
const CONTROL_INSET: f32 = 3.0;

/// 控制字符标签底色的左右外留白（逻辑像素，取自调参）：相邻的两个控制字符标签之间留出间隔，
/// 不连成一块。
const CONTROL_PAD: f32 = 1.0;

/// 控制字符标签底色的圆角半径（逻辑像素），与选区和查找高亮一致。
const CONTROL_RADIUS: f32 = 3.0;

/// 在 `(x, y)` 起、宽 `width` 逻辑像素的范围内居中绘制控制字符的缩写 `label`。
///
/// 供控制字符标签与块状光标下的反色重绘共用。
pub(super) fn draw_control_label(
    app: &App,
    frame: &mut Frame<'_>,
    (x, y, width): (f32, f32, f32),
    label: &str,
    color: Color,
    clip: Rect,
) {
    let lh = app.fonts.line_height;
    let font = Font::mono((app.fonts.code * CONTROL_SCALE).max(6.0));
    let m = frame.metrics(font);
    let text_w = frame.measure(font, label);
    let tx = (x + (width - text_w) / 2.0).round();
    let baseline = (y + (lh - (m.ascent + m.descent)) / 2.0 + m.ascent).round();
    frame.text(font, (tx, baseline), label, color, clip);
}

/// 在 `(x, baseline)` 处宽 `width` 逻辑像素的范围内绘制控制字符 `label` 的圆角标签。
fn draw_control_badge(
    app: &App,
    frame: &mut Frame<'_>,
    (x, baseline): (f32, f32),
    width: f32,
    label: &str,
    faded: bool,
    clip: Rect,
) {
    let lh = app.fonts.line_height;
    let metrics = app.metrics.mono;
    let lead = (lh - (metrics.ascent + metrics.descent)) / 2.0 + metrics.ascent;
    let y = (baseline - lead).round();
    let chip = Rect::new(
        x + CONTROL_PAD,
        y + CONTROL_INSET,
        (width - 2.0 * CONTROL_PAD).max(1.0),
        (lh - 2.0 * CONTROL_INSET).max(1.0),
    );
    if chip.right() < clip.x || chip.x > clip.right() {
        return;
    }
    let p = &*app.palette;
    frame.rect_clipped(chip, CONTROL_RADIUS, p.selected_inactive, clip);
    let edge = Stroke::rounded_rect(chip.inset(0.5, 0.5), (CONTROL_RADIUS - 0.5).max(0.0));
    frame.stroke(&edge, 1.0, p.indent_guide_active, clip);
    let color = if faded { p.text_dim } else { p.text_muted };
    draw_control_label(app, frame, (x, y, width), label, color, clip);
}

/// 一行文字的着色信息：语法记号、淡化列范围与彩虹括号颜色覆盖。
#[derive(Clone, Copy)]
pub(in crate::view) struct LineStyle<'a> {
    pub(in crate::view) tokens: &'a [winc_syntax::Token],
    pub(in crate::view) faded: &'a [Range<usize>],
    pub(in crate::view) brackets: &'a [(usize, Color)],
}

/// 第 `col` 列的空格或制表符在 `mode` 下是否显示。
///
/// `edge` 是行首空白结束或行尾空白开始的列，`selected` 返回该列是否在选区内。超长行的 `chars`
/// 只含可见的一段，`outside` 是段前、段后紧邻的字符，边界模式据此判断两端。
pub(in crate::view) fn whitespace_shown(
    mode: RenderWhitespace,
    chars: &[char],
    col: usize,
    edge: usize,
    outside: [Option<char>; 2],
    selected: impl FnOnce() -> bool,
) -> bool {
    match mode {
        RenderWhitespace::None => false,
        // 制表符总是标出；空格在行首、行尾或与其他空白相邻时标出。
        RenderWhitespace::Boundary => {
            let before = col.checked_sub(1).map_or(outside[0], |i| Some(chars[i]));
            let after = chars.get(col + 1).copied().or(outside[1]);
            let blank = |c| matches!(c, None | Some(' ' | '\t' | '\n' | '\r'));
            chars[col] == '\t' || blank(before) || blank(after)
        }
        RenderWhitespace::Selection => selected(),
        RenderWhitespace::Leading => col < edge,
        RenderWhitespace::Trailing => col >= edge,
        RenderWhitespace::All => true,
    }
}

/// 返回绘制行首或行尾空白时所需的边界列。
pub(in crate::view) fn whitespace_boundary(mode: RenderWhitespace, chars: &[char]) -> usize {
    match mode {
        RenderWhitespace::Leading => chars.iter().take_while(|c| matches!(c, ' ' | '\t')).count(),
        RenderWhitespace::Trailing => trailing_whitespace(chars),
        _ => chars.len(),
    }
}

/// 返回 `chars` 行尾空白开始的列；行尾没有空白时是行长。
pub(in crate::view) fn trailing_whitespace(chars: &[char]) -> usize {
    chars.len()
        - chars
            .iter()
            .rev()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .count()
}

/// 绘制一个空白符：空格为单元格中央的小圆点，制表符为占满其宽度的箭头。
///
/// `x`、`y` 是该字符的左上角，`width` 是其宽度（逻辑像素）。颜色取自缩进参考线，明显淡于文字。
pub(in crate::view) fn draw_whitespace_mark(
    app: &App,
    frame: &mut Frame<'_>,
    c: char,
    (x, y): (f32, f32),
    width: f32,
    clip: Rect,
) {
    /// 空格圆点的直径（逻辑像素）。
    const DOT: f32 = 2.0;
    /// 制表符箭头两端的留白（逻辑像素）。
    const TAB_PAD: f32 = 2.0;
    let color = app.palette.indent_guide_active;
    let mid = y + app.fonts.line_height / 2.0;
    if c == ' ' {
        let dot = Rect::new(x + width / 2.0 - DOT / 2.0, mid - DOT / 2.0, DOT, DOT);
        frame.rect_clipped(dot, DOT / 2.0, color, clip);
    } else {
        let shaft = Rect::new(
            x + TAB_PAD,
            mid - 0.5,
            (width - 2.0 * TAB_PAD).max(1.0),
            1.0,
        );
        frame.rect_clipped(shaft, 0.0, color, clip);
        let head = (shaft.right() - app.metrics.cell / 4.0, mid);
        crate::icons::chevron(
            frame,
            head,
            app.metrics.cell / 2.0,
            crate::icons::Direction::Right,
            color,
            clip,
        );
    }
}

/// 按语法记号着色并绘制整行。
#[allow(clippy::too_many_arguments)]
pub(in crate::view) fn draw_glyphs(
    app: &App,
    frame: &mut Frame<'_>,
    chars: &[char],
    tokens: &[winc_syntax::Token],
    origin_x: f32,
    baseline: f32,
    tab_width: usize,
    clip: Rect,
) {
    let style = LineStyle {
        tokens,
        faded: &[],
        brackets: &[],
    };
    let layout = (tab_width, text::Gaps::NONE);
    draw_faded_glyphs(app, frame, chars, style, (origin_x, baseline), layout, clip);
}

/// 排列整行并按样式绘制。
pub(in crate::view) fn draw_faded_glyphs(
    app: &App,
    frame: &mut Frame<'_>,
    chars: &[char],
    style: LineStyle<'_>,
    (origin_x, baseline): (f32, f32),
    (tab_width, gaps): (usize, text::Gaps<'_>),
    clip: Rect,
) {
    let row = text::RowX::of(chars, 0, app.cell_rule(tab_width), gaps);
    draw_glyph_run(
        app,
        frame,
        (chars, 0..chars.len()),
        style,
        (origin_x, baseline),
        (&row, gaps),
        clip,
    );
}

/// 按段内的字符边界绘制文字，连字和整形均限于本段。
pub(in crate::view) fn draw_glyph_run(
    app: &App,
    frame: &mut Frame<'_>,
    (chars, range): (&[char], Range<usize>),
    style: LineStyle<'_>,
    (origin_x, baseline): (f32, f32),
    (row, gaps): (&text::RowX, text::Gaps<'_>),
    clip: Rect,
) {
    let chars = &chars[..range.end];
    let axis = app.metrics.text_x(origin_x);
    let LineStyle {
        tokens,
        faded,
        brackets,
    } = style;
    let p = &*app.palette;
    let mut fade = Fade::new(faded);
    let mut bracket = BracketColor::new(brackets);
    let cell = app.metrics.cell;
    let controls = app.render_control_characters();
    let ligatures = app.config.editor_font_ligatures == Some(true);
    let italic_comments = app.italic_comments();
    let start = range.start;
    let mut token = tokens.partition_point(|t| t.end <= start);
    let mut joined = start;
    let mut gap = text::GapCursor::new(gaps, start);
    for col in range {
        let c = chars[col];
        let x = axis.x(row.x_of(col - start) + gap.at(col) * text::SUB);
        let width = axis.x(row.x_of(col + 1 - start)) - x;
        if x > clip.right() {
            break;
        }

        if c == ' ' || c == '\t' || col < joined {
            continue;
        }
        // 序列和字素簇的首字符在裁剪框左侧时仍需绘制：合成的图形可能延伸到裁剪框内。
        let joins = |n: char| n >= '\u{200d}' || text::shaping::needs_shaping(n);
        if x + width < clip.x && !chars.get(col + 1).is_some_and(|&n| joins(n)) {
            continue;
        }

        let (dim, fade_end) = fade.at(col);
        if controls && let Some(label) = text::control_label(c) {
            draw_control_badge(app, frame, (x, baseline), width, label, dim, clip);
            continue;
        }
        if width == 0.0 && c.is_control() {
            continue;
        }

        while tokens.get(token).is_some_and(|t| t.end <= col) {
            token += 1;
        }

        let current = tokens.get(token).filter(|t| t.start <= col);
        let kind = current.map_or(TokenKind::Text, |t| t.kind);
        let font = (
            token_font(kind, app.fonts.code, italic_comments),
            cell,
            width,
        );
        let (bracket_color, bracket_end) = bracket.at(col);
        let color = if dim {
            p.text_dim
        } else {
            bracket_color.unwrap_or_else(|| p.token(kind))
        };
        let at = (x, baseline);
        // 连字只在同一种颜色之内：到所在记号的末尾，或到下一个记号的开头，也不跨过变淡的边界
        // 和内联提示。符号连字还不跨过彩虹括号的边界，标签整体按其开括号的颜色绘制。
        let limit = match current {
            Some(t) => t.end,
            None => tokens.get(token).map_or(chars.len(), |t| t.start),
        }
        .min(fade_end)
        .min(next_gap(gaps, col));
        let run_end = ligatures
            .then(|| ligature_at(chars, col, (limit, bracket_end)))
            .flatten();
        if let Some(end) = run_end {
            let run: String = chars[col..end].iter().collect();
            if frame.cell_ligatures(font.0, at, cell, &run, color, clip) {
                joined = end;
                continue;
            }
        }
        let ascii_end = ascii_run_end(
            chars,
            col,
            limit.min(bracket_end),
            ligatures,
            (x, cell, clip.right()),
        );
        if ascii_end - col >= 2 {
            let mut buf = [0u8; ASCII_RUN];
            let len = ascii_end - col;
            for (dst, &ch) in buf[..len].iter_mut().zip(&chars[col..ascii_end]) {
                *dst = ch as u8;
            }
            if let Ok(run) = std::str::from_utf8(&buf[..len]) {
                frame.cell_ascii_run(font.0, at, cell, run, color, clip);
                joined = ascii_end;
                continue;
            }
        }
        joined = col + draw_grid_char(frame, font, at, (chars, col), color, clip);
    }
}

/// 一段批量绘制的 ASCII 字符上限，使用栈上缓冲区避免堆分配。
const ASCII_RUN: usize = 128;

/// 返回从 `col` 起、在 `limit` 之前可交给 [`Frame::cell_ascii_run`] 批量绘制的 ASCII 图形字符末尾（不含）。
///
/// 遇到空白、控制字符、非 ASCII、超出裁剪右边界、开启连字时的后续标点，或后接组合/表情连接符
/// 时停止，保证行为与逐字符调用 [`draw_grid_char`] 一致。
fn ascii_run_end(
    chars: &[char],
    col: usize,
    limit: usize,
    ligatures: bool,
    (x, cell, clip_right): (f32, f32, f32),
) -> usize {
    let limit = limit.min(chars.len()).min(col + ASCII_RUN);
    let mut end = col;
    while end < limit {
        let ch = chars[end];
        if !ch.is_ascii_graphic() {
            break;
        }
        if ligatures && end > col && ch.is_ascii_punctuation() {
            break;
        }
        if x + (end - col) as f32 * cell > clip_right {
            break;
        }
        if chars.get(end + 1).is_some_and(|&next| {
            !next.is_ascii()
                && (winc_emoji::may_join(ch, next) || text::shaping::needs_shaping(next))
        }) {
            break;
        }
        end += 1;
    }
    end
}

/// 返回第 `col` 列之后第一处虚拟宽度所在的列；没有时为 `usize::MAX`。
fn next_gap(gaps: text::Gaps<'_>, col: usize) -> usize {
    let after = gaps.0.partition_point(|&(at, _)| at <= col);
    gaps.0.get(after).map_or(usize::MAX, |&(at, _)| at)
}

/// 一段连字最多的字符数（字符）：更长的连续符号（如分隔线）分段整形，缓存的键不至过长。
///
/// 取自调参：编程字体中最长的连字（如 `<!--`、`|||>`）远短于此，整行分隔线通常不超过此长度。
const LIGATURE_RUN: usize = 128;

/// 标签连字方括号内最多的字符数：字体内置的标签（如 `[INFO]`、`[FIXME]`）都很短。
const LIGATURE_TAG: usize = 7;

/// 返回从 `col` 起的一段连字的末尾（不含）：标签到 `limit` 为止，符号连字到 `limit` 与
/// `symbol_limit` 中较小者为止，没有时返回 `None`。
pub(in crate::view) fn ligature_at(
    chars: &[char],
    col: usize,
    (limit, symbol_limit): (usize, usize),
) -> Option<usize> {
    ligature_tag(chars, col, limit).or_else(|| ligature_run(chars, col, limit.min(symbol_limit)))
}

/// 返回从 `col` 起、在 `limit` 之前的一段相邻符号的末尾（不含）；不足两个字符时返回 `None`。
///
/// 只取 ASCII 标点：编程字体的连字基本由标点组成，字母、数字和其他文字逐字符绘制，不必整形。
/// 遇到标签的开括号时止于其前，使标签可以单独成段。
fn ligature_run(chars: &[char], col: usize, limit: usize) -> Option<usize> {
    let limit = limit.min(chars.len()).min(col + LIGATURE_RUN);
    let len = (col..limit)
        .take_while(|&i| {
            chars[i].is_ascii_punctuation() && (i == col || ligature_tag(chars, i, limit).is_none())
        })
        .count();
    (len >= 2).then_some(col + len)
}

/// 返回从 `col` 起、在 `limit` 之前的标签（如 `[NOTE]`）的末尾（不含），不是标签时返回 `None`。
///
/// 标签是方括号包围的 2 至 [`LIGATURE_TAG`] 个大写字母或数字，且以字母开头：普通单词和下标
/// 不送去整形。
fn ligature_tag(chars: &[char], col: usize, limit: usize) -> Option<usize> {
    if chars.get(col) != Some(&'[') {
        return None;
    }
    let limit = limit.min(chars.len()).min(col + LIGATURE_TAG + 2);
    let inner = chars.get(col + 1..limit)?;
    let len = inner
        .iter()
        .take_while(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        .count();
    let closed = inner.get(len) == Some(&']');
    (closed && len >= 2 && inner[0].is_ascii_uppercase()).then_some(col + len + 2)
}

/// 绘制 CSV、TSV 的一行：每个字符绘制在对齐之后的单元格内，各列的颜色和分隔符的颜色与按原文
/// 排布时相同（见 [`winc_syntax::columns`]）。
///
/// 返回绘制结束时的格数。
pub(super) fn draw_columns(
    app: &App,
    frame: &mut Frame<'_>,
    (chars, positions, fields, separator): (&[char], &[usize], &[usize], char),
    origin_x: f32,
    baseline: f32,
    clip: Rect,
) -> usize {
    use winc_syntax::columns::COLUMN_KINDS;
    let p = &*app.palette;
    let cell = app.metrics.cell;
    let controls = app.render_control_characters();
    let mut joined = 0;
    for (col, &c) in chars.iter().enumerate() {
        let (start, end) = (positions[col], positions[col + 1]);
        let x = origin_x + start as f32 * cell;
        if x > clip.right() {
            break;
        }
        if x + (end - start) as f32 * cell < clip.x || col < joined {
            continue;
        }
        // 垂直制表符、换页符与 NEL 在 Unicode 中属于空白，先于空白过滤处理控制字符标签。
        if controls && let Some(label) = text::control_label(c) {
            let width = label.len() as f32 * cell;
            draw_control_badge(app, frame, (x, baseline), width, label, false, clip);
            continue;
        }
        if c.is_whitespace() || c.is_control() {
            continue;
        }
        let field = fields[col];
        // 分隔符：其后的字符属于下一列（分隔符是行内最后一个字符时，其后没有字符）。
        let is_separator = c == separator && fields.get(col + 1).is_none_or(|&next| next != field);
        let color = if is_separator {
            p.token(TokenKind::Separator)
        } else {
            p.token(COLUMN_KINDS[field % COLUMN_KINDS.len()])
        };
        // 按字符自身的宽度绘制，不计入为对齐而留出的空白。
        let font = (
            Font::mono(app.fonts.code),
            cell,
            text::char_cells(c, 0, 1) as f32 * cell,
        );
        joined = col + draw_grid_char(frame, font, (x, baseline), (chars, col), color, clip);
    }
    positions.last().copied().unwrap_or(0)
}

/// 在等宽网格上绘制从 `chars[col]` 起的一个单位，返回已处理的字符数，见 [`draw_grid_unit`]。
///
/// 字体参数依次为字体、字符格宽度和当前字符的像素宽度。
/// 表情序列仍以整格合成，整形范围不超过当前显示行。
pub(in crate::view) fn draw_grid_char(
    frame: &mut Frame<'_>,
    font: (Font, f32, f32),
    at: (f32, f32),
    (chars, col): (&[char], usize),
    color: Color,
    clip: Rect,
) -> usize {
    draw_grid_unit(frame, font, at, &chars[col..], true, color, clip)
}

/// 与 [`draw_grid_char`] 相同，需要整形的一段文字只画开头的一个字形簇：块状光标下的字。
pub(in crate::view) fn draw_grid_cluster(
    frame: &mut Frame<'_>,
    font: (Font, f32, f32),
    at: (f32, f32),
    (chars, col): (&[char], usize),
    color: Color,
    clip: Rect,
) -> usize {
    draw_grid_unit(frame, font, at, &chars[col..], false, color, clip)
}

/// 槽位按整数物理像素取整引入的最大误差（物理像素）。
const SLOT_ROUNDING: f32 = 1.5;

/// 返回绘制宽字符 `c` 时交给 [`Frame::cell_char`] 的宽度。
///
/// 槽位 `slot` 取整后可能略窄于字体的字宽，宽度小于字宽时 `cell_char` 会把墨迹宽于槽位的字形
/// 缩小，斜体的倾斜部分也计入墨迹，同一段文字中只有部分字符变小。字宽只超出槽位取整的误差时
/// 改用字宽，字形照常绘制。字宽更大的字形（后备字体）仍按槽位缩放。
fn wide_width(frame: &mut Frame<'_>, font: Font, c: char, slot: f32) -> f32 {
    let advance = frame.advance(font, c);
    if advance > slot && (advance - slot) * frame.scale() <= SLOT_ROUNDING {
        advance
    } else {
        slot
    }
}

/// 绘制 `chars` 开头的一个单位：emoji 序列、需要整形的一段文字（`whole` 为假时只画其中第一个
/// 字形簇）或单个字符，返回绘制的字符数（至少为 1）。
fn draw_grid_unit(
    frame: &mut Frame<'_>,
    (font, cell, slot): (Font, f32, f32),
    (x, baseline): (f32, f32),
    chars: &[char],
    whole: bool,
    color: Color,
    clip: Rect,
) -> usize {
    let c = chars[0];
    let next = chars.get(1).copied();
    if !next.is_some_and(|next| winc_emoji::may_join(c, next)) {
        let shaped = text::shaping::needs_shaping;
        if (shaped(c) || next.is_some_and(shaped))
            && let Some(len) = draw_shaped(
                frame,
                (font, cell),
                (x, baseline),
                chars,
                whole,
                color,
                clip,
            )
        {
            return len;
        }
        let width = match slot {
            slot if slot > cell => wide_width(frame, font, c, slot),
            slot if slot > 0.0 => slot,
            _ => cell,
        };
        frame.cell_char(font, (x, baseline), width, 1, c, color, clip);
        return 1;
    }
    let len = winc_emoji::sequence_len(chars.iter().copied());
    let span = text::sequence_cells(chars[..len].iter().copied(), 0, 1).max(1);
    let unit: String = chars[..len].iter().collect();
    if len == 1 || !frame.cell_sequence(font.size, (x, baseline), cell, span, &unit, color, clip) {
        frame.cell_char(font, (x, baseline), cell, span, c, color, clip);
    }
    len
}

/// 整形绘制 `chars` 开头需要整形的一段文字（见 [`shaped::draw_shaped_run`]），返回绘制的字符数；
/// 开头只有一个不需要整形的字符时不绘制，返回 `None`。`whole` 为假时只画第一个字形簇。
fn draw_shaped(
    frame: &mut Frame<'_>,
    font: (Font, f32),
    at: (f32, f32),
    chars: &[char],
    whole: bool,
    color: Color,
    clip: Rect,
) -> Option<usize> {
    let run = SHAPED_RUN.min(chars.len());
    let len = 1 + chars[1..run]
        .iter()
        .take_while(|&&c| shaped::joins(c))
        .count();
    if len == 1 && !text::shaping::needs_shaping(chars[0]) {
        return None;
    }
    let mut buf = [0; SHAPED_RUN * 4];
    let mut bytes = 0;
    for &c in &chars[..len] {
        bytes += c.encode_utf8(&mut buf[bytes..]).len();
    }
    let run = std::str::from_utf8(&buf[..bytes]).unwrap_or_default();
    let more = chars.get(len).is_some_and(|&c| shaped::joins(c));
    let cells_of = |c| text::char_cells(c, 0, 1);
    let drawn = shaped::draw_shaped_run(frame, font, at, run, cells_of, (whole, more), color, clip);
    let count = run[..drawn].chars().count();
    (count > 0).then_some(count)
}

/// 返回 `chars` 中各字符在等宽网格上占的格数，制表符按 `tab_width` 计。
///
/// 与 [`text::Behind::cells`] 的区别：控制字符和孤立的组合符号占 1 格，
/// 只有 emoji 序列的后续字符占 0 格。用于输入法组字和定义列表中的预览，其中每个字符都必须可见。
pub(in crate::view) fn loose_cells(chars: &[char], tab_width: usize) -> Vec<usize> {
    loose_units(
        chars,
        text::CellRule::plain(tab_width).with_advance(text::Advance::GRID),
    )
    .into_iter()
    .map(|x| x / text::SUB)
    .collect()
}

/// 返回组字和预览文字的各字符定点宽度，孤立的零宽字符占一格。
pub(in crate::view) fn loose_units(chars: &[char], rule: text::CellRule) -> Vec<usize> {
    let mut behind = text::Behind::default();
    let mut cells = 0;
    (chars.iter().enumerate())
        .map(|(col, &c)| {
            let before = |back: usize| col.checked_sub(back).map(|k| chars[k]);
            let member = winc_emoji::joined((before(2), before(1)), c);
            let width = behind.units(c, cells, rule);
            let width = if member { width } else { width.max(text::SUB) };
            cells += width;
            width
        })
        .collect()
}
