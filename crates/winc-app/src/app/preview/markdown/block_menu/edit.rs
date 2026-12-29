//! 块操作的原文改动：删除、粘贴、转换。
//!
//! 改动的形状都是一处：删除删掉一段原文，转换用新的原文替换单元的正文，粘贴在单元之后插入
//! 新的原文。

use std::ops::Range;

use winc_preview::markdown::{ListItems, OrderedList, split_list_items};

use super::BlockTarget;
use super::convert::{self, Kind, ListItem, Marker};
use crate::app::preview::markdown::drag::rewrite::{body_end, line_start};

/// 一处改动：把旧原文中的字节范围换成新文字。
pub(super) struct Edit {
    /// 旧原文中被替换的字节范围。
    pub(super) range: Range<usize>,
    /// 替换后的文字。
    pub(super) text: String,
    /// 改动后光标应落到的字节偏移（相对改动后的原文）。
    pub(super) caret: usize,
}

/// `at` 处的行尾长度（字节）：`\r\n` 为 2，`\n` 为 1，没有为 0。
fn eol_len<S: super::Source + ?Sized>(source: &S, at: usize) -> usize {
    let mut bytes = source.bytes_from(at);
    match bytes.next() {
        Some(b'\n') => 1,
        Some(b'\r') => 1 + usize::from(bytes.next() == Some(b'\n')),
        _ => 0,
    }
}

/// `at` 处的空行（只有空白）连同行尾的字节数，该行不是空行时为 0。
fn blank_line_len<S: super::Source + ?Sized>(source: &S, at: usize) -> usize {
    let len = source.len_bytes();
    if at >= len {
        return 0;
    }
    let mut blank = true;
    let mut end = len;
    for (n, byte) in source.bytes_from(at).enumerate() {
        match byte {
            b'\n' => {
                end = at + n + 1;
                break;
            }
            b' ' | b'\t' | b'\r' => {}
            _ => {
                blank = false;
                break;
            }
        }
    }
    if blank { end - at } else { 0 }
}

/// `at` 之前紧邻的空行的行首字节偏移，没有空行时为 `at`。
fn blank_line_before<S: super::Source + ?Sized>(source: &S, at: usize) -> usize {
    if at == 0 || source.bytes_before(at).next() != Some(b'\n') {
        return at;
    }
    // 上一行的末尾（去掉行尾的 `\r`）。
    let mut end = at - 1;
    if end > 0 && source.bytes_before(at).nth(1) == Some(b'\r') {
        end -= 1;
    }
    // 上一行的行首：往前找换行。
    let mut start = 0;
    for (n, byte) in source.bytes_before(end).enumerate() {
        if byte == b'\n' {
            start = end - n;
            break;
        }
    }
    if source
        .get(start..end)
        .is_some_and(|line| line.trim().is_empty())
    {
        start
    } else {
        at
    }
}

/// 顶层块正文的末尾（不含行尾）的字节偏移。
fn body_end_at<S: super::Source + ?Sized>(source: &S, range: &Range<usize>) -> Option<usize> {
    let text = source.get(range.clone())?;
    Some(range.start + body_end(&text))
}

/// 顶层块正文的行尾之后（下一行的行首）的字节偏移。
fn line_end_at<S: super::Source + ?Sized>(source: &S, range: &Range<usize>) -> Option<usize> {
    let body = body_end_at(source, range)?;
    Some(body + eol_len(source, body))
}

/// 顶层块的各行（不含末尾的空行）。
fn block_lines<S: super::Source + ?Sized>(source: &S, range: &Range<usize>) -> Option<Vec<String>> {
    let text = source.get(range.clone())?;
    let end = body_end(&text);
    // CRLF 文档里每行末尾有 `\r`：切行时去掉，行尾由写入时按文档的行尾统一加上。
    let mut lines: Vec<String> = text[..end]
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_owned())
        .collect();
    // 末尾是空行时（块的正文以空行结束）去掉。
    while lines.last().is_some_and(|line| line.trim().is_empty()) {
        lines.pop();
    }
    Some(lines)
}

