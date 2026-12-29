//! 原文里的块模型：判断块的种类、取出内容行、按目标类型重新拼出原文行。
//!
//! 判定规则与预览所用的 `CommonMark` / GFM 解析保持一致：缩进代码块、围栏代码块、
//! 公式块、折叠块、ATX/Setext 标题、单行分隔线、表格、引用与提示块、列表（含 0–3 格前导
//! 空格与 ATX 闭合 `#`），以及段落、标题、引用、提示块、列表、代码块各自的拼法。

use winc_preview::markdown::Alert;

use super::BlockTarget;

/// 提示块的种类，按菜单中的顺序排列。
pub(crate) const ALERTS: [Alert; 5] = [
    Alert::Note,
    Alert::Tip,
    Alert::Important,
    Alert::Warning,
    Alert::Caution,
];

/// 提示块种类的原文写法（`> [!NOTE]`）。
fn alert_name(alert: Alert) -> &'static str {
    match alert {
        Alert::Note => "NOTE",
        Alert::Tip => "TIP",
        Alert::Important => "IMPORTANT",
        Alert::Warning => "WARNING",
        Alert::Caution => "CAUTION",
    }
}

/// 块在原文中的种类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Kind {
    /// 正文段落。
    Paragraph,
    /// ATX 标题（`#`），级别 1 至 6。
    Heading(u8),
    /// Setext 标题（`===` 为 1 级，`---` 为 2 级）。
    SetextHeading(u8),
    /// 围栏代码块：围栏后写的语言。
    Code {
        /// 围栏后写的语言，没有写语言时为空。
        lang: String,
    },
    /// 缩进代码块（4 格空格或制表符缩进）。
    IndentedCode,
    /// 公式块（`$$…$$`）。
    Math,
    /// 折叠块（`<details>`）。
    Details,
    /// 分隔线。
    Rule,
    /// 表格。
    Table,
    /// 引用。
    Quote,
    /// 提示块。
    Callout(Alert),
    /// 列表。
    List,
}

/// 一行开头的列表记号，不是列表项时没有。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Marker {
    /// 记号前的缩进（字节数）。
    pub(super) indent: usize,
    /// 记号本身（`-`、`1.`、`2)`）。
    pub(super) marker: String,
    /// 是否是有序列表。
    pub(super) ordered: bool,
    /// 有序列表的编号，无序列表为 `None`。
    pub(super) number: Option<u64>,
    /// 任务框：`Some(true)` 已勾选，`Some(false)` 未勾选，不是任务项时为 `None`。
    pub(super) task: Option<bool>,
    /// 记号与任务框之后的文字。
    pub(super) content: String,
    /// 缩进、记号与其后空白的字节数：续行按此缩进，任务框属于内容，不计入。
    pub(super) prefix: usize,
}

/// 解析一行开头的列表记号，不是列表项时返回 `None`。
///
/// 记号之后是空白或行尾才是列表项，记号后的空白算进记号的长度，任务框不算。
pub(super) fn item_info(line: &str) -> Option<Marker> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    let bytes = rest.as_bytes();
    let marker_len = match bytes.first()? {
        b'-' | b'*' | b'+' => 1,
        b'0'..=b'9' => {
            let digits = bytes.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 || digits > 9 {
                return None;
            }
            match bytes.get(digits) {
                Some(b'.' | b')') => digits + 1,
                _ => return None,
            }
        }
        _ => return None,
    };
    let marker = rest[..marker_len].to_owned();
    let after = &rest[marker_len..];
    let gap = after.len() - after.trim_start_matches([' ', '\t']).len();
    if gap == 0 && !after.is_empty() {
        return None;
    }
    let ordered = marker.as_bytes()[0].is_ascii_digit();
    let number = if ordered {
        marker[..marker.len() - 1].parse::<u64>().ok()
    } else {
        None
    };
    let prefix = indent + marker_len + gap;
    let mut body = &after[gap..];
    let mut task = None;
    // 任务框：`[ ] ` 或 `[x] `，框后至少一个空白。
    if body.starts_with('[') && body.len() > 4 {
        let boxed = body.as_bytes();
        if matches!(boxed[1], b' ' | b'x' | b'X')
            && boxed[2] == b']'
            && matches!(boxed[3], b' ' | b'\t')
        {
            task = Some(boxed[1] != b' ');
            let spaces = body[3..].len() - body[3..].trim_start_matches([' ', '\t']).len();
            body = &body[3 + spaces..];
        }
    }
    Some(Marker {
        indent,
        marker,
        ordered,
        number,
        task,
        content: body.to_owned(),
        prefix,
    })
}

