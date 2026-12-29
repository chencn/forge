//! 清单 JSON 条目的字段读取辅助函数。

use super::*;

/// 读取必需的字段。
pub(crate) fn required<'a>(item: &'a Json, key: &'static str) -> Result<&'a Json, Issue> {
    item.get(key).ok_or_else(|| Reason::Missing(key).into())
}

/// 读取不含 NUL 的字符串，可以为空。
pub(crate) fn string(value: &Json) -> Result<String, Issue> {
    crate::run::text(value).ok_or_else(|| Reason::Type(Expected::String).into())
}

/// 读取不含 NUL、不全是空白的字符串。
pub(crate) fn text(value: &Json) -> Result<String, Issue> {
    crate::run::text(value)
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| Reason::Type(Expected::Text).into())
}

/// 读取必需的非空文字字段。
pub(crate) fn text_field(item: &Json, key: &'static str) -> Result<String, Issue> {
    text(required(item, key)?).map_err(|issue| issue.at(key))
}

/// 读取可选的非空文字字段。
pub(crate) fn optional_text(item: &Json, key: &'static str) -> Result<Option<String>, Issue> {
    item.get(key)
        .map(|value| text(value).map_err(|issue| issue.at(key)))
        .transpose()
}

/// 读取可选的字符串字段，可以为空，缺少时为空文字。
pub(crate) fn optional_string(item: &Json, key: &'static str) -> Result<String, Issue> {
    item.get(key).map_or_else(
        || Ok(String::new()),
        |value| string(value).map_err(|issue| issue.at(key)),
    )
}

/// 读取可选的布尔字段。
pub(crate) fn optional_bool(item: &Json, key: &'static str) -> Result<Option<bool>, Issue> {
    item.get(key)
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| Issue::from(Reason::Type(Expected::Bool)).at(key))
        })
        .transpose()
}

/// 读取取值为 `values` 之一的可选字段，返回表中的取值。
pub(crate) fn optional_choice(
    item: &Json,
    key: &'static str,
    values: &'static [&'static str],
) -> Result<Option<&'static str>, Issue> {
    item.get(key)
        .map(|value| choice(value, values).map_err(|issue| issue.at(key)))
        .transpose()
}

/// 读取取值为 `values` 之一的值，返回表中的取值。
pub(crate) fn choice(value: &Json, values: &'static [&'static str]) -> Result<&'static str, Issue> {
    value
        .as_str()
        .and_then(|text| values.iter().copied().find(|value| *value == text))
        .ok_or_else(|| Reason::NotOneOf(value.compact(), values).into())
}

/// 读取取值为 `values` 之一的必需字段，缺少时给出可用的取值。
pub(crate) fn required_choice(
    item: &Json,
    key: &'static str,
    values: &'static [&'static str],
) -> Result<&'static str, Issue> {
    optional_choice(item, key, values)?.ok_or_else(|| Reason::MissingOneOf(key, values).into())
}

/// 读取可选的字符串数组字段，缺少时为空数组。
pub(crate) fn strings(item: &Json, key: &'static str) -> Result<Vec<String>, Issue> {
    let Some(value) = item.get(key) else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Strings)).at(key))?;
    items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            crate::run::text(item).ok_or_else(|| {
                Issue::from(Reason::Type(Expected::String))
                    .index(index)
                    .at(key)
            })
        })
        .collect()
}
