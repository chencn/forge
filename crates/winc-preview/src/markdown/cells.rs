//! 表格原文中的单元格：可编辑的预览中光标所在的单元格显示原文，Tab、⇧Tab、回车在单元格之间
//! 移动，在最后一行继续向下时新增一行，连续录入无需切换到工具栏。
//!
//! 另外还处理插入、删除行和列，修改列的对齐方式（[`change`]）。切分只用当前原文（GFM 的
//! 规则：`|` 分格，`\|` 不分；两头的 `|` 可有可无），不依赖解析结果，输入快于后台解析时也正确。

use std::ops::Range;

/// 一行里的一个单元格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    /// 两个 `|` 之间的范围（字节偏移，相对这一行）。
    pub segment: Range<usize>,
    /// 内容（去掉两边的空白）的范围（字节偏移，相对这一行）。
    ///
    /// 空单元格是内容应当出现的位置（左侧空白之后）的空范围。
    pub content: Range<usize>,
}

/// 切分表格的一行 `line`（不含换行符），返回这一行的各个单元格。
pub fn cells(line: &str) -> Vec<Cell> {
    let formulas = super::table_math::formulas(line);
    cells_with(line, &formulas)
}

/// 按 GFM 原生规则（不跳过公式中的 `|`）计算一行 `line` 中的单元格数。
pub fn raw_count(line: &str) -> usize {
    segments_with(line, &[]).count()
}

/// 公式是否跨列吞掉了列分隔符：一行跳过公式中的 `|` 时有 `masked` 格，少于表头的 `table_cols`
/// 列，而按原生规则切分的 `raw` 格恰好等于表头列数。
///
/// 两种切分都与表头列数不符的行是单元格少于表头的短行，其中的公式保持有效。
pub(super) fn formulas_cross_cells(masked: usize, raw: usize, table_cols: usize) -> bool {
    masked < table_cols && raw == table_cols
}

/// 切分表头为 `table_cols` 列的表格的一行 `line`，公式跨列吞掉列分隔符时退回原生 GFM 切分。
pub fn cells_for_cols(line: &str, table_cols: usize) -> Vec<Cell> {
    let masked = cells(line);
    if formulas_cross_cells(masked.len(), raw_count(line), table_cols) {
        return cells_with(line, &[]);
    }
    masked
}

/// 用指定的公式范围切分 `line` 中的各个单元格。
fn cells_with(line: &str, formulas: &[Range<usize>]) -> Vec<Cell> {
    segments_with(line, formulas)
        .map(|segment| {
            let (start, end) = (segment.start, segment.end);
            let inner = &line[start..end];
            let left = inner.len() - inner.trim_start().len();
            let content = if inner.trim().is_empty() {
                let at = (start + 1).min(end);
                at..at
            } else {
                start + left..start + inner.trim_end().len()
            };
            Cell { segment, content }
        })
        .collect()
}

/// 是否为表头下面那一行（`|---|:--:|`）。
pub fn is_delimiter(line: &str) -> bool {
    let mut segments = segments_with(line, &[]).peekable();
    segments.peek().is_some()
        && segments.all(|segment| {
            let t = line[segment].trim();
            let t = t.strip_prefix(':').unwrap_or(t);
            let t = t.strip_suffix(':').unwrap_or(t);
            !t.is_empty() && t.bytes().all(|b| b == b'-')
        })
}

/// 剥离行首至多 `limit` 层引用前缀（`>` 及其前导至多 3 个空格、后随至多 1 个空格），
/// 返回 `(跳过的字节数, 剥离的引用层数)`。
pub fn strip_quote_prefix(line: &str, limit: usize) -> (usize, usize) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut depth = 0;
    while depth < limit {
        let mut spaces = 0;
        while spaces < 3 && bytes.get(i + spaces) == Some(&b' ') {
            spaces += 1;
        }
        if bytes.get(i + spaces) != Some(&b'>') {
            break;
        }
        i += spaces + 1;
        if bytes.get(i) == Some(&b' ') {
            i += 1;
        }
        depth += 1;
    }
    (i, depth)
}

/// 返回行首全部引用前缀的字节长度。
fn quote_prefix(line: &str) -> usize {
    strip_quote_prefix(line, usize::MAX).0
}