/// 行首空白占用的列数：空格计 1 列，制表符对齐到下一个 4 列制表位。
fn leading_columns(line: &str) -> usize {
    let mut col = 0;
    for b in line.bytes() {
        match b {
            b' ' => col += 1,
            b'\t' => col = (col / 4 + 1) * 4,
            _ => break,
        }
    }
    col
}

/// 去掉行首 0–3 个空格，缩进达到 4 列（4 个及以上空格，或行首有制表符）时返回 `None`。
fn strip_indent3(line: &str) -> Option<&str> {
    if leading_columns(line) > 3 {
        return None;
    }
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    Some(&line[spaces..])
}

/// 从行首去掉至多 `limit` 列空白（空格计 1 列，制表符对齐到下一个 4 列制表位）。
fn strip_indent_columns(line: &str, limit: usize) -> String {
    if limit == 0 {
        return line.to_owned();
    }
    let mut col = 0;
    for (i, b) in line.bytes().enumerate() {
        if col >= limit {
            return line[i..].to_owned();
        }
        match b {
            b' ' => col += 1,
            b'\t' => {
                let next = (col / 4 + 1) * 4;
                if next > limit {
                    return format!("{}{}", " ".repeat(next - limit), &line[i + 1..]);
                }
                col = next;
            }
            _ => return line[i..].to_owned(),
        }
    }
    String::new()
}

/// 围栏的字符与长度，不是围栏时为 `None`。
///
/// 依照 `CommonMark` 规则，反引号围栏的语言信息串中不能再出现反引号。
fn fence_open(body: &str) -> Option<(u8, usize)> {
    let bytes = body.as_bytes();
    let &first = bytes.first()?;
    if !matches!(first, b'\x60' | b'~') {
        return None;
    }
    let count = bytes.iter().take_while(|b| **b == first).count();
    if count < 3 {
        return None;
    }
    if first == b'\x60' && body[count..].contains('\x60') {
        return None;
    }
    Some((first, count))
}

/// 这一行是否是围栏字符 `ch`、长度不少于 `min_len` 的闭合围栏。
fn is_closing_fence(line: &str, ch: u8, min_len: usize) -> bool {
    let Some(rest) = strip_indent3(line) else {
        return false;
    };
    let trimmed = rest.trim_end_matches([' ', '\t']);
    trimmed.len() >= min_len && trimmed.bytes().all(|b| b == ch)
}

/// Setext 标题的下划线行：0–3 个前导空格，后接一个及以上 `=`（1 级）或 `-`（2 级）
/// 以及可选的尾随空格或制表符。
fn setext_level(line: &str) -> Option<u8> {
    let rest = strip_indent3(line)?.trim_end_matches([' ', '\t']);
    let bytes = rest.as_bytes();
    let &first = bytes.first()?;
    if matches!(first, b'=' | b'-') && bytes.iter().all(|&b| b == first) {
        Some(if first == b'=' { 1 } else { 2 })
    } else {
        None
    }
}

/// 分隔线：三个以上的 `-`、`*` 或 `_`（中间允许空格或制表符）。
fn is_rule(trimmed: &str) -> bool {
    let mut marker = None;
    let mut count = 0usize;
    for b in trimmed.bytes() {
        match b {
            b' ' | b'\t' => {}
            b'-' | b'*' | b'_' => {
                if *marker.get_or_insert(b) != b {
                    return false;
                }
                count += 1;
            }
            _ => return false,
        }
    }
    count >= 3
}

