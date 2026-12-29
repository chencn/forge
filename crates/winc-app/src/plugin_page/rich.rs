//! 富文本段落的排版：按宽度折行，一段文字跨过折行处时两边保持同样的样式。等宽的段落像代码块
//! 一样按字折行。

use crate::app::plugins::pages::{NodeKind, PageNode};
use cpui_render::Font;
use std::sync::Arc;

use super::code::{code_line, code_size};
use super::text_line;
use crate::app::plugins::pages::{RichText, SpanStyle, Tone, link_index};
use winc_layout::wrap_ranges;

/// 带色调的段落中文字到底色边缘的距离（逻辑像素）。
pub(crate) const TONE_PAD: f32 = 8.0;

/// 每行只记录原文起点和首段序号，空行不占用文字段。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Line {
    start: u32,
    first: u32,
}

#[derive(Debug, Clone, PartialEq)]
struct Piece {
    start: u32,
    end: u32,
    span: u32,
    w: f32,
}

/// 绘制和命中测试共用的行内文字段。
pub(crate) struct RichRun<'a> {
    /// 原文片段和字节起点。
    pub text: &'a str,
    /// 起始字节位置。
    pub start: usize,
    /// 样式序号。
    pub span: usize,
    /// 行内起点和宽度。
    pub x: f32,
    /// 文字段的宽度。
    pub w: f32,
}

/// 排好的富文本段落。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RichLines {
    node: Arc<PageNode>,
    lines: Vec<Line>,
    pieces: Vec<Piece>,
    scope: u64,
    /// 是否用等宽字体。
    pub mono: bool,
    /// 没有字色的文字是否用次要颜色。
    pub muted: bool,
    /// 色调。
    pub tone: Option<Tone>,
}

impl RichLines {
    pub(super) fn bytes(&self) -> usize {
        self.lines.capacity() * size_of::<Line>() + self.pieces.capacity() * size_of::<Piece>()
    }

    /// 段落的显示行数。
    pub(crate) fn len(&self) -> usize {
        self.lines.len()
    }

    /// 原文字段的样式。
    pub(crate) fn style(&self, span: usize) -> Option<&SpanStyle> {
        let NodeKind::Rich(rich) = &self.node.kind else {
            return None;
        };
        Some(&rich.spans.get(span)?.style)
    }

    /// 只展开指定行的文字段，空行保留原文位置供选取。
    ///
    /// # Panics
    ///
    /// 行号超出段落范围时触发。
    pub(crate) fn runs(&self, index: usize) -> impl Iterator<Item = RichRun<'_>> + Clone {
        let line = self.lines[index];
        let end = self
            .lines
            .get(index + 1)
            .map_or(self.pieces.len(), |l| l.first as usize);
        let pieces = &self.pieces[line.first as usize..end];
        let text = match &self.node.kind {
            NodeKind::Rich(rich) => rich.text.as_str(),
            _ => "",
        };
        let mut x = 0.0;
        (0..pieces.len().max(1)).map(move |at| {
            let Some(piece) = pieces.get(at) else {
                return RichRun {
                    text: "",
                    start: line.start as usize,
                    span: 0,
                    x,
                    w: 0.0,
                };
            };
            let start = piece.start as usize;
            let run = RichRun {
                text: &text[start..piece.end as usize],
                start,
                span: piece.span as usize,
                x,
                w: piece.w,
            };
            x += piece.w;
            run
        })
    }

    pub(super) fn first_line(&self, span: usize) -> Option<usize> {
        let at = self
            .pieces
            .partition_point(|piece| (piece.span as usize) < span);
        (self.pieces.get(at)?.span as usize == span).then(|| {
            self.lines
                .partition_point(|line| (line.first as usize) <= at)
                - 1
        })
    }

    /// 当前焦点对应的链接文字段。
    pub(crate) fn focused_span(&self, key: &str) -> Option<usize> {
        let index = link_index(self.scope, key)?;
        self.style(index)?.link.as_ref()?;
        Some(index)
    }

    /// 最宽一行文字的宽度。
    pub(super) fn widest(&self) -> f32 {
        (0..self.len())
            .map(|index| self.runs(index).map(|run| run.w).sum::<f32>())
            .fold(0.0, f32::max)
    }

    pub(super) fn height(&self, size: f32) -> f32 {
        let pad = if self.tone.is_some() { TONE_PAD } else { 0.0 };
        self.len() as f32 * rich_line(size, self.mono) + 2.0 * pad
    }
}

