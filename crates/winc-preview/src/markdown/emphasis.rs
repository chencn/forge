//! 中日韩文字与标点相邻时，补足星号和双波浪号的定界符方向。

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

use memchr::memchr2_iter;
use pulldown_cmark::{CowStr, Event, Parser, Tag, TagEnd};

use super::syntax::parse;
use super::{delims, is_cjk};

/// 先替换公式定界符、保护单独成行的公式，再处理强调，所有事件范围仍按原文的字节偏移计算。
pub(super) struct Input<'a> {
    /// 替换公式定界符、保护单独成行的公式后的文本，用于恢复行内文字。
    latex: Cow<'a, str>,
    /// 补足强调定界符方向后的文本，无需替换时为空。
    emphasis: Option<String>,
    /// 表格里含 `|` 的公式的范围，升序（见 [`super::table_math::mask`]）。
    formulas: Vec<Range<usize>>,
    /// 单独成行的公式中换掉了行首字符的位置，升序（见 [`delims::protect`]）。
    protected: Vec<usize>,
}

impl<'a> Input<'a> {
    /// 按顺序应用公式、表格里的公式和强调的等长替换。
    pub(super) fn new(text: &'a str) -> Self {
        let (latex, mut protected) = match delims::mask(text) {
            Cow::Borrowed(text) => delims::protect(text),
            Cow::Owned(masked) => {
                let (latex, protected) = delims::protect(&masked);
                (Cow::Owned(latex.into_owned()), protected)
            }
        };
        let latex = match delims::protect_currency(&latex, &mut protected) {
            Cow::Borrowed(_) => latex,
            Cow::Owned(masked) => Cow::Owned(masked),
        };
        let (pipes, formulas) = super::table_math::mask(&latex);
        let emphasis = mask(pipes.as_deref().unwrap_or(&latex)).or(pipes);
        Self {
            latex,
            emphasis,
            formulas,
            protected,
        }
    }

    /// 返回带原文字节范围的解析事件，恢复直接借用原文的文字事件，换回公式中保护起来的字符。
    pub(super) fn events(&self) -> impl Iterator<Item = (Event<'_>, Range<usize>)> {
        let text = self.emphasis.as_deref().unwrap_or(&self.latex);
        parse(text).map(move |(mut event, range)| {
            if self.emphasis.is_some()
                && let Event::Text(CowStr::Borrowed(value)) = &mut event
                && std::ptr::eq(*value, &text[range.clone()])
            {
                *value = &self.latex[range.clone()];
            }
            if let Event::InlineMath(value) = &mut event
                && self
                    .formulas
                    .binary_search_by_key(&range.start, |r| r.start)
                    .is_ok_and(|i| self.formulas[i] == range)
            {
                *value = super::table_math::content(&self.latex[range.clone()]).into();
            }
            let k = self.protected.partition_point(|&at| at < range.start);
            let swapped = self.protected.get(k).is_some_and(|&at| at < range.end);
            if swapped
                && let Event::Text(value)
                | Event::Code(value)
                | Event::InlineMath(value)
                | Event::DisplayMath(value) = &mut event
                && let Some(restored) = delims::unprotect(value)
            {
                *value = CowStr::from(restored);
            }
            (event, range)
        })
    }
}

