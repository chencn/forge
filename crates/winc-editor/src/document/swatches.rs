//! 颜色字面量之前的色块：十六进制颜色（`#rgb`、`#rgba`、`#rrggbb`、`#rrggbbaa`）和参数都是数字的
//! `rgb()`、`rgba()`、`hsl()`、`hsla()`。
//!
//! 色块与内联提示一样占用虚拟宽度（见 `lsp::inlays`）。只扫描绘制的行，结果记在 [`SwatchScan`]
//! 中；编辑后只重新扫描改动行及其下方的可见行。十六进制颜色须位于字符串中或着色为数字，前后须
//! 为空白、引号、括号或常见分隔符；颜色函数前后不能紧接字母、数字或下划线且不在注释中。

use std::ops::Range;

use ropey::Rope;
use winc_core::text::MAX_LINE_CHARS;
use winc_syntax::{Highlighter, Token, TokenKind};

use super::Document;
use super::content::Content;

/// 色块占用的显示列数（列）：色块居中，两侧与相邻字符留出间隔。
pub const SWATCH_CELLS: usize = 2;

/// 扫描的行的字节上限（字节）：更长的行不扫描。
///
/// 等于内联提示的行长上限 [`MAX_LINE_CHARS`]：更长的行按窗口绘制，不显示虚拟宽度。字节数不小于
/// 字符数，按字节判断不必逐字计数。
const LINE_LIMIT: usize = MAX_LINE_CHARS;

/// 已扫描的行数超过可见行数的此倍数时，只保留可见行上下各一屏之内的结果（倍）。
///
/// 两个窗格显示同一文档的不同位置时，两处的结果都能保留。连续滚动时每滚过约一屏才丢弃一次远处
/// 的结果，色块数量和编辑时移动它们的耗时不随浏览过的范围增长。
const KEEP_SCREENS: usize = 4;

/// 颜色函数括号内的字节上限（字节）：括号内更长时不认作颜色。
const ARGS_LIMIT: usize = 64;

/// 颜色字面量的格式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorFormat {
    /// 十六进制格式（`#rrggbb` / `#rrggbbaa`）。
    Hex,
    /// `rgb()` / `rgba()`。
    Rgb,
    /// `hsl()` / `hsla()`。
    Hsl,
}

impl ColorFormat {
    /// 依次在 `Hex` → `Rgb` → `Hsl` 之间循环切换。
    pub fn next(self) -> Self {
        match self {
            ColorFormat::Hex => ColorFormat::Rgb,
            ColorFormat::Rgb => ColorFormat::Hsl,
            ColorFormat::Hsl => ColorFormat::Hex,
        }
    }
}

/// 按 `format` 将 RGBA 色值格式化为代码字面量。
pub fn format_color([r, g, b, a]: [u8; 4], format: ColorFormat) -> String {
    let alpha_str = || -> String {
        let rounded = ((f32::from(a) / 255.0) * 100.0).round() / 100.0;
        let s = format!("{rounded:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_owned()
    };
    match format {
        ColorFormat::Hex => {
            if a == 255 {
                format!("#{r:02x}{g:02x}{b:02x}")
            } else {
                format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
            }
        }
        ColorFormat::Rgb => {
            if a == 255 {
                format!("rgb({r}, {g}, {b})")
            } else {
                format!("rgba({r}, {g}, {b}, {})", alpha_str())
            }
        }
        ColorFormat::Hsl => {
            let (rf, gf, bf) = (
                f32::from(r) / 255.0,
                f32::from(g) / 255.0,
                f32::from(b) / 255.0,
            );
            let max = rf.max(gf).max(bf);
            let min = rf.min(gf).min(bf);
            let d = max - min;
            let l = (max + min) * 0.5;
            let s = if d == 0.0 {
                0.0
            } else {
                d / (1.0 - (2.0 * l - 1.0).abs())
            };
            let h = if d == 0.0 {
                0.0
            } else if max == rf {
                60.0 * (((gf - bf) / d).rem_euclid(6.0))
            } else if max == gf {
                60.0 * ((bf - rf) / d + 2.0)
            } else {
                60.0 * ((rf - gf) / d + 4.0)
            };
            let (hi, si, li) = (
                h.round() as u16 % 360,
                (s * 100.0).round() as u8,
                (l * 100.0).round() as u8,
            );
            if a == 255 {
                format!("hsl({hi}, {si}%, {li}%)")
            } else {
                format!("hsla({hi}, {si}%, {li}%, {})", alpha_str())
            }
        }
    }
}

/// 一个颜色色块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Swatch {
    /// 字面量第一个字符在文档中的字符偏移：色块显示在它之前。
    pub at: usize,
    /// 字面量的字符长度。
    pub len: usize,
    /// 颜色的红、绿、蓝分量与不透明度（各 0 到 255）。
    pub color: [u8; 4],
    /// 原字面量的颜色格式。
    pub format: ColorFormat,
}

