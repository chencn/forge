//! 插件的文件页面：用户关掉的文件页面，以及现场中以文件页面打开的标签，和它们在状态文件中的
//! 读写。

use std::collections::{BTreeMap, BTreeSet};

use super::State;
use crate::json::Json;

/// 状态文件中最多记录的已关掉的文件页面数。
const MAX_OFF: usize = 1000;

/// 现场中以插件的文件页面打开的一个标签。标签本身在现场的标签列表中记为文件，插件不在时
/// 按文件打开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageTab {
    /// 标签在现场标签列表中的下标。
    pub tab: usize,
    /// 插件标识。
    pub plugin: String,
    /// 插件内的页面标识。
    pub page: String,
}

/// 返回文件页面在状态文件中的键：插件标识、点号和页面标识。页面标识不含点号。
fn key(plugin: &str, page: &str) -> String {
    format!("{plugin}.{page}")
}

/// 读出状态文件 `root` 中用户关掉的文件页面，超出上限的项被丢弃。
pub(super) fn read_file_pages_off(root: &BTreeMap<String, Json>) -> BTreeSet<String> {
    let items = root.get("filePagesOff").and_then(Json::as_array);
    (items.into_iter().flatten())
        .filter_map(Json::as_str)
        .filter(|item| item.contains('.'))
        .take(MAX_OFF)
        .map(str::to_owned)
        .collect()
}

/// 返回用户关掉的文件页面 `off` 在状态文件中的写法，没有时返回 `None`，不写这一项。
pub(super) fn file_pages_off_json(off: &BTreeSet<String>) -> Option<Json> {
    (!off.is_empty()).then(|| Json::Array(off.iter().cloned().map(Json::String).collect()))
}

/// 读出现场 `s` 中以文件页面打开的标签，现场共有 `tabs` 个标签，下标越界的项被丢弃。
pub(super) fn read_page_tabs(s: &BTreeMap<String, Json>, tabs: usize) -> Vec<PageTab> {
    let items = s.get("pageTabs").and_then(Json::as_array);
    let read = |item: &Json| {
        let text = |key| item.get(key)?.as_str().filter(|text| !text.is_empty());
        let tab = item.get("tab")?.as_number().filter(|n| n.fract() == 0.0)?;
        let tab = (tab >= 0.0 && tab < tabs as f64).then_some(tab as usize)?;
        Some(PageTab {
            tab,
            plugin: text("plugin")?.to_owned(),
            page: text("page")?.to_owned(),
        })
    };
    (items.into_iter().flatten()).filter_map(read).collect()
}

/// 返回以文件页面打开的标签 `tabs` 在状态文件中的写法，没有时返回 `None`，不写这一项。
pub(super) fn page_tabs_json(tabs: &[PageTab]) -> Option<Json> {
    let item = |tab: &PageTab| {
        Json::object([
            ("tab", Json::Number(tab.tab as f64)),
            ("plugin", Json::String(tab.plugin.clone())),
            ("page", Json::String(tab.page.clone())),
        ])
    };
    (!tabs.is_empty()).then(|| Json::Array(tabs.iter().map(item).collect()))
}

/// 按最近设置的顺序匹配，空提供者表示内置查看器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DefaultPage {
    pattern: String,
    provider: Option<(String, String)>,
    mode: Option<String>,
}

const MAX_DEFAULTS: usize = 256;

pub(super) fn defaults(root: &BTreeMap<String, Json>, field: &str) -> Vec<DefaultPage> {
    let Some(items) = root.get(field).and_then(Json::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_DEFAULTS)
        .filter_map(|item| {
            let name = |s: &Json| {
                s.as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 512)
                    .map(str::to_owned)
            };
            let pattern = name(item.get("pattern")?)?;
            let p = item.get("provider")?;
            let provider = if p.get("builtIn") == Some(&Json::Bool(true)) {
                None
            } else {
                Some((name(p.get("plugin")?)?, name(p.get("page")?)?))
            };
            let mode = item
                .get("mode")
                .and_then(Json::as_str)
                .filter(|s| matches!(*s, "source" | "split" | "preview"))
                .map(str::to_owned);
            Some(DefaultPage {
                pattern,
                provider,
                mode,
            })
        })
        .collect()
}