/// 列表项的各行（不含末尾的空行）与它的记号。
fn item_lines<S: super::Source + ?Sized>(
    source: &S,
    range: &Range<usize>,
) -> Option<(Vec<String>, Marker)> {
    let lines = block_lines(source, range)?;
    let marker = convert::item_info(lines.first()?)?;
    Some((lines, marker))
}

/// 列表项的正文按新的位置重新编号，不是有序列表时原样返回。
fn renumber_chunk(chunk: &str, ordered: &Option<OrderedList>, index: usize) -> Option<String> {
    let Some(ordered) = ordered else {
        return Some(chunk.to_owned());
    };
    let body = body_end(chunk);
    let mut out = ordered.renumber(&chunk[..body], index)?;
    out.push_str(&chunk[body..]);
    Some(out)
}

/// 顶层块在原文中的字节范围：首行行首的缩进算在块内（如缩进代码块、带前导空格的标题与引用）。
fn block_range<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
) -> Option<Range<usize>> {
    let range = ranges.get(block)?.clone();
    if range.is_empty() {
        return None;
    }
    Some(line_start(source, range.start)..range.end)
}

/// 删除一个顶层块的改动。
///
/// 删掉块的正文各行和紧跟其后的一个空行，块是最后一个时改为删掉紧邻其前的一个空行，文首的
/// 空行不动。
pub(super) fn delete_block<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
) -> Option<Edit> {
    let range = block_range(source, ranges, block)?;
    let last = !ranges
        .iter()
        .enumerate()
        .any(|(i, other)| i != block && !other.is_empty() && other.start > range.start);
    // 前面还有块时，删掉的是块之间的空行，文首的空行不动。
    let first = !ranges
        .iter()
        .enumerate()
        .any(|(i, other)| i != block && !other.is_empty() && other.start < range.start);
    let (start, end) = if last {
        let start = if first {
            range.start
        } else {
            blank_line_before(source, range.start)
        };
        (start, range.end)
    } else {
        let line_end = line_end_at(source, &range)?;
        (range.start, line_end + blank_line_len(source, line_end))
    };
    Some(Edit {
        range: start..end,
        text: String::new(),
        caret: start,
    })
}

/// 删除一个列表项的改动。
///
/// 删掉该项的各行和它之后、下一项之前的空行，该项是最后一项时删掉它前面的空行。有序列表按
/// 新的位置重新编号。
pub(super) fn delete_item<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
    list: &ListItems,
    item: usize,
) -> Option<Edit> {
    let range = ranges.get(block)?.clone();
    let rel = list.ranges.get(item)?.clone();
    let count = list.ranges.len();
    if count == 0 || item >= count {
        return None;
    }
    let start = range.start + rel.start;
    // 最后一项把它前面的空行一起删掉，空行属于列表内的分隔，不动列表之前的分隔。
    let del_start = if item + 1 == count {
        blank_line_before(source, start)
    } else {
        start
    };
    // 列表之后的空行不属于最后一项，留在原处。
    let del_end = if item + 1 == count {
        line_end_at(source, &(start..range.end))?
    } else {
        range.end
    };
    // 删除位置之前的各项不动，之后的各项按新的位置重新编号。
    let mut kept = String::new();
    for (other_index, other) in list.ranges.iter().enumerate() {
        if other_index <= item {
            continue;
        }
        let chunk = source.get(range.start + other.start..range.start + other.end)?;
        kept.push_str(&renumber_chunk(&chunk, &list.ordered, other_index - 1)?);
    }
    Some(Edit {
        range: del_start..del_end,
        text: kept,
        caret: del_start,
    })
}

