//! 可编辑的预览中正文（段落、标题）的回车：另起一段，列表新增一项，引用中另起一段；
//! 在空的列表项、空的引用段落上按回车时退出一层。⇧ 回车在段内换行，继续同一项或同一段引用。
//!
//! `backspace` 在光标紧跟列表记号、引用的 `>` 或标题的 `#` 时移除该标记；`shift` 处理 Tab、
//! ⇧Tab 的列表缩进与退出；`fence` 在围栏行末尾补全闭围栏。只读光标所在行及其上方若干行，
//! 不依赖解析结果，因此输入快于后台解析时结果仍正确。

use pulldown_cmark::{Event, Parser, Tag};

/// 往上找上一层列表项时最多读取的行数（行，取自调参）。
///
/// 列表项之间隔着很多空行时不再向上找，避免每次回车都扫描到文档开头。
const LOOKBACK: usize = 200;

/// 按回车要做的修改：把光标之前 `before` 个字节到光标之后 `after` 个字节替换成 `text`，光标
/// 放在 `text` 之后。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// 换掉的字节数（光标之前）。
    pub before: usize,
    /// 换掉的字节数（光标之后）。
    pub after: usize,
    /// 换成的文字（换行是 `\n`，插入时按文档的行尾风格转换）。
    pub text: String,
}

impl Edit {
    fn insert(text: String) -> Self {
        Self {
            before: 0,
            after: 0,
            text,
        }
    }
}

/// 一行开头的块标记（引用、缩进、列表记号、标记之后的内容）。
#[derive(Debug, Default)]
pub(super) struct Prefix<'a> {
    /// 引用的 `>`（连同前后的空格），可以有几层。
    pub(super) quote: &'a str,
    /// 列表项的缩进（引用之后）。
    pub(super) indent: &'a str,
    /// 列表项的记号。
    pub(super) marker: Option<Marker<'a>>,
    /// 标记之后的内容。
    pub(super) rest: &'a str,
}

/// 列表项的记号：`-`、`*`、`+`，或者 `1.`、`1)`；后面的空格；是否为任务列表。
#[derive(Debug)]
pub(super) struct Marker<'a> {
    pub(super) bullet: &'a str,
    pub(super) gap: &'a str,
    pub(super) task: bool,
    /// 任务框是否勾上了。
    pub(super) checked: bool,
}

impl Marker<'_> {
    /// 返回下一项的记号：符号不变，序号加一，任务框为未勾选状态。
    fn next(&self) -> String {
        let bullet = match self.bullet.split_at(self.bullet.len() - 1) {
            (digits, delim) if !digits.is_empty() => match digits.parse::<u64>() {
                Ok(n) => format!("{}{delim}", n + 1),
                Err(_) => self.bullet.to_owned(),
            },
            _ => self.bullet.to_owned(),
        };
        let task = if self.task { "[ ] " } else { "" };
        format!("{bullet}{}{task}", self.gap)
    }

    /// 是否为有序列表项。
    pub(super) fn ordered(&self) -> bool {
        self.bullet.len() > 1
    }

    /// 有序列表项的序号；无序列表项为 `None`。
    fn number(&self) -> Option<u64> {
        self.bullet[..self.bullet.len() - 1].parse().ok()
    }

    /// 两个记号是否属于同一种列表：同为有序且分隔符相同，或同为无序且符号相同。
    fn same_kind(&self, other: &Marker<'_>) -> bool {
        self.ordered() == other.ordered()
            && self.bullet.as_bytes().last() == other.bullet.as_bytes().last()
    }

    /// 记号（连同空格、任务框）占的宽度（字节）：同一项的续行缩进到这里。
    fn width(&self) -> usize {
        self.bullet.len() + self.gap.len() + if self.task { 4 } else { 0 }
    }
}