/// 返回行首的引用前缀和其后的缩进，新行以此开头时留在同一引用或列表项中。
fn row_prefix(line: &str) -> &str {
    let rest = line[quote_prefix(line)..].trim_start();
    &line[..line.len() - rest.len()]
}

/// 剥离行首引用前缀后该行是否为空白行。
pub fn is_blank(line: &str) -> bool {
    line[quote_prefix(line)..].trim().is_empty()
}

/// 依次返回 `line` 中各单元格两个 `|` 之间的范围（字节偏移）。
///
/// 开头没有 `|` 时第一格从左侧空白之后起，末尾没有 `|` 时最后一格到右侧空白之前止。`formulas`
/// 中的 `|` 不分隔单元格（见 [`super::table_math`]）。
fn segments_with<'a>(
    line: &'a str,
    formulas: &'a [Range<usize>],
) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut math = formulas.iter().peekable();
    let bytes = line.as_bytes();
    let prefix = quote_prefix(line);
    let lead = prefix + (line[prefix..].len() - line[prefix..].trim_start().len());
    let trail = line.trim_end().len();
    // `piped`：当前一格的起点紧跟在 `|` 之后。
    let mut piped = bytes.get(lead) == Some(&b'|');
    let mut start = Some(lead + usize::from(piped));
    let (mut at, mut escaped) = (lead + usize::from(piped), false);
    std::iter::from_fn(move || {
        let from = start?;
        while let Some(&b) = bytes.get(at) {
            at += 1;
            while math.next_if(|r| r.end < at).is_some() {}
            if b == b'|' && !escaped && !math.peek().is_some_and(|r| r.contains(&(at - 1))) {
                (start, piped) = (Some(at), true);
                return Some(from..at - 1);
            }
            escaped = b == b'\\' && !escaped;
        }
        start = None;
        (!piped || from != trail || from == lead + 1).then(|| from..trail.max(from))
    })
}

/// 光标在单元格之间移动的一步。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Tab 键：移到下一格，行末时移到下一行的第一格。
    Next,
    /// ⇧Tab 键：移到上一格。
    Previous,
    /// 回车键：移到下一行的同一列。
    Down,
}

/// 走一步的结果：要插入的行和要走到的单元格。
///
/// 先在 `insert` 处插入一行（在最后一行继续向下时），再选中 `select`（插入之后的偏移，空
/// 单元格是一个位置）。偏移都相对表格原文 `text` 的起点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// 要插入的新行：插入位置和文字（以换行符开头）。
    pub insert: Option<(usize, String)>,
    /// 插入之后要选中的单元格内容。
    pub select: Range<usize>,
}

/// 返回光标在表格原文 `text` 的 `caret` 处（字节偏移）按 `step` 走到的单元格。
///
/// 光标在表头下面那一行或不在任何一格中时返回 `None`。
pub fn step(text: &str, caret: usize, step: Step) -> Option<Target> {
    // 各行：起点、单元格、原文切片；跳过表头下面那一行和末尾的空行。
    let mut rows: Vec<(usize, Vec<Cell>, &str)> = Vec::new();
    let delimiter = text.split('\n').nth(1).filter(|line| is_delimiter(line))?;
    let table_cols = raw_count(delimiter);
    let mut here = None;
    let mut start = 0;
    for (i, line) in text.split('\n').enumerate() {
        let end = start + line.len();
        let on_line = (start..=end).contains(&caret);
        if i == 1 {
            if on_line {
                return None;
            }
        } else if !is_blank(line) {
            let cells = cells_for_cols(line, table_cols);
            if on_line {
                let col = cells
                    .iter()
                    .position(|c| caret - start <= c.segment.end)
                    .unwrap_or(cells.len().saturating_sub(1));
                here = Some((rows.len(), col));
            }
            rows.push((start, cells, line));
        }
        start = end + 1;
    }
    let (row, col) = here?;
    let at = |r: usize, c: usize| {
        let (offset, cells, _) = &rows[r];
        let cell = &cells[c.min(cells.len() - 1)];
        offset + cell.content.start..offset + cell.content.end
    };
    let row_cols = rows[row].1.len();
    let cols = table_cols.max(rows.first().map_or(row_cols, |r| r.1.len()));
    let next_row = rows.get(row + 1).map(|_| row + 1);
    let target = match step {
        Step::Next if col + 1 < row_cols => at(row, col + 1),
        Step::Next if col + 1 < cols => return Some(pad_row(&rows[row], cols, col + 1)),
        Step::Next => match next_row {
            Some(r) => at(r, 0),
            None => return Some(append(&rows[row], cols, delimiter, 0)),
        },
        Step::Previous if col > 0 => at(row, col - 1),
        Step::Previous if row > 0 => at(row - 1, rows[row - 1].1.len() - 1),
        Step::Previous => at(row, 0),
        Step::Down => match next_row {
            Some(r) if col < rows[r].1.len() => at(r, col),
            Some(r) if col < cols => return Some(pad_row(&rows[r], cols, col)),
            Some(r) => at(r, col),
            None => return Some(append(&rows[row], cols, delimiter, col)),
        },
    };
    Some(Target {
        insert: None,
        select: target,
    })
}