/// 色块的扫描状态及逐行复用的缓冲区。
#[derive(Debug, Default)]
pub(crate) struct SwatchScan {
    /// 扫描时的文档版本号。
    revision: u64,
    /// 扫描时的语言标识。从未扫描或已清除时为 `None`。
    language: Option<&'static str>,
    /// 已扫描的行（行号范围），升序且互不相接。
    lines: Vec<Range<usize>>,
    /// 正在扫描的一行的文字。
    text: String,
    /// 正在扫描的一行的着色范围。
    tokens: Vec<Token>,
    /// 新的色块列表，与文档中的列表交替使用。
    fresh: Vec<Swatch>,
}

impl Document {
    /// 按可见的各段行 `visible`（行号范围，升序）更新颜色色块，返回色块是否有变化：有变化时各行
    /// 的断行可能改变，调用方应按新的断行重新确定可见的行。
    ///
    /// `on` 为 `false` 时移除全部色块，不扫描。大文件和按列对齐的表格不显示色块。高亮暂不可用时
    /// 不扫描，留待下次调用。
    pub fn update_swatches(&mut self, visible: &[Range<usize>], on: bool) -> bool {
        if !on || self.is_large() || self.column_separator().is_some() {
            return self.clear_swatches();
        }
        let language = self.highlighter.language().id;
        let scan = &self.swatch_scan;
        let (known, scanned_at) = (scan.language == Some(language), scan.revision);
        let current = known && scanned_at == self.revision;
        if current && visible.iter().all(|range| covers(&scan.lines, range)) {
            return false;
        }
        let Some(last) = visible
            .iter()
            .rev()
            .find(|r| !r.is_empty())
            .map(|r| r.end - 1)
        else {
            return false;
        };
        if !self.prepare_highlight(last) {
            return false;
        }
        // 编辑之后，改动之上的行仍然有效。换了语言后全部失效。
        let valid = match (known, current) {
            (_, true) => usize::MAX,
            (true, false) => self.unchanged_lines_since(scanned_at),
            (false, _) => 0,
        };
        let Some(rope) = self.text.rope() else {
            return self.clear_swatches();
        };
        if self.inlays.stale() {
            self.inlays.reindex(rope);
        }
        let scan = &mut self.swatch_scan;
        let kept = &mut scan.lines;
        kept.retain_mut(|r| {
            r.end = r.end.min(valid);
            r.start < r.end
        });
        let rows: usize = visible.iter().map(ExactSizeIterator::len).sum();
        let scanned: usize = kept.iter().map(ExactSizeIterator::len).sum();
        if scanned + rows > KEEP_SCREENS * rows {
            let first = visible
                .iter()
                .find(|r| !r.is_empty())
                .map_or(0, |r| r.start);
            let near = first.saturating_sub(rows)..last + 1 + rows;
            kept.retain_mut(|r| {
                *r = r.start.max(near.start)..r.end.min(near.end);
                r.start < r.end
            });
        }

        let mut fresh = std::mem::take(&mut scan.fresh);
        fresh.clear();
        let old = self.inlays.swatches_within(0..usize::MAX);
        let held = old.filter(|(_, (line, _))| kept.iter().any(|r| r.contains(line)));
        fresh.extend(held.map(|(swatch, _)| *swatch));
        let count = rope.len_lines();
        let buffers = (&mut scan.text, &mut scan.tokens);
        let mut reader = LineReader {
            text: &self.text,
            rope,
            highlighter: &mut self.highlighter,
            buffers,
        };
        for range in visible {
            let lines = range.start.min(count)..range.end.min(count);
            for line in lines.filter(|line| !kept.iter().any(|r| r.contains(line))) {
                reader.scan(line, &mut fresh);
            }
        }
        for range in visible {
            insert(kept, range.clone());
        }
        fresh.sort_unstable_by_key(|swatch| swatch.at);
        (scan.revision, scan.language) = (self.revision, Some(language));

        let lines = changed_lines(rope, self.inlays.swatches(), &fresh);
        let changed = !lines.is_empty();
        if changed {
            self.inlays.swap_swatches(rope, &mut fresh);
            self.inlays_changed(lines);
        }
        fresh.clear();
        self.swatch_scan.fresh = fresh;
        changed
    }