/// 解析一行开头的块标记；不是列表项时 `marker` 为 `None`，`rest` 是第一个非缩进字符之后的
/// 全部内容。
pub(super) fn parse(line: &str) -> Prefix<'_> {
    let bytes = line.as_bytes();
    let mut at = 0;
    // 引用：每层前面最多 3 个空格，`>` 后面的一个空格算在标记里。
    loop {
        let spaces = bytes[at..].iter().take_while(|&&b| b == b' ').count();
        if spaces > 3 || bytes.get(at + spaces) != Some(&b'>') {
            break;
        }
        at += spaces + 1;
        if matches!(bytes.get(at), Some(b' ' | b'\t')) {
            at += 1;
        }
    }
    let quote = &line[..at];
    let indent_len = bytes[at..]
        .iter()
        .take_while(|&&b| b == b' ' || b == b'\t')
        .count();
    let indent = &line[at..at + indent_len];
    let body = &line[at + indent_len..];
    let digits = body.bytes().take_while(u8::is_ascii_digit).count();
    let bullet_len = match body.as_bytes().first() {
        Some(b'-' | b'*' | b'+') => 1,
        Some(b'0'..=b'9')
            if digits <= 9 && matches!(body.as_bytes().get(digits), Some(b'.' | b')')) =>
        {
            digits + 1
        }
        _ => 0,
    };
    let gap_len = body.as_bytes()[bullet_len..]
        .iter()
        .take_while(|&&b| b == b' ' || b == b'\t')
        .count();
    if bullet_len == 0 || gap_len == 0 {
        return Prefix {
            quote,
            rest: &line[at..],
            ..Default::default()
        };
    }
    let after = &body[bullet_len + gap_len..];
    let task = ["[ ] ", "[x] ", "[X] "]
        .iter()
        .any(|t| after.starts_with(t))
        || ["[ ]", "[x]", "[X]"].contains(&after);
    let checked = task
        && after
            .as_bytes()
            .get(1)
            .is_some_and(|b| b.eq_ignore_ascii_case(&b'x'));
    let rest = if task {
        after.get(4..).unwrap_or("")
    } else {
        after
    };
    Prefix {
        quote,
        indent,
        marker: Some(Marker {
            bullet: &body[..bullet_len],
            gap: &body[bullet_len..bullet_len + gap_len],
            task,
            checked,
        }),
        rest,
    }
}

/// 返回引用的层数。
fn depth(quote: &str) -> usize {
    quote.bytes().filter(|&b| b == b'>').count()
}

/// 返回去掉最内层之后的引用标记。
fn outer(quote: &str) -> &str {
    quote
        .rfind('>')
        .map_or("", |i| &quote[..i])
        .trim_end_matches(' ')
        .trim_end_matches('\t')
}

/// 返回在正文里按回车要做的修改。
///
/// `before` 是光标所在的行从行首到光标的文字，`after` 是光标到行尾（不含换行符）的文字，
/// `next` 是下一行（没有时为 `None`），`above` 从上一行起往上的各行。
pub fn enter(
    before: &str,
    after: &str,
    next: Option<&str>,
    above: impl Iterator<Item = impl AsRef<str>>,
) -> Edit {
    let p = parse(before);
    let empty = p.rest.trim().is_empty() && after.trim().is_empty();
    match &p.marker {
        // 空的嵌套项：退到上一层，记号延续上一层的编号。
        Some(m) if empty && !p.indent.is_empty() => {
            let parent = above.take(LOOKBACK).find_map(|line| {
                let q = parse(line.as_ref());
                let marker = q.marker?;
                (depth(q.quote) == depth(p.quote) && q.indent.len() < p.indent.len())
                    .then(|| format!("{}{}{}", p.quote, q.indent, marker.next()))
            });
            let text = parent.unwrap_or_else(|| format!("{}{}", p.quote, m.next()));
            Edit {
                before: before.len(),
                after: after.len(),
                text,
            }
        }
        // 空的项：结束列表，另起一段。
        Some(_) if empty => Edit {
            before: before.len(),
            after: after.len(),
            text: format!("{}\n{}", p.quote.trim_end(), p.quote),
        },
        Some(m) => Edit::insert(format!("\n{}{}{}", p.quote, p.indent, m.next())),
        // 空的引用段落：退出一层引用。
        None if !p.quote.is_empty() && empty => {
            let outer = outer(p.quote);
            let inner = if outer.is_empty() {
                String::new()
            } else {
                format!("{outer} ")
            };
            Edit {
                before: before.len(),
                after: after.len(),
                text: format!("{outer}\n{inner}"),
            }
        }
        None if !p.quote.is_empty() => {
            Edit::insert(format!("\n{}\n{}", p.quote.trim_end(), p.quote))
        }
        // 空行上：只多一行。
        None if empty => Edit::insert("\n".to_owned()),
        // 光标在一行文字的开头（标题在 `#` 之后）：上方多一行空行，这一行原样下移，光标随之
        // 下移；位于段落的续行开头时把段落分成两段。
        None if before.is_empty() => Edit::insert("\n".to_owned()),
        None if heading_marker(before) => Edit {
            before: before.len(),
            after: 0,
            text: format!("\n{before}"),
        },
        // 段落、标题：另起一段。光标在行尾、下一行是空行或仍属于这一段（见 [`continues`]）时，
        // 把这一行末尾的换行也替换掉：续行成为新的一段，光标落在它的开头；空行时光标所在的新
        // 空行之后不多出一个空行。下一行是另一个块的开头时它保持原样，新的一段在它前面另起。
        None => {
            let joined = after.is_empty()
                && next.is_some_and(|next| next.trim().is_empty() || continues(before, next));
            Edit {
                before: 0,
                after: usize::from(joined),
                text: "\n\n".to_owned(),
            }
        }
    }
}

