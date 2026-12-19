//! 插件声明的模态对话框及其字段与底部按钮的解析。

use std::collections::BTreeSet;

use crate::Json;

use super::When;
use super::inputs::Input;
use super::issue::{
    Expected, Issue, Reason, Report, Step, choice, optional_string, optional_text, quoted,
    text_field, unknown_keys,
};
use super::keys::{
    DIALOG_BUTTON_ROW_FIELDS, DIALOG_FIELDS, DIALOG_FOOTER_ACTIONS, DIALOG_FOOTER_BUTTON_FIELDS,
    DIALOG_FOOTER_FIELDS, DIALOG_KEY_ROW_FIELDS,
};
use super::platforms::Platforms;
use super::scope::Scope;
use super::settings::Setting;
use super::variables::has_input_reference;

/// 单个插件最多声明的对话框数。
pub const MAX_DIALOGS: usize = 16;

/// 单个对话框中最多声明的字段行数。
pub const MAX_DIALOG_FIELDS: usize = 32;

/// 单个对话框底部右侧最多声明的按钮数。
pub const MAX_DIALOG_FOOTER_RIGHT: usize = 6;

/// 对话框内容区中的命令按钮行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogButtonRow {
    /// 左侧显示的标题。
    pub title: String,
    /// 可选的说明文字。
    pub description: String,
    /// 右侧按钮文字。
    pub label: String,
    /// 点击后执行的命令标识。
    pub command: String,
    /// 显示这一行的条件。
    pub when: When,
}

/// 对话框内容区的一行声明。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogField {
    /// 引用本插件声明的全局设置项及显示条件。
    Setting(String, When),
    /// 引用本插件声明的运行时输入项及显示条件。
    Input(String, When),
    /// 执行命令的按钮行。
    Button(DialogButtonRow),
}

impl DialogField {
    /// 返回这一行的显示条件。
    #[must_use]
    pub fn when(&self) -> &When {
        match self {
            Self::Setting(_, when) | Self::Input(_, when) => when,
            Self::Button(row) => &row.when,
        }
    }
}

/// 对话框底部的自定义按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DialogFooterButton {
    /// 内置应用按钮，未指定标题时使用默认文案。
    Apply {
        /// 可选的自定义按钮标题。
        title: Option<String>,
    },
    /// 应用当前值、关闭对话框并执行命令的按钮。
    Command {
        /// 按钮标题。
        title: String,
        /// 执行的命令标识。
        command: String,
    },
}

/// 对话框底部按钮配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialogFooter {
    /// 紧跟在关闭按钮右侧的可选按钮。
    pub left: Option<DialogFooterButton>,
    /// 靠右顺序排列的按钮列表，最后一项为主按钮。
    pub right: Vec<DialogFooterButton>,
}

/// 插件声明的一个模态对话框。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dialog {
    /// 插件内的对话框标识。
    pub id: String,
    /// 对话框标题，同时用于命令面板。
    pub title: String,
    /// 可选的说明文字，显示在标题下方。
    pub description: String,
    /// 内容区各行，按声明顺序排列。
    pub fields: Vec<DialogField>,
    /// 底部按钮配置。
    pub footer: DialogFooter,
    /// 对话框适用的系统。
    pub platforms: Platforms,
    /// 条目在清单中的序号，从 0 开始，用于在问题说明中指出条目。
    pub entry: usize,
}