/// 正文字号为 `size` 时样式为 `style` 的文字的字体，`mono` 为真时用等宽字体。
pub(crate) fn rich_font(size: f32, mono: bool, style: &SpanStyle) -> Font {
    let font = match mono {
        true => Font::mono(code_size(size)),
        false => Font::ui(size),
    };
    let font = if style.bold { font.bold() } else { font };
    if style.italic { font.italic() } else { font }
}

/// 正文字号为 `size` 时段落一行的高度（逻辑像素），`mono` 为真时同代码块。
pub(crate) fn rich_line(size: f32, mono: bool) -> f32 {
    match mono {
        true => code_line(size),
        false => text_line(size),
    }
}

/// 字节位置 `at` 所在的文字段的序号。
fn span_at(rich: &RichText, at: usize) -> usize {
    rich.spans.partition_point(|span| span.end <= at)
}

/// 把全文中字节范围 `start..end` 的文字按文字段分开，依次给出（段序号，起点，终点）。
fn pieces(
    rich: &RichText,
    start: usize,
    end: usize,
) -> impl Iterator<Item = (usize, usize, usize)> {
    let mut at = start;
    std::iter::from_fn(move || {
        if at >= end {
            return None;
        }
        let span = span_at(rich, at);
        let stop = rich.spans.get(span).map_or(end, |span| span.end.min(end));
        let piece = (span, at, stop);
        at = stop;
        Some(piece)
    })
}

/// 等宽段落跨批次保留行内位置，普通段落只重排上一批尚未确定的末行。
#[derive(Debug)]
pub(super) struct Wrapping {
    out: RichLines,
    at: usize,
    pen: f32,
}

impl Wrapping {
    pub(super) fn bytes(&self) -> usize {
        self.out.bytes()
    }

    fn line(&mut self, start: usize) {
        self.out.lines.push(Line {
            start: start as u32,
            first: self.out.pieces.len() as u32,
        });
        self.pen = 0.0;
    }

    fn mono(
        &mut self,
        rich: &RichText,
        room: f32,
        size: f32,
        measure: &mut dyn FnMut(Font, &str) -> f32,
    ) {
        if self.out.lines.is_empty() {
            self.line(0);
        }
        let cell = measure(Font::mono(code_size(size)), "0");
        for c in rich.text[self.at..].chars().take(256) {
            let start = self.at;
            self.at += c.len_utf8();
            if c == '\n' {
                self.line(self.at);
                continue;
            }
            if c == '\r' {
                continue;
            }
            let span = span_at(rich, start);
            let w = if c.is_ascii() {
                cell
            } else {
                measure(
                    rich_font(size, true, &rich.spans[span].style),
                    &rich.text[start..self.at],
                )
            };
            if self.pen > 0.0 && self.pen + w > room {
                self.line(start);
            }
            if let Some(last) = self.out.pieces.last_mut()
                && last.span as usize == span
                && last.end as usize == start
                && self
                    .out
                    .lines
                    .last()
                    .is_some_and(|line| (line.start as usize) < start)
            {
                last.end = self.at as u32;
                last.w += w;
            } else {
                self.out.pieces.push(Piece {
                    start: start as u32,
                    end: self.at as u32,
                    span: span as u32,
                    w,
                });
            }
            self.pen += w;
        }
        if self.at == rich.text.len() {
            self.at += 1;
        }
    }