/// `next` 是否仍属于以 `line` 结尾的这一段：按预览使用的语法规则解析这两行，`next` 既没有
/// 开始新块（标题、列表、引用、代码块、分隔线、HTML 块），也没有使 `line` 成为 Setext 标题。
///
/// 单独成行的 `$$` 公式在预览中单独成块，同样不算续行。只解析这两行，耗时与两行的长度成正比。
fn continues(line: &str, next: &str) -> bool {
    if next.trim_start().starts_with("$$") {
        return false;
    }
    let text = format!("{line}\n{next}\n");
    let split = line.len() + 1;
    Parser::new_ext(&text, super::syntax::options())
        .into_offset_iter()
        .find_map(|(event, range)| match event {
            Event::Start(Tag::Paragraph) => Some(range.start < split && range.end > split),
            _ => None,
        })
        .unwrap_or(false)
}

/// `text` 是否只有标题的标记：至多 3 个空格的缩进、1 至 6 个 `#`，以及其后的空白。
fn heading_marker(text: &str) -> bool {
    let body = text.trim_start_matches(' ');
    let level = body.bytes().take_while(|&b| b == b'#').count();
    text.len() - body.len() <= 3
        && (1..=6).contains(&level)
        && body.len() > level
        && body[level..].bytes().all(|b| b == b' ' || b == b'\t')
}

/// 返回任务项 `line` 中勾选框的位置（字节偏移，指向 `[`）和是否已勾选；不是任务项时为
/// `None`。
pub fn task_box(line: &str) -> Option<(usize, bool)> {
    let p = parse(line);
    let m = p.marker.as_ref().filter(|m| m.task)?;
    Some((
        p.quote.len() + p.indent.len() + m.bullet.len() + m.gap.len(),
        m.checked,
    ))
}

