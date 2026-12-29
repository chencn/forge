//! 插件声明式模态对话框的收集、构建、应用、命令触发与生命周期维护。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use winc_config::Json;
use winc_config::plugin::{
    self, DialogButtonRow, DialogField, DialogFooterButton, Input, InputType, Platforms,
    SettingType,
};
use winc_i18n::t;

use super::contributions::Contributions;
use super::inputs::{
    PluginFieldKind, PluginInputDialog, PluginInputField, PluginInputMode, ResolvedInput,
    initial_value, input_default, input_field, same_as_initial, validate_field,
    validate_field_value,
};
use super::interface::{Conditions, OwnedPluginTarget, PluginTarget, add_patterns};
use super::platforms::matches_platform;
use super::secrets;
use super::*;
use winc_keymap::Action;
use winc_layout::{
    PluginInputFooterSpec, PluginInputGroupSpec, PluginInputLayout, PluginInputPart,
    PluginInputRowSpec,
};
use winc_theme::{DIALOG_BUTTON_PAD, DIALOG_BUTTON_W};

/// 对话框命令按钮解析后的执行目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DialogCommandTarget {
    /// 内置动作。
    Action(Action),
    /// 安装或卸载命令行工具动作，附带当前系统是否支持。
    ShellAction(Action, bool),
    /// 插件命令的完整标识。
    Command(String),
}

impl DialogCommandTarget {
    fn resolve(command: &str, all: &Contributions) -> Option<Self> {
        if all.command_ids.contains_key(command) {
            return Some(Self::Command(command.to_owned()));
        }
        Action::from_id(command).map(|action| match action {
            Action::InstallShellCommand | Action::UninstallShellCommand => {
                Self::ShellAction(action, crate::shell_command::placement().is_some())
            }
            _ => Self::Action(action),
        })
    }
}

/// 合并到当前窗口贡献中的插件声明式对话框。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PluginDialog {
    /// 所属插件标识。
    pub(crate) plugin_id: String,
    /// 带 `dialog:` 前缀的完整对话框标识。
    pub(crate) id: String,
    /// 插件显示名称。
    pub(crate) source: Arc<str>,
    /// 清单中的对话框声明。
    pub(crate) dialog: plugin::Dialog,
    /// 对话框引用的设置项声明，按键索引。
    pub(crate) settings: BTreeMap<String, plugin::Setting>,
    /// 对话框引用的运行时输入声明，按键索引。
    pub(crate) inputs: BTreeMap<String, plugin::Input>,
    /// 对话框适用的系统。
    pub(in crate::app) platforms: Platforms,
    /// 内容区按钮行解析后的目标，键为 `dialog.fields` 中的下标。
    pub(crate) row_targets: BTreeMap<usize, DialogCommandTarget>,
    /// 底部左侧可选按钮解析后的目标。
    pub(crate) footer_left_target: Option<DialogCommandTarget>,
    /// 底部右侧各命令按钮解析后的目标，键为 `dialog.footer.right` 中的下标。
    pub(crate) footer_right_targets: BTreeMap<usize, DialogCommandTarget>,
}

impl PluginDialog {
    /// 把各行条件中 `projectFiles` 的路径加入需要检查的集合。
    pub(super) fn add_patterns(&self, patterns: &mut BTreeSet<String>) {
        for field in &self.dialog.fields {
            add_patterns(patterns, field.when());
        }
    }
}

/// 对话框字段对应的内容区行及其条件。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DialogRow {
    /// 该行在 `dialog.fields` 中的下标。
    raw: usize,
    /// 除 `values` 以外的条件是否成立。
    holds: bool,
}

/// 对话框底部按钮执行的操作。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DialogFooterAction {
    /// 校验并应用当前值，保持对话框打开。
    Apply,
    /// 校验并应用当前值，关闭对话框后执行命令。
    Command(DialogCommandTarget),
}

/// 对话框底部的一个自定义按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DialogFooterItem {
    /// 按钮显示的标题。
    pub(crate) title: String,
    /// 点击或按键时执行的操作。
    pub(crate) action: DialogFooterAction,
    /// 是否为主按钮（右侧最后一个按钮）。
    pub(crate) primary: bool,
}

/// 对话框内容区的一个分组。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DialogGroup {
    /// 分组标题。
    pub(crate) title: String,
    /// 分组副标题。
    pub(crate) subtitle: String,
    /// 起始行下标（含）。
    pub(crate) start: usize,
    /// 结束行下标（不含）。
    pub(crate) end: usize,
}

