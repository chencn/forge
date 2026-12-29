//! 解析插件声明的代码片段来源和快捷键。

use std::path::PathBuf;

use super::issue::{Expected, Issue, Reason, required, text_field, unknown_keys};
use super::keys::{KEYBINDING_FIELDS, SNIPPET_ANY_LANGUAGE, SNIPPET_FILE_FIELDS, STEP_FIELDS};
use super::scope::Scope;
use super::variables::has_input_reference;
use super::{Json, When, plugin_path, valid_id, valid_language_id, valid_local_id};
use crate::json::{quote_into, write_object};

/// 插件中的一份片段文件及其适用语言。
#[derive(Debug, Clone)]
pub struct SnippetFile {
    /// 语言标识或表示所有语言的星号。
    pub language: String,
    /// 相对于插件目录的文件路径。
    pub path: PathBuf,
}

impl SnippetFile {
    pub(super) fn parse(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, SNIPPET_FILE_FIELDS));
        let language = text_field(item, "language")?;
        if !SNIPPET_ANY_LANGUAGE.contains(&language.as_str()) && !valid_language_id(&language) {
            return Err(Issue::from(Reason::BadLanguage(language)).at("language"));
        }
        let path = plugin_path(required(item, "path")?).map_err(|issue| issue.at("path"))?;
        Ok(Self { language, path })
    }
}

/// 插件声明的快捷键。
#[derive(Debug, Clone)]
pub struct Keybinding {
    /// 按键或组合键。
    pub key: String,
    /// 适用语言，未指定时适用于所有语言。
    pub languages: Option<Vec<String>>,
    /// 按键执行的操作。
    pub target: KeybindingTarget,
    /// 快捷键适用的本机系统。
    pub platforms: super::Platforms,
    /// 按当前文档和当前项目判断的生效条件，与 `languages` 须同时成立。
    pub when: When,
}

/// 插件快捷键执行的操作。
#[derive(Debug, Clone)]
pub enum KeybindingTarget {
    /// 编辑器命令或插件命令标识。
    Command(String),
    /// 带 `snippet:` 前缀的完整片段标识。
    NamedSnippet(String),
    /// 直接声明的片段正文。
    InlineSnippet(String),
    /// 带 `dialog:` 前缀的完整对话框标识。
    Dialog(String),
    /// 带 `page:` 前缀的完整页面标识。
    Page(String),
    /// 带 `main:` 前缀的主进程动作，后接插件标识、点号与动作标识。
    Main(String),
    /// 带 `picker:` 前缀的完整快速打开来源标识。
    Picker(String),
    /// 按顺序执行的编辑器命令与片段，不含嵌套步骤。
    Steps(Vec<KeybindingTarget>),
}

impl KeybindingTarget {
    /// 返回目标的标识文字。多步骤操作没有单独的标识，返回空字符串。
    pub fn id(&self) -> &str {
        match self {
            Self::Command(id)
            | Self::NamedSnippet(id)
            | Self::InlineSnippet(id)
            | Self::Dialog(id)
            | Self::Page(id)
            | Self::Main(id)
            | Self::Picker(id) => id,
            Self::Steps(_) => "",
        }
    }

    /// 读取条目的 `command` 字段。
    pub(super) fn parse_command(item: &Json) -> Result<Self, Issue> {
        let command = text_field(item, "command")?;
        if has_input_reference(&command) {
            return Err(Issue::from(Reason::InputReference).at("command"));
        }
        let valid = if let Some(id) = command.strip_prefix("snippet:") {
            id.match_indices('.')
                .any(|(at, _)| valid_id(&id[..at]) && at + 1 < id.len())
                .then(|| Self::NamedSnippet(command.clone()))
        } else if let Some(id) = command.strip_prefix("dialog:") {
            split_owned(id).map(|_| Self::Dialog(command.clone()))
        } else if let Some(id) = command.strip_prefix("page:") {
            split_owned(id).map(|_| Self::Page(command.clone()))
        } else if let Some(id) = command.strip_prefix("main:") {
            split_owned(id).map(|_| Self::Main(command.clone()))
        } else if let Some(id) = command.strip_prefix("picker:") {
            split_owned(id).map(|_| Self::Picker(command.clone()))
        } else {
            Some(Self::Command(command.clone()))
        };
        valid.ok_or_else(|| Issue::from(Reason::BadTarget(command)).at("command"))
    }

    fn inline(body: &Json) -> Result<Self, Issue> {
        let at = |reason: Reason| Issue::from(reason).at("snippet");
        let text = string_list(body)
            .ok_or_else(|| at(Reason::Type(Expected::StringOrStrings)))?
            .join("\n");
        if text.is_empty() {
            return Err(at(Reason::Empty));
        }
        if has_input_reference(&text) {
            return Err(at(Reason::InputReference));
        }
        Ok(Self::InlineSnippet(text))
    }

