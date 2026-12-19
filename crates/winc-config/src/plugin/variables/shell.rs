//! 交给 shell 的命令行中各引用所在的位置。
//!
//! 命令行引用变量时，其余文字只能由引号、空白和普通字符组成：不含转义、命令替换、注释、
//! 算术求值、here-document 等 shell 各自读取的结构。这样各种 shell 对引号的读法一致，引用
//! 所在的引号只由引号字符决定，代入的值按所在位置加引号即可原样传给命令。

use super::references;

/// 命令行中一个引用所在的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellSpot {
    /// 引用所在的引号，写作对应的直引号，不在引号内时为 `None`。
    pub delimiter: Option<char>,
    /// 引用是否单独构成一个词：不在引号内，前后是命令的开头、结尾、空格或制表符。
    pub word: bool,
}

/// 引用变量的命令行中不能出现的文字。另外 `$` 之后只能是变量名。
const FORBIDDEN: &[&str] = &[
    "\\", "`", "#", "\n", "\r", "((", "[[", "\u{2018}", "\u{2019}", "\u{201a}", "\u{201b}",
    "\u{201c}", "\u{201d}", "\u{201e}",
];

/// 返回 `text` 中第一处不允许与变量同时出现的文字。没有引用时不检查。
pub fn shell_forbidden(text: &str) -> Option<String> {
    if references(text).all(|(_, reference)| reference.is_none()) {
        return None;
    }
    for (before, _) in references(text) {
        if let Some(found) = FORBIDDEN.iter().find(|token| before.contains(**token)) {
            return Some(found.escape_debug().to_string());
        }
        // `$` 之后只能是变量名，其他写法是命令替换、算术展开或特殊参数。
        let mut chars = before.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '$'
                && !chars
                    .peek()
                    .is_some_and(|c| c.is_alphanumeric() || *c == '_')
            {
                return Some(match chars.peek() {
                    Some(next) => format!("${next}"),
                    None => "$".to_owned(),
                });
            }
        }
    }
    None
}

/// 按出现顺序返回命令行 `text` 中各引用所在的位置。命令行含有 [`shell_forbidden`] 返回的文字时
/// 返回 `None`。
pub fn shell_spots(text: &str) -> Option<Vec<ShellSpot>> {
    if shell_forbidden(text).is_some() {
        return None;
    }
    let mut spots = Vec::new();
    let mut quote = None;
    let mut offset = 0;
    for (before, reference) in references(text) {
        for c in before.chars() {
            match (quote, c) {
                (None, '"' | '\'') => quote = Some(c),
                (Some(open), _) if open == c => quote = None,
                _ => {}
            }
        }
        offset += before.len();
        if reference.is_none() {
            continue;
        }
        let after = offset
            + text[offset..]
                .find('}')
                .map_or(text.len() - offset, |at| at + 1);
        let blank = |c: Option<char>| c.is_none_or(|c| matches!(c, ' ' | '\t'));
        spots.push(ShellSpot {
            delimiter: quote,
            word: quote.is_none()
                && blank(text[..offset].chars().next_back())
                && blank(text[after..].chars().next()),
        });
        offset = after;
    }
    Some(spots)
}

/// 按出现顺序返回命令行中各引用是否单独构成一个词，见 [`ShellSpot::word`]。只有这样的引用才能
/// 在运行时展开为几个参数。
pub fn shell_words(text: &str) -> Vec<bool> {
    let spots = shell_spots(text).unwrap_or_default();
    spots.into_iter().map(|spot| spot.word).collect()
}

#[cfg(test)]
mod tests;
