//! 插件运行时输入对话框的状态、校验、交互与执行桥接。

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use winc_config::Json;
use winc_config::plugin::{self, ContextVariable, Input, InputType};
use winc_i18n::t;
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use super::contributions::PluginCommand;
use super::interface::{OwnedPluginTarget, PluginTarget};
use super::*;
use crate::app::input::context_menu::{MenuTarget, menu_below};
use crate::app::workspace::files::{Pick, PickField};
use winc_layout::{PluginInputExtras, PluginInputLayout, PluginInputPart};

mod field;
mod keys;
pub(crate) mod paths;
mod preview;
mod validate;

pub(super) use field::input_field;
pub(crate) use field::{PluginFieldKind, PluginInputField};
pub(super) use validate::{
    flags_json, initial_value, input_default, same_as_initial, validate_field, validate_typed_field,
};
pub(in crate::app) use validate::{
    format_remembered_value, validate_field_value, validate_json_input, validate_raw,
    violation_message,
};

/// 已校验的单个输入结果，包含保存值和命令替换值。
#[derive(Debug, Clone)]
pub(in crate::app) struct ResolvedInput {
    /// 写入状态文件的原始值，路径字段保持用户输入形式。
    pub(in crate::app) json: Json,
    /// 代入命令行的最终文字，路径字段为目标主机上的绝对路径。
    pub(in crate::app) substituted: String,
    /// 文件夹字段解析出的后端访问路径，供 `cwd` 作为起点使用。
    pub(in crate::app) folder: Option<PathBuf>,
}

/// 插件输入对话框的工作模式。
#[derive(Debug, Clone)]
pub(crate) enum PluginInputMode {
    /// 运行插件命令。
    Run {
        /// 将要执行的命令。
        command: Box<PluginCommand>,
        /// 触发命令时的目标对象。
        target: OwnedPluginTarget,
        /// 预览代入的当前文件与项目变量，打开对话框时取得。
        context: Vec<(ContextVariable, String)>,
    },
    /// 仅编辑并保存当前项目的记住值。
    Save,
    /// 插件声明的模态对话框。
    Dialog(Box<super::dialogs::PluginDialogState>),
    /// 选择来源中要安装的插件，每个插件是一个勾选框。
    Choose(Box<super::sources::PluginChoice>),
    /// 代码插件请用户输入的一个输入框，值为请求的序号。
    Ask(u64),
    /// 举报恶意或风险插件。
    Report(Box<super::risks::ReportTarget>),
}

fn check_report_desc_length(field: &mut PluginInputField) -> bool {
    if field.text.text().trim().chars().count() > super::risks::MAX_REPORT_DESC_CHARS {
        field.valid = false;
        field.error = Some(t!("settings-plugin-report-too-long").to_owned());
        field.show_error = true;
        return false;
    }
    true
}

/// 下次打开的插件输入对话框实例编号；同一对话框重建或停靠恢复时保持不变。
static NEXT_PLUGIN_INPUT: AtomicU64 = AtomicU64::new(1);

/// 插件运行时输入模态对话框的状态。
pub(crate) struct PluginInputDialog {
    /// 本对话框实例的唯一编号，用于拒绝迟到输入法提交写入后来打开的对话框。
    pub(crate) instance: u64,
    /// 所属插件标识。
    pub(crate) plugin_id: String,
    /// 显示在副标题行的插件名称。
    pub(crate) plugin_name: String,
    /// 显示在标题行的命令标题或编辑标题。
    pub(crate) title: String,
    /// 运行命令或仅保存记住值。
    pub(crate) mode: PluginInputMode,
    /// 记住值归属的项目根目录，无项目时为 `None`。
    pub(crate) project: Option<PathBuf>,
    /// 相对路径解析基准目录（项目根目录或当前文件所在目录）。
    pub(crate) base_dir: Option<PathBuf>,
    /// 所有展示的输入字段。
    pub(crate) fields: Vec<PluginInputField>,
    /// 左下角是否有勾选框：运行时为记住选项（至少有一个字段支持记住），选择插件时为全选。
    pub(crate) can_remember: bool,
    /// 是否勾选记住选项。
    pub(crate) remember: bool,
    /// 字段区纵向滚动偏移（逻辑像素）。
    pub(crate) scroll: f32,
    /// 当前键盘焦点所在的部件。
    pub(crate) focus: PluginInputPart,
    /// 当前是否由键盘导航触发焦点；仅在键盘导航时绘制焦点环。
    pub(crate) keyboard: bool,
    /// 最近聚焦的字段行。选择插件时焦点离开各行后，Tab 回到这一行。
    pub(crate) row: usize,
    /// 当前鼠标悬停的部件。
    pub(crate) hover: Option<PluginInputPart>,
    /// 打开对话框前的焦点，关闭时恢复。
    pub(crate) back: Focus,
}

