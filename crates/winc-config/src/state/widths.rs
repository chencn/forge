//! 侧栏宽度和插件面板宽度在状态文件中的读写。

use std::collections::BTreeMap;

use crate::json::Json;

/// 读出状态文件根对象 `root` 中键为 `key` 的面板宽度，没有或不是数字时返回 `None`。
pub(super) fn read(root: &BTreeMap<String, Json>, key: &str) -> Option<f32> {
    let width = root.get(key).and_then(Json::as_number);
    width.map(|width| width as f32)
}

/// 返回面板宽度 `width` 在状态文件中键为 `key` 的写法，没有记录时返回 `None`，不写这一项。
pub(super) fn json(key: &'static str, width: Option<f32>) -> Option<(&'static str, Json)> {
    width.map(|width| (key, Json::Number(f64::from(width))))
}
