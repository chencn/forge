//! 从 Git 安装的插件的更新检查记录在状态文件中的读写。

use std::collections::BTreeMap;

use super::State;
use crate::json::Json;

/// 检查失败原因保存的最大字符数。
const MAX_ERROR_CHARS: usize = 500;

/// 一个插件最近一次更新检查的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PluginUpdate {
    /// 远端默认分支最近一次成功读到的提交号。
    pub remote: Option<String>,
    /// 最近一次检查失败的原因，成功检查后清除。
    pub error: Option<String>,
    /// 远端提交 `inspected` 中插件清单的版本，未能读取时为 `None`。
    pub version: Option<String>,
    /// 读取 `version` 时插件清单文件的 Git 对象号，远端提交中没有清单时为 `None`。对象号不变时
    /// 沿用版本，读不出版本的对象不再读取。
    pub manifest: Option<String>,
    /// 最近一次查看插件清单的远端提交号。与 `remote` 相同时 `version` 是远端最新的版本。
    pub inspected: Option<String>,
}

/// 插件更新检查的时间和各插件的结果。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PluginUpdates {
    /// 最近一次开始检查的时刻（自 Unix 纪元起的秒数）。
    checked: Option<u64>,
    /// 按插件标识保存的结果。
    plugins: BTreeMap<String, PluginUpdate>,
}

fn valid_commit(commit: &str) -> bool {
    (4..=64).contains(&commit.len()) && commit.bytes().all(|b| b.is_ascii_hexdigit())
}

fn short_error(error: &str) -> String {
    error.trim().chars().take(MAX_ERROR_CHARS).collect()
}

/// 从状态文件的根对象读出 `pluginUpdates`。
pub(super) fn read_plugin_updates(root: &BTreeMap<String, Json>) -> PluginUpdates {
    let Some(item) = root.get("pluginUpdates") else {
        return PluginUpdates::default();
    };
    let checked = item
        .get("checked")
        .and_then(Json::as_number)
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0 && seconds.fract() == 0.0)
        .map(|seconds| seconds as u64);
    let plugins = item
        .get("plugins")
        .and_then(Json::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(id, item)| {
            if !crate::plugin::valid_id(id) {
                return None;
            }
            let remote = item
                .get("remote")
                .and_then(Json::as_str)
                .filter(|commit| valid_commit(commit))
                .map(str::to_owned);
            let error = item
                .get("error")
                .and_then(Json::as_str)
                .filter(|error| !error.trim().is_empty())
                .map(short_error);
            let text = |key: &str, valid: fn(&str) -> bool| {
                item.get(key)
                    .and_then(Json::as_str)
                    .filter(|text| remote.is_some() && valid(text))
                    .map(str::to_owned)
            };
            let version = text("version", crate::plugin::valid_version);
            let manifest = text("manifest", valid_commit);
            // 没有记下查看过的提交时，版本按原有的含义属于远端提交 `remote`。
            let inspected =
                text("inspected", valid_commit).or_else(|| version.as_ref().and(remote.clone()));
            (remote.is_some() || error.is_some()).then(|| {
                let update = PluginUpdate {
                    remote,
                    error,
                    version,
                    manifest,
                    inspected,
                };
                (id.clone(), update)
            })
        })
        .collect();
    PluginUpdates { checked, plugins }
}

/// 返回 `pluginUpdates` 在状态文件中的 JSON 表示。
pub(super) fn plugin_updates_json(updates: &PluginUpdates) -> Option<Json> {
    if updates.checked.is_none() && updates.plugins.is_empty() {
        return None;
    }
    let mut fields = Vec::new();
    if let Some(checked) = updates.checked {
        fields.push(("checked", Json::Number(checked as f64)));
    }
    if !updates.plugins.is_empty() {
        let plugins = updates.plugins.iter().map(|(id, update)| {
            let mut item = Vec::new();
            if let Some(remote) = &update.remote {
                item.push(("remote", Json::String(remote.clone())));
            }
            if let Some(error) = &update.error {
                item.push(("error", Json::String(error.clone())));
            }
            for (key, value) in [
                ("version", &update.version),
                ("manifest", &update.manifest),
                ("inspected", &update.inspected),
            ] {
                if let Some(value) = value {
                    item.push((key, Json::String(value.clone())));
                }
            }
            (id.as_str(), Json::object(item))
        });
        fields.push(("plugins", Json::object(plugins)));
    }
    Some(Json::object(fields))
}

impl State {
    /// 返回最近一次开始检查插件更新的时刻（自 Unix 纪元起的秒数）。
    pub fn plugin_updates_checked(&self) -> Option<u64> {
        self.plugin_updates.checked
    }

    /// 距上次检查已满 `interval` 秒时把检查时刻记为 `now` 并返回 `true`，否则不修改并返回
    /// `false`。记录的时刻晚于 `now`（系统时间被调回）时同样视为已满。
    pub fn claim_plugin_update_check(&mut self, now: u64, interval: u64) -> bool {
        let due = self
            .plugin_updates
            .checked
            .is_none_or(|checked| checked > now || now - checked >= interval);
        if due {
            self.plugin_updates.checked = Some(now);
        }
        due
    }

    /// 返回插件 `id` 最近一次更新检查的结果。
    pub fn plugin_update(&self, id: &str) -> Option<&PluginUpdate> {
        self.plugin_updates.plugins.get(id)
    }

    /// 记录插件 `id` 的检查结果：成功时保存远端提交号并清除失败原因，失败时保留此前读到的
    /// 提交号并保存原因。此前读到的清单版本与对象号保留。
    pub fn record_plugin_update(&mut self, id: &str, result: Result<&str, &str>) {
        if !crate::plugin::valid_id(id) {
            return;
        }
        match result {
            Ok(remote) if valid_commit(remote) => {
                let entry = (self.plugin_updates.plugins)
                    .entry(id.to_owned())
                    .or_default();
                entry.remote = Some(remote.to_owned());
                entry.error = None;
            }
            Ok(_) => {}
            Err(error) => {
                let entry = self
                    .plugin_updates
                    .plugins
                    .entry(id.to_owned())
                    .or_default();
                entry.error = Some(short_error(error)).filter(|error| !error.is_empty());
                if entry.remote.is_none() && entry.error.is_none() {
                    self.plugin_updates.plugins.remove(id);
                }
            }
        }
    }

    /// 记下远端提交 `remote` 中插件 `id` 的清单对象号 `manifest` 与版本 `version`。记录的远端
    /// 提交号不是 `remote` 时不修改。无效的对象号和版本记为 `None`。
    pub fn set_plugin_update_manifest(
        &mut self,
        id: &str,
        remote: &str,
        manifest: Option<&str>,
        version: Option<&str>,
    ) {
        if let Some(update) = self.plugin_updates.plugins.get_mut(id)
            && update.remote.as_deref() == Some(remote)
        {
            update.inspected = Some(remote.to_owned());
            update.manifest = manifest.filter(|oid| valid_commit(oid)).map(str::to_owned);
            update.version = (version.filter(|v| crate::plugin::valid_version(v)))
                .filter(|_| update.manifest.is_some())
                .map(str::to_owned);
        }
    }

    /// 删除插件 `id` 的更新检查结果。
    pub fn forget_plugin_update(&mut self, id: &str) {
        self.plugin_updates.plugins.remove(id);
    }
}
