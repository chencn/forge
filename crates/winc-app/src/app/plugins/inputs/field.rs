//! 插件输入对话框中单个字段的来源、编辑状态与初始取值。

use std::collections::BTreeMap;
use std::path::Path;

use winc_config::Json;
use winc_config::plugin::{Input, InputType};

use super::{initial_value, paths, validate_field};
use crate::app::TextField;

/// 对话框中一行的来源与用途。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum PluginFieldKind {
    /// 运行时输入字段。
    Input,
    /// 全局插件设置项。
    Setting,
    /// 执行命令的按钮行。
    Button {
        /// 按钮上的文字。
        label: String,
        /// 解析后的命令目标。
        target: super::dialogs::DialogCommandTarget,
    },
}

/// 对话框中单个输入字段的编辑状态。
pub(crate) struct PluginInputField {
    /// 该行的来源与控件类型。
    pub(crate) kind: PluginFieldKind,
    /// 清单中的字段声明。
    pub(crate) spec: Input,
    /// 文本、数值与路径类型的单行输入框。
    pub(crate) text: TextField,
    /// 布尔类型的勾选状态。
    pub(crate) checked: bool,
    /// 选项类型的当前取值。
    pub(crate) choice: String,
    /// 多选类型勾选的选项，按 `options` 的顺序排列。
    pub(crate) picked: Vec<String>,
    /// 多选类型中键盘焦点所在选项的下标。
    pub(crate) option: usize,
    /// 当前取值是否通过校验。
    pub(crate) valid: bool,
    /// 最近一次校验失败的原因。
    pub(crate) error: Option<String>,
    /// 是否向用户显示校验错误。
    pub(crate) show_error: bool,
    /// 是否显示路径浏览按钮。
    pub(crate) browse: bool,
    /// 未记住值时字段的初始值，与之相同的值提交时不记住。
    pub(crate) default: Option<Json>,
    /// 是否因显示条件不成立而隐藏。隐藏的行保留取值，不参与校验与焦点切换。
    pub(crate) hidden: bool,
    /// 是否不可编辑。系统凭据存储不可用时机密设置不可编辑，不参与焦点切换。
    pub(crate) disabled: bool,
    /// 带 `discover` 的选项一项也没有找到、值为空且须选择时提示的程序，显示在字段下方。
    pub(crate) missing: Option<crate::app::plugins::requires::Need>,
}

impl PluginInputField {
    /// 用来源、声明与取值构建字段，取值为空时文本、开关与选项保持空白。
    pub(crate) fn new(
        kind: PluginFieldKind,
        spec: Input,
        value: Option<&Json>,
        default: Option<Json>,
        browse: bool,
    ) -> Self {
        let text = if spec.kind == InputType::Secret {
            TextField::masked()
        } else {
            TextField::default()
        };
        let mut field = Self {
            kind,
            spec,
            text,
            checked: false,
            choice: String::new(),
            picked: Vec::new(),
            option: 0,
            valid: true,
            error: None,
            show_error: false,
            browse,
            default,
            hidden: false,
            disabled: false,
            missing: None,
        };
        field.set_value(value.unwrap_or(&Json::Null));
        field
    }

    /// 把 JSON 值写入与字段类型对应的控件，类型不符时写入空白值。
    pub(in crate::app::plugins) fn set_value(&mut self, value: &Json) {
        match self.spec.kind {
            InputType::Boolean => self.checked = value.as_bool().unwrap_or(false),
            InputType::Choice => self.choice = value.as_str().unwrap_or_default().to_owned(),
            InputType::Flags => self.picked = self.spec.arguments(value).unwrap_or_default(),
            InputType::Number => {
                let shown = value.as_number().map(|n| n.to_string()).unwrap_or_default();
                self.text.set_text(&shown);
                self.text.set_caret(shown.len(), false);
            }
            InputType::Text
            | InputType::File
            | InputType::Folder
            | InputType::SaveFile
            | InputType::Secret => {
                let shown = value.as_str().unwrap_or_default();
                self.text.set_text(shown);
                self.text.set_caret(shown.len(), false);
            }
        }
    }

    /// 改用多行输入框编辑文本，保留当前文字。
    pub(crate) fn into_multiline(mut self) -> Self {
        let text = self.text.text().to_owned();
        self.text = TextField::multiline();
        self.text.set_text(&text);
        self.text.set_caret(text.len(), false);
        self
    }

    /// 返回是否由文本输入框编辑。
    pub(crate) fn is_text_input(&self) -> bool {
        !matches!(self.kind, PluginFieldKind::Button { .. })
            && !self.disabled
            && !matches!(
                self.spec.kind,
                InputType::Boolean | InputType::Choice | InputType::Flags
            )
    }

    /// 勾选或取消多选的第 `index` 个选项，勾选的选项保持 `options` 的顺序。
    pub(in crate::app::plugins) fn toggle_option(&mut self, index: usize) {
        let options = &self.spec.options;
        let Some(option) = options.get(index) else {
            return;
        };
        match self.picked.iter().position(|item| item == option) {
            Some(at) => {
                self.picked.remove(at);
            }
            None => self.picked.push(option.clone()),
        }
        (self.picked).sort_by_key(|item| options.iter().position(|option| option == item));
    }

    /// 返回当前应当在界面上展示的错误提示。
    pub(crate) fn visible_error(&self) -> Option<&str> {
        self.show_error.then_some(self.error.as_deref()).flatten()
    }
}

/// 构建运行时输入字段，优先使用已记住且类型相符的值，无效的已填值直接显示错误。
pub(in crate::app::plugins) fn input_field(
    spec: &Input,
    saved: Option<&BTreeMap<String, Json>>,
    base_dir: Option<&Path>,
    default: Option<Json>,
) -> PluginInputField {
    let remembered = spec
        .remember
        .then(|| saved.and_then(|map| map.get(&spec.key)))
        .flatten()
        .filter(|value| spec.accepts_type(value));
    let from_remembered = remembered.is_some();
    let initial = initial_value(spec, default);
    let value = remembered.cloned().or_else(|| initial.clone());
    let browse = paths::browse_supported(spec.kind, base_dir);
    let mut field = PluginInputField::new(
        PluginFieldKind::Input,
        spec.clone(),
        value.as_ref(),
        initial,
        browse,
    );
    validate_field(&mut field, base_dir);
    if !field.valid && (from_remembered || !field.text.text().is_empty()) {
        field.show_error = true;
    }
    field
}
