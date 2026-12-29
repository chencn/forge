//! LaTeX 的公式定界符（`\(…\)`、`\[…\]`、公式环境）：解析前原地换成等长的 `$$`，解析后还原。
//!
//! 单独成行的公式中间的各行同样在解析前保护起来（见 [`protect`]），免得其中的 `=`、`-` 等被
//! 当作标题的下划线、列表等新块的开头，把公式拆开。

use std::borrow::Cow;
use std::ops::Range;

use pulldown_cmark::{Event, Tag};

/// 环境名最多几个字（`flalign*` 是 8 个）。
const MAX_NAME: usize = 16;

/// 写在正文里就是单独成行的公式的环境（可带 `*`）。
const ENVIRONMENTS: [&str; 7] = [
    "equation", "align", "alignat", "gather", "multline", "flalign", "eqnarray",
];

/// 返回把 LaTeX 定界符换成 `$$` 之后的 `text`；没有可换的定界符时原样借用。
pub(super) fn mask(text: &str) -> Cow<'_, str> {
    if !(text.contains("\\(") || text.contains("\\[") || text.contains("\\begin{")) {
        return Cow::Borrowed(text);
    }
    let skip = verbatim(text);
    let bytes = text.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut i = 0;
    while let Some(at) = bytes[i..].iter().position(|&b| b == b'\\').map(|at| i + at) {
        let found = (!escaped(bytes, at) && !inside(&skip, at))
            .then(|| span(text, at, &skip))
            .flatten();
        let Some((open, close)) = found else {
            i = at + 1;
            continue;
        };
        let out = out.get_or_insert_with(|| bytes.to_vec());
        out[open.clone()].fill(b'x');
        out[close.clone()].fill(b'x');
        out[open.start..open.start + 2].copy_from_slice(b"$$");
        out[close.end - 2..close.end].copy_from_slice(b"$$");
        i = close.end;
    }
    match out {
        Some(out) => Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| text.to_owned())),
        None => Cow::Borrowed(text),
    }
}

/// 还原 [`mask`] 换掉的公式，返回是否为行内公式和公式的原文；`source` 含定界符。
pub(super) fn restore<'a>(source: &str, text: &'a str) -> (bool, Cow<'a, str>) {
    if source.starts_with("\\(") {
        return (true, Cow::Borrowed(text));
    }
    let (Some(open), Some(close)) = (
        source
            .strip_prefix("\\begin{")
            .and_then(|_| source.find('}')),
        source.rfind("\\end{"),
    ) else {
        return (false, Cow::Borrowed(text));
    };
    // 两头各剩下环境名换成的 `x`。
    let (head, tail) = (open - 1, source.len() - close - 2);
    if head + tail > text.len() {
        return (false, Cow::Borrowed(text));
    }
    match text.get(head..text.len() - tail) {
        Some(body) => {
            let latex = format!("{}{body}{}", &source[..=open], &source[close..]);
            (false, Cow::Owned(latex))
        }
        None => (false, Cow::Borrowed(text)),
    }
}

/// 单独成行的公式中，行首会被当作新块开头的字符（标题下划线、分隔线、标题、引用、列表、
/// 围栏、HTML），以及行内货币 `$` 的占位控制字符。控制字符在 Markdown 中不是空白，不开始
/// 任何块，也不作为公式定界符。
const PROTECTED: [(u8, u8); 12] = [
    (b'=', 0x01),
    (b'-', 0x02),
    (b'+', 0x03),
    (b'*', 0x04),
    (b'_', 0x05),
    (b'#', 0x06),
    (b'>', 0x07),
    (b'<', 0x08),
    (b'`', 0x0e),
    (b'~', 0x0f),
    (b'1', 0x10),
    (b'$', 0x11),
];

/// `text` 中 `at` 处是否紧跟 ASCII 数字（用于识别如 `+$221`、`-$50` 这类货币写法）。
pub(super) fn followed_by_digit(text: &str, at: usize) -> bool {
    text.as_bytes().get(at).is_some_and(u8::is_ascii_digit)
}

