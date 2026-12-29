//! 设置页中的插件开关、设置项和选项。

mod page;
pub(super) mod project;
mod shown;

use std::borrow::Cow;

use winc_config::{Json, plugin};

use super::inputs::{format_remembered_value, violation_message};
use super::secrets::{DOTS, SecretState};
use super::*;
use crate::app::workspace::files::{Pick, PickField};
use winc_layout::{PluginInputsListed, PluginKeyLine, PluginKeysListed, PluginValueRow};

impl App {
    pub(super) fn refresh_plugin_values(&mut self) {
        let catalog = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref());
        self.settings.listed.plugin_values = catalog
            .into_iter()
            .flat_map(|catalog| &catalog.plugins)
            .enumerate()
            .map(|(index, installed)| {
                let full = self.plugin_on(index);
                let tools_only = !full && self.plugin_tools_only(index);
                installed
                    .manifest
                    .as_ref()
                    .ok()
                    .map_or_else(Vec::new, |plugin| {
                        let serves_lsp = !plugin.language_servers.is_empty()
                            && (full || (tools_only && self.config.lsp_enabled != Some(false)));
                        plugin
                            .settings
                            .iter()
                            .map(|setting| {
                                let visible = setting.when.settings_hold(|key| {
                                    plugin
                                        .settings
                                        .iter()
                                        .find(|other| other.key == key)
                                        .map(|other| self.plugin_value_in(installed, other))
                                });
                                PluginValueRow {
                                    kind: setting.kind,
                                    title: setting.title.clone(),
                                    description: setting.description.clone(),
                                    checks: match setting.kind {
                                        plugin::SettingType::Flags => setting.options.len(),
                                        _ => 0,
                                    },
                                    lsp: serves_lsp && setting.lsp_page,
                                    visible,
                                }
                            })
                            .collect()
                    })
            })
            .collect();
        let project = self.editor.root();
        let (places, platform) = (self.discover_places(), self.discover_platform());
        self.settings.listed.plugin_project = project.map(|path| {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            t!("settings-plugin-project-name", name = name.as_ref())
        });
        self.settings.listed.plugin_inputs = catalog
            .into_iter()
            .flat_map(|catalog| &catalog.plugins)
            .map(|installed| {
                installed.manifest.as_ref().ok().map_or_else(
                    PluginInputsListed::default,
                    |plugin| {
                        if !installed.owns_values() {
                            return PluginInputsListed {
                                has_inputs: !plugin.inputs.is_empty(),
                                ..Default::default()
                            };
                        }
                        let saved = self.state.plugin_inputs(project, &plugin.id);
                        let remembered = plugin
                            .inputs
                            .iter()
                            .filter(|input| input.remember)
                            .filter_map(|input| {
                                let value = saved?.get(&input.key)?;
                                input.accepts_type(value).then(|| {
                                    (
                                        input.title.clone(),
                                        format_remembered_value(input, value, &places, platform),
                                    )
                                })
                            })
                            .collect();
                        PluginInputsListed {
                            has_inputs: !plugin.inputs.is_empty(),
                            has_rememberable: plugin.inputs.iter().any(|input| input.remember),
                            remembered,
                            confirmed: saved.is_some(),
                        }
                    },
                )
            })
            .collect();
        self.settings.listed.refresh_plugin_filter();
        self.refresh_plugin_keys();
        self.sync_plugin_page();
        if self.settings.open
            && (self.settings.selected.page() == winc_layout::SettingsPage::LanguageServices
                || self.settings_searching())
        {
            self.look_up_listed_plugin_secrets();
        }
    }

    pub(in crate::app) fn plugin_on(&self, index: usize) -> bool {
        self.plugins_enabled()
            && (self.plugins.as_ref()).and_then(|plugins| plugins.on.get(index))
                == Some(&PluginStatus::On)
    }

    /// 重新列出各插件设置页中「快捷键」一组的行。
    fn refresh_plugin_keys(&mut self) {
        let count = (self.plugins.as_ref())
            .and_then(|plugins| plugins.catalog.as_ref())
            .map_or(0, |catalog| catalog.plugins.len());
        let keys = (0..count)
            .map(|index| {
                let (off, rows) = self.plugin_page_key_rows(index);
                // 插件页的标题已是插件名称，各行去掉名称前缀。
                let name = (self.plugin_at(index))
                    .and_then(|installed| installed.manifest.as_ref().ok())
                    .map(|plugin| plugin.name.as_str());
                let prefix =
                    name.map(|name| t!("settings-keys-plugin-row", plugin = name, title = ""));
                let short = |title: Arc<str>| match prefix.as_deref() {
                    Some(prefix) if !prefix.is_empty() => {
                        (title.strip_prefix(prefix)).map_or(title.clone(), Arc::from)
                    }
                    _ => title,
                };
                let lines = (rows.into_iter())
                    .map(|(row, line)| PluginKeyLine {
                        keys: (line.keys.iter())
                            .map(|&keys| winc_keymap::keys_label(keys, winc_keymap::Os::CURRENT))
                            .collect(),
                        fixed: line.target.is_none(),
                        title: short(line.title),
                        row,
                    })
                    .collect();
                PluginKeysListed { off, lines }
            })
            .collect();
        self.settings.listed.plugin_keys = keys;
    }

    /// 该插件是否显示开关。
    pub(crate) fn plugin_has_switch(&self, index: usize) -> bool {
        self.plugins
            .as_ref()
            .and_then(|plugins| plugins.on.get(index))
            .is_some_and(|status| {
                matches!(
                    status,
                    PluginStatus::On
                        | PluginStatus::Off
                        | PluginStatus::ProjectOff
                        | PluginStatus::ProjectPending
                )
            })
    }

    /// 打开指定插件行的记住值编辑对话框。
    pub(in crate::app) fn open_plugin_inputs_edit(&mut self, index: usize) {
        let Some(plugin_id) = self
            .plugin_at(index)
            .and_then(|installed| installed.manifest.as_ref().ok())
            .map(|manifest| manifest.id.clone())
        else {
            return;
        };
        self.open_plugin_input_save(&plugin_id);
    }

    pub(in crate::app) fn plugin_setting(&self, row: Setting) -> Option<(&str, &plugin::Setting)> {
        let (installed, id, setting) = self.plugin_setting_definition(row)?;
        installed.owns_values().then_some((id, setting))
    }

    fn plugin_setting_definition(
        &self,
        setting: Setting,
    ) -> Option<(&InstalledPlugin, &str, &plugin::Setting)> {
        let Setting::PluginValue(plugin, index, kind, _) = setting else {
            return None;
        };
        let installed = self.plugin_at(plugin)?;
        let manifest = installed.manifest.as_ref().ok()?;
        let setting = manifest
            .settings
            .get(index)
            .filter(|setting| setting.kind == kind)?;
        Some((installed, &manifest.id, setting))
    }

    /// 返回设置项是否可编辑。
    pub(crate) fn plugin_value_editable(&self, row: Setting) -> bool {
        self.plugin_setting(row).is_some_and(|(id, setting)| {
            !setting.is_secret()
                || self.plugin_secret_state(id, &setting.key) != SecretState::Unavailable
        })
    }

    /// 返回机密设置行 `row` 的状态，不是机密设置时返回 `None`。
    pub(crate) fn plugin_value_secret(&self, row: Setting) -> Option<SecretState> {
        let (_, id, setting) = self.plugin_setting_definition(row)?;
        setting
            .is_secret()
            .then(|| self.plugin_secret_state(id, &setting.key))
    }

    /// 返回设置行 `row` 的恢复链接文字：机密设置、GitHub 令牌和模型服务的密钥为
    /// 「清除」。
    pub(crate) fn reset_label(&self, row: Setting) -> &'static str {
        if matches!(row, Setting::GithubToken | Setting::AiApiKey)
            || self.plugin_value_secret(row).is_some()
        {
            t!("settings-plugin-secret-clear")
        } else {
            t!("settings-reset")
        }
    }

    pub(in crate::app) fn plugin_value(&self, setting: Setting) -> Option<&Json> {
        let (installed, _, setting) = self.plugin_setting_definition(setting)?;
        Some(self.plugin_value_in(installed, setting))
    }

    pub(in crate::app) fn plugin_value_changed(&self, row: Setting) -> bool {
        self.plugin_setting(row).is_some_and(|(id, setting)| {
            if setting.is_secret() {
                return self.plugin_secret_state(id, &setting.key) == SecretState::Set;
            }
            let value = setting.value(self.saved_plugin_values(id, &setting.key));
            let default = self.plugin_value_default(id, setting);
            project::setting_differs(setting, value, default)
        })
    }

    pub(in crate::app) fn reset_plugin_value(&mut self, row: Setting) {
        self.settings_cancel_field();
        let Some((id, setting)) = self.plugin_setting(row) else {
            return;
        };
        let (id, key) = (id.to_owned(), setting.key.clone());
        if setting.is_secret() {
            if matches!(self.settings.selected, Setting::PluginReset(..)) {
                self.settings.selected = row;
            }
            self.clear_plugin_secrets(&id, vec![key]);
            return;
        }
        if !self.write_plugin_values(&id, vec![(key, None)]) {
            return;
        }
        if matches!(self.settings.selected, Setting::PluginReset(..)) {
            self.settings.selected = row;
        }
    }

    pub(in crate::app) fn reset_plugin_settings(&mut self, index: usize) {
        self.settings_cancel_field();
        let Some(installed) = self.plugin_at(index) else {
            return;
        };
        if !installed.owns_values() {
            return;
        }
        let Ok(manifest) = &installed.manifest else {
            return;
        };
        let id = manifest.id.clone();
        let keys = (manifest.settings.iter()).map(|setting| (setting.key.clone(), None));
        let keys = keys.collect();
        let own = self.own_plugin_values(&id).is_some();
        let secrets: Vec<String> = (manifest.settings.iter())
            .filter(|setting| setting.is_secret() && !own)
            .map(|setting| setting.key.clone())
            .collect();
        if !secrets.is_empty() {
            self.settings.selected = Setting::PluginHeader(index);
            self.clear_plugin_secrets(&id, secrets);
        }
        if self.write_plugin_values(&id, keys) {
            self.settings.selected = Setting::PluginHeader(index);
        }
    }

    /// 返回插件文本框或选项菜单显示的当前文字，以及 GitHub 令牌显示的文字。
    pub(crate) fn plugin_value_text(&self, setting: Setting) -> Option<String> {
        if setting == Setting::GithubToken {
            return Some(self.github_token_text());
        }
        let (installed, id, spec) = self.plugin_setting_definition(setting)?;
        if spec.is_secret() {
            let set = self.plugin_secret_state(id, &spec.key) == SecretState::Set;
            return Some(if set { DOTS } else { "" }.to_owned());
        }
        let value = self.plugin_value_in(installed, spec);
        if spec.kind == plugin::SettingType::Choice
            && let Some(text) = value.as_str()
        {
            let label = match &spec.discover {
                Some(discover) if text.is_empty() => {
                    let platform = self.discover_platform();
                    super::discover::auto_text(discover, platform, &self.discover_places())
                }
                Some(_) => self.discover_places().label(spec.label_for(text)),
                None => Cow::Borrowed(spec.label_for(text)),
            };
            return Some(label.into_owned());
        }
        Some(plugin::setting_text(value))
    }

    pub(in crate::app) fn set_plugin_value(&mut self, row: Setting, value: Json) {
        let Some((id, setting)) = self.plugin_setting(row) else {
            return;
        };
        if setting.is_secret()
            || !setting.accepts(&value)
            || setting.value(self.saved_plugin_values(id, &setting.key)) == &value
        {
            return;
        }
        let (id, key) = (id.to_owned(), setting.key.clone());
        let unchanged =
            !project::setting_differs(setting, &value, self.plugin_value_default(&id, setting));
        self.write_plugin_values(&id, vec![(key, (!unchanged).then_some(value))]);
    }

    /// 返回多选设置行 `row` 各选项的标签与是否勾选，按 `options` 的顺序排列。
    pub(crate) fn plugin_checks(&self, row: Setting) -> Vec<(String, bool)> {
        let Some((_, _, setting)) = self.plugin_setting_definition(row) else {
            return Vec::new();
        };
        let picked = self
            .plugin_value(row)
            .and_then(|value| setting.arguments(value));
        let picked = picked.unwrap_or_default();
        (setting.options.iter())
            .map(|option| {
                (
                    setting.label_for(option).to_owned(),
                    picked.contains(option),
                )
            })
            .collect()
    }

    /// 勾选或取消多选设置行 `row` 的第 `index` 个选项，写入的值按 `options` 的顺序排列。
    pub(in crate::app) fn toggle_plugin_check(&mut self, row: Setting, index: usize) {
        let Some((_, setting)) = self.plugin_setting(row) else {
            return;
        };
        let Some(option) = setting.options.get(index) else {
            return;
        };
        let picked = self
            .plugin_value(row)
            .and_then(|value| setting.arguments(value));
        let mut picked = picked.unwrap_or_default();
        match picked.iter().position(|item| item == option) {
            Some(at) => {
                picked.remove(at);
            }
            None => picked.push(option.clone()),
        }
        let chosen = setting
            .options
            .iter()
            .filter(|option| picked.contains(option));
        let value = Json::Array(chosen.cloned().map(Json::String).collect());
        (self.settings.check, self.settings.check_row) = (index, Some(row));
        self.set_plugin_value(row, value);
    }

    /// 返回选中的多选设置中键盘焦点所在的选项。焦点属于别的行或超出选项数时为第一个选项。
    pub(crate) fn plugin_check_focus(&self) -> usize {
        let selected = self.settings.selected;
        let owned = self.settings.check_row == Some(selected);
        match owned && self.settings.check < self.plugin_checks(selected).len() {
            true => self.settings.check,
            false => 0,
        }
    }

    /// 用键盘在选中的多选设置中移到上一个或下一个选项，已到首尾或选中的不是多选设置时返回
    /// `false`。焦点属于别的行或超出选项数时，焦点落在移入方向上的第一个选项。
    pub(in crate::app) fn settings_move_check(&mut self, down: bool) -> bool {
        let selected = self.settings.selected;
        let count = self.plugin_checks(selected).len();
        let owned = self.settings.check_row == Some(selected) && self.settings.check < count;
        if count > 0 && !owned {
            self.settings_enter_checks(down);
            self.settings.keyboard = true;
            self.request_redraw();
            return true;
        }
        let next = match down {
            true => self.settings.check + 1,
            false => self.settings.check.wrapping_sub(1),
        };
        if next >= count {
            return false;
        }
        self.settings.check = next;
        self.settings.keyboard = true;
        self.request_redraw();
        true
    }

    /// 用键盘移到一行之后：移到多选设置时焦点落在移入方向上的第一个选项。
    pub(in crate::app) fn settings_enter_checks(&mut self, down: bool) {
        let selected = self.settings.selected;
        let count = self.plugin_checks(selected).len();
        self.settings.check = if down { 0 } else { count.saturating_sub(1) };
        self.settings.check_row = Some(selected);
    }

    pub(super) fn apply_plugin_setting_values(
        &mut self,
        plugin_id: &str,
        updates: &[(String, Json, Option<Json>)],
    ) {
        let own = self.own_plugin_values(plugin_id).is_some();
        let updates = (updates.iter())
            .map(|(key, value, default)| {
                // 使用单独的设置时，与全局设置相同的值也不保存。
                let global = (self.config.plugins_settings.get(plugin_id))
                    .filter(|_| own)
                    .and_then(|saved| saved.get(key));
                let unchanged = global.or(default.as_ref()) == Some(value);
                (key.clone(), (!unchanged).then(|| value.clone()))
            })
            .collect();
        self.write_plugin_values(plugin_id, updates);
    }

    pub(super) fn save_plugin_values(&mut self) {
        self.refresh_plugins();
        self.save_config();
        self.request_redraw();
    }

    pub(in crate::app) fn choose_plugin_value(&mut self, row: Setting, index: usize) {
        if let Some(value) = self
            .plugin_setting(row)
            .and_then(|(_, setting)| setting.options.get(index))
            .cloned()
        {
            self.set_plugin_value(row, Json::String(value));
        }
    }

    pub(in crate::app) fn commit_plugin_field(&mut self, row: Setting) {
        let Some((id, setting)) = self.plugin_setting(row) else {
            return;
        };
        let Some((_, field)) = self.settings.editing.as_ref() else {
            return;
        };
        // 机密设置留空表示不修改，输入的内容整体替换已保存的值。
        if setting.is_secret() && field.text().is_empty() {
            self.settings_cancel_field();
            self.request_redraw();
            return;
        }
        let value = match setting.parse_input(field.text()) {
            Ok(value) => value,
            Err(violation) => {
                let message = match violation {
                    Some(violation) => {
                        violation_message(violation, &setting.constraints.pattern_message)
                    }
                    None if setting.kind == plugin::SettingType::Number => {
                        t!("settings-plugin-input-error-number").to_owned()
                    }
                    None if setting.kind == plugin::SettingType::File => t!(
                        "settings-plugin-input-error-extension",
                        extensions = setting.extensions.join(", ")
                    ),
                    None => t!("settings-plugin-invalid-value").to_owned(),
                };
                self.settings.error = Some((row, message));
                self.request_redraw();
                return;
            }
        };
        if setting.is_secret() {
            let (id, key, title) = (id.to_owned(), setting.key.clone(), setting.title.clone());
            let secret = value.as_str().unwrap_or_default().to_owned();
            self.settings_cancel_field();
            self.save_plugin_secret(&id, &key, &title, secret);
            return;
        }
        self.settings_cancel_field();
        self.set_plugin_value(row, value);
    }

    /// 是否为多行文本设置：输入时 `↩` 换行，`⌘↩` 提交。
    pub(crate) fn plugin_value_multiline(&self, row: Setting) -> bool {
        self.plugin_setting_definition(row)
            .is_some_and(|(_, _, spec)| spec.multiline)
    }

    /// 返回插件设置和 GitHub 令牌的输入框为空时显示的提示文字。
    pub(crate) fn plugin_value_placeholder(&self, row: Setting) -> Option<&str> {
        if row == Setting::GithubToken {
            return Some(self.github_token_placeholder());
        }
        let (_, id, spec) = self.plugin_setting_definition(row)?;
        if !spec.is_secret() {
            return Some(spec.placeholder.as_str());
        }
        let editing = matches!(&self.settings.editing, Some((s, _)) if *s == row);
        Some(match self.plugin_secret_state(id, &spec.key) {
            SecretState::Unavailable => t!("settings-plugin-secret-unavailable"),
            _ if editing && !spec.placeholder.is_empty() => spec.placeholder.as_str(),
            SecretState::Set if editing => DOTS,
            _ => t!("settings-plugin-secret-not-set"),
        })
    }

    /// 为文件或文件夹设置弹出本机的选择面板，从当前值所在的目录或主目录开始。
    pub(in crate::app) fn browse_plugin_setting(&mut self, row: Setting) {
        let Some((id, setting)) = self.plugin_setting(row) else {
            return;
        };
        if !setting.is_path() {
            return;
        }
        let home = std::env::home_dir();
        let current = self.plugin_value_text(row).unwrap_or_default();
        let typed = match home.as_deref().and_then(std::path::Path::to_str) {
            Some(home) => plugin::expand_home(current.trim(), home),
            None => current.trim().to_owned(),
        };
        let kind = match setting.kind {
            plugin::SettingType::Folder => plugin::InputType::Folder,
            _ => plugin::InputType::File,
        };
        let (dir, _) = super::inputs::paths::browse_start(kind, &typed, None, None);
        let dir = dir.or(home);
        let field = PickField::Setting(Box::new((row, id.to_owned(), setting.key.clone())));
        let pick = match kind {
            plugin::InputType::Folder => Pick::PluginInputFolder { field, dir },
            _ => Pick::PluginInputFile {
                field,
                dir,
                extensions: setting.extensions.clone().into(),
            },
        };
        self.settings_cancel_field();
        self.pick(pick);
    }

    /// 把选择面板返回的绝对路径写入文件或文件夹设置。期间插件重新载入，这一行已是另一项设置时
    /// 不写入。
    pub(in crate::app) fn plugin_setting_picked(
        &mut self,
        (row, id, key): (Setting, String, String),
        path: PathBuf,
    ) {
        let text = path.to_string_lossy().into_owned();
        let Some((_, setting)) = (self.plugin_setting(row))
            .filter(|(owner, setting)| *owner == id && setting.key == key)
        else {
            return;
        };
        let is_choice = setting.kind == plugin::SettingType::Choice;
        // 选项设置的路径来自「浏览…」，本机的路径不适用于项目所在的主机时不收下。
        if is_choice && !self.local_paths_apply() {
            return;
        }
        let choice = is_choice.then(|| Json::String(text.clone()));
        match choice.map_or_else(|| setting.parse_input(&text), Ok) {
            Ok(value) => {
                self.settings.error = None;
                self.set_plugin_value(row, value);
            }
            Err(_) => {
                let message = t!(
                    "settings-plugin-input-error-extension",
                    extensions = setting.extensions.join(", ")
                );
                self.settings.error = Some((row, message));
            }
        }
        self.request_redraw();
    }
}
