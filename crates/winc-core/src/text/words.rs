//! 按词比对两段文本。
//!
//! 放在按速度优化的 crate 中：比对逐字节扫描两段全文。

use std::collections::HashMap;

/// 是否 `input` 中过半的词仍在 `output` 中，用于区分格式化结果与工具打印的处理情况。
///
/// 词指 ASCII 字母、数字和下划线组成的串（不分大小写），其他文字逐字计；同一个词按出现次数
/// 计。`input` 中没有词时，`output` 中也没有词才返回 `true`。
pub fn keeps_words(input: &str, output: &str) -> bool {
    if input == output {
        return true;
    }
    // 整段一次转小写，各词直接引用其中的切片，不逐词分配。
    let (input, output) = (input.to_ascii_lowercase(), output.to_ascii_lowercase());
    let mut left: HashMap<&str, usize> = HashMap::new();
    for word in words(&output) {
        *left.entry(word).or_default() += 1;
    }
    let (mut total, mut kept) = (0usize, 0usize);
    for word in words(&input) {
        total += 1;
        if let Some(count) = left.get_mut(word).filter(|count| **count > 0) {
            *count -= 1;
            kept += 1;
        }
    }
    match total {
        0 => left.is_empty(),
        _ => kept * 2 > total,
    }
}

/// 返回 `text` 中的词，先是全部 ASCII 词，之后是逐个的其他文字。
fn words(text: &str) -> impl Iterator<Item = &str> {
    let ascii = text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .filter(|word| !word.is_empty());
    // 中日韩文字之间没有空格，逐字计数不受中英文之间增删空格影响。
    let other = (text.char_indices())
        .filter(|(_, c)| !c.is_ascii() && c.is_alphanumeric())
        .map(move |(at, c)| &text[at..at + c.len_utf8()]);
    ascii.chain(other)
}

#[cfg(test)]
mod tests;
