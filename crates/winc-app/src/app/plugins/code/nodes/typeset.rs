//! `markdown`、`math` 和 `table` 节点的读取：Markdown 在读取线程中解析，表格在这里按上限截取。

use winc_config::Json;
use winc_preview::markdown::Align;

use super::flag;
use crate::app::plugins::code::messages::{clip, plain};
use crate::app::plugins::pages::{
    Cell, MAX_CELL_TEXT, MAX_MARKDOWN, MAX_MATH, MAX_TABLE_CELLS, MAX_TABLE_COLUMNS, NodeKind,
    TableSpec, Typeset,
};

/// 返回 `text` 的前缀，不超过 `max` 个字节且不切开字符。
fn clip_bytes(text: &str, max: usize) -> &str {
    let mut end = max.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// 读取 `markdown` 节点：`source` 是 Markdown 文字，超过 [`MAX_MARKDOWN`] 字节的部分被截去。
pub(super) fn markdown(item: &Json, reader: &super::Reader) -> Option<NodeKind> {
    let source = clip_bytes(item.get("source")?.as_str()?, MAX_MARKDOWN);
    let mut content = Typeset::bounded(source, reader.blocks, reader.metadata, reader.text)?;
    content.activate = flag(item, "activate");
    Some(NodeKind::Typeset(content))
}

/// 读取 `math` 节点：`latex` 是公式，`display` 为真时单独成块。
pub(super) fn math(item: &Json) -> Option<NodeKind> {
    let tex = clip(item.get("latex")?.as_str()?, MAX_MATH);
    Some(NodeKind::Typeset(Typeset::math(
        &tex,
        flag(item, "display"),
    )))
}

/// 读取 `table` 节点，没有任何单元格时无效。
pub(super) fn table(item: &Json, strict: bool) -> Option<NodeKind> {
    let caption = (item.get("caption").and_then(Json::as_str))
        .map_or_else(String::new, |text| clip(text, MAX_CELL_TEXT));
    let mut left = MAX_TABLE_CELLS;
    let head = rows(item.get("head"), &mut left)?;
    let body = rows(item.get("body"), &mut left)?;
    if head.iter().chain(&body).all(Vec::is_empty) {
        return None;
    }
    let spec = TableSpec {
        caption,
        head,
        body,
    };
    Some(NodeKind::Typeset(Typeset::table(&spec, strict, plain)?))
}

/// 读取 `value` 中的各行，没有这个字段时为空。最多读 `left` 个单元格，读过的从 `left` 中扣除。
/// 字段不是由行组成的列表时返回 `None`。
fn rows(value: Option<&Json>, left: &mut usize) -> Option<Vec<Vec<Cell>>> {
    let Some(value) = value.filter(|value| !matches!(value, Json::Null)) else {
        return Some(Vec::new());
    };
    let mut rows = Vec::new();
    for row in value.as_array()?.iter().take(MAX_TABLE_CELLS) {
        let mut cells = Vec::new();
        for cell in row.as_array()? {
            if *left == 0 {
                break;
            }
            *left -= 1;
            cells.push(self::cell(cell)?);
        }
        rows.push(cells);
    }
    Some(rows)
}

/// 读取一个单元格：字符串，或带 `text`、`colspan`、`rowspan`、`align` 和 `header` 的对象。
fn cell(value: &Json) -> Option<Cell> {
    let span = |key: &str, max: usize| {
        let n = item_number(value, key).unwrap_or(1.0);
        n.clamp(1.0, max as f64) as usize
    };
    // 换行符对在显示时占一个字符，保留原文供复制。
    let text = |text: &str| {
        let end = text
            .char_indices()
            .filter(|&(i, c)| c != '\n' || !text[..i].ends_with('\r'))
            .nth(MAX_CELL_TEXT)
            .map_or(text.len(), |(i, _)| i);
        text[..end].to_owned()
    };
    if let Some(text_of) = value.as_str() {
        return Some(Cell {
            text: text(text_of),
            colspan: 1,
            rowspan: 1,
            align: Align::None,
            header: false,
        });
    }
    let text_of = match value.get("text") {
        None | Some(Json::Null) => "",
        Some(text) => text.as_str()?,
    };
    let align = match value.get("align").and_then(Json::as_str) {
        Some("left") => Align::Left,
        Some("center") => Align::Center,
        Some("right") => Align::Right,
        _ => Align::None,
    };
    Some(Cell {
        text: text(text_of),
        colspan: span("colspan", MAX_TABLE_COLUMNS),
        rowspan: span("rowspan", MAX_TABLE_CELLS),
        align,
        header: flag(value, "header"),
    })
}

/// `value` 的数字字段 `key`，不是有限数字时为 `None`。
fn item_number(value: &Json, key: &str) -> Option<f64> {
    value
        .get(key)
        .and_then(Json::as_number)
        .filter(|n| n.is_finite())
}