/// 保护被误判为行内公式定界符的货币 `$`（闭合 `$` 后紧跟 ASCII 数字，如 `+$221`、`$10~$20`）。
///
/// 依 Pandoc / GFM 数学公式规则，闭合 `$` 后紧跟数字时不应结束公式。把这类误配公式两端的
/// `$` 临时换成控制字符并记入 `protected`（保持升序），解析后由 [`unprotect`] 换回。
pub(super) fn protect_currency<'a>(text: &'a str, protected: &mut Vec<usize>) -> Cow<'a, str> {
    let bytes = text.as_bytes();
    let has_candidate = bytes.windows(3).any(|w| {
        w[1] == b'$' && !w[0].is_ascii_whitespace() && w[0] != b'$' && w[2].is_ascii_digit()
    });
    if !has_candidate {
        return Cow::Borrowed(text);
    }
    let mut out: Option<Vec<u8>> = None;
    let mut added = false;
    for (event, range) in super::syntax::parse(text) {
        if matches!(event, Event::InlineMath(_))
            && range.len() >= 2
            && bytes.get(range.start) == Some(&b'$')
            && bytes.get(range.end - 1) == Some(&b'$')
            && followed_by_digit(text, range.end)
        {
            let buf = out.get_or_insert_with(|| bytes.to_vec());
            for pos in [range.start, range.end - 1] {
                buf[pos] = 0x11;
                protected.push(pos);
            }
            added = true;
        }
    }
    if added {
        protected.sort_unstable();
        protected.dedup();
    }
    match out {
        Some(out) => Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| text.to_owned())),
        None => Cow::Borrowed(text),
    }
}

/// 把单独成行的公式中间各行的行首字符换成控制字符（见 [`PROTECTED`]），返回换过的文本和
/// 换掉的位置（升序）；没有要换的时原样借用。解析后由 [`unprotect`] 换回。
///
/// 公式以只有 `$$`（或 [`mask`] 换成的 `$$` 开头、不在同一行收尾）的一行开始，到下一个含 `$$`
/// 的行结束，中间有空行或离开所在引用层时不算公式。围栏代码块里的行不动；引用块内的多行
/// 公式按剥离引用前缀 `>` 后的内容同样保护，避免 `> - b` 被拆成列表。
pub(super) fn protect(text: &str) -> (Cow<'_, str>, Vec<usize>) {
    let mut swapped = Vec::new();
    if !text.contains("$$") {
        return (Cow::Borrowed(text), swapped);
    }
    let mut out: Option<Vec<u8>> = None;
    let mut fence: Option<(u8, usize, usize)> = None;
    let mut math: Option<usize> = None;
    let mut at = 0;
    while at < text.len() {
        let end = text[at..].find('\n').map_or(text.len(), |i| at + i + 1);
        let line = &text[at..end];
        let (quote, depth) = super::cells::strip_quote_prefix(line, usize::MAX);
        let after_quote = &line[quote..];
        let body = after_quote.trim_start_matches(' ');
        let indent = after_quote.len() - body.len();
        let content = body.trim_end();
        let run = |mark: u8| body.bytes().take_while(|&b| b == mark).count();
        if let Some((mark, len, fence_depth)) = fence {
            if depth < fence_depth {
                fence = None;
            } else if body.as_bytes().first() == Some(&mark) && run(mark) >= len {
                fence = None;
                at = end;
                continue;
            } else {
                at = end;
                continue;
            }
        }
        if let Some(math_depth) = math {
            if depth != math_depth || content.is_empty() || content.contains("$$") {
                math = None;
            } else if let Some(&(_, code)) =
                (PROTECTED.iter()).find(|(from, _)| body.as_bytes().first() == Some(from))
            {
                let pos = at + quote + indent;
                out.get_or_insert_with(|| text.as_bytes().to_vec())[pos] = code;
                swapped.push(pos);
            }
        } else if let Some(mark) = (body.as_bytes().first().copied())
            .filter(|&b| (b == b'`' || b == b'~') && indent < 4 && run(b) >= 3)
        {
            fence = Some((mark, run(mark), depth));
        } else if content.starts_with("$$") && !content[2..].contains("$$") {
            math = Some(depth);
        }
        at = end;
    }
    let text = match out {
        Some(out) => Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| text.to_owned())),
        None => Cow::Borrowed(text),
    };
    (text, swapped)
}