/// 声明式对话框模式的附加状态。
#[derive(Debug, Clone)]
pub(crate) struct PluginDialogState {
    /// 带 `dialog:` 前缀的完整对话框标识。
    pub(crate) dialog_id: String,
    /// 标题下方的说明文字。
    pub(crate) description: String,
    /// 打开对话框时的命令触发目标。
    pub(crate) target: OwnedPluginTarget,
    /// 内容区分组列表。
    pub(crate) groups: Vec<DialogGroup>,
    /// 底部是否存在紧跟关闭按钮的左侧自定义按钮。
    pub(crate) footer_has_left: bool,
    /// 底部所有自定义按钮，按从左到右排列。
    pub(crate) footer: Vec<DialogFooterItem>,
    /// 主按钮在 `footer` 中的下标，右侧按钮为空时为 `None`。
    pub(crate) primary: Option<usize>,
    /// 与对话框字段一一对应的行条件。
    pub(crate) rows: Vec<DialogRow>,
    /// 构建对话框时所依据的清单定义，用于变更校验。
    pub(crate) definition: Box<PluginDialog>,
}

struct AppliedDialog {
    plugin_id: String,
    target: OwnedPluginTarget,
    resolved_inputs: BTreeMap<String, ResolvedInput>,
}

#[derive(Clone, Copy)]
enum FieldScope {
    Global,
    Project,
}

/// 收集全部已启用插件的声明式对话框，并校验其按钮引用的命令是否存在。
pub(super) fn collect<'a>(
    plugins: impl Iterator<Item = (usize, &'a InstalledPlugin, &'a Plugin)>,
    all: &Contributions,
    notes: &mut [Vec<String>],
) -> (Vec<PluginDialog>, BTreeMap<String, usize>) {
    let mut dialogs = Vec::new();
    let mut dialog_ids = BTreeMap::new();
    for (index, _, plugin) in plugins {
        let source = Arc::<str>::from(plugin.name.as_str());
        for dialog in &plugin.dialogs {
            let missing = |key: &str, command: &str| {
                let entry = ("dialogs", dialog.entry, dialog.id.as_str());
                super::interface::unknown_target(entry, key, command)
            };
            let mut valid = true;
            let mut row_targets = BTreeMap::new();
            for (row_index, field) in dialog.fields.iter().enumerate() {
                if let DialogField::Button(row) = field {
                    if let Some(target) = DialogCommandTarget::resolve(&row.command, all) {
                        row_targets.insert(row_index, target);
                    } else {
                        let key = format!("fields[{}].command", row_index + 1);
                        notes[index].push(missing(&key, &row.command));
                        valid = false;
                    }
                }
            }
            let mut footer_left_target = None;
            if let Some(DialogFooterButton::Command { command, .. }) = &dialog.footer.left {
                if let Some(target) = DialogCommandTarget::resolve(command, all) {
                    footer_left_target = Some(target);
                } else {
                    notes[index].push(missing("footer.left.command", command));
                    valid = false;
                }
            }
            let mut footer_right_targets = BTreeMap::new();
            for (btn_index, button) in dialog.footer.right.iter().enumerate() {
                if let DialogFooterButton::Command { command, .. } = button {
                    if let Some(target) = DialogCommandTarget::resolve(command, all) {
                        footer_right_targets.insert(btn_index, target);
                    } else {
                        let key = format!("footer.right[{}].command", btn_index + 1);
                        notes[index].push(missing(&key, command));
                        valid = false;
                    }
                }
            }
            if !valid {
                continue;
            }
            let mut settings = BTreeMap::new();
            let mut inputs = BTreeMap::new();
            for field in &dialog.fields {
                match field {
                    DialogField::Setting(key, _) => {
                        if let Some(setting) = plugin.settings.iter().find(|s| &s.key == key) {
                            settings.insert(key.clone(), setting.clone());
                        }
                    }
                    DialogField::Input(key, _) => {
                        if let Some(input) = plugin.inputs.iter().find(|i| &i.key == key) {
                            inputs.insert(key.clone(), input.clone());
                        }
                    }
                    DialogField::Button(_) => {}
                }
            }
            let id = format!("dialog:{}.{}", plugin.id, dialog.id);
            dialog_ids.insert(id.clone(), dialogs.len());
            dialogs.push(PluginDialog {
                plugin_id: plugin.id.clone(),
                id,
                source: Arc::clone(&source),
                dialog: dialog.clone(),
                settings,
                inputs,
                platforms: dialog.platforms,
                row_targets,
                footer_left_target,
                footer_right_targets,
            });
        }
    }
    (dialogs, dialog_ids)
}