/// 表格的分隔行：各格都是 `-`、`:-`、`-:` 或 `:-:`。
fn is_delimiter(line: &str) -> bool {
    let trimmed = line.trim();
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    if inner.is_empty() {
        return false;
    }
    inner.split('|').all(|cell| {
        let cell = cell.trim();
        let left = cell.strip_prefix(':').unwrap_or(cell);
        let right = left.strip_suffix(':').unwrap_or(left);
        !right.is_empty() && right.bytes().all(|b| b == b'-')
    })
}

/// 引用里的提示块种类（允许行首 0–3 个空格），不是提示块时为 `None`。
fn alert_of(line: &str) -> Option<Alert> {
    let rest = strip_indent3(line)?.strip_prefix('>')?.trim_start();
    let rest = rest.strip_prefix("[!")?;
    let end = rest.find(']')?;
    if !rest[end + 1..].trim().is_empty() {
        return None;
    }
    match rest[..end].to_ascii_uppercase().as_str() {
        "NOTE" => Some(Alert::Note),
        "TIP" => Some(Alert::Tip),
        "IMPORTANT" => Some(Alert::Important),
        "WARNING" => Some(Alert::Warning),
        "CAUTION" => Some(Alert::Caution),
        _ => None,
    }
}

/// 判断第一行开始的块是哪一种。
pub(super) fn classify(lines: &[&str]) -> Kind {
    if lines
        .iter()
        .find(|line| !line.trim().is_empty())
        .is_some_and(|line| leading_columns(line) >= 4)
    {
        return Kind::IndentedCode;
    }
    let line = lines.first().copied().unwrap_or("");
    let body = strip_indent3(line).unwrap_or(line);
    let trimmed = body.trim();
    if let Some((_, count)) = fence_open(body) {
        return Kind::Code {
            lang: body[count..].trim().to_owned(),
        };
    }
    if body.starts_with("$$") {
        return Kind::Math;
    }
    // 按字节切前八个字节：切点落在多字节字符中间时不是折叠块。
    if body
        .get(..8)
        .is_some_and(|head| head.eq_ignore_ascii_case("<details"))
    {
        return Kind::Details;
    }
    let hashes = body.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let after = &body[hashes..];
        if after.is_empty() || after.starts_with([' ', '\t']) {
            return Kind::Heading(hashes as u8);
        }
    }
    if lines.len() == 1 && is_rule(trimmed) {
        return Kind::Rule;
    }
    if trimmed.contains('|')
        && lines
            .get(1)
            .is_some_and(|next| next.contains('|') && is_delimiter(next))
    {
        return Kind::Table;
    }
    if body.starts_with('>') {
        return match alert_of(line) {
            Some(alert) => Kind::Callout(alert),
            None => Kind::Quote,
        };
    }
    if item_info(line).is_some() {
        return Kind::List;
    }
    if lines.len() >= 2
        && lines[..lines.len() - 1]
            .iter()
            .any(|l| !l.trim().is_empty())
        && let Some(level) = lines.last().copied().and_then(setext_level)
    {
        return Kind::SetextHeading(level);
    }
    Kind::Paragraph
}

/// 块当前的目标类型，按原文判定，列表看第一项的记号，不可转换的类型返回 `None`。
pub(super) fn current_of(kind: &Kind, items: &[ListItem]) -> Option<BlockTarget> {
    Some(match kind {
        Kind::Paragraph => BlockTarget::Paragraph,
        Kind::Heading(level) | Kind::SetextHeading(level) => BlockTarget::Heading(*level),
        Kind::Code { lang } => {
            if lang.eq_ignore_ascii_case("math") {
                return None;
            }
            BlockTarget::Code
        }
        Kind::IndentedCode => BlockTarget::Code,
        Kind::Quote => BlockTarget::Quote,
        Kind::Callout(alert) => BlockTarget::Callout(*alert),
        Kind::List => {
            let first = items
                .first()
                .and_then(|item| item.lines.first())
                .and_then(|line| item_info(line));
            match first {
                Some(marker) if marker.ordered => BlockTarget::Ordered,
                Some(marker) if marker.task.is_some() => BlockTarget::Task,
                _ => BlockTarget::Bullet,
            }
        }
        Kind::Math | Kind::Details | Kind::Rule | Kind::Table => return None,
    })
}