/// 解析插件 `plugin` 的 `contributes.dialogs`，把无效条目与超限条目记入 `report`。
///
/// 按钮运行本插件中因无效而去掉的命令时，对话框同样无效。
pub(super) fn parse_all(
    contributes: &Json,
    (scope, plugin): (&Scope<'_>, &str),
    report: &mut Report,
) -> Vec<Dialog> {
    let mut ids = BTreeSet::new();
    let mut count = 0;
    let invalid = report.invalid_names();
    super::items(contributes, "dialogs", report, |item, notes| {
        count += 1;
        if count > MAX_DIALOGS {
            return Err(Reason::Limit(MAX_DIALOGS).into());
        }
        let mut dialog = Dialog::parse(item, scope, notes)?;
        dialog.entry = count - 1;
        if !ids.insert(dialog.id.clone()) {
            return Err(Issue::from(Reason::DialogTaken(dialog.id)).at("id"));
        }
        for (path, target) in button_targets(item) {
            if let Some(reason) = super::invalid_target(target, plugin, &invalid) {
                let issue = path
                    .into_iter()
                    .rev()
                    .fold(Issue::from(reason), |issue, step| match step {
                        Step::Key(key) => issue.at(&key),
                        Step::Index(index) => issue.index(index),
                    });
                return Err(issue);
            }
        }
        Ok(dialog)
    })
}

/// 返回对话框条目中各按钮的 `command` 及其相对于条目的路径：内容区的按钮行、底部左侧按钮和
/// 底部右侧的各个按钮。
pub(crate) fn button_targets(item: &Json) -> Vec<(Vec<Step>, &str)> {
    fn command(value: &Json) -> Option<&str> {
        value.get("command")?.as_str()
    }
    let key = |name: &str| Step::Key(name.to_owned());
    let mut out = Vec::new();
    let rows = item.get("fields").and_then(Json::as_array);
    for (row, value) in rows.into_iter().flatten().enumerate() {
        if let Some(target) = command(value) {
            out.push((
                vec![key("fields"), Step::Index(row), key("command")],
                target,
            ));
        }
    }
    let footer = item.get("footer");
    if let Some(target) = footer.and_then(|footer| command(footer.get("left")?)) {
        out.push((vec![key("footer"), key("left"), key("command")], target));
    }
    let right = footer.and_then(|footer| footer.get("right")?.as_array());
    for (at, value) in right.into_iter().flatten().enumerate() {
        if let Some(target) = command(value) {
            let path = vec![key("footer"), key("right"), Step::Index(at), key("command")];
            out.push((path, target));
        }
    }
    out
}

impl Dialog {
    fn parse(item: &Json, scope: &Scope<'_>, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, DIALOG_FIELDS));
        let id = super::local_id(item)?;
        let title = text_field(item, "title")?;
        let description = optional_string(item, "description")?;
        let platforms = Platforms::read(item, scope.platforms)?;
        let fields = parse_fields(item, scope, notes)?;
        let footer = parse_footer(item, notes)?;
        let has_command = fields
            .iter()
            .any(|field| matches!(field, DialogField::Button(_)))
            || footer
                .left
                .iter()
                .chain(footer.right.iter())
                .any(|button| matches!(button, DialogFooterButton::Command { .. }));
        if fields.is_empty() && !has_command {
            return Err(Reason::EmptyDialog.into());
        }
        Ok(Self {
            id,
            title,
            description,
            fields,
            footer,
            platforms,
            entry: 0,
        })
    }
}

/// 读取 `fields`，问题的位置相对于对话框条目。
fn parse_fields(
    item: &Json,
    scope: &Scope<'_>,
    notes: &mut Vec<Issue>,
) -> Result<Vec<DialogField>, Issue> {
    let Some(value) = item.get("fields") else {
        return Ok(Vec::new());
    };
    let entries = value
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Array)).at("fields"))?;
    if entries.len() > MAX_DIALOG_FIELDS {
        return Err(Issue::from(Reason::TooMany(MAX_DIALOG_FIELDS)).at("fields"));
    }
    let mut seen_keys = BTreeSet::new();
    let mut fields = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let at = |issue: Issue| issue.index(index).at("fields");
        let mut found = Vec::new();
        let field = parse_field(entry, scope, &mut seen_keys, &mut found);
        notes.extend(found.into_iter().map(at));
        fields.push(field.map_err(at)?);
    }
    let shown_settings: Vec<&Setting> = (scope.settings.iter())
        .filter(|setting| seen_keys.contains(&setting.key))
        .collect();
    let shown_inputs: Vec<&Input> = (scope.inputs.iter())
        .filter(|input| seen_keys.contains(&input.key))
        .collect();
    for (index, field) in fields.iter().enumerate() {
        let when = field.when();
        when.check_settings(scope.settings)
            .and_then(|()| when.check_values(&shown_settings, &shown_inputs))
            .map_err(|issue| issue.at("when").index(index).at("fields"))?;
    }
    Ok(fields)
}

/// 读取 `fields` 中的一行，问题的位置相对于该行。
fn parse_field(
    entry: &Json,
    scope: &Scope<'_>,
    seen_keys: &mut BTreeSet<String>,
    notes: &mut Vec<Issue>,
) -> Result<DialogField, Issue> {
    let (key, when, at_key) = match entry {
        Json::String(key) => (key.as_str(), When::default(), false),
        Json::Object(object) if object.contains_key("key") => {
            notes.extend(unknown_keys(entry, DIALOG_KEY_ROW_FIELDS));
            let key = entry
                .get("key")
                .and_then(Json::as_str)
                .ok_or_else(|| Issue::from(Reason::Type(Expected::Text)).at("key"))?;
            (key, When::parse_row(entry, notes)?, true)
        }
        _ => return Ok(DialogField::Button(parse_button_row(entry, notes)?)),
    };
    let wrap = |issue: Issue| if at_key { issue.at("key") } else { issue };
    let field = if scope.setting(key).is_some() {
        DialogField::Setting(key.to_owned(), when)
    } else if scope.input(key).is_some() {
        DialogField::Input(key.to_owned(), when)
    } else {
        return Err(wrap(Reason::UnknownRow(key.to_owned()).into()));
    };
    if !seen_keys.insert(key.to_owned()) {
        return Err(wrap(Reason::Duplicate(quoted(key)).into()));
    }
    Ok(field)
}

