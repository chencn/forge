//! Markdown 围栏代码块信息字符串的切词：开围栏之后的整段信息字符串，以及其中的语言标识。
//!
//! 切词规则只有这一份：`winc-syntax`（识别语言）、`winc-preview`（解析）与 `winc-typeset`（排版）
//! 都调用这里的函数。

/// 返回 `text` 第一行上围栏之后的信息字符串在 `text` 中的字节范围；第一行不是代码块的围栏时为
/// `None`。
///
/// 围栏是行首至多三个空格之后三个以上相同的反引号或波浪号；反引号围栏的信息字符串里不能再
/// 出现反引号（CommonMark 4.5）。范围不含行尾的空白。
pub fn info_at(text: &str) -> Option<std::ops::Range<usize>> {
    let first = text.split('\n').next().unwrap_or_default();
    let indent = first.len() - first.trim_start_matches(' ').len();
    if indent > 3 {
        return None;
    }
    let bytes = first.as_bytes();
    let mark = *bytes.get(indent)?;
    if mark != b'`' && mark != b'~' {
        return None;
    }
    let run = bytes[indent..].iter().take_while(|&&b| b == mark).count();
    if run < 3 {
        return None;
    }
    if mark == b'`' && first[indent + run..].contains('`') {
        return None;
    }
    let start = indent + run;
    let end = first.trim_end().len().max(start);
    Some(start..end)
}

/// 返回信息字符串 `info` 里语言标识在 `info` 中的字节范围；没有语言标识时为 `None`。
///
/// 以空白、`,`、`{`、`}` 分隔，跳过前导的点（`.python`、`{.python}`）；纯属性的写法（`{#id}`、
/// `{linenos=true}`、`...`）没有语言标识。
pub fn language_in_info(info: &str) -> Option<std::ops::Range<usize>> {
    let is_sep = |c: char| c.is_whitespace() || matches!(c, ',' | '{' | '}');
    let start = info.find(|c: char| !is_sep(c))?;
    let len = info[start..].find(is_sep).unwrap_or(info.len() - start);
    let raw = &info[start..start + len];
    let dots = raw.len() - raw.trim_start_matches('.').len();
    let word = &raw[dots..];
    if word.is_empty() || word.starts_with('#') || word.contains('=') {
        return None;
    }
    Some(start + dots..start + len)
}

/// 返回 `text` 第一行围栏的语言标识在 `text` 中的字节范围；第一行不是围栏时为 `None`。
///
/// 没有语言标识时返回信息字符串里第一个非空白字符处的空范围（插入点）：在 ```` ```{#id} ````
/// 上选一种语言会写成 ```` ```rust {#id} ````，属性保留。
pub fn language_at(text: &str) -> Option<std::ops::Range<usize>> {
    let info = info_at(text)?;
    let rest = &text[info.clone()];
    Some(match language_in_info(rest) {
        Some(word) => info.start + word.start..info.start + word.end,
        None => {
            let at = info.start + rest.len() - rest.trim_start().len();
            at..at
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_opening_fence_gives_the_info_string() {
        assert_eq!(info_at("```rust\nx\n```\n"), Some(3..7));
        assert_eq!(info_at("   ~~~ rust \r\nx\n"), Some(6..11));
        // 四个空格不是围栏。
        assert_eq!(info_at("    ```rust\n"), None);
        // 混写的围栏只认连续相同的那一种。
        assert_eq!(info_at("```~~~rust\n"), Some(3..10));
        // 反引号围栏的信息字符串里不能再有反引号；波浪号围栏可以。
        assert_eq!(info_at("```a`b\n"), None);
        assert_eq!(info_at("~~~a`b\n"), Some(3..6));
        // 两个反引号不是围栏；没有信息字符串时是空范围。
        assert_eq!(info_at("``rust\n"), None);
        assert_eq!(info_at("```\nx\n```\n"), Some(3..3));
    }

    /// 信息字符串里的语言标识。
    fn word(info: &str) -> Option<&str> {
        language_in_info(info).map(|range| &info[range])
    }

    #[test]
    fn the_language_is_the_first_identifier_in_the_info_string() {
        assert_eq!(word("rust"), Some("rust"));
        assert_eq!(word("rust,ignore"), Some("rust"));
        assert_eq!(word(".python"), Some("python"));
        assert_eq!(word("{.python}"), Some("python"));
        assert_eq!(word("{ .js #id }"), Some("js"));
        assert_eq!(word("{python, echo=FALSE}"), Some("python"));
        assert_eq!(word("c++"), Some("c++"));
        assert_eq!(word(""), None);
        assert_eq!(word("{}"), None);
        assert_eq!(word("{#id}"), None);
        assert_eq!(word("{linenos=true}"), None);
        assert_eq!(word("..."), None);
        assert_eq!(word("{.}"), None);
    }
}