/// 剪贴板文字 → 若干块：行尾统一成换行，去掉首尾的空行，在空行处分块。
///
/// 空行之后的一行不是新顶层块的开头时（围栏代码块中的空行、松散列表的项间空行），空行属于
/// 前一块，原样保留在块内，不拆开也不合并。
pub(super) fn paste_blocks(text: &str) -> Vec<Vec<String>> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let parsed = winc_preview::markdown::parse(&text);
    let starts: Vec<usize> = (parsed.ranges.iter())
        .filter(|range| !range.is_empty())
        .map(|range| range.start)
        .collect();
    let mut blocks: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut blank = 0;
    let mut offset = 0;
    for line in text.split('\n') {
        let start = offset;
        offset += line.len() + 1;
        if line.trim().is_empty() {
            if !current.is_empty() {
                blank += 1;
            }
            continue;
        }
        if blank > 0 {
            let begins = starts
                .iter()
                .any(|&at| (start..=start + line.len()).contains(&at));
            if begins {
                blocks.push(std::mem::take(&mut current));
            } else {
                current.extend(std::iter::repeat_n(String::new(), blank));
            }
            blank = 0;
        }
        current.push(line.to_owned());
    }
    if !current.is_empty() {
        blocks.push(current);
    }
    blocks
}

/// 粘贴 `blocks` 后应当多出的顶层块数：按粘贴的原文重新解析，一块中没有空行隔开的几个顶层块
/// （如段落后紧跟的标题）各算一块。
pub(super) fn pasted_block_count(blocks: &[Vec<String>]) -> usize {
    let text = pasted_text(blocks, "\n");
    let parsed = winc_preview::markdown::parse(&text);
    parsed
        .ranges
        .iter()
        .filter(|range| !range.is_empty())
        .count()
}

/// 粘贴到列表项之后的一个新项。
pub(super) struct PastedItem {
    /// 内容行：已去掉原有的列表记号与续行的缩进。
    pub(super) lines: Vec<String>,
    /// 原项的任务框：`Some(true)` 已勾选，`Some(false)` 未勾选，不是任务项时为 `None`。
    pub(super) task: Option<bool>,
}

/// 剪贴板文字 → 若干新列表项：每块一项，列表块按项拆开。
///
/// 各项去掉原有的列表记号和续行的缩进，粘贴后与目标项同级，不会成为目标项里的嵌套列表。
pub(super) fn paste_items(text: &str) -> Vec<PastedItem> {
    let mut items = Vec::new();
    for lines in paste_blocks(text) {
        if lines
            .first()
            .and_then(|line| convert::item_info(line))
            .is_none()
        {
            items.push(PastedItem { lines, task: None });
            continue;
        }
        let joined = lines.join("\n");
        let whole = || std::iter::once(0..joined.len()).collect();
        let ranges: Vec<Range<usize>> = split_list_items(&joined).map_or_else(whole, |l| l.ranges);
        for range in ranges {
            let chunk = &joined[range];
            let lines: Vec<String> = chunk[..body_end(chunk)]
                .split('\n')
                .map(str::to_owned)
                .collect();
            let Some(marker) = lines.first().and_then(|line| convert::item_info(line)) else {
                continue;
            };
            let item = ListItem { lines, blank: 0 };
            items.push(PastedItem {
                lines: convert::item_content_lines(&item, &marker),
                task: marker.task,
            });
        }
    }
    items
}

/// 粘贴的原文：各块之间空一行，每块以行尾结束。
fn pasted_text(blocks: &[Vec<String>], eol: &str) -> String {
    let mut out = String::new();
    for (index, block) in blocks.iter().enumerate() {
        if index > 0 {
            out.push_str(eol);
        }
        out.push_str(&block.join(eol));
        out.push_str(eol);
    }
    out
}

/// 粘贴到顶层块之后的改动。
///
/// 新的块插在该块之后，块之间各留一个空行，文末不留多余的尾随空行。
pub(super) fn paste_block<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
    blocks: &[Vec<String>],
    eol: &str,
) -> Option<Edit> {
    let range = block_range(source, ranges, block)?;
    if blocks.is_empty() {
        return None;
    }
    let body = body_end_at(source, &range)?;
    let line_end = body + eol_len(source, body);
    // 块的最后一行没有行尾时（文末）先补上行尾，再空一行。
    let separator = if eol_len(source, body) == 0 {
        format!("{eol}{eol}")
    } else {
        eol.to_owned()
    };
    let pasted = pasted_text(blocks, eol);
    let text = format!("{separator}{pasted}");
    // 光标落在粘贴内容最后一行的行尾（不含行尾换行）。
    let caret = line_end + separator.len() + pasted.len() - eol.len();
    Some(Edit {
        range: line_end..line_end,
        text,
        caret,
    })
}