/// 为缺列短行补齐到 `cols` 列，并返回光标移到第 `target_col` 列的 `Target`。
fn pad_row(
    (offset, cells, line): &(usize, Vec<Cell>, &str),
    cols: usize,
    target_col: usize,
) -> Target {
    let missing = cols.saturating_sub(cells.len()).max(1);
    let last_end = cells.last().map_or(quote_prefix(line), |c| c.segment.end);
    let has_pipe = line[last_end..].starts_with('|');
    let insert_at = offset + last_end + usize::from(has_pipe);
    let pad = if has_pipe {
        "  |".repeat(missing)
    } else {
        format!("|{}", "  |".repeat(missing))
    };
    let added_index = target_col.saturating_sub(cells.len());
    let lead = if has_pipe { 1 } else { 2 };
    let caret = insert_at + lead + 3 * added_index;
    Target {
        insert: Some((insert_at, pad)),
        select: caret..caret,
    }
}

/// 在最后一行 `last` 之后添加一行 `cols` 列的空行，并返回光标移到第 `col` 格的 `Target`。
fn append(
    (offset, cells, line): &(usize, Vec<Cell>, &str),
    cols: usize,
    delimiter: &str,
    col: usize,
) -> Target {
    let cols = cols.max(cells.len()).max(1);
    let quote = row_prefix(delimiter);
    // 只有表头时，首行正文插在分隔行之后。
    let (offset, line) = if *offset == 0 {
        (line.len() + 1, delimiter)
    } else {
        (*offset, *line)
    };
    // 插入点在行尾之前，行尾是 `\r\n` 时位于 `\r` 之前。
    let end = offset + line.trim_end_matches('\r').len();
    // 新行以 `\n{quote}|` 开头，之后每格是两个空格加一个 `|`：第 `col` 格的内容从 `\n` 起
    // 第 `3 + quote.len() + 3 * col` 个字节处开始。
    let row = format!("\n{quote}|{}", "  |".repeat(cols));
    let caret = end + 3 + quote.len() + 3 * col.min(cols.saturating_sub(1));
    Target {
        insert: Some((end, row)),
        select: caret..caret,
    }
}

/// 对表格的一种修改，对应表格工具栏和右键菜单中的操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// 在光标所在的行上方插入一行（表头上方不能插入）。
    RowAbove,
    /// 在光标所在的行下方插入一行（光标在表头上时插入到分隔行之后）。
    RowBelow,
    /// 在光标所在的列左侧插入一列。
    ColumnLeft,
    /// 在光标所在的列右侧插入一列。
    ColumnRight,
    /// 删除光标所在的行（表头不能删除）。
    DeleteRow,
    /// 删除光标所在的列（只剩一列时不能删除）。
    DeleteColumn,
    /// 将光标所在的列设为指定的对齐方式，即修改分隔行中的 `:`。
    Align(super::Align),
}

