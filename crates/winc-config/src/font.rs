//! 字体设置：字体名与字体文件路径的区分和解析。

use std::path::PathBuf;

/// 解析用户填写的字体设置，返回按字体名还是按文件路径加载。
///
/// 含路径分隔符（`/` 或 `\`），或扩展名为 `.ttf`、`.ttc`、`.otf`（不区分大小写）时按文件路径，
/// 其余按字体名交给系统查找（macOS 用 CoreText，Windows 用 DirectWrite，Linux 用 fontconfig）。
/// `font` 为 `None` 或只有空白时使用 `fallback`。
pub fn resolve_font(font: Option<&str>, fallback: &str) -> FontRequest {
    let Some(text) = font.map(str::trim).filter(|t| !t.is_empty()) else {
        return FontRequest::Name(fallback.to_string());
    };

    let lower = text.to_ascii_lowercase();
    let path_like = text.contains('/')
        || text.contains('\\')
        || lower.ends_with(".ttf")
        || lower.ends_with(".ttc")
        || lower.ends_with(".otf");

    if path_like {
        FontRequest::Path(PathBuf::from(text))
    } else {
        FontRequest::Name(text.to_string())
    }
}

/// 解析用户填写的字体列表（如 `JetBrains Mono, Noto Sans SC`），按书写顺序返回各字体。
///
/// 以英文逗号分隔，各项去掉首尾空白和成对的引号，空项略去；每一项按 [`resolve_font`] 区分字体名
/// 与文件路径。第一个字体缺字时依次用后面的字体。`font` 为 `None` 或没有字体时返回空列表。
pub fn resolve_font_list(font: Option<&str>) -> Vec<FontRequest> {
    (font_list(font).into_iter())
        .map(|name| resolve_font(Some(name), ""))
        .collect()
}

/// 字体列表中的各项，按书写顺序，规则同 [`resolve_font_list`]，但不区分字体名与路径。
pub fn font_list(font: Option<&str>) -> Vec<&str> {
    (font.unwrap_or_default().split(','))
        .map(unquote)
        .filter(|name| !name.is_empty())
        .collect()
}

/// 去掉 `text` 首尾的空白和成对的引号（`"` 或 `'`）。
fn unquote(text: &str) -> &str {
    let text = text.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return inner.trim();
        }
    }
    text
}

/// 字体设置解析后的去向：交给系统按名字查找，或者直接加载某个文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontRequest {
    /// 字体名，交给系统按名字查找。
    Name(String),
    /// 字体文件路径，直接加载该文件。
    Path(PathBuf),
}

/// 解析用户填写的 OpenType 字体特性列表（如 `ss01, zero, -calt, cv01=2` 或 `'ss01', 'cv01' 2`）。
///
/// 以英文逗号分隔，支持以下写法：
/// - `ss01`、`+ss01`、`'ss01'`：开启特性（值为 1）；
/// - `-calt`、`!calt`：关闭特性（值为 0）；
/// - `cv01=2`、`'cv01' 2`、`'ss01' on`、`'calt' off`：显式指定特性值。
///
/// 无效的标签（非 4 字节可打印 ASCII）或非法数值会被跳过。
pub fn parse_font_features(raw: Option<&str>) -> Vec<([u8; 4], u32)> {
    let Some(raw) = raw else {
        return Vec::new();
    };
    raw.split(',').filter_map(parse_font_feature_item).collect()
}

/// 解析单个 OpenType 字体特性条目。
fn parse_font_feature_item(item: &str) -> Option<([u8; 4], u32)> {
    let item = item.trim();
    if item.is_empty() {
        return None;
    }
    if let Some(rest) = item.strip_prefix('+') {
        return Some((parse_feature_tag(rest)?, 1));
    }
    if let Some(rest) = item.strip_prefix('-').or_else(|| item.strip_prefix('!')) {
        return Some((parse_feature_tag(rest)?, 0));
    }
    if let Some((tag, val)) = item
        .split_once('=')
        .or_else(|| item.split_once(char::is_whitespace))
    {
        return Some((parse_feature_tag(tag)?, parse_feature_value(val)?));
    }
    Some((parse_feature_tag(item)?, 1))
}

/// 把带引号或裸写的 4 字符 OpenType 标签转为 `[u8; 4]`。
fn parse_feature_tag(raw: &str) -> Option<[u8; 4]> {
    let tag = unquote(raw);
    let bytes = tag.as_bytes();
    if bytes.len() != 4
        || !bytes.iter().all(|b| (0x20..=0x7e).contains(b))
        || bytes.iter().all(|&b| b == b' ')
    {
        return None;
    }
    bytes.try_into().ok()
}

/// 解析特性开关值：`on`/`true` 为 1，`off`/`false` 为 0，或非负整数。
fn parse_feature_value(raw: &str) -> Option<u32> {
    let raw = raw.trim();
    if raw.eq_ignore_ascii_case("on") || raw.eq_ignore_ascii_case("true") {
        Some(1)
    } else if raw.eq_ignore_ascii_case("off") || raw.eq_ignore_ascii_case("false") {
        Some(0)
    } else {
        raw.parse::<u32>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::parse_font_features;

    #[test]
    fn parses_shorthand_and_css_opentype_features() {
        assert_eq!(
            parse_font_features(Some("ss01, +zero, -calt, !liga, cv01=2")),
            vec![
                (*b"ss01", 1),
                (*b"zero", 1),
                (*b"calt", 0),
                (*b"liga", 0),
                (*b"cv01", 2),
            ]
        );
        assert_eq!(
            parse_font_features(Some("'ss02', \"cv03\" 3, 'calt' off, 'zero' on")),
            vec![(*b"ss02", 1), (*b"cv03", 3), (*b"calt", 0), (*b"zero", 1),]
        );
        assert_eq!(
            parse_font_features(Some("bad, too_long, , ss01=abc, zero")),
            vec![(*b"zero", 1)]
        );
    }
}
