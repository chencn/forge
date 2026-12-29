//! 插件运行时输入和插件设置的按项目保存的值在状态文件中的读写。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::State;
use crate::json::Json;

/// 记住的插件输入和单独的插件设置各自最多保留的项目数量，超出时丢弃最久未使用的项目。
pub const MAX_PLUGIN_INPUT_PROJECTS: usize = 50;

/// 单个项目或无项目状态下各插件保存的值。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PluginProjectInputs {
    /// 项目根目录的绝对路径，单文件无项目时为 `None`。
    pub project: Option<PathBuf>,
    /// 按插件标识与输入键组织的值。
    pub plugins: BTreeMap<String, BTreeMap<String, Json>>,
}

/// 返回记住的值是否为可以保存的形式：字符串、布尔、有限的数值，或多选的字符串数组。
fn valid_stored_value(value: &Json) -> bool {
    match value {
        Json::String(text) => !text.contains('\0'),
        Json::Bool(_) => true,
        Json::Number(number) => number.is_finite(),
        Json::Array(items) => {
            items.len() <= crate::plugin::MAX_FLAG_ITEMS
                && (items.iter()).all(|item| item.as_str().is_some_and(|text| !text.contains('\0')))
        }
        _ => false,
    }
}

fn read_plugins_map(value: &Json) -> BTreeMap<String, BTreeMap<String, Json>> {
    let Some(plugins) = value.as_object() else {
        return BTreeMap::new();
    };
    plugins
        .iter()
        .filter_map(|(plugin_id, entries)| {
            if !crate::plugin::valid_id(plugin_id) {
                return None;
            }
            let values: BTreeMap<String, Json> = entries
                .as_object()?
                .iter()
                .filter_map(|(key, val)| {
                    if !crate::plugin::valid_key(key) || !valid_stored_value(val) {
                        return None;
                    }
                    Some((key.clone(), val.clone()))
                })
                .collect();
            Some((plugin_id.clone(), values))
        })
        .collect()
}

/// 从状态文件的根对象读出 `field`（`pluginInputs` 或 `pluginSettings`）。
pub(super) fn read_plugin_inputs(
    root: &BTreeMap<String, Json>,
    field: &str,
) -> Vec<PluginProjectInputs> {
    let mut out: Vec<PluginProjectInputs> = Vec::new();
    let Some(raw) = root.get(field) else {
        return out;
    };
    let mut push = |project: Option<PathBuf>, plugins: BTreeMap<String, BTreeMap<String, Json>>| {
        if plugins.is_empty()
            || out.len() >= MAX_PLUGIN_INPUT_PROJECTS
            || out.iter().any(|item| item.project == project)
        {
            return;
        }
        out.push(PluginProjectInputs { project, plugins });
    };
    match raw {
        Json::Array(items) => {
            for item in items {
                let Some(object) = item.as_object() else {
                    continue;
                };
                let project = match object.get("project") {
                    None | Some(Json::Null) => None,
                    Some(Json::String(path)) if path.is_empty() => None,
                    Some(Json::String(path)) => Some(PathBuf::from(path)),
                    _ => continue,
                };
                let Some(plugins) = object.get("plugins").map(read_plugins_map) else {
                    continue;
                };
                push(project, plugins);
            }
        }
        Json::Object(map) => {
            for (project_key, plugins) in map {
                let project = if project_key.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(project_key))
                };
                push(project, read_plugins_map(plugins));
            }
        }
        _ => {}
    }
    out
}

/// 返回 `pluginInputs` 或 `pluginSettings` 在状态文件中的 JSON 表示。
pub(super) fn plugin_inputs_json(entries: &[PluginProjectInputs]) -> Option<Json> {
    if entries.is_empty() {
        return None;
    }
    let items: Vec<Json> = entries
        .iter()
        .filter(|entry| !entry.plugins.is_empty())
        .map(|entry| {
            let plugins = entry.plugins.iter().map(|(plugin_id, values)| {
                let map = values.iter().map(|(key, val)| (key.as_str(), val.clone()));
                (plugin_id.as_str(), Json::object(map))
            });
            let mut fields = Vec::with_capacity(2);
            if let Some(project) = &entry.project {
                fields.push((
                    "project",
                    Json::String(project.to_string_lossy().into_owned()),
                ));
            }
            fields.push(("plugins", Json::object(plugins)));
            Json::object(fields)
        })
        .collect();
    (!items.is_empty()).then_some(Json::Array(items))
}