    /// 按位置依次返回第 `line` 行的色块：（行内列，红、绿、蓝分量与不透明度）。
    pub fn swatches_on(&self, line: usize) -> impl Iterator<Item = (usize, [u8; 4])> {
        let within = self.inlays.swatches_within(line..line + 1);
        within.map(|(swatch, (_, col))| (col, swatch.color))
    }

    /// 返回第 `line` 行、行内列 `col` 处色块对应的文档字符范围、RGBA 色值与原格式。
    pub fn swatch_at(
        &self,
        line: usize,
        col: usize,
    ) -> Option<(Range<usize>, [u8; 4], ColorFormat)> {
        self.inlays
            .swatches_within(line..line + 1)
            .find(|(_, (_, c))| *c == col)
            .map(|(s, _)| (s.at..s.at + s.len, s.color, s.format))
    }

    /// 移除全部色块并忘记已扫描的行，返回是否移除了色块。
    fn clear_swatches(&mut self) -> bool {
        self.swatch_scan = SwatchScan::default();
        if self.inlays.swatches().is_empty() {
            return false;
        }
        let Some(rope) = self.text.rope() else {
            return false;
        };
        let lines = changed_lines(rope, self.inlays.swatches(), &[]);
        self.inlays.swap_swatches(rope, &mut Vec::new());
        self.inlays_changed(lines);
        true
    }
}

/// 逐行读取文字和着色并找出颜色的状态。
struct LineReader<'a> {
    /// 文档的文本。
    text: &'a Content,
    /// 文档的文本（rope 形式），与 `text` 相同。
    rope: &'a Rope,
    /// 文档的高亮。
    highlighter: &'a mut Highlighter,
    /// 复用的行文字与着色范围。
    buffers: (&'a mut String, &'a mut Vec<Token>),
}

impl LineReader<'_> {
    /// 扫描第 `line` 行，把找到的色块追加到 `out`。过长的行、没有 `#` 也没有颜色函数括号的行
    /// 不读取着色，不复制文字。
    fn scan(&mut self, line: usize, out: &mut Vec<Swatch>) {
        let slice = self.rope.line(line);
        if slice.len_bytes() > LINE_LIMIT || !maybe_color(slice.chunks()) {
            return;
        }
        let (text, tokens) = (&mut *self.buffers.0, &mut *self.buffers.1);
        text.clear();
        text.extend(slice.chunks());
        self.highlighter.tokens(self.text, line, tokens);
        let start = self.rope.line_to_char(line);
        find_colors(text, tokens, |col, len, color, format| {
            out.push(Swatch {
                at: start + col,
                len,
                color,
                format,
            });
        });
    }
}

/// 一段文字中是否可能有颜色字面量：含有 `#`，或含有前一个字符为 `b`、`l`、`a`（不分大小写）的
/// `(`。只逐字节比较，不分配内存。
fn maybe_color<'a>(chunks: impl Iterator<Item = &'a str>) -> bool {
    let mut previous = 0u8;
    for chunk in chunks {
        for &b in chunk.as_bytes() {
            if b == b'#' || (b == b'(' && matches!(previous | 0x20, b'b' | b'l' | b'a')) {
                return true;
            }
            previous = b;
        }
    }
    false
}

/// 在一行文字 `line` 中找出颜色字面量，按出现顺序以（行内字符偏移，长度，颜色，格式）调用 `found`。
///
/// `tokens` 是该行的着色范围（行内字符偏移），用于排除注释等位置，规则见模块说明。
fn find_colors(
    line: &str,
    tokens: &[Token],
    mut found: impl FnMut(usize, usize, [u8; 4], ColorFormat),
) {
    let bytes = line.as_bytes();
    let mut chars = 0;
    // 已找到的字面量之后第一个字节：字面量内部不再查找。
    let mut next = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let col = chars;
        if b & 0xC0 != 0x80 {
            chars += 1;
        }
        if i < next {
            continue;
        }
        if b == b'#'
            && let Some((len, color)) = hex_color(bytes, i)
            && matches!(kind_at(tokens, col), TokenKind::String | TokenKind::Number)
        {
            found(col, len, color, ColorFormat::Hex);
            next = i + len;
        } else if b == b'('
            && let Some((name, len, color, format)) = function_color(line, i)
            && kind_at(tokens, col - name) != TokenKind::Comment
        {
            found(col - name, name + len, color, format);
            next = i + len;
        }
    }
}

/// 返回行内字符偏移 `col` 处的着色类别。不在任何着色范围内时为普通文本。
fn kind_at(tokens: &[Token], col: usize) -> TokenKind {
    let token = tokens.iter().find(|t| (t.start..t.end).contains(&col));
    token.map_or(TokenKind::Text, |t| t.kind)
}

