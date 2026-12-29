//! 快速打开面板的插件来源：由插件命令列出候选项，选中后运行另一条命令。

use std::collections::BTreeSet;

use crate::Json;

use super::Command;
use super::issue::{
    Expected, Issue, Reason, Report, optional_choice, optional_text, required, text_field,
    unknown_keys,
};
use super::keys::{DISCOVER_COMMAND_FIELDS, PICKER_ACCEPT_FIELDS, PICKER_FIELDS, PICKER_MODES};
use super::scope::Scope;
use super::variables::{ContextVariable, Reference, references, written};

/// 单个插件最多声明的来源数。
pub const MAX_PICKER_PROVIDERS: usize = 32;

/// `trigger` 最多的字符数。
pub const MAX_TRIGGER_CHARS: usize = 16;

/// 判断变量能否用于来源的一条命令。
type Allowed<'a> = &'a dyn Fn(Reference<'_>) -> bool;

/// 快速打开面板的一个插件来源。
#[derive(Debug, Clone, PartialEq)]
pub struct PickerProvider {
    /// 插件内的来源标识。
    pub id: String,
    /// 显示的标题。
    pub title: String,
    /// 在快速打开中输入后切换到此来源的前缀，没有声明时只能经 `picker:` 目标打开。
    pub trigger: Option<String>,
    /// 是否在每次输入后重新运行命令。为假时只运行一次，由 Winc 筛选。
    pub query: bool,
    /// 列出候选项的命令，各项适用于不同的系统。
    pub commands: Vec<Command>,
    /// 选中一项后运行的命令，各项适用于不同的系统。
    pub accept: Vec<Command>,
}

impl PickerProvider {
    fn parse(item: &Json, scope: &Scope<'_>, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, PICKER_FIELDS));
        let id = super::local_id(item)?;
        let title = text_field(item, "title")?;
        let trigger = optional_text(item, "trigger")?;
        if let Some(text) = trigger.as_deref().filter(|text| !valid_trigger(text)) {
            return Err(Issue::from(Reason::BadTrigger(text.to_owned())).at("trigger"));
        }
        let query = optional_choice(item, "mode", PICKER_MODES)? == Some("query");
        let scope = Scope {
            picker: true,
            ..*scope
        };
        let mut part = |key: &'static str, fields, allowed: Allowed<'_>| {
            let raw = required(item, key)?;
            let mut found = Vec::new();
            let commands = parse_part(raw, (fields, allowed), (&id, &title), &scope, &mut found);
            notes.extend(found.into_iter().map(|issue| issue.at(key)));
            commands.map_err(|issue| issue.at(key))
        };
        let commands = part(
            "command",
            DISCOVER_COMMAND_FIELDS,
            &|reference| match reference {
                Reference::Setting(key) => !scope.setting(key).is_some_and(|s| s.is_secret()),
                Reference::Context(ContextVariable::PickerQuery) => query,
                Reference::Context(variable) => matches!(
                    variable,
                    ContextVariable::ProjectRoot
                        | ContextVariable::PluginDir
                        | ContextVariable::HostOs
                        | ContextVariable::HostArch
                ),
                Reference::Input(_) | Reference::Nearest(_) => false,
                Reference::Unknown(_) => true,
            },
        )?;
        let accept = part(
            "accept",
            PICKER_ACCEPT_FIELDS,
            &|reference| !matches!(reference, Reference::Context(variable) if variable.is_git()),
        )?;
        Ok(Self {
            id,
            title,
            trigger,
            query,
            commands,
            accept,
        })
    }
}

/// 读取来源中的一条命令 `raw`。`fields` 是可以写的键，`allowed` 判断变量能否使用，`id` 与
/// `title` 取自来源。没有写 `in` 时在后台运行。
fn parse_part(
    raw: &Json,
    (fields, allowed): (&'static [&'static str], Allowed<'_>),
    (id, title): (&str, &str),
    scope: &Scope<'_>,
    notes: &mut Vec<Issue>,
) -> Result<Vec<Command>, Issue> {
    let mut item = raw.clone();
    let Json::Object(object) = &mut item else {
        return Err(Reason::Type(Expected::Object).into());
    };
    notes.extend(unknown_keys(raw, fields));
    object.retain(|key, _| fields.contains(&key.as_str()));
    let text = |text: &str| Json::String(text.to_owned());
    object.insert("id".to_owned(), text(id));
    object.insert("title".to_owned(), text(title));
    (object.entry("in".to_owned())).or_insert_with(|| text("background"));
    let commands = Command::parse(&item, scope, notes)?;
    let refused = (commands.iter().flat_map(Command::fields))
        .flat_map(references)
        .filter_map(|(_, reference)| reference)
        .find(|&reference| !allowed(reference));
    match refused.map(written) {
        Some(name) => Err(Issue::from(Reason::PickerVariable(name.clone())).marking(&name)),
        None => Ok(commands),
    }
}

/// `trigger` 是否有效：1 到 [`MAX_TRIGGER_CHARS`] 个字符，不与文件名、路径和内置前缀混淆。
fn valid_trigger(text: &str) -> bool {
    let body = text.strip_suffix(' ').unwrap_or(text);
    !body.is_empty()
        && text.chars().count() <= MAX_TRIGGER_CHARS
        && !body.starts_with(['>', '@', '#', ':', '~'])
        && !body
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '.' | '/' | '\\'))
        && (body.len() < text.len()
            || body
                .chars()
                .any(|c| !c.is_alphanumeric() && !matches!(c, '-' | '_')))
}

/// 解析 `contributes.pickerProviders`。标识和前缀在插件内不能重复。
pub(super) fn parse_all(
    contributes: &Json,
    scope: &Scope<'_>,
    report: &mut Report,
) -> Vec<PickerProvider> {
    let (mut ids, mut triggers) = (BTreeSet::new(), BTreeSet::new());
    let mut count = 0;
    super::items(contributes, "pickerProviders", report, |item, notes| {
        count += 1;
        if count > MAX_PICKER_PROVIDERS {
            return Err(Reason::Limit(MAX_PICKER_PROVIDERS).into());
        }
        let picker = PickerProvider::parse(item, scope, notes)?;
        if let Some(trigger) = &picker.trigger
            && triggers.contains(trigger)
        {
            return Err(Issue::from(Reason::TriggerTaken(trigger.clone())).at("trigger"));
        }
        if !ids.insert(picker.id.clone()) {
            return Err(Issue::from(Reason::PickerTaken(picker.id)).at("id"));
        }
        triggers.extend(picker.trigger.clone());
        Ok(picker)
    })
}