/// 返回有序列表中新增一项之后，其后同一层各项需要修改的序号，以及序号位数变化时对应子项
/// 和续行需要同步增减的缩进。
///
/// `item` 是新增的一项所在的行，`below` 是其后的各行。返回的每一项依次为：行在 `below` 中的
/// 序号、该行中要替换的字节范围、替换后的文字。遇到序号已经正确的项、缩进更少的行、不是有序
/// 列表项的同层行或分隔符（`.`、`)`）不同的项时停止：分隔符不同的是另一个列表。`item` 不是
/// 有序列表项时返回空表。
pub fn renumber<S: AsRef<str>>(
    item: &str,
    below: impl Iterator<Item = S>,
) -> Vec<(usize, std::ops::Range<usize>, String)> {
    let p = parse(item);
    let Some((delim, mut next)) = p
        .marker
        .as_ref()
        .and_then(|m| Some((m.bullet.as_bytes().last().copied()?, m.number()?)))
    else {
        return Vec::new();
    };
    let mut changes = Vec::new();
    // 最近一次重排的同层有序列表项因序号位数增减产生的列宽变化（如 `9.` -> `10.` 为 +1）。
    let mut indent_delta: isize = 0;
    for (i, line) in below.enumerate() {
        let line = line.as_ref();
        if line.trim().is_empty() {
            continue;
        }
        let q = parse(line);
        if depth(q.quote) != depth(p.quote) {
            break;
        }
        let indent = match &q.marker {
            Some(_) => q.indent.len(),
            None => q.rest.len() - q.rest.trim_start().len(),
        };
        if indent > p.indent.len() {
            if indent_delta > 0 {
                let at = q.quote.len();
                changes.push((i, at..at, " ".repeat(indent_delta as usize)));
            } else if indent_delta < 0 {
                let at = q.quote.len();
                let spaces = line[at..].bytes().take_while(|&b| b == b' ').count();
                let drop = ((-indent_delta) as usize).min(spaces.saturating_sub(p.indent.len()));
                if drop > 0 {
                    changes.push((i, at..at + drop, String::new()));
                }
            }
            continue;
        }
        let Some((m, number)) = q
            .marker
            .as_ref()
            .filter(|m| m.bullet.as_bytes().last() == Some(&delim))
            .and_then(|m| Some((m, m.number()?)))
        else {
            break;
        };
        next += 1;
        if indent < p.indent.len() || number == next {
            break;
        }
        let start = q.quote.len() + q.indent.len();
        let old_len = m.bullet.len() - 1;
        let replacement = next.to_string();
        indent_delta = replacement.len() as isize - old_len as isize;
        changes.push((i, start..start + old_len, replacement));
    }
    changes
}

/// 增删行之后，返回要从哪些有序列表项起用 [`renumber`] 重排其后的序号：改动处所在各层列表中，
/// 位于改动处或其上方、离改动处最近的一项。
///
/// `line` 是第一处改动所在的行，`above` 是从上一行起向上的各行。返回的每一项是从 `line`
/// 向上数的行数，0 表示 `line` 本身（它是同层的第一项时）。
pub fn renumber_from(line: &str, above: impl Iterator<Item = impl AsRef<str>>) -> Vec<usize> {
    let own = parse(line);
    let quote = depth(own.quote);
    // 越往上只找更外层的项：缩进须小于该值。
    let mut limit = match own.marker {
        Some(_) => own.indent.len() + 1,
        None => usize::MAX,
    };
    let mut first = true;
    let mut found = Vec::new();
    for (i, text) in above.take(LOOKBACK).enumerate() {
        let text = text.as_ref();
        if text.trim().is_empty() {
            continue;
        }
        let p = parse(text);
        if depth(p.quote) != quote {
            break;
        }
        match &p.marker {
            Some(m) if p.indent.len() < limit => {
                // 同层的上一项存在时，从上一项起重排；否则 `line` 是同层的第一项。
                if first && own.marker.is_some() && p.indent.len() < own.indent.len() {
                    found.push(0);
                }
                first = false;
                if m.ordered() {
                    found.push(i + 1);
                }
                limit = p.indent.len();
            }
            Some(_) => {}
            None if p.rest.starts_with([' ', '\t']) => {}
            None => break,
        }
        if limit == 0 {
            break;
        }
    }
    if first && own.marker.is_some() {
        found.push(0);
    }
    found.retain(|&i| i > 0 || own.marker.as_ref().is_some_and(Marker::ordered));
    found
}

/// 光标所在行是否为最外层、无内容的非任务列表项（如 `- |`、`4. |`），且记号后恰好一个空白：
/// 退格时移除记号，光标留在行首的空行上，再退格才删去该行。
pub fn is_empty_top_level_list_marker(before: &str, after: &str) -> bool {
    let p = parse(before);
    p.quote.is_empty()
        && p.indent.is_empty()
        && p.rest.is_empty()
        && after.trim().is_empty()
        && matches!(&p.marker, Some(m) if !m.task && m.gap.len() == 1)
}