impl PluginInputDialog {
    /// 返回所有字段是否全部有效。选择插件时还要求至少勾选一个。
    pub(crate) fn all_valid(&self) -> bool {
        self.fields.iter().all(|field| field.valid || field.hidden)
            && (!matches!(self.mode, PluginInputMode::Choose(_))
                || self.fields.iter().any(|field| field.checked))
    }

    /// 返回主按钮文字。
    pub(crate) fn confirm_label(&self) -> Cow<'static, str> {
        match self.mode {
            PluginInputMode::Run { .. } => t!("settings-plugin-input-run").into(),
            PluginInputMode::Save => t!("settings-plugin-input-save").into(),
            PluginInputMode::Dialog(_) => t!("settings-plugin-dialog-apply").into(),
            PluginInputMode::Choose(_) => self.choose_label().into(),
            PluginInputMode::Ask(_) => t!("plugin-input-ok").into(),
            PluginInputMode::Report(_) => t!("settings-plugin-report-submit").into(),
        }
    }

    /// 切换对话框内部焦点，并在离开文本输入框时收起其选区。
    pub(crate) fn set_focus(&mut self, next: PluginInputPart) {
        let prev = std::mem::replace(&mut self.focus, next);
        if prev != next
            && let PluginInputPart::Field(prev) = prev
            && let Some(field) = self.fields.get_mut(prev)
        {
            let caret = field.text.caret();
            field.text.set_caret(caret, false);
        }
        if let PluginInputPart::Field(row) = next {
            self.row = row;
        }
    }

    pub(super) fn focus_order(&self) -> Vec<PluginInputPart> {
        let extra = match &self.mode {
            PluginInputMode::Dialog(state) => state.footer.len() + 1,
            _ => 3,
        };
        let mut order = Vec::with_capacity(self.fields.len() * 2 + extra);
        for (i, field) in self.fields.iter().enumerate() {
            if field.hidden || field.disabled {
                continue;
            }
            order.push(PluginInputPart::Field(i));
            if field.browse {
                order.push(PluginInputPart::Browse(i));
            }
        }
        if let PluginInputMode::Dialog(state) = &self.mode {
            order.push(PluginInputPart::Cancel);
            for i in 0..state.footer.len() {
                order.push(PluginInputPart::FooterButton(i));
            }
            return order;
        }
        // 选择插件时各行只占焦点顺序中的一项：聚焦的行，没有时为最近聚焦的行或第一行。行之间
        // 用方向键移动。
        if matches!(self.mode, PluginInputMode::Choose(_)) {
            let row = |part: &PluginInputPart| matches!(part, PluginInputPart::Field(_));
            let candidates = [self.focus, PluginInputPart::Field(self.row)];
            let focused = candidates.into_iter().find(|p| row(p) && order.contains(p));
            let keep = focused.or_else(|| order.first().copied());
            order.retain(|part| !row(part) || Some(*part) == keep);
        }
        if self.can_remember {
            order.push(PluginInputPart::Remember);
        }
        order.push(PluginInputPart::Cancel);
        order.push(PluginInputPart::Confirm);
        order
    }
}

impl App {
    /// 尝试不打开对话框直接解析命令所需的全部输入。
    ///
    /// 优先采用 `overrides` 中由插件对话框传入的值。其余字段仅当该项目已确认过此插件的输入、
    /// 允许记住且取值有效时直接解析，否则返回 `None`。
    pub(in crate::app) fn try_remembered_command_inputs(
        &self,
        command: &PluginCommand,
        project: Option<&Path>,
        base_dir: Option<&Path>,
        overrides: &BTreeMap<String, ResolvedInput>,
        context: &crate::app::terminal::run::PluginCommandContext<'_>,
    ) -> Option<BTreeMap<String, ResolvedInput>> {
        let saved = self.state.plugin_inputs(project, &command.plugin_id);
        let mut resolved = BTreeMap::new();
        for spec in &command.inputs {
            if let Some(item) = overrides.get(&spec.key) {
                resolved.insert(spec.key.clone(), item.clone());
                continue;
            }
            let saved = saved?;
            if !spec.remember {
                return None;
            }
            let value = match saved.get(&spec.key) {
                Some(value) => value.clone(),
                None => initial_value(spec, input_default(spec, &command.values, context))?,
            };
            let item = validate_json_input(spec, &value, base_dir).ok()?;
            resolved.insert(spec.key.clone(), item);
        }
        Some(resolved)
    }