    fn step(item: &Json) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        if let Some(issue) = unknown_keys(item, STEP_FIELDS).into_iter().next() {
            return Err(issue);
        }
        match (item.get("command"), item.get("snippet")) {
            (Some(_), None) => match Self::parse_command(item)? {
                Self::Command(id)
                | Self::Dialog(id)
                | Self::Page(id)
                | Self::Main(id)
                | Self::Picker(id)
                    if id.contains('.') =>
                {
                    Err(Issue::from(Reason::StepTarget(id)).at("command"))
                }
                target => Ok(target),
            },
            (None, Some(body)) => Self::inline(body),
            _ => Err(Reason::NeedsOne(STEP_FIELDS).into()),
        }
    }

    fn steps(value: &Json) -> Result<Self, Issue> {
        let items = value.as_array().ok_or(Reason::Type(Expected::Array))?;
        if items.is_empty() {
            return Err(Reason::Empty.into());
        }
        let mut steps = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            steps.push(Self::step(item).map_err(|issue| issue.index(index))?);
        }
        Ok(Self::Steps(steps))
    }
}

/// 把 `<插件标识>.<本地标识>` 拆成两部分，两部分都有效时返回。
pub(super) fn split_owned(id: &str) -> Option<(&str, &str)> {
    let (plugin, local) = id.rsplit_once('.')?;
    (valid_id(plugin) && valid_local_id(local)).then_some((plugin, local))
}

impl Keybinding {
    pub(super) fn parse(
        item: &Json,
        scope: &Scope<'_>,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, KEYBINDING_FIELDS));
        let target = match (item.get("command"), item.get("snippet"), item.get("steps")) {
            (Some(_), None, None) => KeybindingTarget::parse_command(item)?,
            (None, Some(body), None) => KeybindingTarget::inline(body)?,
            (None, None, Some(value)) => {
                KeybindingTarget::steps(value).map_err(|issue| issue.at("steps"))?
            }
            _ => return Err(Reason::NeedsOne(&["command", "snippet", "steps"]).into()),
        };
        let languages = if let Some(value) = item.get("language") {
            let at = |reason: Reason| Issue::from(reason).at("language");
            let languages =
                string_list(value).ok_or_else(|| at(Reason::Type(Expected::StringOrStrings)))?;
            if languages.is_empty() {
                return Err(at(Reason::Empty));
            }
            if let Some(id) = languages.iter().find(|id| !valid_language_id(id)) {
                return Err(at(Reason::BadLanguage(id.clone())));
            }
            Some(languages)
        } else {
            None
        };
        let key = text_field(item, "key")?;
        if has_input_reference(&key) {
            return Err(Issue::from(Reason::InputReference).at("key"));
        }
        let platforms = super::Platforms::read(item, scope.platforms)?;
        let when = When::parse(item, notes)?;
        when.check_settings(scope.settings)
            .map_err(|issue| issue.at("when"))?;
        Ok(Self {
            key,
            languages,
            target,
            platforms,
            when,
        })
    }
}

/// 片段文件中的一项。
#[derive(Debug, PartialEq, Eq)]
pub struct SnippetSpec {
    /// 片段名称。
    pub name: String,
    /// 用于补全的前缀。
    pub prefixes: Vec<String>,
    /// 片段正文。
    pub body: String,
    /// 片段说明。
    pub description: String,
    /// 在文件语言范围内进一步限定的语言标识。
    pub scope: Vec<String>,
}

impl SnippetSpec {
    fn parse(name: String, item: &Json) -> Option<Self> {
        let prefixes = string_list(item.get("prefix")?)?;
        if prefixes.is_empty() || prefixes.iter().any(|prefix| prefix.trim().is_empty()) {
            return None;
        }
        let body = string_list(item.get("body")?)?.join("\n");
        if body.is_empty() {
            return None;
        }
        let description = match item.get("description") {
            Some(value) => string_list(value)?.join("\n"),
            None => String::new(),
        };
        let scope = match item.get("scope") {
            Some(value) => value
                .as_str()?
                .split(',')
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
                .collect(),
            None => Vec::new(),
        };
        Some(Self {
            name,
            prefixes,
            body,
            description,
            scope,
        })
    }
}

fn string_list(value: &Json) -> Option<Vec<String>> {
    match value {
        Json::String(text) => Some(vec![text.clone()]),
        value => value
            .as_array()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect(),
    }
}