/// 列表项 `below` 与 `above`（从上方最近的非空行起向上的各行）里同一层最近的一项是否属于同一
/// 个列表：记号同种，中间只隔着上一项的子项、续行和至多一个空行。
pub fn same_list(below: &str, above: impl Iterator<Item = impl AsRef<str>>) -> bool {
    let target = parse(below);
    let Some(marker) = target.marker.as_ref() else {
        return false;
    };
    let (quote, indent) = (depth(target.quote), target.indent.len());
    let mut blanks = 0;
    for text in above.take(LOOKBACK) {
        let text = text.as_ref();
        if text.trim().is_empty() {
            blanks += 1;
            if blanks > 1 {
                return false;
            }
            continue;
        }
        blanks = 0;
        let p = parse(text);
        if depth(p.quote) != quote {
            return false;
        }
        match &p.marker {
            Some(m) if p.indent.len() == indent => return m.same_kind(marker),
            Some(_) if p.indent.len() > indent => {}
            Some(_) => return false,
            None if p.rest.len() - p.rest.trim_start_matches([' ', '\t']).len() > indent => {}
            None => return false,
        }
    }
    false
}

/// `line` 是否以缩进不超过 3 个空格的顶层列表记号开始（`ordered` 为真时找有序列表的记号），
/// 包括记号后没有空白的空项（`-`、`1.`）；是时返回缩进的字节数。
pub(super) fn top_level_list_marker(line: &str, ordered: bool) -> Option<usize> {
    let p = parse(line);
    if let Some(m) = &p.marker {
        let top = p.quote.is_empty() && p.indent.len() <= 3 && m.ordered() == ordered;
        return top.then_some(p.indent.len());
    }
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    let bare = match ordered {
        true => {
            let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
            (1..=9).contains(&digits)
                && trimmed.len() == digits + 1
                && matches!(trimmed.as_bytes()[digits], b'.' | b')')
        }
        false => matches!(trimmed, "-" | "*" | "+"),
    };
    (indent <= 3 && bare).then_some(indent)
}

/// `line` 去掉开头的引用标记（`>`）和缩进后，是否以列表记号及其后的空白开始。
pub fn has_list_marker(line: &str) -> bool {
    parse(line).marker.is_some()
}

/// 返回 `line` 开头的引用标记（`>`）和缩进的长度（字节）。
///
/// 段落的续行中这一部分不显示；可编辑的预览移动光标时跳过。
pub fn indent(line: &str) -> usize {
    let (quote, indent) = margins(line);
    quote + indent
}

/// 返回 `line` 开头引用标记（`>`）的长度和其后缩进的长度（字节）。
pub fn margins(line: &str) -> (usize, usize) {
    let p = parse(line);
    let indent = match p.marker {
        Some(_) => p.indent.len(),
        None => p.rest.len() - p.rest.trim_start_matches([' ', '\t']).len(),
    };
    (p.quote.len(), indent)
}