    /// 打开用于运行插件命令的输入对话框，可预填来自声明式对话框的输入值。
    pub(in crate::app) fn open_plugin_input_run_with_overrides(
        &mut self,
        command: PluginCommand,
        target: PluginTarget<'_>,
        overrides: &BTreeMap<String, ResolvedInput>,
    ) {
        let owned_target = OwnedPluginTarget::from_target(target);
        let context = self.plugin_command_context_at(target);
        let project = context.root().map(Path::to_path_buf);
        let base_dir = context
            .root()
            .or_else(|| context.file_dir())
            .map(Path::to_path_buf);
        let (mut fields, confirmed) = self.build_input_fields(
            &command.plugin_id,
            &command.inputs,
            project.as_deref(),
            base_dir.as_deref(),
            |spec| input_default(spec, &command.values, &context),
        );
        for field in &mut fields {
            if let Some(item) = overrides.get(&field.spec.key) {
                field.set_value(&item.json);
                validate_field(field, base_dir.as_deref());
            }
        }
        let can_remember = fields.iter().any(|field| field.spec.remember);
        let title = command.command.run.name.clone();
        let plugin_id = command.plugin_id.clone();
        let plugin_name = command.source.to_string();
        let mode = PluginInputMode::Run {
            context: command.preview_values(&context),
            command: Box::new(command),
            target: owned_target,
        };
        self.show_plugin_input_dialog(
            plugin_id,
            plugin_name,
            title,
            mode,
            project,
            base_dir,
            fields,
            can_remember,
            can_remember && confirmed,
        );
    }

    /// 打开用于编辑并保存某插件全部可记住输入的对话框。
    pub(in crate::app) fn open_plugin_input_save(&mut self, plugin_id: &str) {
        let found = self
            .plugin_input_groups()
            .iter()
            .find(|group| group.plugin_id == plugin_id)
            .map(|group| {
                (
                    group.name.to_string(),
                    group.inputs.clone(),
                    group.settings.clone(),
                )
            })
            .or_else(|| self.catalog_plugin_inputs(plugin_id));
        let Some((plugin_name, inputs, settings)) = found else {
            return;
        };
        if inputs.is_empty() {
            return;
        }
        let context = self.plugin_command_context();
        let project = self.editor.root().map(Path::to_path_buf);
        let base_dir = project
            .clone()
            .or_else(|| context.file_dir().map(Path::to_path_buf));
        let (fields, _) = self.build_input_fields(
            plugin_id,
            &inputs,
            project.as_deref(),
            base_dir.as_deref(),
            |spec| input_default(spec, &settings, &context),
        );
        self.show_plugin_input_dialog(
            plugin_id.to_owned(),
            plugin_name,
            t!("settings-plugin-remembered-title").to_owned(),
            PluginInputMode::Save,
            project,
            base_dir,
            fields,
            true,
            true,
        );
    }

    fn catalog_plugin_inputs(
        &self,
        plugin_id: &str,
    ) -> Option<(String, Vec<Input>, BTreeMap<String, String>)> {
        let manifest = self.input_plugin_manifest(plugin_id)?;
        let inputs: Vec<Input> = manifest
            .inputs
            .iter()
            .filter(|input| input.remember)
            .cloned()
            .collect();
        if inputs.is_empty() {
            return None;
        }
        let settings = self.plugin_setting_texts(manifest);
        Some((manifest.name.clone(), inputs, settings))
    }

    pub(super) fn input_plugin_manifest(&self, plugin_id: &str) -> Option<&plugin::Plugin> {
        let catalog = self.plugins.as_ref()?.catalog.as_ref()?;
        let installed = catalog.plugins.iter().find(|installed| {
            installed.owns_values()
                && installed
                    .manifest
                    .as_ref()
                    .is_ok_and(|manifest| manifest.id == plugin_id)
        })?;
        installed.manifest.as_ref().ok()
    }

