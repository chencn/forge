//! 代码块的排版：按行切分、着色和折行。

use super::*;

/// 语言为 `lang`（代码块信息字符串的第一个词）的代码块是否为在终端里运行的命令：shell（`sh`、
/// `bash`、`zsh` 等）、fish 和 PowerShell 的代码块。
///
/// `console` 等写着提示符和输出的会话记录不算：整段送进终端会把提示符和输出当成命令。
pub fn runs_in_terminal(lang: &str) -> bool {
    !lang.eq_ignore_ascii_case("console")
        && winc_syntax::fence(lang).is_some_and(|l| matches!(l.id, "shell" | "fish" | "powershell"))
}

impl Cx<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn code(
        &mut self,
        lang: &str,
        text: &str,
        map: &SourceMap,
        x: f32,
        y: f32,
        width: f32,
        out: &mut Vec<Item>,
        scrolls: &mut Vec<Scroller>,
    ) -> Flow {
        let pad = self.base;
        let size = self.base * 0.85;
        let line_h = (size * 1.45).round();
        let m = self.frame.metrics(Font::mono(size));
        // 行号栏：容得下最大行号的位数，与代码之间隔一个字宽。
        let count = text.split('\n').count();
        let gutter = match self.line_numbers {
            true => (count.to_string().len() + 1) as f32 * m.cell,
            false => 0.0,
        };
        let room = (width - pad * 2.0 - gutter).max(size);
        let code_x = x + pad + gutter;
        // 与语言按钮的标签用同一套识别（`fence`）：别名、扩展名写法的代码块同样着色。
        let language = winc_syntax::fence(lang);
        let tokens = language.map_or_else(Vec::new, |l| winc_syntax::highlight_block(l, text));
        // 背景先占位，最后填入最终高度；这样背景和行号都位于可滚动区间之前，保持固定。
        let bg_at = out.len();
        out.push(Item::Fill {
            rect: Rect::new(x, y, width, 0.0),
            color: self.colors.code_block,
            radius: 6.0,
        });
        let char_start = self.chars;
        let mut top = y + pad;
        let mut first_baseline = None;
        let row = Row {
            room: if self.code_wrap { room } else { f32::INFINITY },
            size,
            line_h,
            ascent: m.ascent,
            descent: m.descent,
        };
        let mut line_start = 0;
        let mut pieces = Vec::with_capacity(count);
        for (n, line) in text.split('\n').enumerate() {
            let source = map.source(line_start).and_then(|s| u32::try_from(s).ok());
            line_start += line.len() + 1;
            let source = source.unwrap_or(0);
            let piece = self.code_piece(line, source, line_tokens(&tokens, n), row);
            let baseline = top + piece.first_baseline.unwrap_or(0.0);
            first_baseline.get_or_insert(baseline);
            if self.line_numbers {
                // 行号右对齐，不属于块文字：不能选中，也不随复制带出，横向滚动时固定在左侧。
                let number = (n + 1).to_string();
                let w = number.len() as f32 * m.cell;
                out.push(Item::Text {
                    x: code_x - m.cell - w,
                    baseline,
                    text: number.into(),
                    font: Font::mono(size),
                    // 行号只作定位参考：不透明度取次要色的 60%（取自调参：浅色、深色主题下都能
                    // 看清，又明显淡于代码）。
                    color: self.colors.muted.alpha(self.colors.muted.a * 0.6),
                    span: None,
                });
            }
            pieces.push((piece, top, source));
            top += pieces.last().map_or(0.0, |(p, ..)| p.height);
        }
        let scroll_start = out.len();
        for (piece, line_top, source) in pieces {
            self.paste(&piece, code_x, line_top, source, out);
        }
        let scroll_end = out.len();
        let mut height = top + pad - y;
        if !self.code_wrap {
            height += push_code_scroller(
                out,
                scroll_start..scroll_end,
                Rect::new(code_x, y, room, height),
                self.colors.code_block,
                scrolls,
            );
        }
        let rect = Rect::new(x, y, width, height);
        if let Item::Fill { rect: bg, .. } = &mut out[bg_at] {
            *bg = rect;
        }
        let char_end = if self.chars > char_start && self.text.ends_with('\n') {
            self.chars - 1
        } else {
            self.chars
        };
        // 放在代码后面且在可滚动区间之外：按钮盖在文字上且不随代码横向滚动。
        out.push(Item::Code {
            rect,
            text: text.into(),
            chars: char_start..char_end,
            diagram: false,
            command: runs_in_terminal(lang),
            source: map.source(0).and_then(|at| u32::try_from(at).ok()),
        });
        Flow {
            height,
            first_baseline,
        }
    }

    /// 排代码的一行（见 [`Cx::code_line`]），按内容、着色范围和排法缓存。
    ///
    /// 长代码块改一行、在显示原文的大块里打字时，只重排改了的那一行。`source` 是这一行在原文
    /// 中的位置，取出后粘贴时按它挪；`state` 换成行末的词法状态。
    pub(super) fn code_piece(
        &mut self,
        line: &str,
        source: u32,
        tokens: &[winc_syntax::Token],
        row: Row,
    ) -> Arc<memo::Piece> {
        let key = memo::key(|h| {
            line.hash(h);
            tokens.hash(h);
            row.room.to_bits().hash(h);
            row.size.to_bits().hash(h);
            row.line_h.to_bits().hash(h);
        });
        self.memo.touch(key);
        if let Some(piece) = self.memo.lines.get(&key) {
            return Arc::clone(piece);
        }
        let mut piece = self.isolated(|cx, out| cx.code_line(line, Some(source), tokens, row, out));
        piece.source = source;
        let piece = Arc::new(piece);
        self.memo.lines.insert(key, Arc::clone(&piece));
        piece
    }

    /// 排代码块的一行（坐标从 0 起），太长时在字之间折到下一行；`source` 是这一行在原文中的
    /// 位置（相对顶层块）。
    pub(super) fn code_line(
        &mut self,
        line: &str,
        source: Option<u32>,
        tokens: &[winc_syntax::Token],
        row: Row,
        out: &mut Vec<Item>,
    ) -> Flow {
        let chars: Vec<char> = line
            .chars()
            .map(|c| if c == '\t' { ' ' } else { c })
            .collect();
        let text_color = self.colors.text;
        // 每个字的颜色：按语法高亮。
        let mut colors = vec![text_color; chars.len()];
        for token in tokens {
            let color = (self.token)(token.kind);
            for c in &mut colors[token.start.min(chars.len())..token.end.min(chars.len())] {
                *c = color;
            }
        }
        // 同一行同一颜色的字合成一段（`run`）。代码行与原文逐字节相同（制表符换成的空格也是一个
        // 字节），没有不连续之处。各段都从整行中截取：按整行整形，与量出的宽度一致（连续的全角
        // 标点、emoji 之后的间距随上下文变化）。
        let whole: Arc<str> = chars.iter().collect::<String>().into();
        let size = row.size;
        let baseline = |top: f32| top + (row.line_h - row.ascent - row.descent) / 2.0 + row.ascent;
        let flush = |out: &mut Vec<Item>, run: &mut Run, top: f32| {
            if !run.range.is_empty() {
                out.push(Item::Text {
                    x: run.x,
                    baseline: baseline(top),
                    text: TextSlice::new(Arc::clone(&whole), std::mem::take(&mut run.range)),
                    font: Font::mono(size),
                    color: run.color.unwrap_or(text_color),
                    span: Some(Span {
                        start: run.start,
                        advances: std::mem::take(&mut run.widths).into(),
                        source: run.source,
                        jumps: None,
                    }),
                });
            }
            run.color = None;
        };
        let (mut top, mut pen) = (0.0, 0.0);
        let mut run = Run::default();
        let mut byte = 0;
        // emoji 序列的宽度记在第一个字符上，其余字符为 0，不会在序列中间折行。
        let widths = self
            .frame
            .advances_in(Font::mono(size), &whole, 0..whole.len());
        for (i, &c) in chars.iter().enumerate() {
            let w = widths[i];
            if pen + w > row.room && pen > 0.0 {
                flush(out, &mut run, top);
                top += row.line_h;
                pen = 0.0;
            }
            if run.color.is_some_and(|rc| rc != colors[i]) {
                flush(out, &mut run, top);
            }
            if run.range.is_empty() {
                run.range = byte as usize..byte as usize;
                run.start = self.chars;
                run.x = pen;
                run.source = source.map(|s| s + byte);
            }
            byte += c.len_utf8() as u32;
            run.color = Some(colors[i]);
            run.range.end = byte as usize;
            run.widths.push(w);
            self.text.push(c);
            self.chars += 1;
            pen += w;
        }
        flush(out, &mut run, top);
        // 空行留一段没有字的文字：光标在空行上时也有位置可画，块文字里也占一个换行。
        if chars.is_empty() {
            out.push(Item::Text {
                x: 0.0,
                baseline: baseline(0.0),
                text: "".into(),
                font: Font::mono(size),
                color: text_color,
                span: Some(Span {
                    start: self.chars,
                    advances: Arc::new([]),
                    source,
                    jumps: None,
                }),
            });
        }
        // 块文字里空行也占一个换行。
        self.text.push('\n');
        self.chars += 1;
        Flow {
            height: top + row.line_h,
            first_baseline: Some(baseline(0.0)),
        }
    }
}