pub(super) fn setting_to_input(setting: &plugin::Setting) -> Input {
    let kind = match setting.kind {
        SettingType::String => InputType::Text,
        SettingType::Boolean => InputType::Boolean,
        SettingType::Number => InputType::Number,
        SettingType::Choice => InputType::Choice,
        SettingType::Flags => InputType::Flags,
        SettingType::File => InputType::File,
        SettingType::Folder => InputType::Folder,
        SettingType::Secret => InputType::Secret,
    };
    Input {
        key: setting.key.clone(),
        title: setting.title.clone(),
        description: setting.description.clone(),
        kind,
        default: Some(setting.default.clone()),
        required: false,
        remember: false,
        placeholder: setting.placeholder.clone(),
        constraints: setting.constraints.clone(),
        options: setting.options.clone(),
        option_labels: setting.option_labels.clone(),
        extensions: setting.extensions.clone(),
        flag: setting.flag.clone(),
        discover: setting.discover.clone(),
    }
}

fn build_setting_field(
    setting: &plugin::Setting,
    saved: Option<&BTreeMap<String, Json>>,
) -> PluginInputField {
    let mut field = PluginInputField::new(
        PluginFieldKind::Setting,
        setting_to_input(setting),
        Some(setting.value(saved)),
        Some(setting.default.clone()),
        setting.is_path(),
    );
    if setting.multiline {
        field = field.into_multiline();
    }
    validate_field(&mut field, None);
    field
}

fn build_button_field(row: &DialogButtonRow, target: DialogCommandTarget) -> PluginInputField {
    let spec = Input {
        key: String::new(),
        title: row.title.clone(),
        description: row.description.clone(),
        kind: InputType::Text,
        default: None,
        required: false,
        remember: false,
        placeholder: String::new(),
        constraints: plugin::Constraints::default(),
        options: Vec::new(),
        option_labels: Vec::new(),
        extensions: Vec::new(),
        flag: None,
        discover: None,
    };
    let kind = PluginFieldKind::Button {
        label: row.label.clone(),
        target,
    };
    PluginInputField::new(kind, spec, None, None, false)
}

/// 多行输入框显示的行数：按文字中的行数增长，最少两行，最多六行。
pub(super) fn field_lines(field: &PluginInputField) -> usize {
    if field.spec.kind == InputType::Flags {
        field.spec.options.len()
    } else if field.text.is_multiline() {
        field.text.text().split('\n').count().clamp(2, 6)
    } else {
        1
    }
}

fn project_subtitle(project: Option<&Path>) -> String {
    match project {
        Some(path) => {
            let name = path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy();
            t!("settings-plugin-project-name", name = name.as_ref())
        }
        None => t!("settings-plugin-project-none").to_owned(),
    }
}

fn build_footer(plugin_dialog: &PluginDialog) -> (bool, Vec<DialogFooterItem>, Option<usize>) {
    let mut items = Vec::new();
    let mut has_left = false;
    if let Some(left) = &plugin_dialog.dialog.footer.left {
        match left {
            DialogFooterButton::Apply { title } => {
                items.push(DialogFooterItem {
                    title: title
                        .clone()
                        .unwrap_or_else(|| t!("settings-plugin-dialog-apply").to_owned()),
                    action: DialogFooterAction::Apply,
                    primary: false,
                });
                has_left = true;
            }
            DialogFooterButton::Command { title, .. } => {
                if let Some(target) = plugin_dialog.footer_left_target.clone() {
                    items.push(DialogFooterItem {
                        title: title.clone(),
                        action: DialogFooterAction::Command(target),
                        primary: false,
                    });
                    has_left = true;
                }
            }
        }
    }
    let right_start = items.len();
    for (index, button) in plugin_dialog.dialog.footer.right.iter().enumerate() {
        match button {
            DialogFooterButton::Apply { title } => {
                items.push(DialogFooterItem {
                    title: title
                        .clone()
                        .unwrap_or_else(|| t!("settings-plugin-dialog-apply").to_owned()),
                    action: DialogFooterAction::Apply,
                    primary: false,
                });
            }
            DialogFooterButton::Command { title, .. } => {
                if let Some(target) = plugin_dialog.footer_right_targets.get(&index).cloned() {
                    items.push(DialogFooterItem {
                        title: title.clone(),
                        action: DialogFooterAction::Command(target),
                        primary: false,
                    });
                }
            }
        }
    }
    let primary = if items.len() > right_start {
        let last = items.len() - 1;
        items[last].primary = true;
        Some(last)
    } else {
        None
    };
    (has_left, items, primary)
}