/// 返回在行首的任务框简写之后输入空格时要做的修改；不是简写时返回 `None`，按普通输入处理。
///
/// `before`、`after` 是光标所在行在光标前后的文字。简写是行首（引用标记、缩进、列表记号
/// 之后）的 `[]`、`[ ]`、`[x]`，方括号可以是全角的 `【】`，也可以紧跟在 `-`、`*`、`+` 之后
/// （`-[]`）；只输入了左括号、右括号由括号配对补在光标之后时同样有效。修改后该行成为任务项
/// `- [ ] `，已有列表记号时沿用该记号。
pub fn task(before: &str, after: &str) -> Option<Edit> {
    let p = parse(before);
    let (bullet, body) = match &p.marker {
        Some(m) if m.task => return None,
        Some(_) => (None, p.rest),
        None => {
            let body = p.rest.trim_start_matches([' ', '\t']);
            match body.chars().next() {
                Some(c @ ('-' | '*' | '+')) if body.len() > 1 => (Some((c, 1)), &body[1..]),
                _ => (Some(('-', 0)), body),
            }
        }
    };
    let closer = after.chars().next().filter(|c| matches!(c, ']' | '】'));
    let (checked, close) = match (body, closer) {
        ("[]" | "[ ]" | "【】" | "【 】", _) => (false, 0),
        ("[x]" | "[X]", _) => (true, 0),
        ("[" | "【", Some(c)) => (false, c.len_utf8()),
        ("[x" | "[X", Some(c)) => (true, c.len_utf8()),
        _ => return None,
    };
    // 其后紧跟 `(`、`[`、`:` 时是链接或链接定义，不是任务框。
    if after[close..].starts_with(['(', '[', ':']) {
        return None;
    }
    let mark = if checked { "[x] " } else { "[ ] " };
    Some(Edit {
        before: body.len() + bullet.map_or(0, |(_, glued)| glued),
        after: close,
        text: match bullet {
            Some((c, _)) => format!("{c} {mark}"),
            None => mark.to_owned(),
        },
    })
}

/// 返回在行首的块标记简写之后输入空格时要做的修改；不是简写时返回 `None`，按普通输入处理。
///
/// 简写有任务框（见 [`task`]），以及中文输入法输入的全角记号：`》` 换成引用的 `>`，`1。`、
/// `1．`、`1）` 换成有序列表项的 `1.`、`1)`。换成的标记之后带一个空格。
pub fn shorthand(before: &str, after: &str) -> Option<Edit> {
    if let Some(edit) = task(before, after) {
        return Some(edit);
    }
    let p = parse(before);
    if p.marker.is_some() {
        return None;
    }
    let body = p.rest.trim_start_matches([' ', '\t']);
    let text = if !body.is_empty() && body.chars().all(|c| c == '》') {
        format!("{} ", ">".repeat(body.chars().count()))
    } else {
        let digits = body.bytes().take_while(u8::is_ascii_digit).count();
        let delim = match &body[digits..] {
            "。" | "．" => '.',
            "）" => ')',
            _ => return None,
        };
        if digits == 0 || digits > 9 {
            return None;
        }
        format!("{}{delim} ", &body[..digits])
    };
    Some(Edit {
        before: body.len(),
        after: 0,
        text,
    })
}

/// 返回在光标紧跟块标记（光标前只有标记）时按删除键要做的修改；否则返回 `None`，按普通删除
/// 处理。
///
/// `before` 是光标所在行从行首到光标的文字。任务框移除 `[ ]`；列表记号后恰好一个空白时替换为
/// 等宽的空格，该项成为上一项中的另一段（第一项则成为段落），多于一个空白时返回 `None`，先按
/// 普通删除逐个删去多出的空格；引用移除最内层的 `>`；标题的 `#` 全部移除。预览中不显示标记
/// 原文，按普通删除会删掉记号后的空格，使 `- 甲` 变为 `-甲`，列表变成段落。
pub fn backspace(before: &str) -> Option<Edit> {
    let p = parse(before);
    let replace = |len: usize, text: String| Edit {
        before: len,
        after: 0,
        text,
    };
    // 标题：行首最多 3 个空格，1 到 6 个 `#`，再是空格。
    let body = p.rest.trim_start_matches(' ');
    let level = body.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&level)
        && p.rest.len() - body.len() <= 3
        && body[level..].starts_with(' ')
        && body[level..].trim().is_empty()
    {
        return Some(replace(p.rest.len(), String::new()));
    }
    if !p.rest.is_empty() {
        return None;
    }
    match &p.marker {
        Some(m) if m.task => {
            let bullet = p.quote.len() + p.indent.len() + m.bullet.len() + m.gap.len();
            Some(replace(before.len() - bullet, String::new()))
        }
        Some(m) if m.gap.len() > 1 => None,
        Some(m) => {
            let width = m.bullet.len() + m.gap.len();
            Some(replace(width, " ".repeat(width)))
        }
        None if !p.quote.is_empty() => {
            let outer = outer(p.quote);
            let text = if outer.is_empty() {
                String::new()
            } else {
                format!("{outer} ")
            };
            Some(replace(p.quote.len(), text))
        }
        None => None,
    }
}

