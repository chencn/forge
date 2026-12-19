//! 作为整个参数引用时展开为零到多个参数的设置与输入。

use crate::Json;

use super::issue::{Expected, Issue, Reason, quoted};
use super::variables::{references, written};

/// `flag`、`offFlag` 写成数组时与多选的 `options` 最多列出的参数数。
pub const MAX_FLAG_ITEMS: usize = 32;

/// 布尔设置或输入作为整个参数引用时代入的参数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flag {
    /// 值为真时代入的参数，至少一项。
    pub on: Vec<String>,
    /// 值为假时代入的参数，可以没有。
    pub off: Vec<String>,
}

impl Flag {
    /// 读取条目中的 `flag` 与 `offFlag`，都没有写时返回 `None`。问题的位置相对于条目。
    pub(super) fn parse(item: &Json) -> Result<Option<Self>, Issue> {
        let on = item.get("flag");
        let off = item.get("offFlag");
        if on.is_none() && off.is_some() {
            return Err(Issue::from(Reason::Requires("flag")).at("offFlag"));
        }
        let Some(on) = on else {
            return Ok(None);
        };
        let on = flag_items(on).map_err(|issue| issue.at("flag"))?;
        let off = match off {
            Some(value) => flag_items(value).map_err(|issue| issue.at("offFlag"))?,
            None => Vec::new(),
        };
        Ok(Some(Self { on, off }))
    }

    /// 返回值为 `on` 时代入的参数。
    pub fn items(&self, on: bool) -> &[String] {
        if on { &self.on } else { &self.off }
    }
}

/// 读取 `flag` 或 `offFlag`：一个非空字符串，或由非空字符串组成的非空数组，每项一个参数。
/// 问题的位置相对于该字段。
fn flag_items(value: &Json) -> Result<Vec<String>, Issue> {
    if let Some(text) = value.as_str() {
        return argument(value).map(|()| vec![text.to_owned()]);
    }
    let items = value
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::StringOrStrings)))?;
    if items.is_empty() {
        return Err(Reason::Empty.into());
    }
    if items.len() > MAX_FLAG_ITEMS {
        return Err(Reason::TooMany(MAX_FLAG_ITEMS).into());
    }
    let mut out = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        argument(item).map_err(|issue| issue.index(index))?;
        out.push(item.as_str().unwrap_or_default().to_owned());
    }
    Ok(out)
}

/// 检查按原文传递的一个参数：非空字符串，不含 NUL，不引用变量。
pub(super) fn argument(value: &Json) -> Result<(), Issue> {
    let text =
        crate::run::text(value).ok_or_else(|| Issue::from(Reason::Type(Expected::String)))?;
    if text.is_empty() {
        return Err(Reason::Empty.into());
    }
    if let Some(reference) = references(&text).find_map(|(_, reference)| reference) {
        let name = written(reference);
        return Err(Issue::from(Reason::FlagVariable(name.clone())).marking(&name));
    }
    Ok(())
}

/// 检查多选的值：由不重复的选项组成的数组，顺序不限。
pub(super) fn check_picked(value: &Json, options: &[String]) -> Result<(), Reason> {
    let items = value.as_array().ok_or(Reason::Type(Expected::Strings))?;
    for (index, item) in items.iter().enumerate() {
        let text = item.as_str().ok_or(Reason::Type(Expected::Strings))?;
        if !options.iter().any(|option| option == text) {
            return Err(Reason::NotAnOption(item.compact(), options.to_vec()));
        }
        if items[..index].contains(item) {
            return Err(Reason::Duplicate(quoted(text)));
        }
    }
    Ok(())
}

/// 返回多选的值 `value` 中勾选的选项，按 `options` 的顺序排列。`value` 不是数组时返回 `None`。
pub(super) fn picked(value: &Json, options: &[String]) -> Option<Vec<String>> {
    let items = value.as_array()?;
    let chosen = |option: &&String| items.iter().any(|item| item.as_str() == Some(option));
    Some(options.iter().filter(chosen).cloned().collect())
}