    fn prose(
        &mut self,
        rich: &RichText,
        room: f32,
        size: f32,
        measure: &mut dyn FnMut(Font, &str) -> f32,
    ) {
        let text = &rich.text;
        let mut width_of = |start, end| {
            pieces(rich, start, end)
                .map(|(span, from, to)| {
                    measure(
                        rich_font(size, false, &rich.spans[span].style),
                        &text[from..to],
                    )
                })
                .sum::<f32>()
        };
        let mut limit = (self.at + 1024).min(text.len());
        while !text.is_char_boundary(limit) {
            limit += 1;
        }
        let first = self.at;
        for _ in 0..32 {
            let base = self.at;
            if base > limit || base == limit && limit < text.len() {
                break;
            }
            let chunk = &text[base..limit];
            let end = chunk.find('\n').unwrap_or(chunk.len());
            let more = end == chunk.len() && limit < text.len();
            self.at = base + end + usize::from(!more);
            if end == 0 {
                self.line(base);
                continue;
            }
            let mut wrapped = wrap_ranges(
                chunk[..end].trim_end_matches('\r'),
                room,
                |r| width_of(base + r.start, base + r.end),
                |r| base + r.start..base + r.end,
            );
            // 只占一行的末段从行首留到下一段。
            if more && wrapped.len() == 1 && base > first {
                self.at = base;
                break;
            }
            if more
                && wrapped.len() > 1
                && let Some(tail) = wrapped.pop()
            {
                self.at = tail.start;
            }
            for line in wrapped {
                self.line(line.start);
                for (span, start, end) in pieces(rich, line.start, line.end) {
                    self.out.pieces.push(Piece {
                        start: start as u32,
                        end: end as u32,
                        span: span as u32,
                        w: width_of(start, end),
                    });
                }
            }
            if more {
                break;
            }
        }
    }
}

pub(super) fn lay_rich(
    state: &mut Option<Wrapping>,
    remaining: &mut usize,
    node: &PageNode,
    scope: u64,
    width: f32,
    size: f32,
    measure: &mut dyn FnMut(Font, &str) -> f32,
) -> Option<RichLines> {
    let NodeKind::Rich(rich) = &node.kind else {
        return None;
    };
    let work = state.get_or_insert_with(|| Wrapping {
        at: 0,
        pen: 0.0,
        out: RichLines {
            node: Arc::new(node.clone()),
            lines: Vec::new(),
            pieces: Vec::new(),
            scope,
            mono: rich.mono,
            muted: rich.muted,
            tone: rich.tone,
        },
    });
    let pad = if rich.tone.is_some() { TONE_PAD } else { 0.0 };
    let room = (width - 2.0 * pad).max(1.0);
    while work.at <= rich.text.len() {
        *remaining = remaining.checked_sub(1)?;
        if rich.mono {
            work.mono(rich, room, size, measure);
        } else {
            work.prose(rich, room, size, measure);
        }
    }
    state.take().map(|work| work.out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::plugins::pages::Span;

    fn lay_rich(
        rich: &RichText,
        scope: u64,
        width: f32,
        size: f32,
        measure: &mut dyn FnMut(Font, &str) -> f32,
    ) -> RichLines {
        let node = PageNode::from(NodeKind::Rich(rich.clone()));
        let mut state = None;
        loop {
            if let Some(lines) =
                super::lay_rich(&mut state, &mut 1, &node, scope, width, size, measure)
            {
                return lines;
            }
        }
    }

    /// 每个字符宽 10 逻辑像素。
    fn measure(_: Font, text: &str) -> f32 {
        text.chars().count() as f32 * 10.0
    }

    fn rich(text: &str, plain_end: usize, mono: bool) -> RichText {
        let bold = SpanStyle {
            bold: true,
            ..SpanStyle::default()
        };
        RichText {
            text: text.into(),
            controls: Vec::new(),
            spans: vec![
                Span {
                    end: plain_end,
                    style: SpanStyle::default(),
                },
                Span {
                    end: text.len(),
                    style: bold,
                },
            ],
            mono,
            muted: false,
            tone: None,
        }
    }

    #[test]
    fn narrow_styled_url_keeps_original_byte_ranges() {
        let url = format!("https://example.org/{}", "abc".repeat(100));
        let text = format!("网址\r\n{url}");
        let lines = lay_rich(
            &rich(&text, text.len() - url.len(), false),
            0,
            25.0,
            14.0,
            &mut measure,
        );
        let runs = (1..lines.len()).flat_map(|i| lines.runs(i));
        assert!(runs.clone().all(|run| run.span == 1 && run.w <= 25.0));
        assert_eq!(runs.map(|run| run.text).collect::<String>(), url);
    }
}