/// 换回 [`protect`] 换掉的行首字符；`text` 中没有时为 `None`。只用于含有换掉的位置的事件：
/// 原文中本来就有的控制字符不动。
pub(super) fn unprotect(text: &str) -> Option<String> {
    // 替换用的控制字符都在这两段里；先按范围判断。
    let protected = |b: u8| matches!(b, 0x01..=0x08 | 0x0e..=0x11);
    if !text.bytes().any(protected) {
        return None;
    }
    let bytes = text.bytes().map(|b| {
        (PROTECTED.iter())
            .find(|&&(_, code)| code == b)
            .map_or(b, |&(from, _)| from)
    });
    String::from_utf8(bytes.collect()).ok()
}

/// 返回从 `at` 开始的公式的开头和收尾定界符的范围。
fn span(text: &str, at: usize, skip: &[Range<usize>]) -> Option<(Range<usize>, Range<usize>)> {
    let rest = &text[at..];
    let (open, close) = if rest.starts_with("\\(") {
        (2, "\\)".to_owned())
    } else if rest.starts_with("\\[") {
        (2, "\\]".to_owned())
    } else {
        // 只在开头几个字里找 `}`。
        let name = rest.strip_prefix("\\begin{")?;
        let len = name
            .char_indices()
            .take(MAX_NAME)
            .find(|&(_, c)| c == '}')?
            .0;
        let name = &name[..len];
        if !ENVIRONMENTS.contains(&name.strip_suffix('*').unwrap_or(name)) {
            return None;
        }
        (
            "\\begin{".len() + name.len() + 1,
            format!("\\end{{{name}}}"),
        )
    };
    let start = at + open;
    // 收尾只在这一段里找。
    let end = paragraph_end(text, start);
    let mut from = start;
    loop {
        let found = from + text[from..end].find(close.as_str())?;
        if escaped(text.as_bytes(), found) || inside(skip, found) {
            from = found + 1;
            continue;
        }
        let inner = &text[start..found];
        return (!inner.trim().is_empty()).then_some((at..start, found..found + close.len()));
    }
}

/// 返回从 `from` 起这一段结束的位置。
fn paragraph_end(text: &str, from: usize) -> usize {
    let mut at = from;
    while let Some(nl) = text[at..].find('\n') {
        let line = at + nl + 1;
        let line_end = text[line..].find('\n').map_or(text.len(), |i| line + i);
        if text[line..line_end].trim().is_empty() {
            return line;
        }
        at = line;
    }
    text.len()
}

/// 返回不换定界符的范围（代码、HTML、链接、`$` 公式），按起点排列、互不重叠。
fn verbatim(text: &str) -> Vec<Range<usize>> {
    let mut skip: Vec<Range<usize>> = Vec::new();
    for (event, range) in super::syntax::parse(text) {
        let whole = matches!(
            event,
            Event::Start(Tag::CodeBlock(_) | Tag::HtmlBlock | Tag::Link { .. } | Tag::Image { .. })
                | Event::Code(_)
                | Event::Html(_)
                | Event::InlineHtml(_)
                | Event::InlineMath(_)
                | Event::DisplayMath(_)
        );
        // 已记下的范围里面的不再记。
        let nested = skip.last().is_some_and(|last| last.end >= range.end);
        if whole && !nested {
            skip.push(range);
        }
    }
    skip
}

/// `at` 是否落在 `skip`（按起点排列、互不重叠）的某个范围里。
fn inside(skip: &[Range<usize>], at: usize) -> bool {
    let k = skip.partition_point(|r| r.start <= at);
    k > 0 && skip[k - 1].contains(&at)
}

/// `at` 处的 `\` 是否被转义。
fn escaped(bytes: &[u8], at: usize) -> bool {
    bytes[..at]
        .iter()
        .rev()
        .take_while(|&&b| b == b'\\')
        .count()
        % 2
        == 1
}

#[cfg(test)]
mod tests;