/// 代码行中攒着的同一颜色的一段。
#[derive(Default)]
struct Run {
    /// 在整行中的字节范围。
    range: std::ops::Range<usize>,
    /// 每个字的宽度。
    widths: Vec<f32>,
    /// 在块文字里的起点（字符）。
    start: usize,
    /// 横坐标。
    x: f32,
    /// 颜色；还没有字时为 `None`。
    color: Option<Color>,
    /// 在原文中的位置。
    source: Option<u32>,
}

/// 未折行的代码块超出显示宽度 `rect.w` 时登记横向滚动区域，返回底部新增的滚动条高度。
pub(super) fn push_code_scroller(
    items: &[Item],
    range: std::ops::Range<usize>,
    rect: Rect,
    bg: Color,
    scrolls: &mut Vec<Scroller>,
) -> f32 {
    let max_right = items[range.clone()]
        .iter()
        .map(Item::span_x)
        .map(|(_, right)| right)
        .fold(rect.x, f32::max);
    let content = (max_right - rect.x).max(0.0);
    if content <= rect.w + 0.5 {
        return 0.0;
    }
    scrolls.push(Scroller {
        items: u32::try_from(range.start).unwrap_or(u32::MAX)
            ..u32::try_from(range.end).unwrap_or(u32::MAX),
        rect: Rect::new(rect.x, rect.y, rect.w, rect.h + SCROLL_BAR_ROOM),
        content,
        bg: Some(bg),
    });
    SCROLL_BAR_ROOM
}

/// 返回一行的着色范围。
pub(super) fn line_tokens(lines: &[Vec<winc_syntax::Token>], row: usize) -> &[winc_syntax::Token] {
    lines.get(row).map_or(&[], Vec::as_slice)
}