/// 解析 JSONC 片段文件，逐项返回合法片段或无效条目的名称。
///
/// # Errors
///
/// 文件不是合法的 JSONC 对象时返回行号。
pub fn parse_snippets(text: &str) -> Result<Vec<Result<SnippetSpec, String>>, usize> {
    let (json, _) = Json::parse_jsonc_with_line(text)?;
    let Json::Object(items) = json else {
        return Err(1);
    };
    Ok(items
        .into_iter()
        .map(|(name, item)| SnippetSpec::parse(name.clone(), &item).ok_or(name))
        .collect())
}

/// 用户或项目片段文件中的一项。
#[derive(Debug, PartialEq, Eq)]
pub enum SnippetOverride {
    /// 定义片段，取代插件和优先级更低的文件中的同名片段。
    Define(SnippetSpec),
    /// 值为 `null`，隐藏插件和优先级更低的文件中的同名片段。
    Hide(String),
    /// 无效的条目，值为其名称。
    Invalid(String),
}

/// 解析用户或项目的 JSONC 片段文件。格式与 [`parse_snippets`] 相同，另外允许值为 `null`。
///
/// # Errors
///
/// 文件不是合法的 JSONC 对象时返回行号。
pub fn parse_snippet_overrides(text: &str) -> Result<Vec<SnippetOverride>, usize> {
    let (json, _) = Json::parse_jsonc_with_line(text)?;
    let Json::Object(items) = json else {
        return Err(1);
    };
    Ok(items
        .into_iter()
        .map(|(name, item)| match item {
            Json::Null => SnippetOverride::Hide(name),
            item => SnippetSpec::parse(name.clone(), &item)
                .map_or(SnippetOverride::Invalid(name), SnippetOverride::Define),
        })
        .collect())
}

/// 向片段文件加入一项时要做的修改。
#[derive(Debug, PartialEq, Eq)]
pub enum SnippetEdit {
    /// 文件中已有同名的键，值为该键左引号的字节偏移。
    Exists(usize),
    /// 把原文中的一段换成新的文字。
    Insert {
        /// 被替换部分的起点，字节偏移。
        at: usize,
        /// 被替换部分的字节数。
        replaced: usize,
        /// 换入的文字。
        text: String,
        /// 修改后的文本中新键左引号的字节偏移。
        key: usize,
    },
}

/// 返回把 `spec` 加入片段文件 `text` 所需的修改。
///
/// 新键写在顶层对象最后一项之后，最后一项同一行末尾的注释仍留在该项之后，原有的文字保持不变。
/// 只有一个前缀时写成字符串，正文按行写成数组，说明为空时省略，不写出 `scope`。换行符沿用原文的
/// 写法。
///
/// # Errors
///
/// 文本不是合法的 JSONC 对象时返回行号。
pub fn add_snippet(text: &str, spec: &SnippetSpec) -> Result<SnippetEdit, usize> {
    let layout = Json::object_layout(text)?;
    if let Some(&(_, at)) = layout.keys.iter().rev().find(|(key, _)| *key == spec.name) {
        return Ok(SnippetEdit::Exists(at));
    }
    let prefix = match spec.prefixes.as_slice() {
        [one] => Json::String(one.clone()),
        all => Json::Array(all.iter().cloned().map(Json::String).collect()),
    };
    let lines = spec
        .body
        .split('\n')
        .map(|line| Json::String(line.to_owned()));
    let mut fields = vec![("prefix", prefix), ("body", Json::Array(lines.collect()))];
    if !spec.description.is_empty() {
        fields.push(("description", Json::String(spec.description.clone())));
    }
    let mut entry = String::from("  ");
    quote_into(&mut entry, &spec.name);
    entry.push_str(": ");
    write_object(&mut entry, 1, fields, |out, value, indent| {
        value.write_into(out, indent);
    });
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let (lead, tail) = match (layout.keys.is_empty(), layout.comma) {
        (true, _) => ("", ""),
        (false, true) => ("", ","),
        (false, false) => (",", ""),
    };
    let gap = &text[layout.end..layout.close];
    let line = gap.split('\n').next().unwrap_or_default();
    let kept = match line.trim_end_matches('\r') {
        comment if gap.contains('\n') && !comment.trim().is_empty() => comment,
        _ => "",
    };
    let mut inserted = format!("{lead}{kept}{newline}");
    let key = layout.end + inserted.len() + 2;
    inserted.push_str(&entry.replace('\n', newline));
    inserted.push_str(tail);
    if !gap.contains('\n') {
        inserted.push_str(newline);
    }
    Ok(SnippetEdit::Insert {
        at: layout.end,
        replaced: kept.len(),
        text: inserted,
        key,
    })
}