impl App {
    /// 打开当前窗口贡献中下标为 `index` 的声明式对话框。
    pub(in crate::app) fn open_plugin_dialog(
        &mut self,
        index: usize,
        target: PluginTarget<'_>,
    ) -> bool {
        let Some(plugin_dialog) = self.plugin_dialogs().get(index).cloned() else {
            return false;
        };
        let owned_target = OwnedPluginTarget::from_target(target);
        let context = self.plugin_command_context_at(target);
        if !matches_platform(plugin_dialog.platforms, context.platform()) {
            return false;
        }
        let (fields, state, project, base_dir) =
            self.build_plugin_dialog_parts(&plugin_dialog, owned_target);
        self.show_plugin_input_dialog(
            plugin_dialog.plugin_id.clone(),
            plugin_dialog.source.to_string(),
            plugin_dialog.dialog.title.clone(),
            PluginInputMode::Dialog(Box::new(state)),
            project,
            base_dir,
            fields,
            false,
            false,
        );
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            dialog.refresh_rows();
        }
        let owner = self.input_plugin_manifest(&plugin_dialog.plugin_id);
        self.look_up_plugin_secrets(owner.and_then(secrets::secret_owner));
        self.plugin_secrets_changed();
        true
    }

    /// 返回对话框第 `raw` 行除 `values` 以外的条件是否成立。
    fn dialog_row_holds(
        &self,
        plugin_dialog: &PluginDialog,
        raw: usize,
        target: PluginTarget<'_>,
    ) -> bool {
        let Some(when) = plugin_dialog.dialog.fields.get(raw).map(DialogField::when) else {
            return false;
        };
        if when.languages.is_none()
            && when.extensions.is_none()
            && when.file_names.is_none()
            && when.project_files.is_none()
            && when.git_hosts.is_none()
            && when.settings.is_none()
            && when.remote.is_none()
            && when.platforms.is_none()
        {
            return true;
        }
        let Some(plugin) = self.input_plugin_manifest(&plugin_dialog.plugin_id) else {
            return false;
        };
        let platform = self.plugin_command_context_at(target).platform();
        Conditions::of(when, plugin, &self.config).matches(&self.interface_input(target, platform))
    }

    /// 重新求值打开的声明式对话框各行除 `values` 以外的条件，再更新隐藏状态。
    fn update_plugin_dialog_rows(&mut self) {
        let holds: Option<Vec<bool>> = self.overlays.plugin_input.as_ref().and_then(|dialog| {
            let PluginInputMode::Dialog(state) = &dialog.mode else {
                return None;
            };
            let target = state.target.as_target();
            Some(
                state
                    .rows
                    .iter()
                    .map(|row| self.dialog_row_holds(&state.definition, row.raw, target))
                    .collect(),
            )
        });
        let Some(holds) = holds else {
            return;
        };
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            if let PluginInputMode::Dialog(state) = &mut dialog.mode {
                for (row, holds) in state.rows.iter_mut().zip(holds) {
                    row.holds = holds;
                }
            }
            dialog.refresh_rows();
        }
    }

    fn build_plugin_dialog_parts(
        &self,
        plugin_dialog: &PluginDialog,
        owned_target: OwnedPluginTarget,
    ) -> (
        Vec<PluginInputField>,
        PluginDialogState,
        Option<PathBuf>,
        Option<PathBuf>,
    ) {
        let context = self.plugin_command_context_at(owned_target.as_target());
        let project = context.root().map(Path::to_path_buf);
        let base_dir = context
            .root()
            .or_else(|| context.file_dir())
            .map(Path::to_path_buf);
        let settings_text = self.plugin_settings_text(&plugin_dialog.plugin_id);
        let saved_inputs = project.as_deref().and_then(|root| {
            self.state
                .plugin_inputs(Some(root), &plugin_dialog.plugin_id)
        });

        let mut leading = Vec::new();
        let mut global_rows = Vec::new();
        let mut project_rows = Vec::new();
        let mut last_scope = None;
        for (raw_index, entry) in plugin_dialog.dialog.fields.iter().enumerate() {
            let row = DialogRow {
                raw: raw_index,
                holds: self.dialog_row_holds(plugin_dialog, raw_index, owned_target.as_target()),
            };
            match entry {
                DialogField::Setting(key, _) => {
                    if let Some(setting) = plugin_dialog.settings.get(key) {
                        global_rows.push((
                            build_setting_field(
                                setting,
                                self.saved_plugin_values(&plugin_dialog.plugin_id, &setting.key),
                            ),
                            row,
                        ));
                        last_scope = Some(FieldScope::Global);
                    }
                }
                DialogField::Input(key, _) => {
                    if let Some(input) = plugin_dialog.inputs.get(key) {
                        let default = input_default(input, &settings_text, &context);
                        let field = input_field(input, saved_inputs, base_dir.as_deref(), default);
                        project_rows.push((field, row));
                        last_scope = Some(FieldScope::Project);
                    }
                }
                DialogField::Button(button) => {
                    if let Some(target) = plugin_dialog.row_targets.get(&raw_index).cloned() {
                        let field = (build_button_field(button, target), row);
                        match last_scope {
                            None => leading.push(field),
                            Some(FieldScope::Global) => global_rows.push(field),
                            Some(FieldScope::Project) => project_rows.push(field),
                        }
                    }
                }
            }
        }

        let mut fields = leading;
        let mut groups = Vec::new();
        if !global_rows.is_empty() {
            let start = fields.len();
            let own = self.own_plugin_values(&plugin_dialog.plugin_id).is_some();
            let (title, subtitle) = match own {
                true => (
                    t!("settings-plugin-own-title"),
                    t!("settings-plugin-own-scope"),
                ),
                false => (
                    t!("settings-plugin-global"),
                    t!("settings-plugin-global-scope"),
                ),
            };
            fields.extend(global_rows);
            groups.push(DialogGroup {
                title: title.to_owned(),
                subtitle: subtitle.to_owned(),
                start,
                end: fields.len(),
            });
        }
        if !project_rows.is_empty() {
            let start = fields.len();
            fields.extend(project_rows);
            groups.push(DialogGroup {
                title: t!("settings-plugin-dialog-project").to_owned(),
                subtitle: project_subtitle(project.as_deref()),
                start,
                end: fields.len(),
            });
        }
        let (fields, rows): (Vec<_>, Vec<_>) = fields.into_iter().unzip();

        let (footer_has_left, footer, primary) = build_footer(plugin_dialog);
        let state = PluginDialogState {
            dialog_id: plugin_dialog.id.clone(),
            description: plugin_dialog.dialog.description.clone(),
            target: owned_target,
            groups,
            footer_has_left,
            footer,
            primary,
            rows,
            definition: Box::new(plugin_dialog.clone()),
        };
        (fields, state, project, base_dir)
    }

    fn plugin_settings_text(&self, plugin_id: &str) -> BTreeMap<String, String> {
        let Some(manifest) = self.input_plugin_manifest(plugin_id) else {
            return BTreeMap::new();
        };
        self.plugin_setting_texts(manifest)
    }

    /// 计算声明式对话框模式的布局，使用调用方提供的文字测量函数避免重复借用字体缓存。
    pub(super) fn compute_plugin_dialog_layout(
        &self,
        dialog: &PluginInputDialog,
        state: &PluginDialogState,
        mut measure: impl FnMut(&str) -> f32,
    ) -> PluginInputLayout {
        let mut button_width = |text: &str| {
            (measure(text) + 2.0 * DIALOG_BUTTON_PAD)
                .max(DIALOG_BUTTON_W)
                .ceil()
        };
        let specs: Vec<PluginInputRowSpec> = dialog
            .fields
            .iter()
            .map(|field| PluginInputRowSpec {
                browse: field.browse,
                lines: field_lines(field),
                hidden: field.hidden,
                has_description: !field.spec.description.is_empty(),
                has_error: field.visible_error().is_some() || field.missing.is_some(),
                button_width: match &field.kind {
                    PluginFieldKind::Button { label, .. } => Some(button_width(label)),
                    _ => None,
                },
                check_left: false,
            })
            .collect();
        let groups: Vec<PluginInputGroupSpec> = state
            .groups
            .iter()
            .map(|group| PluginInputGroupSpec {
                start: group.start,
                end: group.end,
            })
            .collect();
        let left_width = state
            .footer_has_left
            .then(|| state.footer.first().map(|item| button_width(&item.title)))
            .flatten();
        let right_start = usize::from(state.footer_has_left);
        let right_widths: Vec<f32> = state
            .footer
            .iter()
            .skip(right_start)
            .map(|item| button_width(&item.title))
            .collect();
        let footer = PluginInputFooterSpec {
            close_width: button_width(t!("common-close")),
            left_width,
            right_widths,
        };
        PluginInputLayout::compute_dialog(
            self.layout.window,
            &specs,
            &groups,
            !state.description.is_empty(),
            &footer,
            dialog.scroll,
        )
    }

    /// 返回对话框中某个命令目标当前是否可用。
    pub(crate) fn dialog_target_available(
        &self,
        target: &DialogCommandTarget,
        at: &OwnedPluginTarget,
    ) -> bool {
        self.dialog_command_available(target, at.as_target())
    }

    pub(super) fn dialog_command_available(
        &self,
        target: &DialogCommandTarget,
        at: PluginTarget<'_>,
    ) -> bool {
        match target {
            DialogCommandTarget::Action(action) => self.action_available(*action),
            DialogCommandTarget::ShellAction(_, available) => *available,
            DialogCommandTarget::Command(id) => self.dialog_command_index(id, at).is_some(),
        }
    }

    pub(in crate::app) fn dialog_command_index(
        &self,
        id: &str,
        at: PluginTarget<'_>,
    ) -> Option<usize> {
        let all = self.contributions()?;
        let context = self.plugin_command_context_at(at);
        all.command_ids
            .get(id)?
            .iter()
            .copied()
            .find(|&index| context.available(&all.commands[index]))
    }

    /// 触发对话框底部自定义按钮。
    pub(in crate::app) fn trigger_plugin_dialog_footer(&mut self, index: usize) {
        let action = self.overlays.plugin_input.as_ref().and_then(|dialog| {
            let PluginInputMode::Dialog(state) = &dialog.mode else {
                return None;
            };
            state.footer.get(index).map(|item| item.action.clone())
        });
        match action {
            Some(DialogFooterAction::Apply) => {
                let _ = self.apply_plugin_dialog();
            }
            Some(DialogFooterAction::Command(target)) => {
                self.execute_dialog_command(target);
            }
            None => {}
        }
    }

    /// 触发对话框内容区中的按钮行。
    pub(in crate::app) fn trigger_plugin_dialog_row_button(&mut self, field_index: usize) {
        let target = self.overlays.plugin_input.as_ref().and_then(|dialog| {
            let field = dialog.fields.get(field_index)?;
            match &field.kind {
                PluginFieldKind::Button { target, .. } => Some(target.clone()),
                _ => None,
            }
        });
        if let Some(target) = target {
            self.execute_dialog_command(target);
        }
    }

    /// 触发对话框的主按钮（右侧最后一个按钮），无主按钮时不执行操作。
    pub(in crate::app) fn trigger_plugin_dialog_primary(&mut self) {
        let primary = self.overlays.plugin_input.as_ref().and_then(|dialog| {
            let PluginInputMode::Dialog(state) = &dialog.mode else {
                return None;
            };
            state.primary
        });
        if let Some(index) = primary {
            self.trigger_plugin_dialog_footer(index);
        }
    }

    /// 校验并应用对话框中的设置与输入值，保持对话框打开。
    fn apply_plugin_dialog(&mut self) -> Option<AppliedDialog> {
        let validated = {
            let dialog = self.overlays.plugin_input.as_mut()?;
            let PluginInputMode::Dialog(state) = &dialog.mode else {
                return None;
            };
            let base_dir = dialog.base_dir.clone();
            let mut setting_updates = Vec::new();
            let mut secret_updates = Vec::new();
            let mut input_items = Vec::new();
            let mut all_ok = true;
            for (index, field) in dialog.fields.iter_mut().enumerate() {
                let secret = field.kind == PluginFieldKind::Setting && field.spec.is_secret();
                // 留空的机密设置保持已保存的值不变。
                if matches!(field.kind, PluginFieldKind::Button { .. })
                    || (secret && (field.disabled || field.text.text().is_empty()))
                {
                    continue;
                }
                match validate_field_value(field, base_dir.as_deref()) {
                    Ok(item) => {
                        field.valid = true;
                        field.error = None;
                        match field.kind {
                            PluginFieldKind::Setting if secret => {
                                let value = field.text.text().to_owned();
                                secret_updates.push((field.spec.clone(), value));
                            }
                            PluginFieldKind::Setting => {
                                setting_updates.push((
                                    field.spec.key.clone(),
                                    item.json,
                                    field.default.clone(),
                                ));
                            }
                            PluginFieldKind::Input => {
                                input_items.push((index, field.spec.clone(), item));
                            }
                            PluginFieldKind::Button { .. } => {}
                        }
                    }
                    Err(_) if field.hidden => {}
                    Err(error) => {
                        field.valid = false;
                        field.error = Some(error);
                        field.show_error = true;
                        all_ok = false;
                    }
                }
            }
            all_ok.then(|| {
                (
                    dialog.plugin_id.clone(),
                    dialog.project.clone(),
                    state.target.clone(),
                    (setting_updates, secret_updates),
                    input_items,
                )
            })
        };
        let Some((plugin_id, project, target, (setting_updates, secret_updates), input_items)) =
            validated
        else {
            self.request_redraw();
            return None;
        };
        for (spec, value) in secret_updates {
            self.save_plugin_secret(&plugin_id, &spec.key, &spec.title, value);
            let fields = self
                .overlays
                .plugin_input
                .iter_mut()
                .flat_map(|d| &mut d.fields);
            for field in fields.filter(|field| field.kind == PluginFieldKind::Setting) {
                if field.spec.key == spec.key {
                    field.text.set_text("");
                }
            }
        }

        if !setting_updates.is_empty() {
            self.apply_plugin_setting_values(&plugin_id, &setting_updates);
            self.update_plugin_dialog_rows();
        }

        let settings_text = self.plugin_settings_text(&plugin_id);
        let mut resolved_inputs = BTreeMap::new();
        let mut to_remember = BTreeMap::new();
        let mut asked = Vec::new();
        let mut new_defaults = Vec::new();
        {
            let context = self.plugin_command_context_at(target.as_target());
            for (index, spec, item) in input_items {
                let initial = initial_value(&spec, input_default(&spec, &settings_text, &context));
                new_defaults.push((index, initial.clone()));
                if spec.remember {
                    asked.push(spec.key.clone());
                    if !same_as_initial(&spec, &item.json, initial.as_ref()) {
                        to_remember.insert(spec.key.clone(), item.json.clone());
                    }
                }
                resolved_inputs.insert(spec.key, item);
            }
        }
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            for (index, default) in new_defaults {
                if let Some(field) = dialog.fields.get_mut(index) {
                    field.default = default;
                }
            }
        }

        if project.is_some() && !asked.is_empty() {
            let save_project = project.clone();
            let save_plugin = plugin_id.clone();
            self.update_state(move |state| {
                let mut values = state
                    .plugin_inputs(save_project.as_deref(), &save_plugin)
                    .cloned()
                    .unwrap_or_default();
                values.retain(|key, _| !asked.contains(key));
                values.extend(to_remember);
                state.remember_plugin_inputs(save_project.as_deref(), &save_plugin, values, true);
            });
            self.refresh_plugin_values();
            if self.settings.open {
                self.settings.cache = None;
                self.settings.scroll_base = None;
            }
        }
        self.request_redraw();
        Some(AppliedDialog {
            plugin_id,
            target,
            resolved_inputs,
        })
    }

    fn execute_dialog_command(&mut self, command_target: DialogCommandTarget) {
        let dialog_target = self.overlays.plugin_input.as_ref().and_then(|dialog| {
            let PluginInputMode::Dialog(state) = &dialog.mode else {
                return None;
            };
            Some(state.target.clone())
        });
        let Some(dialog_target) = dialog_target else {
            return;
        };
        if !self.dialog_command_available(&command_target, dialog_target.as_target()) {
            return;
        }
        let Some(applied) = self.apply_plugin_dialog() else {
            return;
        };
        self.close_plugin_input();
        match command_target {
            DialogCommandTarget::Action(action)
            | DialogCommandTarget::ShellAction(action, true) => {
                self.run_dialog_builtin_action(action);
            }
            DialogCommandTarget::ShellAction(_, false) => {}
            DialogCommandTarget::Command(id) => {
                if let Some(index) = self.dialog_command_index(&id, applied.target.as_target()) {
                    let same_plugin = self
                        .plugin_command(index)
                        .is_some_and(|cmd| cmd.plugin_id == applied.plugin_id);
                    let empty = BTreeMap::new();
                    let overrides = if same_plugin {
                        &applied.resolved_inputs
                    } else {
                        &empty
                    };
                    self.run_plugin_command_with_overrides(
                        index,
                        applied.target.as_target(),
                        false,
                        overrides,
                    );
                }
            }
        }
        self.request_redraw();
    }

    /// 校验或重建对话框：插件停用或对话框消失时关闭，声明式对话框的清单变化时重建。
    pub(super) fn reconcile_dialog_instance(&self, dialog: &PluginInputDialog) -> ReconcileDialog {
        let PluginInputMode::Dialog(state) = &dialog.mode else {
            return if self.plugin_input_still_valid(dialog) {
                ReconcileDialog::Keep
            } else {
                ReconcileDialog::Close
            };
        };
        if !self.plugins_enabled() {
            return ReconcileDialog::Close;
        }
        let Some(active) = self.contributions() else {
            return ReconcileDialog::Close;
        };
        let Some(&index) = active.dialog_ids.get(&state.dialog_id) else {
            return ReconcileDialog::Close;
        };
        let plugin_dialog = &active.dialogs[index];
        let platform = self
            .plugin_command_context_at(state.target.as_target())
            .platform();
        if !matches_platform(plugin_dialog.platforms, platform) {
            return ReconcileDialog::Close;
        }
        if plugin_dialog == state.definition.as_ref() {
            return ReconcileDialog::Keep;
        }
        let (fields, new_state, project, base_dir) =
            self.build_plugin_dialog_parts(plugin_dialog, state.target.clone());
        let focus = if !fields.is_empty() {
            PluginInputPart::Field(0)
        } else {
            new_state
                .primary
                .map(PluginInputPart::FooterButton)
                .or_else(|| {
                    (!new_state.footer.is_empty()).then_some(PluginInputPart::FooterButton(0))
                })
                .unwrap_or(PluginInputPart::Cancel)
        };
        let mut rebuilt = Box::new(PluginInputDialog {
            instance: dialog.instance,
            plugin_id: plugin_dialog.plugin_id.clone(),
            plugin_name: plugin_dialog.source.to_string(),
            title: plugin_dialog.dialog.title.clone(),
            mode: PluginInputMode::Dialog(Box::new(new_state)),
            project,
            base_dir,
            fields,
            can_remember: false,
            remember: false,
            scroll: 0.0,
            focus,
            keyboard: dialog.keyboard,
            row: dialog.row,
            hover: None,
            back: dialog.back,
        });
        rebuilt.refresh_rows();
        ReconcileDialog::Rebuild(rebuilt)
    }
}

