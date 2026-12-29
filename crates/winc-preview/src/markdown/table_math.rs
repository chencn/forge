//! 表格单元格里的行内公式：公式中的 `|` 不分隔单元格。
//!
//! GFM 先按 `|` 把一行分成单元格，再解析其中的行内内容，`$2^{|W|}$` 会在 `|W|` 处被切开。
//! 解析前把这类公式里的 `|` 换成等长的字符，原文位置不变；公式的内容再从原文取回。

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use super::{cells, delims, options};

/// 一行中含 `|` 的单行公式的范围（含两端的 `$`），按行内的规则（`$` 的配对、代码中的 `$`）
/// 认出；没有时不分配内存。
///
/// 依 Pandoc / GFM 数学公式规则，闭合 `$` 后紧跟 ASCII 数字（如 `+$221`、`-$50`）视为货币
/// 符号而非公式收尾。
pub(super) fn formulas(line: &str) -> Vec<Range<usize>> {
    let Some((_, after_open)) = line.split_once('$') else {
        return Vec::new();
    };
    if !after_open
        .rsplit_once('$')
        .is_some_and(|(inner, _)| inner.contains('|'))
    {
        return Vec::new();
    }
    Parser::new_ext(line, options() - Options::ENABLE_TABLES)
        .into_offset_iter()
        .filter_map(|(event, range)| {
            (matches!(event, Event::InlineMath(_))
                && line[range.clone()].contains('|')
                && !delims::followed_by_digit(line, range.end))
            .then_some(range)
        })
        .collect()
}

/// 把 `text` 中表格里的公式所含的 `|` 换成 `:`，返回换过的文本和这些公式的范围（升序）；没有
/// 时为 `(None, [])`。
///
/// 先逐行找出候选的公式，换过以后由完整的解析确认公式确实在表格里，且不是由不同单元格里的
/// 两个 `$` 跨列配对而成（见 [`cells::formulas_cross_cells`]）：围栏代码块中的示例、普通段落
/// 里的公式以及跨列误配保持原样。
pub(super) fn mask(text: &str) -> (Option<String>, Vec<Range<usize>>) {
    if !text.contains('$') || !text.contains('|') {
        return (None, Vec::new());
    }
    let mut masked = None;
    let mut candidates = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        for span in formulas(line) {
            let range = start + span.start..start + span.end;
            let out = masked.get_or_insert_with(|| text.to_owned());
            for (i, _) in text[range.clone()].match_indices('|') {
                let at = range.start + i;
                out.replace_range(at..at + 1, ":");
            }
            candidates.push(range);
        }
        start += line.len();
    }
    let Some(mut masked) = masked else {
        return (None, Vec::new());
    };
    let found = |list: &[Range<usize>], range: &Range<usize>| {
        list.binary_search_by_key(&range.start, |r| r.start)
            .is_ok_and(|i| list[i] == *range)
    };
    let mut table_cols = 0;
    let mut row_range: Option<Range<usize>> = None;
    let mut row_matches = Vec::new();
    let mut confirmed = Vec::new();
    for (event, range) in super::syntax::parse(&masked) {
        match event {
            Event::Start(Tag::Table(aligns)) => table_cols = aligns.len(),
            Event::End(TagEnd::Table) => {
                table_cols = 0;
                row_range = None;
                row_matches.clear();
            }
            Event::Start(Tag::TableHead | Tag::TableRow) if table_cols > 0 => {
                row_range = Some(range);
                row_matches.clear();
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                if let Some(row) = row_range.take()
                    && !row_matches.is_empty()
                {
                    let count = |text: &str| {
                        cells::raw_count(text[row.clone()].split('\n').next().unwrap_or(""))
                    };
                    if !cells::formulas_cross_cells(count(&masked), count(text), table_cols) {
                        confirmed.append(&mut row_matches);
                    }
                }
                row_matches.clear();
            }
            Event::InlineMath(_) if row_range.is_some() && found(&candidates, &range) => {
                row_matches.push(range);
            }
            _ => {}
        }
    }
    if confirmed.is_empty() {
        return (None, confirmed);
    }
    for range in candidates {
        if !found(&confirmed, &range) {
            masked.replace_range(range.clone(), &text[range]);
        }
    }
    (Some(masked), confirmed)
}

/// 表格里的公式 `$…$`（`source` 是原文中含两端 `$` 的一段）的内容。与 GFM 相同，`\|` 是表格
/// 中转义的 `|`，写作 `|`。
pub(super) fn content(source: &str) -> String {
    source[1..source.len() - 1].replace("\\|", "|")
}