/// 粘贴到列表项之后的改动。
///
/// 每个新项（见 [`paste_items`]）首行加上与原项同级的记号，有序列表按位置编号，任务框沿用
/// 粘贴的项，目标是任务列表时补上 `[ ] `，续行按记号宽度缩进。之后有序列表按新的位置重新编号。
pub(super) fn paste_item<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
    list: &ListItems,
    item: usize,
    items: &[PastedItem],
    eol: &str,
) -> Option<Edit> {
    let range = ranges.get(block)?.clone();
    let rel = list.ranges.get(item)?.clone();
    if items.is_empty() {
        return None;
    }
    let chunk = source.get(range.start + rel.start..range.start + rel.end)?;
    let marker = convert::item_info(chunk.split('\n').next()?)?;
    let mut added = String::new();
    let mut index = item + 1;
    for pasted in items {
        let lines = &pasted.lines;
        let Some(first) = lines.first() else {
            continue;
        };
        // 新项与原项同级：同样的缩进与记号，任务列表里的新项同样是任务项。
        let task = match pasted.task.or(marker.task.map(|_| false)) {
            Some(true) => "[x] ",
            Some(false) => "[ ] ",
            None => "",
        };
        let head = format!("{}{} {task}", " ".repeat(marker.indent), marker.marker);
        let mut text = format!("{head}{first}");
        text.push_str(eol);
        for line in lines.iter().skip(1) {
            if line.trim().is_empty() {
                text.push_str(eol);
            } else {
                text.push_str(&" ".repeat(head.len() - task.len()));
                text.push_str(line);
                text.push_str(eol);
            }
        }
        // 有序列表按新的位置编号。
        let text = match &list.ordered {
            Some(ordered) => ordered.renumber(&text, index)?,
            None => text,
        };
        added.push_str(&text);
        index += 1;
    }
    if added.is_empty() {
        return None;
    }
    // 插在当前项之后，其后的各项按新的位置重新编号。当前项是最后一项时插在列表之后的空行
    // 之前，文末没有行尾时先补上。
    let (at, end, lead) = if item + 1 == list.ranges.len() {
        let body = body_end_at(source, &(range.start + rel.start..range.start + rel.end))?;
        let at = body + eol_len(source, body);
        (at, at, if at == body { eol } else { "" })
    } else {
        (range.start + rel.end, range.end, "")
    };
    let mut text = format!("{lead}{added}");
    let mut index = item + 1 + items.len();
    for (other_index, other) in list.ranges.iter().enumerate() {
        if other_index <= item {
            continue;
        }
        let chunk = source.get(range.start + other.start..range.start + other.end)?;
        text.push_str(&renumber_chunk(&chunk, &list.ordered, index)?);
        index += 1;
    }
    // 光标落在粘贴内容最后一行的行尾（不含行尾换行）。
    let caret = at + lead.len() + added.len() - eol.len();
    Some(Edit {
        range: at..end,
        text,
        caret,
    })
}

/// 顶层块的种类与内容：按原文判定，列表另给出各项。
pub(super) fn block_source<S: super::Source + ?Sized>(
    source: &S,
    range: &Range<usize>,
) -> Option<(Kind, Vec<String>, Vec<ListItem>)> {
    let lines = block_lines(source, range)?;
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let kind = convert::classify(&borrowed);
    let items = if matches!(kind, Kind::List) {
        convert::split_items(&lines)
    } else {
        Vec::new()
    };
    Some((kind, lines, items))
}

/// 转换后光标在新块正文内的字节偏移（相对新块起点）。
///
/// 光标落在新块正文内容的末尾：段落/标题/列表/引用/提示块落在最后一行正文末尾，代码块落在
/// 闭合围栏之前最后一行代码末尾，绝不落在 `# `、`- `、`> `、`> [!NOTE]` 或起始围栏上。
fn converted_caret_offset(new_lines: &[String], target: BlockTarget, eol: &str) -> usize {
    if target == BlockTarget::Code && new_lines.len() >= 2 {
        return new_lines[..new_lines.len() - 1].join(eol).len();
    }
    new_lines.join(eol).len()
}