fn parse_button_row(item: &Json, notes: &mut Vec<Issue>) -> Result<DialogButtonRow, Issue> {
    if item.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    notes.extend(unknown_keys(item, DIALOG_BUTTON_ROW_FIELDS));
    Ok(DialogButtonRow {
        title: text_field(item, "title")?,
        description: optional_string(item, "description")?,
        label: text_field(item, "label")?,
        command: parse_dialog_command(item)?,
        when: When::parse_row(item, notes)?,
    })
}

/// 读取 `footer`，问题的位置相对于对话框条目。
fn parse_footer(item: &Json, notes: &mut Vec<Issue>) -> Result<DialogFooter, Issue> {
    let Some(value) = item.get("footer") else {
        return Ok(DialogFooter {
            left: None,
            right: vec![DialogFooterButton::Apply { title: None }],
        });
    };
    let at = |issue: Issue| issue.at("footer");
    if value.as_object().is_none() {
        return Err(at(Reason::Type(Expected::Object).into()));
    }
    notes.extend(
        unknown_keys(value, DIALOG_FOOTER_FIELDS)
            .into_iter()
            .map(at),
    );
    let left = match value.get("left") {
        Some(button) => {
            let mut found = Vec::new();
            let button = parse_footer_button(button, &mut found);
            notes.extend(found.into_iter().map(|issue| at(issue.at("left"))));
            Some(button.map_err(|issue| at(issue.at("left")))?)
        }
        None => None,
    };
    let right = match value.get("right") {
        Some(list) => {
            let entries = list
                .as_array()
                .ok_or_else(|| at(Issue::from(Reason::Type(Expected::Array)).at("right")))?;
            if entries.len() > MAX_DIALOG_FOOTER_RIGHT {
                let issue = Issue::from(Reason::TooMany(MAX_DIALOG_FOOTER_RIGHT)).at("right");
                return Err(at(issue));
            }
            let mut buttons = Vec::with_capacity(entries.len());
            for (index, entry) in entries.iter().enumerate() {
                let place = |issue: Issue| at(issue.index(index).at("right"));
                let mut found = Vec::new();
                let button = parse_footer_button(entry, &mut found);
                notes.extend(found.into_iter().map(place));
                buttons.push(button.map_err(place)?);
            }
            buttons
        }
        None => vec![DialogFooterButton::Apply { title: None }],
    };
    let apply_count = left
        .iter()
        .chain(right.iter())
        .filter(|button| matches!(button, DialogFooterButton::Apply { .. }))
        .count();
    if apply_count > 1 {
        return Err(at(Reason::ApplyTwice.into()));
    }
    Ok(DialogFooter { left, right })
}

fn parse_footer_button(item: &Json, notes: &mut Vec<Issue>) -> Result<DialogFooterButton, Issue> {
    if item.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    notes.extend(unknown_keys(item, DIALOG_FOOTER_BUTTON_FIELDS));
    match (item.get("action"), item.get("command")) {
        (Some(action), None) => {
            choice(action, DIALOG_FOOTER_ACTIONS).map_err(|issue| issue.at("action"))?;
            let title = optional_text(item, "title")?;
            Ok(DialogFooterButton::Apply { title })
        }
        (None, Some(_)) => {
            let title = text_field(item, "title")?;
            let command = parse_dialog_command(item)?;
            Ok(DialogFooterButton::Command { title, command })
        }
        _ => Err(Reason::NeedsOne(&["action", "command"]).into()),
    }
}

fn parse_dialog_command(item: &Json) -> Result<String, Issue> {
    let command = text_field(item, "command")?;
    if has_input_reference(&command) {
        return Err(Issue::from(Reason::InputReference).at("command"));
    }
    if command.starts_with("snippet:") || command.starts_with("dialog:") {
        return Err(Issue::from(Reason::DialogTarget(command)).at("command"));
    }
    Ok(command)
}