/// 去掉 ATX 标题行首的 0–3 个空格、1–6 个 `#`、前导空白，以及 `CommonMark` 可选的尾随 `#` 序列。
fn strip_heading(line: &str) -> String {
    let body = strip_indent3(line).unwrap_or(line);
    let hashes = body.bytes().take_while(|&b| b == b'#').count().min(6);
    let rest = body[hashes..].trim_start_matches([' ', '\t']);
    let rest = rest.trim_end_matches([' ', '\t']);
    let without_hashes = rest.trim_end_matches('#');
    if without_hashes.len() < rest.len()
        && (without_hashes.is_empty() || without_hashes.ends_with([' ', '\t']))
    {
        without_hashes.trim_end_matches([' ', '\t']).to_owned()
    } else {
        rest.to_owned()
    }
}

/// 去掉引用行开头的 0–3 个空格、`>` 与其后的一个可选空格。
fn strip_quote(line: &str) -> String {
    match strip_indent3(line).and_then(|rest| rest.strip_prefix('>')) {
        Some(rest) => rest.strip_prefix(' ').unwrap_or(rest).to_owned(),
        None => line.to_owned(),
    }
}

/// 去掉行首至多 `limit` 个空白字符。
fn strip_spaces(line: &str, limit: usize) -> String {
    let cut = line
        .char_indices()
        .take(limit)
        .take_while(|(_, c)| c.is_whitespace())
        .last()
        .map_or(0, |(at, c)| at + c.len_utf8());
    line[cut..].to_owned()
}

/// 顶层列表中的一项：该项的各行与末尾的空行数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ListItem {
    /// 该项的各行（不含末尾的空行）。
    pub(super) lines: Vec<String>,
    /// 该项末尾的空行数。
    pub(super) blank: usize,
}

/// 顶层列表按项切开：每项记下它的各行，项后的空行记在 `blank` 里。
pub(super) fn split_items(lines: &[String]) -> Vec<ListItem> {
    let Some(base) = lines
        .first()
        .and_then(|line| item_info(line))
        .map(|m| m.indent)
    else {
        return Vec::new();
    };
    let mut items: Vec<ListItem> = Vec::new();
    for line in lines {
        let same = item_info(line).is_some_and(|m| m.indent == base);
        if same || items.is_empty() {
            items.push(ListItem {
                lines: Vec::new(),
                blank: 0,
            });
        }
        items
            .last_mut()
            .expect("刚放入一项")
            .lines
            .push(line.clone());
    }
    for item in &mut items {
        while item.lines.len() > 1 && item.lines[item.lines.len() - 1].trim().is_empty() {
            item.lines.pop();
            item.blank += 1;
        }
    }
    items
}

/// 列表项去掉记号后的内容行。
pub(super) fn item_content_lines(item: &ListItem, marker: &Marker) -> Vec<String> {
    let mut out = vec![marker.content.clone()];
    for line in item.lines.iter().skip(1) {
        out.push(strip_spaces(line, marker.prefix));
    }
    out
}