pub(super) fn defaults_json(list: &[DefaultPage]) -> Option<Json> {
    (!list.is_empty()).then(|| {
        Json::Array(
            list.iter()
                .map(|d| {
                    let provider = match &d.provider {
                        Some((p, id)) => Json::object([
                            ("plugin", Json::String(p.clone())),
                            ("page", Json::String(id.clone())),
                        ]),
                        None => Json::object([("builtIn", Json::Bool(true))]),
                    };
                    let mut fields = vec![
                        ("pattern", Json::String(d.pattern.clone())),
                        ("provider", provider),
                    ];
                    if let Some(mode) = &d.mode {
                        fields.push(("mode", Json::String(mode.clone())));
                    }
                    Json::object(fields)
                })
                .collect(),
        )
    })
}

impl State {
    /// 按扩展名或语言读取预览方式，内层为空表示内置预览。
    pub fn preview_default(&self, pattern: &str) -> Option<(Option<(&str, &str)>, &str)> {
        let d = self
            .preview_defaults
            .iter()
            .find(|d| d.pattern == pattern)?;
        Some((
            d.provider.as_ref().map(|(p, id)| (p.as_str(), id.as_str())),
            d.mode.as_deref()?,
        ))
    }

    /// 保存预览方式，独立于文件的打开方式。
    pub fn set_preview_default(
        &mut self,
        pattern: String,
        provider: Option<(String, String)>,
        mode: &str,
    ) {
        self.preview_defaults.retain(|d| d.pattern != pattern);
        self.preview_defaults.insert(
            0,
            DefaultPage {
                pattern,
                provider,
                mode: Some(mode.into()),
            },
        );
        self.preview_defaults.truncate(MAX_DEFAULTS);
    }

    /// 查询显式设置的默认打开方式，内层为空表示内置查看器。
    pub fn file_page_default(&self, name: &str, ignore_case: bool) -> Option<Option<(&str, &str)>> {
        let d = self
            .file_page_defaults
            .iter()
            .find(|d| crate::plugin::glob_matches(&d.pattern, name, ignore_case))?;
        Some(d.provider.as_ref().map(|(p, id)| (p.as_str(), id.as_str())))
    }

    /// 保存指定模式的首选打开方式。
    pub fn set_file_page_default(&mut self, pattern: String, provider: Option<(String, String)>) {
        self.file_page_defaults.retain(|d| d.pattern != pattern);
        self.file_page_defaults.insert(
            0,
            DefaultPage {
                pattern,
                provider,
                mode: None,
            },
        );
        self.file_page_defaults.truncate(MAX_DEFAULTS);
    }

    /// 清除指定插件在默认打开方式与默认预览方式中的记录。
    pub fn forget_plugin_defaults(&mut self, plugin: &str) {
        self.file_page_defaults
            .retain(|d| d.provider.as_ref().is_none_or(|(p, _)| p != plugin));
        self.preview_defaults
            .retain(|d| d.provider.as_ref().is_none_or(|(p, _)| p != plugin));
    }

    /// 插件 `plugin` 的文件页面 `page` 是否用来打开文件，默认是。
    pub fn file_page_on(&self, plugin: &str, page: &str) -> bool {
        !self.file_pages_off.contains(&key(plugin, page))
    }

    /// 让插件 `plugin` 的文件页面 `page` 用来打开文件（`on`）或不再用来打开文件。
    pub fn set_file_page_on(&mut self, plugin: &str, page: &str, on: bool) {
        let key = key(plugin, page);
        if on {
            self.file_pages_off.remove(&key);
        } else if self.file_pages_off.len() < MAX_OFF {
            self.file_pages_off.insert(key);
        }
    }
}