/// 返回列表项 `line` 上按 Tab（`outdent` 为假）或 ⇧Tab 时要替换的范围（字节偏移）和文字。
///
/// `above` 是从上一行起向上的各行。范围是缩进，文字是新的缩进；不是列表项时返回 `None`。无法
/// 调整（第一项没有上一项、已在最外层）时替换为原文。只移动该行，子项和续行不随之移动。
/// 有序列表项的范围另含序号，按移动后所在的一层重新编排：成为子项时接在同一层的上一项之后，
/// 没有上一项时从 1 开始；退出一层时接在上一层的那一项之后。
pub fn shift(
    line: &str,
    above: impl Iterator<Item = impl AsRef<str>>,
    outdent: bool,
) -> Option<(std::ops::Range<usize>, String)> {
    let p = parse(line);
    let marker = p.marker.as_ref()?;
    // 只记录可能成为同层前项的缩进和序号，找到目标层级后停止回看。
    let mut descendants = Vec::new();
    let mut indent = if outdent { "" } else { p.indent }.to_owned();
    let mut number = None;
    for line in above.take(LOOKBACK) {
        let q = parse(line.as_ref());
        let Some(m) = q.marker else { continue };
        if depth(q.quote) != depth(p.quote) {
            continue;
        }
        if q.indent.len() < p.indent.len() {
            if outdent {
                indent = q.indent.to_owned();
                number = m.number().map(|n| n + 1);
            }
            break;
        }
        if outdent {
            continue;
        }
        if q.indent.len() == p.indent.len() {
            // 子项与上一项的内容对齐，接续该项下已有的同层编号。
            indent = format!("{}{}", q.indent, " ".repeat(m.bullet.len() + m.gap.len()));
            let sibling = descendants
                .iter()
                .find(|(width, _)| *width <= indent.len())
                .filter(|(width, _)| *width == indent.len());
            number = Some(sibling.and_then(|(_, n)| *n).map_or(1, |n| n + 1));
            break;
        }
        if marker.ordered() {
            descendants.push((q.indent.len(), m.number()));
        }
    }
    let start = p.quote.len();
    let end = start + p.indent.len();
    match (marker.ordered(), number) {
        (true, Some(n)) => {
            let digits = marker.bullet.len() - 1;
            Some((start..end + digits, format!("{indent}{n}")))
        }
        _ => Some((start..end, indent)),
    }
}

/// 返回在源代码中按回车要做的修改：列表项续一项，引用中下一行继续同一段引用；空的列表项、
/// 空的引用退出一层（同 [`enter`]）。不在列表项或引用中时返回 `None`，按普通方式换行。
pub fn source(
    before: &str,
    after: &str,
    next: Option<&str>,
    above: impl Iterator<Item = impl AsRef<str>>,
) -> Option<Edit> {
    let p = parse(before);
    if p.marker.is_none() && p.quote.is_empty() {
        return None;
    }
    let empty = p.rest.trim().is_empty() && after.trim().is_empty();
    if p.marker.is_none() && !empty {
        return Some(Edit::insert(line_break(before, false)));
    }
    Some(enter(before, after, next, above))
}

/// 在空的引用段落上退出引用时，上一行 `prev` 是否为同一层的空引用行（回车另起一段时留下的
/// 分隔），应一并去掉；去掉后引用的末尾不多出一个空行。
pub fn quote_gap(before: &str, after: &str, prev: Option<&str>) -> bool {
    let p = parse(before);
    let empty = p.rest.trim().is_empty() && after.trim().is_empty();
    if p.marker.is_some() || p.quote.is_empty() || !empty {
        return false;
    }
    prev.is_some_and(|line| {
        let q = parse(line);
        q.marker.is_none() && q.rest.trim().is_empty() && depth(q.quote) == depth(p.quote)
    })
}

