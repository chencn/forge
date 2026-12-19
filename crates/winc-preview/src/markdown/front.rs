//! 文件开头的 YAML front matter（`---` 之间的「键: 值」）：按 GFM 显示成一张表，表头是各个键，
//! 第二行是各个值；竖排时一键一行，键在左列。

use super::{Align, Block, Inline, Style};

/// 把每行都是「键: 值」的 front matter 排成一张表格；有不支持的行时返回 `None`。
///
/// 横排时键读成表头，值读成第二行；`vertical` 时每个键值一行，左列是加粗的键。值两侧成对的
/// 引号去掉；以 `#` 开头的行和空行跳过。
pub(super) fn table(text: &str, vertical: bool) -> Option<Block> {
    let mut pairs = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        if line.starts_with([' ', '\t', '-']) {
            return None;
        }
        let (key, value) = line.split_once(':')?;
        let key = key.trim();
        if key.is_empty() || key.contains(char::is_whitespace) {
            return None;
        }
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
            .unwrap_or(value);
        pairs.push((key, value));
    }
    if pairs.is_empty() {
        return None;
    }
    if vertical {
        let strong = Style {
            flags: Style::STRONG,
            ..Style::default()
        };
        let rows = (pairs.iter())
            .map(|&(key, value)| vec![cell(key, strong), cell(value, Style::default())])
            .collect();
        return Some(Block::Table(vec![Align::None; 2], rows, false));
    }
    let keys = pairs.iter().map(|&(key, _)| cell(key, Style::default()));
    let values = pairs
        .iter()
        .map(|&(_, value)| cell(value, Style::default()));
    Some(Block::Table(
        vec![Align::None; pairs.len()],
        vec![keys.collect(), values.collect()],
        true,
    ))
}

fn cell(text: &str, style: Style) -> Inline {
    let mut inline = Inline::default();
    inline.push(text, style);
    inline
}
