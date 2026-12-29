//! 只对当前项目生效的插件设置。
//!
//! 值保存在本机的状态文件中，项目目录中的配置文件不能修改插件设置。没有单独保存的项沿用全局
//! 设置，机密设置总是对所有项目生效。

use std::borrow::Cow;

use winc_config::{Config, State};

use super::super::contributions::setting_values;
use super::*;

/// 设置项当前值 `value` 相对回退值 `default` 是否有变化；多选按实际代入的选项比较。
pub(super) fn setting_differs(setting: &plugin::Setting, value: &Json, default: &Json) -> bool {
    if setting.kind == plugin::SettingType::Flags {
        setting.arguments(value) != setting.arguments(default)
    } else {
        value != default
    }
}

/// 返回插件设置换成在项目 `root` 中生效的值之后的配置。
pub(in crate::app::plugins) fn config<'a>(
    config: &'a Config,
    state: &State,
    root: Option<&Path>,
) -> Cow<'a, Config> {
    let Some(plugins) = root.and_then(|root| state.project_plugin_settings(root)) else {
        return Cow::Borrowed(config);
    };
    let mut merged = config.clone();
    for (id, values) in plugins {
        let saved = merged.plugins_settings.entry(id.clone()).or_default();
        saved.extend(values.clone());
    }
    Cow::Owned(merged)
}

impl App {
    /// 返回插件设置换成在当前项目中生效的值之后的配置。
    pub(in crate::app::plugins) fn project_plugin_config(&self) -> Cow<'_, Config> {
        config(&self.config, &self.state, self.editor.root())
    }

    /// 返回插件 `id` 在当前项目中单独保存的值，使用全局设置时为 `None`。
    pub(in crate::app::plugins) fn own_plugin_values(
        &self,
        id: &str,
    ) -> Option<&BTreeMap<String, Json>> {
        (self.state.project_plugin_settings(self.editor.root()?)?).get(id)
    }

    /// 返回插件 `id` 的设置 `key` 应从中读取的已保存的值：项目单独保存了这一项时为项目的值。
    pub(in crate::app::plugins) fn saved_plugin_values(
        &self,
        id: &str,
        key: &str,
    ) -> Option<&BTreeMap<String, Json>> {
        (self.own_plugin_values(id))
            .filter(|values| values.contains_key(key))
            .or_else(|| self.config.plugins_settings.get(id))
    }

    /// 返回设置 `setting` 的当前值。`installed` 不是生效的安装时为默认值。
    pub(super) fn plugin_value_in<'a>(
        &'a self,
        installed: &'a InstalledPlugin,
        setting: &'a plugin::Setting,
    ) -> &'a Json {
        let id = (installed.manifest.as_ref().ok())
            .filter(|_| installed.owns_values())
            .map(|manifest| manifest.id.as_str());
        setting.value(id.and_then(|id| self.saved_plugin_values(id, &setting.key)))
    }

    /// 返回恢复默认后 `setting` 的值：使用单独的设置时为全局设置的值。
    pub(super) fn plugin_value_default<'a>(
        &'a self,
        id: &str,
        setting: &'a plugin::Setting,
    ) -> &'a Json {
        let own = self.own_plugin_values(id).is_some();
        setting.value(own.then(|| self.config.plugins_settings.get(id)).flatten())
    }

    /// 返回插件 `manifest` 各设置当前值的文字。
    pub(in crate::app::plugins) fn plugin_setting_texts(
        &self,
        manifest: &plugin::Plugin,
    ) -> BTreeMap<String, String> {
        let config = self.project_plugin_config();
        setting_values(manifest, config.plugins_settings.get(&manifest.id)).0
    }

    /// 插件 `manifest` 的设置能否恢复默认。使用单独的设置时不计机密设置。
    pub(in crate::app::plugins) fn plugin_settings_changed(
        &self,
        manifest: &plugin::Plugin,
    ) -> bool {
        let own = self.own_plugin_values(&manifest.id).is_some();
        manifest.settings.iter().any(|setting| {
            if setting.is_secret() {
                let state = self.plugin_secret_state(&manifest.id, &setting.key);
                return !own && state == SecretState::Set;
            }
            let value = setting.value(self.saved_plugin_values(&manifest.id, &setting.key));
            let default = self.plugin_value_default(&manifest.id, setting);
            setting_differs(setting, value, default)
        })
    }

    /// 第 `index` 个插件在当前项目中是否使用单独的设置。
    pub(in crate::app) fn plugin_settings_own(&self, index: usize) -> bool {
        (self.settings.listed.plugin_details_page.get(index)).is_some_and(|page| page.own)
    }

    /// 设置第 `index` 个插件在当前项目中是否使用单独的设置。关闭时清除项目的值。
    pub(in crate::app) fn set_plugin_settings_own(&mut self, index: usize, on: bool) {
        let Some(id) = (self.plugin_at(index))
            .filter(|installed| installed.owns_values())
            .and_then(|installed| installed.manifest.as_ref().ok())
            .map(|manifest| manifest.id.clone())
        else {
            return;
        };
        if on != self.own_plugin_values(&id).is_some() {
            self.settings_cancel_field();
            self.save_own_plugin_values(&id, on.then(BTreeMap::new));
        }
    }

    /// 写入插件 `id` 的设置，值为 `None` 的项恢复默认。项目使用单独的设置时写入项目的值，否则
    /// 写入全局设置。返回是否有改动。
    pub(super) fn write_plugin_values(
        &mut self,
        id: &str,
        updates: Vec<(String, Option<Json>)>,
    ) -> bool {
        let own = self.own_plugin_values(id);
        let project = own.is_some();
        let old = own.or_else(|| self.config.plugins_settings.get(id));
        let mut values = old.cloned().unwrap_or_default();
        for (key, value) in updates {
            match value {
                Some(value) => values.insert(key, value),
                None => values.remove(&key),
            };
        }
        if old.map_or(values.is_empty(), |old| *old == values) {
            return false;
        }
        if project {
            self.save_own_plugin_values(id, Some(values));
            return true;
        }
        if values.is_empty() {
            self.config.plugins_settings.remove(id);
        } else {
            self.config.plugins_settings.insert(id.to_owned(), values);
        }
        self.save_plugin_values();
        true
    }

    /// 保存插件 `id` 在当前项目中的值并同步到其他窗口，`None` 表示改用全局设置。
    fn save_own_plugin_values(&mut self, id: &str, values: Option<BTreeMap<String, Json>>) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let id = id.to_owned();
        self.update_state(move |state| state.set_project_plugin_settings(&root, &id, values));
        self.link
            .shared
            .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
        self.refresh_plugins();
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_values_survive_a_restart_and_apply_to_their_project_only() {
        let values = |text: &str| Json::parse(text).unwrap().as_object().cloned().unwrap();
        let mut saved = Config::default();
        let global = values(r#"{"mode": "fast", "level": 2}"#);
        saved.plugins_settings.insert("acme.a".into(), global);
        let mut state = State::default();
        let own = values(r#"{"mode": "slow"}"#);
        state.set_project_plugin_settings(Path::new("/one"), "acme.a", Some(own));
        let state = State::parse(&state.to_json());
        let applied = |root| {
            let config = config(&saved, &state, Some(Path::new(root)));
            Json::Object(config.plugins_settings["acme.a"].clone()).compact()
        };
        assert_eq!(applied("/one"), r#"{"level":2,"mode":"slow"}"#);
        assert_eq!(applied("/two"), r#"{"level":2,"mode":"fast"}"#);
    }
}