impl State {
    /// 返回指定项目与插件已记住的输入值。
    pub fn plugin_inputs(
        &self,
        project: Option<&Path>,
        plugin_id: &str,
    ) -> Option<&BTreeMap<String, Json>> {
        self.plugin_inputs
            .iter()
            .find(|entry| entry.project.as_deref() == project)
            .and_then(|entry| entry.plugins.get(plugin_id))
    }

    /// 保存指定项目与插件的记住输入值，并将该项目移至最近使用列表首位。
    ///
    /// `replace` 为真时以 `values` 替换该插件在该项目下的全部记住值，否则合并更新。
    /// 记住值为空的条目表示该项目已确认过输入，所有字段采用默认值。
    pub fn remember_plugin_inputs(
        &mut self,
        project: Option<&Path>,
        plugin_id: &str,
        values: BTreeMap<String, Json>,
        replace: bool,
    ) {
        if !crate::plugin::valid_id(plugin_id) {
            return;
        }
        let filtered: BTreeMap<String, Json> = values
            .into_iter()
            .filter(|(key, value)| crate::plugin::valid_key(key) && valid_stored_value(value))
            .collect();
        let mut entry = if let Some(pos) = self
            .plugin_inputs
            .iter()
            .position(|entry| entry.project.as_deref() == project)
        {
            self.plugin_inputs.remove(pos)
        } else {
            PluginProjectInputs {
                project: project.map(Path::to_path_buf),
                plugins: BTreeMap::new(),
            }
        };
        if replace {
            entry.plugins.insert(plugin_id.to_owned(), filtered);
        } else {
            entry
                .plugins
                .entry(plugin_id.to_owned())
                .or_default()
                .extend(filtered);
        }
        self.plugin_inputs.insert(0, entry);
        self.plugin_inputs.truncate(MAX_PLUGIN_INPUT_PROJECTS);
    }

    /// 将指定项目的记住值记录移到最近使用列表首位。
    pub fn touch_plugin_inputs(&mut self, project: Option<&Path>) {
        if let Some(pos) = self
            .plugin_inputs
            .iter()
            .position(|entry| entry.project.as_deref() == project)
            && pos > 0
        {
            let entry = self.plugin_inputs.remove(pos);
            self.plugin_inputs.insert(0, entry);
        }
    }

    /// 清除指定项目下某插件记住的全部输入值。
    pub fn forget_plugin_inputs(&mut self, project: Option<&Path>, plugin_id: &str) {
        if let Some(pos) = self
            .plugin_inputs
            .iter()
            .position(|entry| entry.project.as_deref() == project)
        {
            self.plugin_inputs[pos].plugins.remove(plugin_id);
            if self.plugin_inputs[pos].plugins.is_empty() {
                self.plugin_inputs.remove(pos);
            }
        }
    }

    /// 清除某插件在所有项目下记住的输入值和单独的设置。
    pub fn forget_all_plugin_inputs(&mut self, plugin_id: &str) {
        for entries in [&mut self.plugin_inputs, &mut self.plugin_settings] {
            entries.retain_mut(|entry| {
                entry.plugins.remove(plugin_id);
                !entry.plugins.is_empty()
            });
        }
    }

    /// 返回项目 `project` 中使用单独设置的插件，以及它们在该项目中的设置值。
    pub fn project_plugin_settings(
        &self,
        project: &Path,
    ) -> Option<&BTreeMap<String, BTreeMap<String, Json>>> {
        (self.plugin_settings.iter())
            .find(|entry| entry.project.as_deref() == Some(project))
            .map(|entry| &entry.plugins)
    }

    /// 保存插件 `plugin_id` 在项目 `project` 中的设置值，`None` 表示改用全局设置。值为空时插件
    /// 仍使用单独的设置，各项的值与全局设置相同。
    pub fn set_project_plugin_settings(
        &mut self,
        project: &Path,
        plugin_id: &str,
        values: Option<BTreeMap<String, Json>>,
    ) {
        let at = (self.plugin_settings.iter())
            .position(|entry| entry.project.as_deref() == Some(project));
        let mut plugins =
            at.map_or_else(BTreeMap::new, |at| self.plugin_settings.remove(at).plugins);
        match values {
            Some(values) => plugins.insert(plugin_id.to_owned(), values),
            None => plugins.remove(plugin_id),
        };
        if !plugins.is_empty() {
            let project = Some(project.to_path_buf());
            (self.plugin_settings).insert(0, PluginProjectInputs { project, plugins });
            self.plugin_settings.truncate(MAX_PLUGIN_INPUT_PROJECTS);
        }
    }
}