    /// 构建对话框字段，并返回该项目是否已确认过此插件的输入。
    fn build_input_fields(
        &self,
        plugin_id: &str,
        specs: &[Input],
        project: Option<&Path>,
        base_dir: Option<&Path>,
        default: impl Fn(&Input) -> Option<Json>,
    ) -> (Vec<PluginInputField>, bool) {
        let saved = self.state.plugin_inputs(project, plugin_id);
        let fields = specs
            .iter()
            .map(|spec| input_field(spec, saved, base_dir, default(spec)))
            .collect();
        (fields, saved.is_some())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn show_plugin_input_dialog(
        &mut self,
        plugin_id: String,
        plugin_name: String,
        title: String,
        mode: PluginInputMode,
        project: Option<PathBuf>,
        base_dir: Option<PathBuf>,
        fields: Vec<PluginInputField>,
        can_remember: bool,
        remember: bool,
    ) {
        if self.overlays.picker.open {
            self.close_picker();
        }
        if self.bars.goto_input.is_some() {
            self.close_prompt();
        }
        if !matches!(mode, PluginInputMode::Ask(_)) {
            self.finish_name_input();
        }
        if self.overlays.form_dialog.is_some() {
            self.close_form_dialog();
        }
        self.overlays.project_icon_dialog = None;
        let back = match self.focus {
            focus @ (Focus::Editor
            | Focus::Tree
            | Focus::CommitList
            | Focus::Terminal
            | Focus::Settings
            | Focus::SidebarPage
            | Focus::PanelPage
            | Focus::DockPage
            | Focus::SectionPage(_)) => focus,
            _ if self.settings.open => Focus::Settings,
            _ => Focus::Editor,
        };
        let focus = if !fields.is_empty() {
            PluginInputPart::Field(0)
        } else if let PluginInputMode::Dialog(state) = &mode {
            state
                .primary
                .map(PluginInputPart::FooterButton)
                .or_else(|| (!state.footer.is_empty()).then_some(PluginInputPart::FooterButton(0)))
                .unwrap_or(PluginInputPart::Cancel)
        } else {
            PluginInputPart::Confirm
        };
        self.overlays.plugin_input = Some(PluginInputDialog {
            instance: NEXT_PLUGIN_INPUT.fetch_add(1, Ordering::Relaxed),
            plugin_id,
            plugin_name,
            title,
            mode,
            project,
            base_dir,
            fields,
            can_remember,
            remember,
            scroll: 0.0,
            focus,
            keyboard: false,
            row: 0,
            hover: None,
            back,
        });
        self.set_focus(Focus::PluginInput);
        self.set_hover(Hover::None);
        self.reset_blink();
        self.request_redraw();
    }

    fn dismiss_plugin_input_focus(&mut self, back: Focus) {
        if self
            .overlays
            .context_menu
            .as_ref()
            .is_some_and(|menu| matches!(menu.target, MenuTarget::PluginInputChoice(_)))
        {
            self.overlays.context_menu = None;
        }
        if self.focus == Focus::PluginInput {
            self.set_focus(back);
        } else {
            self.sync_ime_focus_change();
        }
    }

    /// 关闭插件输入对话框并恢复先前的键盘焦点。
    pub(in crate::app) fn close_plugin_input(&mut self) {
        let Some(dialog) = self.overlays.plugin_input.take() else {
            return;
        };
        self.dismiss_plugin_input_focus(dialog.back);
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 计算插件输入对话框的布局。
    pub(crate) fn plugin_input_layout(&self) -> PluginInputLayout {
        let size = self.fonts.ui;
        self.plugin_input_layout_with(|text| {
            self.fonts().measure(cpui_render::Font::ui(size), text)
        })
    }

    /// 使用指定的文字测量函数计算插件输入对话框的布局，供绘制阶段复用帧内字体缓存。
    pub(crate) fn plugin_input_layout_with(
        &self,
        mut measure: impl FnMut(&str) -> f32,
    ) -> PluginInputLayout {
        let Some(dialog) = self.overlays.plugin_input.as_ref() else {
            return PluginInputLayout::default();
        };
        if let PluginInputMode::Dialog(state) = &dialog.mode {
            return self.compute_plugin_dialog_layout(dialog, state, measure);
        }
        let choose = matches!(dialog.mode, PluginInputMode::Choose(_));
        let specs: Vec<_> = (dialog.fields.iter()).map(|f| f.row_spec(choose)).collect();
        let extras = PluginInputExtras {
            check: dialog.can_remember,
            description: choose,
            preview: dialog.preview_lines(),
            confirm_w: (measure(&dialog.confirm_label()) + 2.0 * DIALOG_BUTTON_PAD).ceil(),
        };
        PluginInputLayout::compute(self.layout.window, &specs, extras, dialog.scroll)
    }

    /// 文本或数值字段修改后重新校验当前焦点字段。
    pub(in crate::app) fn plugin_input_field_changed(&mut self) {
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        let is_report = matches!(dialog.mode, PluginInputMode::Report(_));
        if let PluginInputPart::Field(index) = dialog.focus
            && let Some(field) = dialog.fields.get_mut(index)
        {
            field.show_error = true;
            validate_typed_field(field, dialog.base_dir.as_deref());
            if is_report && index == 1 {
                check_report_desc_length(field);
            }
        }
        dialog.refresh_rows();
    }

    /// 提交插件输入对话框，校验通过后保存记住值并执行命令（运行模式）。
    pub(in crate::app) fn submit_plugin_input(&mut self) {
        if self
            .overlays
            .plugin_input
            .as_ref()
            .is_some_and(|dialog| matches!(dialog.mode, PluginInputMode::Dialog(_)))
        {
            self.trigger_plugin_dialog_primary();
            return;
        }
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        let base_dir = dialog.base_dir.clone();
        let mut resolved = BTreeMap::new();
        let mut to_remember = BTreeMap::new();
        let mut asked = Vec::new();
        let mut all_ok = true;
        for field in &mut dialog.fields {
            match validate_raw(
                &field.spec,
                field.text.text(),
                field.checked,
                &field.choice,
                &field.picked,
                base_dir.as_deref(),
            ) {
                Ok(item) => {
                    field.valid = true;
                    field.error = None;
                    if field.spec.remember {
                        asked.push(field.spec.key.clone());
                        if !same_as_initial(&field.spec, &item.json, field.default.as_ref()) {
                            to_remember.insert(field.spec.key.clone(), item.json.clone());
                        }
                    }
                    resolved.insert(field.spec.key.clone(), item);
                }
                Err(error) => {
                    field.valid = false;
                    field.error = Some(error);
                    field.show_error = true;
                    all_ok = false;
                }
            }
        }
        if matches!(dialog.mode, PluginInputMode::Report(_))
            && let Some(field) = dialog.fields.get_mut(1)
            && !check_report_desc_length(field)
        {
            all_ok = false;
        }
        if !all_ok {
            self.request_redraw();
            return;
        }
        let Some(dialog) = self.overlays.plugin_input.take() else {
            return;
        };
        self.dismiss_plugin_input_focus(dialog.back);
        let project = dialog.project.clone();
        let plugin_id = dialog.plugin_id.clone();
        match dialog.mode {
            PluginInputMode::Save => {
                let save = dialog.remember;
                self.update_state(move |state| {
                    if save {
                        state.remember_plugin_inputs(
                            project.as_deref(),
                            &plugin_id,
                            to_remember,
                            true,
                        );
                    } else {
                        state.forget_plugin_inputs(project.as_deref(), &plugin_id);
                    }
                });
                self.refresh_plugin_values();
                if self.settings.open {
                    self.settings.cache = None;
                    self.settings.scroll_base = None;
                }
            }
            PluginInputMode::Run {
                command, target, ..
            } => {
                if dialog.remember {
                    let save_project = project.clone();
                    let save_plugin = plugin_id.clone();
                    self.update_state(move |state| {
                        let mut values = state
                            .plugin_inputs(save_project.as_deref(), &save_plugin)
                            .cloned()
                            .unwrap_or_default();
                        values.retain(|key, _| !asked.contains(key));
                        values.extend(to_remember);
                        state.remember_plugin_inputs(
                            save_project.as_deref(),
                            &save_plugin,
                            values,
                            true,
                        );
                    });
                    self.refresh_plugin_values();
                }
                self.execute_plugin_command(&command, target.as_target(), &resolved);
            }
            PluginInputMode::Dialog(_) => {}
            PluginInputMode::Choose(choice) => self.install_chosen_plugins(*choice, &dialog.fields),
            PluginInputMode::Ask(token) => {
                let value = dialog.fields.first().map_or("", |field| field.text.text());
                self.code_input_submitted(&plugin_id, token, value);
            }
            PluginInputMode::Report(target) => {
                let category = dialog
                    .fields
                    .first()
                    .map(|field| field.choice.clone())
                    .unwrap_or_else(|| "other".to_owned());
                let description = dialog
                    .fields
                    .get(1)
                    .map(|field| field.text.text().trim().to_owned())
                    .unwrap_or_default();
                self.submit_plugin_report(*target, category, description);
            }
        }
        self.update_cursor_icon();
        self.request_redraw();
    }

    /// 清除当前项目下某插件的全部记住值，并刷新设置页。
    pub(in crate::app) fn forget_plugin_remembered_inputs(&mut self, index: usize) {
        let Some(plugin_id) = self
            .plugin_at(index)
            .and_then(|installed| installed.manifest.as_ref().ok())
            .map(|manifest| manifest.id.clone())
        else {
            return;
        };
        let project = self.editor.root().map(Path::to_path_buf);
        self.update_state(move |state| {
            state.forget_plugin_inputs(project.as_deref(), &plugin_id);
        });
        self.refresh_plugin_values();
        if self.settings.open {
            self.settings.cache = None;
            self.settings.scroll_base = None;
        }
        self.request_redraw();
    }

    /// 对话框是否仍然有效。运行命令的对话框要求命令仍然存在，且目标的项目目录与打开时相同。
    pub(super) fn plugin_input_still_valid(&self, dialog: &PluginInputDialog) -> bool {
        if !self.plugins_enabled() {
            return false;
        }
        match &dialog.mode {
            PluginInputMode::Run {
                command, target, ..
            } => {
                let context = self.plugin_command_context_at(target.as_target());
                let active = self.contributions();
                context.root() == dialog.project.as_deref()
                    && active.is_some_and(|active| active.commands.contains(command.as_ref()))
            }
            PluginInputMode::Save => {
                self.input_plugin_manifest(&dialog.plugin_id)
                    .is_some_and(|manifest| {
                        manifest
                            .inputs
                            .iter()
                            .filter(|input| input.remember)
                            .eq(dialog.fields.iter().map(|field| &field.spec))
                    })
            }
            PluginInputMode::Dialog(_)
            | PluginInputMode::Choose(_)
            | PluginInputMode::Ask(_)
            | PluginInputMode::Report(_) => true,
        }
    }

    /// 当插件停用、移除或贡献变更时，关闭不再有效的输入对话框或重建变更的声明式对话框。
    pub(in crate::app) fn reconcile_plugin_input(&mut self) {
        use super::dialogs::ReconcileDialog;
        if let Some(dialog) = self.overlays.parked_plugin_input.as_ref() {
            match self.reconcile_dialog_instance(dialog) {
                ReconcileDialog::Keep => {}
                ReconcileDialog::Close => self.overlays.parked_plugin_input = None,
                ReconcileDialog::Rebuild(rebuilt) => {
                    self.overlays.parked_plugin_input = Some(*rebuilt);
                }
            }
        }
        if let Some(dialog) = self.overlays.plugin_input.as_ref() {
            match self.reconcile_dialog_instance(dialog) {
                ReconcileDialog::Keep => {}
                ReconcileDialog::Close => self.close_plugin_input(),
                ReconcileDialog::Rebuild(rebuilt) => {
                    self.overlays.plugin_input = Some(*rebuilt);
                    self.request_redraw();
                }
            }
        }
    }

    /// 打开指定路径字段的系统或远端选择器。
    pub(in crate::app) fn browse_plugin_input(&mut self, field_index: usize) {
        let Some(dialog) = self.overlays.plugin_input.as_ref() else {
            return;
        };
        let Some(field) = dialog.fields.get(field_index) else {
            return;
        };
        if !field.browse {
            return;
        }
        let global = field.kind == PluginFieldKind::Setting;
        let (dir, name) = if global {
            let home = std::env::home_dir();
            let typed = match home.as_deref().and_then(Path::to_str) {
                Some(home) => plugin::expand_home(field.text.text().trim(), home),
                None => field.text.text().trim().to_owned(),
            };
            let (dir, name) = paths::browse_start(field.spec.kind, &typed, None, None);
            (dir.or(home), name)
        } else {
            paths::browse_start(
                field.spec.kind,
                field.text.text(),
                dialog.base_dir.as_deref(),
                dialog.project.as_deref(),
            )
        };
        let extensions: Box<[String]> = field.spec.extensions.clone().into();
        let kind = field.spec.kind;
        if !global
            && let Some(target) = dir
                .as_deref()
                .or(dialog.base_dir.as_deref())
                .and_then(winc_backend::locate)
        {
            if kind == InputType::Folder {
                let start = String::from_utf8_lossy(&target.path).into_owned();
                if let Some(active) = self.overlays.plugin_input.take() {
                    self.overlays.parked_plugin_input = Some(active);
                }
                self.browse_remote_for_plugin_input(target.target, start, field_index);
            }
            return;
        }
        let pick = match kind {
            InputType::File => Pick::PluginInputFile {
                field: PickField::Input(field_index),
                dir,
                extensions,
            },
            InputType::Folder => Pick::PluginInputFolder {
                field: PickField::Input(field_index),
                dir,
            },
            InputType::SaveFile => Pick::PluginInputSaveFile {
                field: PickField::Input(field_index),
                dir,
                name: name.into(),
                extensions,
            },
            _ => return,
        };
        self.pick(pick);
    }

    /// 接收系统或远端选择器返回的路径并更新对应输入字段。
    pub(in crate::app) fn plugin_input_picked(&mut self, field_index: usize, path: PathBuf) {
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        if (dialog.fields.get(field_index)).is_some_and(|f| f.spec.kind == InputType::Choice) {
            return self.choose_browsed_input_value(field_index, &path);
        }
        let base_dir = dialog.base_dir.clone();
        let project = dialog.project.clone();
        if let Some(field) = dialog.fields.get_mut(field_index) {
            let text = if field.kind == PluginFieldKind::Setting {
                path.to_string_lossy().into_owned()
            } else {
                paths::display_picked_path(&path, project.as_deref())
            };
            field.text.set_text(&text);
            field.text.set_caret(text.len(), false);
            field.show_error = true;
            validate_field(field, base_dir.as_deref());
            dialog.set_focus(PluginInputPart::Field(field_index));
        }
        dialog.refresh_rows();
        self.set_focus(Focus::PluginInput);
        self.reset_blink();
        self.request_redraw();
    }

    /// 从下拉菜单为选项字段选定一项。
    pub(in crate::app) fn choose_plugin_input_option(
        &mut self,
        field_index: usize,
        option_index: usize,
    ) {
        let option = (self.overlays.plugin_input.as_ref())
            .and_then(|dialog| dialog.fields.get(field_index))
            .and_then(|field| field.spec.options.get(option_index).cloned());
        if let Some(option) = option {
            self.choose_plugin_input_value(field_index, &option);
        }
    }

    /// 把选项字段的值设为 `value`。
    pub(in crate::app) fn choose_plugin_input_value(&mut self, field_index: usize, value: &str) {
        let Some(dialog) = self.overlays.plugin_input.as_mut() else {
            return;
        };
        let base_dir = dialog.base_dir.clone();
        if let Some(field) = dialog.fields.get_mut(field_index) {
            (field.choice, field.missing) = (value.to_owned(), None);
            field.show_error = true;
            validate_field(field, base_dir.as_deref());
        }
        dialog.refresh_rows();
        self.request_redraw();
    }

    fn open_plugin_input_choice_menu(&mut self, field_index: usize) {
        let layout = self.plugin_input_layout();
        let Some(row) = layout.rows.get(field_index) else {
            return;
        };
        let target = MenuTarget::PluginInputChoice(field_index);
        self.start_discover(&target);
        self.open_context_menu(target, menu_below(row.control));
    }

    /// 处理插件输入对话框打开时的键盘按键。
    pub(in crate::app) fn on_key_plugin_input(&mut self, event: &KeyEvent, base: &str, cmd: bool) {
        let multiline = self.overlays.plugin_input.as_ref().is_some_and(|dialog| {
            let PluginInputPart::Field(index) = dialog.focus else {
                return false;
            };
            dialog
                .fields
                .get(index)
                .is_some_and(|field| field.is_text_input() && field.text.is_multiline())
        });
        if multiline && !cmd && event.logical_key == Key::Named(NamedKey::Enter) {
            self.edit_field(|field| field.insert("\n"));
            return;
        }
        if self.plugin_input_key(&event.logical_key) {
            return;
        }
        if self.plugin_input_focus_in_text() {
            self.on_key_field(event, base, cmd);
        }
    }

    pub(super) fn plugin_input_focus_in_text(&self) -> bool {
        let focus = self.overlays.plugin_input.as_ref().map(|d| d.focus);
        matches!(focus, Some(PluginInputPart::Field(index))
            if self
                .overlays
                .plugin_input
                .as_ref()
                .and_then(|d| d.fields.get(index))
                .is_some_and(PluginInputField::is_text_input))
    }

    pub(super) fn activate_plugin_input_field(&mut self, index: usize, click: Option<(f32, f32)>) {
        let target = self
            .overlays
            .plugin_input
            .as_ref()
            .and_then(|d| d.fields.get(index))
            .map(|f| {
                (
                    matches!(f.kind, PluginFieldKind::Button { .. }),
                    f.spec.kind,
                )
            });
        match target {
            Some((true, _)) => self.trigger_plugin_dialog_row_button(index),
            Some((false, InputType::Boolean)) => self.toggle_plugin_input_bool(index),
            Some((false, InputType::Flags)) => {
                self.toggle_plugin_flag(index, click.map(|(_, y)| y));
            }
            Some((false, InputType::Choice)) => self.open_plugin_input_choice_menu(index),
            Some((false, _)) => {
                if let Some((x, y)) = click {
                    self.click_field(x, y);
                    self.request_redraw();
                }
            }
            None => {}
        }
    }

    /// 处理插件输入对话框上的鼠标左键点击。
    pub(in crate::app) fn click_plugin_input(&mut self, x: f32, y: f32) {
        let layout = self.plugin_input_layout();
        if !layout.card.contains(x, y) {
            self.close_plugin_input();
            return;
        }
        let Some(part) = layout.part_at(x, y) else {
            return;
        };
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            dialog.keyboard = false;
        }
        match part {
            PluginInputPart::Close | PluginInputPart::Cancel => self.close_plugin_input(),
            PluginInputPart::Confirm => self.submit_plugin_input(),
            PluginInputPart::FooterButton(index) => {
                if let Some(dialog) = self.overlays.plugin_input.as_mut() {
                    dialog.set_focus(PluginInputPart::FooterButton(index));
                }
                self.sync_ime_focus_change();
                self.trigger_plugin_dialog_footer(index);
            }
            PluginInputPart::Remember => {
                if let Some(dialog) = self.overlays.plugin_input.as_mut() {
                    dialog.set_focus(PluginInputPart::Remember);
                    dialog.toggle_remember();
                }
                self.sync_ime_focus_change();
                self.request_redraw();
            }
            PluginInputPart::Browse(index) => {
                if let Some(dialog) = self.overlays.plugin_input.as_mut() {
                    dialog.set_focus(PluginInputPart::Browse(index));
                }
                self.sync_ime_focus_change();
                self.browse_plugin_input(index);
            }
            PluginInputPart::Link(index) => self.open_missing_link(index),
            PluginInputPart::Field(index)
                if (self.overlays.plugin_input.as_ref())
                    .and_then(|d| d.fields.get(index))
                    .is_some_and(|f| f.disabled) => {}
            PluginInputPart::Field(index) => {
                if let Some(dialog) = self.overlays.plugin_input.as_mut() {
                    dialog.set_focus(PluginInputPart::Field(index));
                }
                self.set_focus(Focus::PluginInput);
                self.activate_plugin_input_field(index, Some((x, y)));
            }
        }
    }

    /// 处理插件输入对话框上的鼠标悬停。
    pub(in crate::app) fn hover_plugin_input(&mut self, x: f32, y: f32) {
        let part = self.plugin_input_layout().part_at(x, y);
        if let Some(dialog) = self.overlays.plugin_input.as_mut()
            && dialog.hover != part
        {
            dialog.hover = part;
            self.request_redraw();
        }
        self.set_hover(Hover::None);
        self.update_cursor_icon();
    }

    /// 处理插件输入对话框字段区的鼠标滚轮滚动。
    pub(in crate::app) fn wheel_plugin_input(&mut self, dy: f32) {
        let layout = self.plugin_input_layout();
        if layout.max_scroll <= 0.0 {
            return;
        }
        if let Some(dialog) = self.overlays.plugin_input.as_mut() {
            let next = (dialog.scroll - dy).clamp(0.0, layout.max_scroll);
            if (next - dialog.scroll).abs() > f32::EPSILON {
                dialog.scroll = next;
                self.request_redraw();
            }
        }
    }

    /// 返回当前是否按住 ⌥（Windows 与 Linux 上为 Alt）键。
    pub(in crate::app) fn alt_held(&self) -> bool {
        if self.pointer.modifiers.alt_key() {
            return true;
        }
        #[cfg(target_os = "macos")]
        {
            crate::macos::option_pressed()
        }
        #[cfg(not(target_os = "macos"))]
        {
            false
        }
    }

    /// 返回当前模态对话框上的鼠标指针形状，未打开模态对话框时返回 `None`。
    pub(in crate::app) fn dialog_cursor_icon(&self, x: f32, y: f32) -> Option<CursorIcon> {
        if let Some(dialog) = self.overlays.plugin_input.as_ref() {
            let in_field = match self.plugin_input_layout().part_at(x, y) {
                Some(PluginInputPart::Field(index)) => dialog
                    .fields
                    .get(index)
                    .is_some_and(PluginInputField::is_text_input),
                _ => false,
            };
            return Some(if in_field {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            });
        }
        if self.overlays.form_dialog.is_some() {
            let in_field = if self.picker_chooses_form_base() {
                crate::app::workspace::picker::picker_parts(self, self.layout.picker)
                    .bar
                    .contains(x, y)
            } else {
                self.dialog_part_at(x, y) == Some(winc_layout::DialogPart::Branch)
            };
            return Some(if in_field {
                CursorIcon::Text
            } else {
                CursorIcon::Default
            });
        }
        None
    }
}