/// 依次读完 `lines`（从文档开头起）之后，是否位于围栏代码块（```` ``` ````、`~~~`）或公式块
/// （`$$`）之中。引用中的围栏同样计算。
pub fn inside_fence(lines: impl Iterator<Item = impl AsRef<str>>) -> bool {
    // 打开的围栏：符号和长度；公式块的符号记为 `$`。
    let mut open: Option<(u8, usize)> = None;
    for line in lines {
        let line = line.as_ref();
        if memchr::memchr3(b'`', b'~', b'$', line.as_bytes()).is_none() {
            continue;
        }
        let p = parse(line);
        let body = p.rest.trim_start_matches(' ');
        if p.rest.len() - body.len() > 3 {
            continue;
        }
        let Some(&first) = body.as_bytes().first() else {
            continue;
        };
        match open {
            Some((b'$', _)) if body.trim_end() == "$$" => open = None,
            Some((c, n)) if c == first && c != b'$' => {
                let run = body.bytes().take_while(|&b| b == c).count();
                if run >= n && body[run..].trim().is_empty() {
                    open = None;
                }
            }
            None if body.trim_end() == "$$" => open = Some((b'$', 2)),
            None => {
                if let Some(info) = winc_core::text::fence::info_at(body) {
                    open = Some((first, info.start));
                }
            }
            _ => {}
        }
    }
    open.is_some()
}

/// 返回 ⇧ 回车要插入的文字：段内换行。
///
/// 位于列表项或引用中时，下一行继续同一项或同一段引用，行首带引用的 `>` 和与内容对齐的缩进。
/// `hard` 为真时写成硬换行：行尾加反斜杠，光标前已是硬换行（两个空格、未转义的反斜杠）时
/// 不再加。
pub fn line_break(before: &str, hard: bool) -> String {
    let p = parse(before);
    let indent = match &p.marker {
        Some(m) => format!("{}{}", p.indent, " ".repeat(m.width())),
        None => String::new(),
    };
    let trailing = before.len() - before.trim_end_matches('\\').len();
    let broken = before.ends_with("  ") || trailing % 2 == 1;
    let mark = if hard && !broken { "\\" } else { "" };
    format!("{mark}\n{}{indent}", p.quote)
}

/// 返回在开围栏（```` ```rust ````、`~~~`、`$$`）末尾按回车时要插入到光标前后的文字。
///
/// 插入后光标位于两行围栏之间的空行。不是围栏、光标后还有文字、下方已有闭围栏时返回 `None`。
/// `below` 是下方的各行：短于开围栏的标记属于代码内容。第一个足够长的同类围栏行只含标记时
/// 为闭围栏，带语言标识时是下一个代码块的开头。公式在下一个空行之前出现 `$$` 即为已闭合。
pub fn fence(
    before: &str,
    after: &str,
    below: impl Iterator<Item = impl AsRef<str>>,
) -> Option<(String, String)> {
    if !after.trim().is_empty() {
        return None;
    }
    let p = parse(before);
    let body = p.rest.trim_start_matches(' ');
    if p.rest.len() - body.len() > 3 {
        return None;
    }
    let body = body.trim_end();
    let quotes = depth(p.quote);
    let fence = if body == "$$" {
        let closed = below
            .take_while(|l| !l.as_ref().trim().is_empty())
            .any(|l| l.as_ref().trim_end().ends_with("$$"));
        (!closed).then(|| "$$".to_owned())?
    } else {
        let n = winc_core::text::fence::info_at(body)?.start;
        let marker = &body[..n];
        let c = body.chars().next()?;
        for line in below {
            let line = line.as_ref();
            // 引用层数少于开围栏的行不在这段代码之内。
            let (at, found) = super::cells::strip_quote_prefix(line, quotes);
            if found != quotes {
                break;
            }
            let rest = line[at..].trim_start_matches([' ', '\t']);
            if rest.starts_with(marker) {
                if rest.trim_end().chars().all(|x| x == c) {
                    return None;
                }
                break;
            }
        }
        marker.to_owned()
    };
    let prefix = &line_break(before, false)[1..];
    Some((format!("\n{prefix}"), format!("\n{prefix}{fence}")))
}

#[cfg(test)]
mod tests;