/// 是否为标识符中的字符（ASCII 字母、数字或下划线）。
fn word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// 十六进制颜色之前允许紧接的字符。
fn hex_prefix(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'"' | b'\'' | b'`' | b'(' | b'[' | b'{' | b',' | b':' | b'=' | b';'
        )
}

/// 十六进制颜色（或 CSS `!important`）之后的剩余字节是否以合法结束边界开头。
fn hex_end(rest: &[u8]) -> bool {
    match rest.first() {
        None => true,
        Some(&b)
            if b.is_ascii_whitespace()
                || matches!(
                    b,
                    b'"' | b'\'' | b'`' | b')' | b']' | b'}' | b',' | b';' | b':'
                ) =>
        {
            true
        }
        // 字符串内的转义引号与空白转义（如 `\"#00ff00\"`、`"#ff0000\n"`）。
        Some(b'\\') => matches!(rest.get(1), Some(b'"' | b'\'' | b'n' | b'r' | b't')),
        // CSS 紧跟块注释（如 `color: #fff/*comment*/;`）。
        Some(b'/') => rest.get(1) == Some(&b'*'),
        Some(_) => false,
    }
}

/// 十六进制颜色之后的剩余字节是否以合法边界开头（包含 CSS 的 `!important`）。
fn hex_suffix(rest: &[u8]) -> bool {
    if hex_end(rest) {
        return true;
    }
    rest.get(..10)
        .is_some_and(|head| head.eq_ignore_ascii_case(b"!important"))
        && hex_end(&rest[10..])
}

/// 解析从第 `i` 个字节（`#`）开始的十六进制颜色，返回（字面量的字节数，颜色）。
fn hex_color(bytes: &[u8], i: usize) -> Option<(usize, [u8; 4])> {
    if i > 0 && !hex_prefix(bytes[i - 1]) {
        return None;
    }
    let rest = &bytes[i + 1..];
    let digits = rest
        .iter()
        .take(9)
        .take_while(|b| b.is_ascii_hexdigit())
        .count();
    if !hex_suffix(&rest[digits..]) {
        return None;
    }
    let d = |k: usize| match rest[k] {
        b @ b'0'..=b'9' => b - b'0',
        b => (b | 0x20) - b'a' + 10,
    };
    let short = |k: usize| d(k) * 17;
    let long = |k: usize| d(2 * k) * 16 + d(2 * k + 1);
    let color = match digits {
        3 => [short(0), short(1), short(2), 255],
        4 => [short(0), short(1), short(2), short(3)],
        6 => [long(0), long(1), long(2), 255],
        8 => [long(0), long(1), long(2), long(3)],
        _ => return None,
    };
    Some((1 + digits, color))
}

/// 颜色函数参数的单位。
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    /// 没有单位。
    None,
    /// 百分比。
    Percent,
    /// 角度，数值为换算成度的倍数。
    Angle(f32),
}

/// 解析第 `i` 个字节（`(`）之前的函数名和括号内的参数，返回（函数名的字节数，从 `(` 到 `)` 的
/// 字节数，颜色，格式）。
fn function_color(line: &str, i: usize) -> Option<(usize, usize, [u8; 4], ColorFormat)> {
    let bytes = line.as_bytes();
    let before = &bytes[i.saturating_sub(5)..i];
    let name = before
        .iter()
        .rev()
        .take_while(|b| b.is_ascii_alphabetic())
        .count();
    let from = i - name;
    if from > 0 && (word(bytes[from - 1]) || bytes[from - 1] == b'-') {
        return None;
    }
    let format = match &bytes[from..i] {
        n if n.eq_ignore_ascii_case(b"rgb") || n.eq_ignore_ascii_case(b"rgba") => ColorFormat::Rgb,
        n if n.eq_ignore_ascii_case(b"hsl") || n.eq_ignore_ascii_case(b"hsla") => ColorFormat::Hsl,
        _ => return None,
    };
    let close = bytes[i + 1..]
        .iter()
        .take(ARGS_LIMIT)
        .position(|&b| b == b')')?;
    let (args, count) = arguments(&line[i + 1..i + 1 + close])?;
    let alpha = match (count, args[3]) {
        (3, _) => 1.0,
        (_, (v, Unit::Percent)) => v / 100.0,
        (_, (v, Unit::None)) => v,
        _ => return None,
    };
    let [r, g, b] = match format {
        ColorFormat::Rgb => {
            let channel = |(v, unit): (f32, Unit)| match unit {
                Unit::None => Some(v / 255.0),
                Unit::Percent => Some(v / 100.0),
                Unit::Angle(_) => None,
            };
            [channel(args[0])?, channel(args[1])?, channel(args[2])?]
        }
        ColorFormat::Hsl => {
            let hue = match args[0] {
                (v, Unit::None) => v,
                (v, Unit::Angle(scale)) => v * scale,
                _ => return None,
            };
            // 饱和度和亮度在新写法中可以不带百分号，数值同样按百分比理解。
            let share = |(v, unit): (f32, Unit)| match unit {
                Unit::None | Unit::Percent => Some((v / 100.0).clamp(0.0, 1.0)),
                Unit::Angle(_) => None,
            };
            hsl_to_rgb(hue, share(args[1])?, share(args[2])?)
        }
        ColorFormat::Hex => return None,
    };
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Some((
        name,
        close + 2,
        [byte(r), byte(g), byte(b), byte(alpha)],
        format,
    ))
}