/// 块去掉标记后的内容行，列表的内容由各项的内容行拼成。
pub(super) fn content_of(kind: &Kind, lines: &[String], items: &[ListItem]) -> Vec<String> {
    match kind {
        Kind::Heading(_) => lines
            .first()
            .map(|l| vec![strip_heading(l)])
            .unwrap_or_default(),
        Kind::SetextHeading(_) => lines[..lines.len().saturating_sub(1)]
            .iter()
            .map(|l| l.trim_matches([' ', '\t']).to_owned())
            .collect(),
        Kind::Quote => lines.iter().map(|l| strip_quote(l)).collect(),
        Kind::Callout(_) => lines.iter().skip(1).map(|l| strip_quote(l)).collect(),
        Kind::Code { .. } => fenced_code_lines(lines),
        Kind::IndentedCode => lines.iter().map(|l| strip_indent_columns(l, 4)).collect(),
        Kind::Math => {
            let trimmed = lines.first().map(|l| l.trim()).unwrap_or("");
            if trimmed.len() > 4 && trimmed.ends_with("$$") {
                vec![trimmed[2..trimmed.len() - 2].trim().to_owned()]
            } else {
                inner_lines(lines)
            }
        }
        Kind::List => items
            .iter()
            .filter_map(|item| {
                let marker = item_info(item.lines.first()?)?;
                Some(item_content_lines(item, &marker))
            })
            .flatten()
            .collect(),
        _ => lines.to_vec(),
    }
}

/// 围栏代码块的内容行：去掉起始围栏与可选闭合围栏，并按起始围栏缩进量剥离每行前导空白。
fn fenced_code_lines(lines: &[String]) -> Vec<String> {
    let Some(first) = lines.first() else {
        return Vec::new();
    };
    let indent = leading_columns(first);
    let body = strip_indent3(first).unwrap_or(first);
    let Some((ch, count)) = fence_open(body) else {
        return inner_lines(lines);
    };
    let end = if lines.len() >= 2
        && lines
            .last()
            .is_some_and(|last| is_closing_fence(last, ch, count))
    {
        lines.len() - 1
    } else {
        lines.len()
    };
    lines[1..end]
        .iter()
        .map(|line| strip_indent_columns(line, indent))
        .collect()
}

/// 公式块的内容行：去掉首尾的围栏。
fn inner_lines(lines: &[String]) -> Vec<String> {
    if lines.len() < 2 {
        return Vec::new();
    }
    lines[1..lines.len() - 1].to_vec()
}

/// 连续的白符合成一个空格。
fn collapse_spaces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        out.push(c);
    }
    out
}

/// 内容行 → 正文段落。
pub(super) fn build_paragraph(lines: &[String]) -> Vec<String> {
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines.to_vec()
    }
}

/// 内容行 → 标题：多行用空格并成一行。
pub(super) fn build_heading(lines: &[String], level: u8) -> Vec<String> {
    let joined = collapse_spaces(&lines.join(" "));
    vec![format!("{} {}", "#".repeat(level as usize), joined.trim())]
}

/// 内容行 → 引用：每行加 `> `，空行写 `>`。
pub(super) fn build_quote(lines: &[String]) -> Vec<String> {
    if lines.is_empty() {
        return vec!["> ".to_owned()];
    }
    lines
        .iter()
        .map(|line| {
            if line.trim().is_empty() {
                ">".to_owned()
            } else {
                format!("> {line}")
            }
        })
        .collect()
}

/// 内容行 → 提示块：首行写 `> [!KIND]`，其余同引用。
pub(super) fn build_callout(lines: &[String], alert: Alert) -> Vec<String> {
    let mut out = vec![format!("> [!{}]", alert_name(alert))];
    out.extend(build_quote(lines));
    out
}

/// 内容行 → 列表：首行加记号，续行缩进 `indent` 格（记号的宽度，不含任务框）。
///
/// 内容为空时也产出首行（记号后面没有文字）。
pub(super) fn build_list(lines: &[String], marker: &str, indent: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len().max(1));
    out.push(format!(
        "{marker}{}",
        lines.first().map_or("", |line| line.as_str())
    ));
    for line in lines.iter().skip(1) {
        out.push(if line.trim().is_empty() {
            String::new()
        } else {
            format!("{}{line}", " ".repeat(indent))
        });
    }
    out
}