/// 用等长标点替换定界符外侧的中日韩文字，只保留通过事件比较的块内替换。
fn mask(text: &str) -> Option<String> {
    let mut punctuation = HashMap::new();
    let mut candidates = Vec::new();
    let bytes = text.as_bytes();
    let mut end = 0;
    for start in memchr2_iter(b'*', b'~', bytes) {
        if start < end {
            continue;
        }
        let mark = bytes[start];
        end = start + bytes[start..].iter().take_while(|&&b| b == mark).count();
        if start == 0
            || end == bytes.len()
            || (bytes[start - 1].is_ascii() && bytes[end].is_ascii())
            || (mark == b'~' && end - start != 2)
            || super::mark::escaped(text, start)
        {
            continue;
        }
        let (left_at, left) = text[..start].char_indices().next_back().unwrap();
        let right = text[end..].chars().next().unwrap();
        let mut is_punctuation = |c| *punctuation.entry(c).or_insert_with(|| punctuation_char(c));
        let (at, c) = if is_cjk(left) && is_punctuation(right) && !is_punctuation(left) {
            (left_at, left)
        } else if is_cjk(right) && is_punctuation(left) && !is_punctuation(right) {
            (end, right)
        } else {
            continue;
        };
        let at = at..at + c.len_utf8();
        if !c.is_whitespace() && keeps_neighbor(text, &at, at.end == start, &mut is_punctuation) {
            candidates.push(at);
        }
    }
    if candidates.is_empty() {
        return None;
    }

    let mut candidates = candidates.into_iter().peekable();
    let mut baseline = Vec::new();
    let mut blocks = Vec::new();
    let mut depth = 0;
    let mut masked = None;
    let mut literal = false;
    for item in parse(text) {
        let (event, range) = &item;
        match event {
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::MetadataBlock(_)) => {
                literal = true;
            }
            Event::End(TagEnd::CodeBlock | TagEnd::HtmlBlock | TagEnd::MetadataBlock(_)) => {
                literal = false;
            }
            // 只替换直接来自原文的行内文字，避开链接地址、代码、HTML 标签和公式。
            Event::Text(CowStr::Borrowed(value))
                if !literal && std::ptr::eq(*value, &text[range.clone()]) =>
            {
                while let Some(at) = candidates.next_if(|at| at.start < range.end) {
                    if at.start >= range.start && at.end <= range.end {
                        // 外侧文字换成等长的标点后，定界符串两侧均为标点，可开始也可结束强调。
                        let replacement = if at.len() == 3 { "。" } else { "𐄀" };
                        masked
                            .get_or_insert_with(|| text.to_owned())
                            .replace_range(at, replacement);
                    }
                }
            }
            _ => {}
        }
        if guarded_event(&item, text) {
            match event {
                Event::Start(_) => depth += 1,
                Event::End(_) => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                blocks.push((range.clone(), baseline.len() + 1));
            }
            baseline.push(item);
        }
    }

    let mut masked = masked?;
    // 逐块比较受保护事件的顺序、内容和字节范围。
    let mut restore = Vec::new();
    let mut proposed = parse(&masked)
        .filter(|item| guarded_event(item, text))
        .peekable();
    let mut start = 0;
    for (block, end) in blocks {
        let mut original = baseline[start..end].iter();
        start = end;
        let mut changed = false;
        while let Some(item) = proposed.next_if(|(_, range)| range.start < block.end) {
            changed |= original.next() != Some(&item);
        }
        if changed || original.next().is_some() {
            // 受保护事件有变化时恢复整块原文，同块内其他位置的替换一并放弃。
            restore.push(block);
        }
    }
    if proposed.next().is_some() {
        return None;
    }
    drop(proposed);
    for block in restore {
        masked.replace_range(block.clone(), &text[block]);
    }
    (masked != text).then_some(masked)
}

/// 判断把 `at` 处的字符换成标点后，紧挨在它另一侧的定界符串是否仍保有原来的方向。
///
/// `before` 为真时该字符在本次处理的定界符串之前，另一侧是它的左边，否则是它的右边。字符换成
/// 标点后，左边紧挨的定界符串可能不再能开始强调，右边紧挨的定界符串可能不再能结束强调。只有
/// 那一串定界符的另一端是空白、标点或文本边界时，方向才不受影响。
fn keeps_neighbor(
    text: &str,
    at: &Range<usize>,
    before: bool,
    mut is_punctuation: impl FnMut(char) -> bool,
) -> bool {
    let delimiter = |b: u8| matches!(b, b'*' | b'_' | b'~');
    let bytes = text.as_bytes();
    let far = if before {
        let Some(&mark) = bytes[..at.start].last().filter(|&&b| delimiter(b)) else {
            return true;
        };
        let run = bytes[..at.start]
            .iter()
            .rev()
            .take_while(|&&b| b == mark)
            .count();
        text[..at.start - run].chars().next_back()
    } else {
        let Some(&mark) = bytes.get(at.end).filter(|&&b| delimiter(b)) else {
            return true;
        };
        let run = bytes[at.end..].iter().take_while(|&&b| b == mark).count();
        text[at.end + run..].chars().next()
    };
    far.is_none_or(|c| c.is_whitespace() || is_punctuation(c))
}

/// 判断字符是否为标点，非 ASCII 字符通过试解析沿用解析器自身的分类。
fn punctuation_char(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    !c.is_whitespace()
        && !Parser::new(&format!("a**{c}b**"))
            .any(|event| matches!(event, Event::Start(Tag::Strong)))
}

/// 判断事件是否参与比较，允许文字事件和星号或波浪号定界的强调事件变化。
fn guarded_event((event, range): &(Event<'_>, Range<usize>), text: &str) -> bool {
    match event {
        Event::Text(_) => false,
        Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough)
        | Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough) => {
            !matches!(text.as_bytes().get(range.start), Some(b'*' | b'~'))
        }
        _ => true,
    }
}