/// 按 `change` 修改表格原文 `text`（光标位于 `caret`，字节偏移），返回修改后的原文和光标
/// 的新位置（字节偏移）。
///
/// 插入后光标位于新单元格开头，修改对齐或删除后留在同一或相邻单元格。光标位于分隔行上、
/// 不在任何单元格中、或修改无效时返回 `None`。只修改表格本身的行（至第一个空行为止）。
pub fn change(text: &str, caret: usize, change: Change) -> Option<(String, usize)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let starts: Vec<usize> = lines
        .iter()
        .scan(0, |at, line| {
            let start = *at;
            *at += line.len() + 1;
            Some(start)
        })
        .collect();
    let end = lines
        .iter()
        .position(|l| is_blank(l))
        .unwrap_or(lines.len());
    let delim = 1;
    if end <= delim || !is_delimiter(lines[delim]) {
        return None;
    }
    let table_cols = raw_count(lines[delim]);
    let quote = row_prefix(lines[delim]);
    let here = (0..end).find(|&i| (starts[i]..=starts[i] + lines[i].len()).contains(&caret))?;
    if here == delim {
        return None;
    }
    let row = cells_for_cols(lines[here], table_cols);
    let at = caret - starts[here];
    let col = row
        .iter()
        .position(|c| at <= c.segment.end)
        .unwrap_or(row.len().checked_sub(1)?);
    let content = &row.get(col)?.content;
    let offset = at.saturating_sub(content.start).min(content.len());
    let mut out: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    // 修改后光标所在的行号、单元格序号，以及单元格内容中的字节偏移。
    let (line, col, offset) = match change {
        Change::RowAbove | Change::RowBelow => {
            let below = change == Change::RowBelow;
            let at = match (below, here) {
                (false, 0) => return None,
                (true, 0) => delim + 1,
                (true, _) => here + 1,
                (false, _) => here,
            };
            let cols = table_cols.max(row.len());
            out.insert(at, format!("{quote}|{}", "  |".repeat(cols)));
            // 换行符是 `\r\n` 时每行保留 `\r`，新行成为没有换行的末行时补给它的上一行。
            if lines[0].ends_with('\r') {
                out[if at < lines.len() { at } else { at - 1 }].push('\r');
            }
            (at, col, 0)
        }
        Change::DeleteRow => {
            if here == 0 {
                return None;
            }
            out.remove(here);
            // 删除没有换行的末行后，上一行成为末行，它的 `\r` 一并去掉。
            if here + 1 == lines.len() && out[here - 1].ends_with('\r') {
                out[here - 1].pop();
            }
            // 光标留在下一行的同一单元格；删除的是最后一行时移到上一行（跳过分隔行）。
            let line = if here + 1 < end { here } else { here - 1 };
            (if line == delim { 0 } else { line }, col, 0)
        }
        Change::ColumnLeft | Change::ColumnRight => {
            let new = col + usize::from(change == Change::ColumnRight);
            for (i, line) in out[..end].iter_mut().enumerate() {
                let fill = if i == delim { "---" } else { "  " };
                add_column(line, new, fill, table_cols);
            }
            (here, new, 0)
        }
        Change::DeleteColumn => {
            let cols = table_cols.max(row.len());
            if cols <= 1 {
                return None;
            }
            for line in &mut out[..end] {
                let cells = cells_for_cols(line, table_cols);
                let Some(cell) = cells.get(col) else {
                    continue;
                };
                if cells.len() == 1 {
                    line.replace_range(row_prefix(line).len()..line.trim_end().len(), "|  |");
                    continue;
                }
                let seg = cell.segment.clone();
                // 两端没有竖线的两列表格，保留中间的竖线以标明剩下的一列。
                if cells.len() == 2
                    && cells[0].segment.start == row_prefix(line).len()
                    && !line[cells[1].segment.end..].starts_with('|')
                {
                    line.replace_range(seg, "");
                    continue;
                }
                // 连同右侧的 `|` 一起删除；最后一个单元格右侧没有 `|` 时删除左侧的 `|`。
                let range = if line[seg.end..].starts_with('|') {
                    seg.start..seg.end + 1
                } else {
                    let pipe = usize::from(line[..seg.start].ends_with('|'));
                    seg.start - pipe..seg.end
                };
                line.replace_range(range, "");
            }
            (here, col.min(cols - 2), 0)
        }
        Change::Align(align) => {
            let line = &mut out[delim];
            let seg = cells(line).into_iter().nth(col)?.segment;
            let inner = &line[seg.clone()];
            let dashes = inner.bytes().filter(|&b| b == b'-').count().max(3);
            let lead = &inner[..inner.len() - inner.trim_start().len()];
            let trail = &inner[inner.trim_end().len()..];
            let dash = "-".repeat(dashes);
            let mark = match align {
                super::Align::None => dash,
                super::Align::Left => format!(":{dash}"),
                super::Align::Center => format!(":{dash}:"),
                super::Align::Right => format!("{dash}:"),
            };
            let cell = format!("{lead}{mark}{trail}");
            line.replace_range(seg, &cell);
            (here, col, offset)
        }
    };
    let start: usize = out[..line].iter().map(|l| l.len() + 1).sum();
    let new_cols = raw_count(&out[delim]);
    let cell = cells_for_cols(&out[line], new_cols).into_iter().nth(col)?;
    let caret = start + cell.content.start + offset.min(cell.content.len());
    Some((out.join("\n"), caret))
}

