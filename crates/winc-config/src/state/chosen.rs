//! 现场里用户为打开着的文件选择的语言和编码，以及在状态文件中的读写。
//!
//! 状态文件中各写作一个对象：键是文件路径，值是语言的 id 或编码的名字；没有选择的文件不记录。

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::json::Json;

/// 读出现场 `s` 中 `key` 一项记下的各文件的选择；没有记录、路径或值为空的项被丢弃。
pub(super) fn read_chosen(s: &BTreeMap<String, Json>, key: &str) -> Vec<(PathBuf, String)> {
    let files = s.get(key).and_then(Json::as_object).into_iter().flatten();
    let files = files.filter(|(path, _)| !path.is_empty());
    let value = |(path, value): (&String, &Json)| {
        let value = value.as_str().filter(|value| !value.is_empty())?;
        Some((PathBuf::from(path), value.to_owned()))
    };
    files.filter_map(value).collect()
}

/// 返回各文件的选择 `chosen` 在状态文件中的写法；没有记录时返回 `None`，不写这一项。
pub(super) fn chosen_json(chosen: &[(PathBuf, String)]) -> Option<Json> {
    if chosen.is_empty() {
        return None;
    }
    let files = chosen.iter().map(|(path, value)| {
        (
            path.to_string_lossy().into_owned(),
            Json::String(value.clone()),
        )
    });
    Some(Json::Object(files.collect()))
}
