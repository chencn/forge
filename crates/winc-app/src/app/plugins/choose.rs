//! 来源中有多个插件时的选择对话框。
//!
//! 对话框沿用插件输入对话框，每个插件是一行勾选框。无法安装的插件不能勾选，下方显示原因。
//! 确认后所选的插件经「全部更新」的队列依次安装，已安装的插件仍逐个显示替换确认。

use winc_config::Json;
use winc_config::plugin::{Input, InputType};

use super::inputs::{PluginFieldKind, PluginInputDialog, PluginInputField, PluginInputMode};
use super::sources::{Candidate, PluginChoice, PluginFound};
use super::*;
use winc_layout::PluginInputRowSpec;

/// 返回选择对话框中第 `index` 个插件的一行，`checked` 为可以安装时是否预先勾选。
fn choice_field(index: usize, item: &Candidate, checked: bool) -> PluginInputField {
    let (title, description, problem) = match &item.plugin {
        Ok(plugin) => {
            let (id, version) = (plugin.id.as_str(), plugin.version.as_str());
            let description = match &plugin.old {
                Some((_, old)) => t!(
                    "settings-plugin-choose-detail-installed",
                    id = id,
                    version = version,
                    installed = old
                        .as_deref()
                        .unwrap_or_else(|| t!("settings-plugin-error"))
                ),
                None => t!("settings-plugin-choose-detail", id = id, version = version),
            };
            let description = match plugin.download_line() {
                Some(line) => format!("{description} · {line}"),
                None => description.to_owned(),
            };
            (plugin.name.clone(), description, None)
        }
        Err(reason) => (item.folder.clone(), String::new(), Some(reason.clone())),
    };
    let spec = Input {
        key: format!("plugin{index}"),
        title,
        description,
        kind: InputType::Boolean,
        default: None,
        required: false,
        remember: false,
        placeholder: String::new(),
        constraints: Default::default(),
        options: Vec::new(),
        option_labels: Vec::new(),
        extensions: Vec::new(),
        flag: None,
        discover: None,
    };
    let checked = Json::Bool(checked && problem.is_none());
    let mut field =
        PluginInputField::new(PluginFieldKind::Input, spec, Some(&checked), None, false);
    field.disabled = problem.is_some();
    field.show_error = problem.is_some();
    field.error = problem;
    field
}

impl PluginInputField {
    /// 返回运行、保存与选择插件模式下这一行的布局规格，`choose` 为真时勾选框在标题左侧。
    pub(super) fn row_spec(&self, choose: bool) -> PluginInputRowSpec {
        PluginInputRowSpec {
            browse: self.browse,
            lines: super::dialogs::field_lines(self),
            hidden: false,
            has_description: !self.spec.description.is_empty(),
            has_error: self.visible_error().is_some() || self.missing.is_some(),
            button_width: None,
            check_left: choose,
        }
    }
}

impl PluginInputDialog {
    /// 可以安装的插件中已勾选的个数与总数。
    fn chosen_count(&self) -> (usize, usize) {
        let enabled = self.fields.iter().filter(|field| !field.disabled);
        let checked = enabled.clone().filter(|field| field.checked).count();
        (checked, enabled.count())
    }

    /// 选择插件时主按钮的文字，带上勾选的插件数。
    pub(super) fn choose_label(&self) -> String {
        match self.chosen_count().0 {
            0 => t!("settings-plugin-choose-install").to_owned(),
            count => t!("settings-plugin-choose-install-count", count = count),
        }
    }

    /// 选择插件时副标题下方的说明，其他模式为 `None`。
    pub(crate) fn choose_description(&self) -> Option<String> {
        let PluginInputMode::Choose(choice) = &self.mode else {
            return None;
        };
        Some(t!(
            "settings-plugin-choose-desc",
            count = choice.items.len()
        ))
    }

    /// 选择插件时左下角「全选」勾选框的状态：全部勾选为 `Some(true)`，只勾选了一部分为
    /// `Some(false)`，都没有勾选为 `None`。
    pub(crate) fn chosen_state(&self) -> Option<bool> {
        match self.chosen_count() {
            (0, _) => None,
            (checked, total) => Some(checked == total),
        }
    }

    /// 切换左下角的勾选框：选择插件时全部勾选可以安装的插件，已全部勾选时全部取消，其他模式
    /// 切换记住选项。
    pub(super) fn toggle_remember(&mut self) {
        if !matches!(self.mode, PluginInputMode::Choose(_)) {
            self.remember = !self.remember;
            return;
        }
        let all = self.chosen_state() != Some(true);
        for field in self.fields.iter_mut().filter(|field| !field.disabled) {
            field.checked = all;
        }
    }
}

impl App {
    /// 处理准备「安装插件…」所选来源的结果。
    pub(in crate::app) fn plugin_found(&mut self, result: Result<PluginFound, String>) {
        match result {
            Ok(PluginFound::One(plugin)) => self.plugin_prepared(Ok(*plugin)),
            Ok(PluginFound::Several(choice)) => self.choose_plugins(*choice),
            Err(error) => self.plugin_prepared(Err(error)),
        }
    }

    /// 显示选择对话框，列出来源中的插件。官方插件仓库中的插件都不预先勾选，其他来源默认勾选
    /// 全部可以安装的插件。
    pub(in crate::app) fn choose_plugins(&mut self, choice: PluginChoice) {
        if !self.plugins_enabled() {
            return;
        }
        let checked = !super::git::official_plugins(&choice.source);
        let fields = choice
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| choice_field(index, item, checked))
            .collect();
        let source = choice.source.clone();
        let mode = PluginInputMode::Choose(Box::new(choice));
        let title = t!("settings-plugin-choose-title").to_owned();
        self.show_plugin_input_dialog(
            String::new(),
            source,
            title,
            mode,
            None,
            None,
            fields,
            true,
            false,
        );
        // 第一行无法安装时，焦点落在第一个可以操作的部件上。
        if let Some(dialog) = &mut self.overlays.plugin_input
            && let Some(&first) = dialog.focus_order().first()
        {
            dialog.focus = first;
        }
    }

    /// 依次安装选择对话框中勾选的插件。
    pub(in crate::app) fn install_chosen_plugins(
        &mut self,
        choice: PluginChoice,
        fields: &[PluginInputField],
    ) {
        let chosen: Vec<InstallPlugin> = choice
            .items
            .into_iter()
            .zip(fields)
            .filter(|(_, field)| field.checked && !field.disabled)
            .filter_map(|(item, _)| item.plugin.ok())
            .collect();
        self.queue_plugin_installs(chosen);
    }
}
