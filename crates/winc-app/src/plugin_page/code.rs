//! 插件页面中代码块的排版：按语言着色，行太长时在字之间折行。

use cpui_render::Font;
use winc_syntax::TokenKind;

/// 代码块的字号与正文字号之比。
const SCALE: f32 = 0.85;
/// 代码块一行的高度与代码字号之比。
const LEADING: f32 = 1.45;

/// 返回正文字号为 `size` 时代码块的字号（逻辑像素）。
pub(crate) fn code_size(size: f32) -> f32 {
    size * SCALE
}

/// 返回正文字号为 `size` 时代码块一行的高度（逻辑像素）。
pub(crate) fn code_line(size: f32) -> f32 {
    (code_size(size) * LEADING).round()
}

/// 代码块一行中同一种着色的一段文字。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CodeRun {
    /// 这段文字，制表符已换成空格。
    pub text: String,
    /// 在代码原文中的起始字节。
    pub start: usize,
    /// 着色使用的类别，没有指定语言时都是普通文本。
    pub kind: TokenKind,
    /// 左边距这一行起点的距离（逻辑像素）。
    pub x: f32,
}

/// 行首同时记录原文字节和连续着色段的起点，空行不分配着色段。
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct CodeLines {
    starts: Vec<(u32, u32)>,
    runs: Vec<CodeRun>,
    text_bytes: usize,
}
impl CodeLines {
    pub(crate) fn len(&self) -> usize {
        self.starts.len()
    }
    pub(super) fn bytes(&self) -> usize {
        self.starts.capacity() * 8 + self.runs.capacity() * size_of::<CodeRun>() + self.text_bytes
    }
    pub(super) fn start(&self, i: usize) -> usize {
        self.starts[i].0 as usize
    }
    fn push(&mut self, start: usize) {
        self.starts.push((start as u32, self.runs.len() as u32));
    }
    pub(super) fn row(&self, i: usize) -> &[CodeRun] {
        let end = self
            .starts
            .get(i + 1)
            .map_or(self.runs.len(), |s| s.1 as usize);
        &self.runs[self.starts[i].1 as usize..end]
    }
    pub(crate) fn iter(&self) -> impl ExactSizeIterator<Item = &[CodeRun]> {
        (0..self.len()).map(|i| self.row(i))
    }
}

/// 把代码 `text` 排成宽度不超过 `room` 的各行，每行是一组按位置排列的着色段。
///
/// `language` 是语言标识，不能识别时不着色。`measure` 返回一段等宽文字的宽度。
pub(super) fn code_runs(
    text: &str,
    language: &str,
    room: f32,
    size: f32,
    mut measure: impl FnMut(Font, &str) -> f32,
) -> CodeLines {
    let font = Font::mono(code_size(size));
    let source = text.replace('\r', "");
    let tokens = winc_syntax::fence(language)
        .map(|language| winc_syntax::highlight_block(language, &source))
        .unwrap_or_default();
    let cell = measure(font, "0");
    let mut lines = CodeLines::default();
    let mut base = 0;
    for (n, line) in text.split('\n').enumerate() {
        let chars: Vec<_> = line.char_indices().filter(|&(_, c)| c != '\r').collect();
        let mut kinds = vec![TokenKind::Text; chars.len()];
        for token in tokens.get(n).map_or(&[][..], Vec::as_slice) {
            let (start, end) = (token.start.min(chars.len()), token.end.min(chars.len()));
            if start < end {
                kinds[start..end].fill(token.kind);
            }
        }
        lines.push(base);
        let mut pen = 0.;
        for (&(i, c), &kind) in chars.iter().zip(&kinds) {
            let c = if c == '\t' { ' ' } else { c };
            let w = match c.is_ascii() {
                true => cell,
                false => measure(font, c.encode_utf8(&mut [0; 4])),
            };
            if pen + w > room && pen > 0.0 {
                lines.push(base + i);
                pen = 0.0;
            }
            match lines.runs.last_mut() {
                Some(run)
                    if pen > 0. && run.kind == kind && run.start + run.text.len() == base + i =>
                {
                    run.text.push(c)
                }
                _ => lines.runs.push(CodeRun {
                    text: c.to_string(),
                    start: base + i,
                    kind,
                    x: pen,
                }),
            }
            pen += w;
        }
        base += line.len() + 1;
    }
    lines.text_bytes = lines.runs.iter().map(|r| r.text.capacity()).sum();
    lines
}