/// 转换顶层块的改动：按目标类型改写单元的原文行，周围的空行不动。
pub(super) fn convert_block_edit<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
    target: BlockTarget,
    eol: &str,
) -> Option<Edit> {
    let range = block_range(source, ranges, block)?;
    let (kind, lines, items) = block_source(source, &range)?;
    let current = convert::current_of(&kind, &items)?;
    if current == target {
        return None;
    }
    let new_lines = convert::convert_block(&kind, &lines, &items, target)?;
    let body = body_end_at(source, &range)?;
    let terminator = if eol_len(source, body) == 0 { "" } else { eol };
    let caret = range.start + converted_caret_offset(&new_lines, target, eol);
    Some(Edit {
        range: range.start..line_end_at(source, &range)?,
        text: format!("{}{terminator}", new_lines.join(eol)),
        caret,
    })
}

/// 转换列表项的改动。
///
/// 无序列表项在普通项与任务项之间切换时原位改写首行记号，其余转换在当前项原位替换为目标块，
/// 与前后剩余的列表项之间以空行隔开，并将剩余有序列表重新编号。
pub(super) fn convert_item_edit<S: super::Source + ?Sized>(
    source: &S,
    ranges: &[Range<usize>],
    block: usize,
    list: &ListItems,
    item: usize,
    target: BlockTarget,
    eol: &str,
) -> Option<Edit> {
    let range = ranges.get(block)?.clone();
    let rel = list.ranges.get(item)?.clone();
    let chunk_range = range.start + rel.start..range.start + rel.end;
    let (lines, marker) = item_lines(source, &chunk_range)?;
    let current = convert::item_current(&marker);
    if current == target {
        return None;
    }
    let list_item = ListItem {
        lines: lines.clone(),
        blank: 0,
    };
    if convert::is_in_place_task_toggle(&marker, target) {
        let new_lines = convert::toggle_item_task(&list_item, &marker, target == BlockTarget::Task);
        // 只改首行：首行到行尾之间的字节被换掉，光标落在该项首行正文末尾。
        let first = lines.first()?;
        let new_first = new_lines.first()?;
        return Some(Edit {
            range: chunk_range.start..chunk_range.start + first.len(),
            text: new_first.clone(),
            caret: chunk_range.start + new_first.len(),
        });
    }
    let content = convert::item_content_lines(&list_item, &marker);
    let new_lines = convert::build_target(&content, target);
    let middle = new_lines.join(eol);
    let blank_sep = format!("{eol}{eol}");

    // 保留该项之前的列表项（原有编号不变）。
    let mut before = String::new();
    for other in list.ranges.iter().take(item) {
        let chunk = source.get(range.start + other.start..range.start + other.end)?;
        before.push_str(&chunk);
    }
    let before_body = &before[..body_end(&before)];

    // 保留该项之后的列表项（有序列表从起始编号重新编号）。
    let mut after = String::new();
    for (new_idx, other) in list.ranges.iter().skip(item + 1).enumerate() {
        let chunk = source.get(range.start + other.start..range.start + other.end)?;
        after.push_str(&renumber_chunk(&chunk, &list.ordered, new_idx)?);
    }
    let after_body = &after[..body_end(&after)];

    let mut out = String::new();
    if !before_body.is_empty() {
        out.push_str(before_body);
        out.push_str(&blank_sep);
    }
    let middle_start = range.start + out.len();
    out.push_str(&middle);
    if !after_body.is_empty() {
        out.push_str(&blank_sep);
        out.push_str(after_body);
    }
    let body = body_end_at(source, &range)?;
    if eol_len(source, body) > 0 {
        out.push_str(eol);
    }
    let caret = middle_start + converted_caret_offset(&new_lines, target, eol);
    Some(Edit {
        range: range.start..line_end_at(source, &range)?,
        text: out,
        caret,
    })
}