/// 解析颜色函数括号内的文字 `text`，返回各参数（数值，单位）及参数个数（3 或 4）。
///
/// 接受逗号分隔的三或四个参数，或空格分隔的三个参数之后可选的 `/ 不透明度`。
fn arguments(text: &str) -> Option<([(f32, Unit); 4], usize)> {
    let mut args = [(0.0, Unit::None); 4];
    let mut count = 0;
    let mut push = |part: &str| {
        let arg = argument(part.trim())?;
        *args.get_mut(count)? = arg;
        count += 1;
        Some(())
    };
    if text.contains(',') {
        if text.contains('/') {
            return None;
        }
        for part in text.split(',') {
            push(part)?;
        }
    } else {
        let (main, alpha) = match text.split_once('/') {
            Some((main, alpha)) => (main, Some(alpha)),
            None => (text, None),
        };
        if main.split_ascii_whitespace().count() != 3 {
            return None;
        }
        for part in main.split_ascii_whitespace().chain(alpha) {
            push(part)?;
        }
    }
    (count >= 3).then_some((args, count))
}

/// 解析一个参数：十进制数，之后可以带 `%` 或角度单位。
fn argument(text: &str) -> Option<(f32, Unit)> {
    let split = text
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '+' | '-')))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(split);
    let value: f32 = number.parse().ok().filter(|v: &f32| v.is_finite())?;
    let unit = match unit {
        "" => Unit::None,
        "%" => Unit::Percent,
        "deg" => Unit::Angle(1.0),
        "grad" => Unit::Angle(0.9),
        "rad" => Unit::Angle(180.0 / std::f32::consts::PI),
        "turn" => Unit::Angle(360.0),
        _ => return None,
    };
    Some((value, unit))
}

/// 把色相 `hue`（度）、饱和度 `s` 和亮度 `l`（0 到 1）换算为红、绿、蓝分量（0 到 1）。
fn hsl_to_rgb(hue: f32, s: f32, l: f32) -> [f32; 3] {
    let hue = hue.rem_euclid(360.0);
    let a = s * l.min(1.0 - l);
    let f = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    [f(0.0), f(8.0), f(4.0)]
}

/// 返回 `ranges` 是否完整覆盖 `range`。`ranges` 升序且互不相接。
fn covers(ranges: &[Range<usize>], range: &Range<usize>) -> bool {
    range.is_empty()
        || ranges
            .iter()
            .any(|r| r.start <= range.start && range.end <= r.end)
}

/// 把 `range` 并入 `ranges`，与之重叠或相接的范围合为一段。`ranges` 升序且互不相接。
fn insert(ranges: &mut Vec<Range<usize>>, range: Range<usize>) {
    if range.is_empty() {
        return;
    }
    let from = ranges.partition_point(|r| r.end < range.start);
    let to = ranges.partition_point(|r| r.start <= range.end);
    let merged = match from < to {
        true => ranges[from].start.min(range.start)..ranges[to - 1].end.max(range.end),
        false => range,
    };
    ranges.splice(from..to, [merged]);
}

/// 比较按位置排列的新旧两份色块列表，返回两者不同的部分所在的行号。
fn changed_lines(rope: &Rope, old: &[Swatch], new: &[Swatch]) -> Vec<usize> {
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old, new) = (&old[head..], &new[head..]);
    let tail = (old.iter().rev().zip(new.iter().rev()))
        .take_while(|(a, b)| a == b)
        .count();
    let (old, new) = (&old[..old.len() - tail], &new[..new.len() - tail]);
    old.iter()
        .chain(new)
        .map(|swatch| rope.char_to_line(swatch.at.min(rope.len_chars())))
        .collect()
}
