//! 插件收缩栏在状态文件中的读写：各目录现场中的展开状态，以及所有窗口共用的高度。

use std::collections::BTreeMap;

use crate::Json;

/// 文件树下方的一个插件收缩栏。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct SessionSection {
    /// 插件标识。
    pub plugin: String,
    /// 插件内的页面标识。
    pub page: String,
}

impl SessionSection {
    /// 读出插件和页面标识，缺少时返回 `None`。
    fn read(item: &Json) -> Option<Self> {
        Some(Self {
            plugin: item.get("plugin")?.as_str()?.to_owned(),
            page: item.get("page")?.as_str()?.to_owned(),
        })
    }

    fn fields(&self) -> [(&'static str, Json); 2] {
        [
            ("plugin", Json::String(self.plugin.clone())),
            ("page", Json::String(self.page.clone())),
        ]
    }
}

/// 返回展开着的各收缩栏 `sections` 的 JSON。
pub(super) fn sections_json(sections: &[SessionSection]) -> Json {
    let item = |section: &SessionSection| Json::object(section.fields());
    Json::Array(sections.iter().map(item).collect())
}

/// 读取 [`sections_json`] 写入的各收缩栏，缺少插件或页面标识的略去。
pub(super) fn read_sections(value: Option<&Json>) -> Vec<SessionSection> {
    let items = value.and_then(Json::as_array).unwrap_or_default();
    items.iter().filter_map(SessionSection::read).collect()
}

/// 返回调整过的高度 `heights` 的 JSON。
pub(super) fn heights_json(heights: &BTreeMap<SessionSection, f32>) -> Json {
    let item = |(section, height): (&SessionSection, &f32)| {
        let height = ("height", Json::Number(f64::from(*height)));
        Json::object(section.fields().into_iter().chain([height]))
    };
    Json::Array(heights.iter().map(item).collect())
}

/// 读取 [`heights_json`] 写入的高度，不是正数的略去。
pub(super) fn read_heights(value: Option<&Json>) -> BTreeMap<SessionSection, f32> {
    let items = value.and_then(Json::as_array).unwrap_or_default();
    (items.iter())
        .filter_map(|item| {
            let height = item.get("height").and_then(Json::as_number)? as f32;
            let valid = height.is_finite() && height > 0.0;
            SessionSection::read(item)
                .filter(|_| valid)
                .zip(Some(height))
        })
        .collect()
}