/// 内容行 → 代码块：围栏长度取内容里最长的反引号串加一，至少三个。
pub(super) fn build_code(lines: &[String], lang: &str) -> Vec<String> {
    let mut run = 0usize;
    for line in lines {
        let mut current = 0usize;
        for c in line.chars() {
            if c == '\x60' {
                current += 1;
                run = run.max(current);
            } else {
                current = 0;
            }
        }
    }
    let fence = "\x60".repeat(run.saturating_add(1).max(3));
    let mut out = vec![format!("{fence}{lang}")];
    if lines.is_empty() {
        out.push(String::new());
    } else {
        out.extend(lines.iter().cloned());
    }
    out.push(fence);
    out
}

/// 顶层块转换成目标类型的原文行，不能转换时返回 `None`。
///
/// 列表转成另一种列表时逐项换记号（各项之间的空行不再保留），其余按内容行重新拼出。
pub(super) fn convert_block(
    kind: &Kind,
    lines: &[String],
    items: &[ListItem],
    target: BlockTarget,
) -> Option<Vec<String>> {
    if matches!(kind, Kind::List)
        && matches!(
            target,
            BlockTarget::Bullet | BlockTarget::Ordered | BlockTarget::Task
        )
    {
        return Some(convert_list(items, target));
    }
    let content = content_of(kind, lines, items);
    Some(build_target(&content, target))
}

/// 内容行按目标类型拼出原文行。
pub(super) fn build_target(content: &[String], target: BlockTarget) -> Vec<String> {
    match target {
        BlockTarget::Paragraph => build_paragraph(content),
        BlockTarget::Heading(level) => build_heading(content, level),
        BlockTarget::Bullet => build_list(content, "- ", 2),
        BlockTarget::Ordered => build_list(content, "1. ", 3),
        BlockTarget::Task => build_list(content, "- [ ] ", 2),
        BlockTarget::Quote => build_quote(content),
        BlockTarget::Callout(alert) => build_callout(content, alert),
        BlockTarget::Code => build_code(content, ""),
    }
}

/// 列表逐项换成目标列表的记号，有序列表按位置重新编号。
fn convert_list(items: &[ListItem], target: BlockTarget) -> Vec<String> {
    let mut out = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let marker = match target {
            BlockTarget::Bullet => "- ".to_owned(),
            BlockTarget::Task => "- [ ] ".to_owned(),
            BlockTarget::Ordered => format!("{}. ", index + 1),
            _ => return Vec::new(),
        };
        let indent = if target == BlockTarget::Task {
            2
        } else {
            marker.len()
        };
        let Some(info) = item.lines.first().and_then(|line| item_info(line)) else {
            continue;
        };
        let content = item_content_lines(item, &info);
        out.extend(build_list(&content, &marker, indent));
    }
    out
}

/// 无序列表项在普通项与任务项之间原位切换：只改首行记号，保留续行与缩进。
pub(super) fn toggle_item_task(item: &ListItem, marker: &Marker, task: bool) -> Vec<String> {
    let head = format!("{}{} ", " ".repeat(marker.indent), marker.marker);
    let first = if task {
        format!("{head}[ ] {}", marker.content)
    } else {
        format!("{head}{}", marker.content)
    };
    let mut out = vec![first];
    out.extend(item.lines.iter().skip(1).cloned());
    out
}

/// 列表项当前的目标类型。
pub(super) fn item_current(marker: &Marker) -> BlockTarget {
    if marker.ordered {
        BlockTarget::Ordered
    } else if marker.task.is_some() {
        BlockTarget::Task
    } else {
        BlockTarget::Bullet
    }
}

/// 无序列表项在 `Bullet` 与 `Task` 之间切换时，无需拆开列表，原位修改该项记号即可。
pub(super) fn is_in_place_task_toggle(marker: &Marker, target: BlockTarget) -> bool {
    !marker.ordered && matches!(target, BlockTarget::Bullet | BlockTarget::Task)
}