/// 对话框中字段当前显示的值，数值无法解析时为 `None`。
fn shown_value(field: &PluginInputField) -> Option<Json> {
    let text = field.text.text();
    match field.spec.kind {
        InputType::Boolean => Some(Json::Bool(field.checked)),
        InputType::Choice => Some(Json::String(field.choice.clone())),
        InputType::Flags => Some(super::inputs::flags_json(&field.spec, &field.picked)),
        InputType::Number => (text.trim().parse::<f64>().ok())
            .filter(|number| number.is_finite())
            .map(Json::Number),
        InputType::File | InputType::SaveFile | InputType::Folder => {
            Some(Json::String(text.trim().to_owned()))
        }
        InputType::Text | InputType::Secret => Some(Json::String(text.to_owned())),
    }
}

impl PluginInputDialog {
    /// 按各行条件与当前显示的值更新隐藏状态，焦点所在的行被隐藏时移到其后第一个可聚焦处。
    pub(super) fn refresh_rows(&mut self) {
        let PluginInputMode::Dialog(state) = &self.mode else {
            return;
        };
        let current: BTreeMap<&str, Json> = (self.fields.iter())
            .filter(|field| {
                matches!(
                    field.kind,
                    PluginFieldKind::Setting | PluginFieldKind::Input
                )
            })
            .filter_map(|field| Some((field.spec.key.as_str(), shown_value(field)?)))
            .collect();
        let hidden: Vec<bool> = (state.rows.iter())
            .map(|row| {
                !row.holds
                    || !state
                        .definition
                        .dialog
                        .fields
                        .get(row.raw)
                        .is_some_and(|field| {
                            field.when().values_hold(|key| current.get(key).cloned())
                        })
            })
            .collect();
        for (field, hidden) in self.fields.iter_mut().zip(hidden) {
            field.hidden = hidden;
        }
        let (PluginInputPart::Field(index) | PluginInputPart::Browse(index)) = self.focus else {
            return;
        };
        if !self.fields.get(index).is_some_and(|field| field.hidden) {
            return;
        }
        let next = (self.focus_order().into_iter())
            .find(|part| match part {
                PluginInputPart::Field(other) | PluginInputPart::Browse(other) => *other > index,
                _ => true,
            })
            .unwrap_or(PluginInputPart::Cancel);
        self.set_focus(next);
    }
}

/// 对话框在贡献更新时的处理结果。
pub(super) enum ReconcileDialog {
    /// 保持当前对话框不变。
    Keep,
    /// 关闭对话框。
    Close,
    /// 清单发生变化，替换为重建后的对话框。
    Rebuild(Box<PluginInputDialog>),
}