/// 在表格的一行 `line` 中插入内容为 `fill` 的单元格，作为第 `col` 个单元格。
fn add_column(line: &mut String, col: usize, fill: &str, table_cols: usize) {
    let row = cells_for_cols(line, table_cols);
    let Some(last) = row.last() else {
        return;
    };
    match row.get(col) {
        // 第一个单元格前没有 `|` 时补上，否则新单元格会与原来的第一个单元格合并。
        Some(cell) if col == 0 && !line[quote_prefix(line)..].trim_start().starts_with('|') => {
            line.insert_str(cell.segment.start, &format!("|{fill}|"));
        }
        Some(cell) => line.insert_str(cell.segment.start, &format!("{fill}|")),
        // 插入到末尾：最后一个单元格右侧有 `|` 时插入到该 `|` 之后。
        None if line[last.segment.end..].starts_with('|') => {
            line.insert_str(last.segment.end + 1, &format!("{fill}|"));
        }
        None => line.insert_str(last.segment.end, &format!("|{fill}|")),
    }
}

/// 把制表符分隔的文字 `text` 写成 GFM 表格，第一行作表头；不符合时返回 `None`。
///
/// 要求至少两行、每行列数相同、表头没有空单元格；单元格中的 `|` 转义，不支持多行单元格。
pub fn from_tsv(text: &str) -> Option<String> {
    let rows: Vec<Vec<&str>> = text
        .trim_end_matches(['\n', '\r'])
        .lines()
        .map(|line| line.trim_end_matches('\r').split('\t').collect())
        .collect();
    let columns = rows.first()?.len();
    if rows.len() < 2 || columns < 2 || rows.iter().any(|row| row.len() != columns) {
        return None;
    }
    // 表头有空单元格时不作为表格，排除用制表符缩进的代码。
    if rows[0].iter().any(|c| c.trim().is_empty()) {
        return None;
    }
    let line = |cells: Vec<String>| format!("| {} |", cells.join(" | "));
    let row = |cells: &[&str]| line(cells.iter().map(|c| c.trim().replace('|', "\\|")).collect());
    let mut out = row(&rows[0]);
    out.push('\n');
    out.push_str(&line(vec!["---".to_owned(); columns]));
    for cells in &rows[1..] {
        out.push('\n');
        out.push_str(&row(cells));
    }
    out.push('\n');
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alignment_preserves_a_header_of_dashes() {
        use crate::markdown::{Align, Block, parse};

        let text = "| - | - |\n|---|---|\n| a | b |";
        assert!(matches!(parse(text).blocks.first(), Some(Block::Table(..))));
        let (updated, _) =
            change(text, text.find('b').unwrap(), Change::Align(Align::Right)).unwrap();
        assert_eq!(updated, "| - | - |\n|---|---:|\n| a | b |");
    }

    #[test]
    fn blockquote_tables_and_short_row_tab_navigation() {
        let quoted = "> | Col A | Col B |\n> | --- | --- |\n> | 1 | 2 |";
        assert!(is_delimiter("> | --- | --- |"));
        let header = cells("> | Col A | Col B |");
        assert_eq!(header.len(), 2);
        assert_eq!(&quoted[header[0].content.clone()], "Col A");
        let (added, _) = change(quoted, quoted.find("Col A").unwrap(), Change::RowBelow).unwrap();
        assert!(added.contains("\n> |  |  |\n> | 1 | 2 |"), "{added}");

        let short = "| Col 1 | Col 2 | Col 3 |\n| --- | --- | --- |\n| a |";
        let target = step(short, short.find('a').unwrap(), Step::Next).unwrap();
        let (at, inserted) = target.insert.expect("should pad missing columns");
        let mut updated = short.to_owned();
        updated.insert_str(at, &inserted);
        assert_eq!(
            updated,
            "| Col 1 | Col 2 | Col 3 |\n| --- | --- | --- |\n| a |  |  |"
        );
        // 光标落在第 2 列空单元格内。
        assert_eq!(target.select.start, short.len() + 1);
    }
}
