//! 选项设置与运行时输入的 `discover`：打开选项菜单时在项目所在的主机上列出的候选值。
//!
//! 清单只声明从哪里找。`files` 与 `path` 只列出已有的文件，不运行程序。`command` 是一条插件
//! 命令，标准输出的每一行是一个候选值，与其他命令一样须由权限覆盖。

use crate::Json;

use super::issue::{Expected, Issue, Reason, optional_choice, quoted, unknown_keys};
use super::keys::{DISCOVER_BROWSE, DISCOVER_COMMAND_FIELDS, DISCOVER_FIELDS, PLATFORM_VALUE_KEYS};
use super::scope::Scope;
use super::variables::{ContextVariable, Reference, references, written};
use super::{Command, Platform, check_global_path, permissions};

/// `files` 与 `path` 中一组模式最多的项数。
pub const MAX_DISCOVER_PATTERNS: usize = 16;

/// 一次查找最多列出的候选值数，多出的不列出。
pub const MAX_DISCOVERED: usize = 200;

/// 带有 `discover` 的选项保存的值最多的字符数。
pub const MAX_CHOICE_CHARS: usize = 4096;

/// 浏览按钮选择的对象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browse {
    /// 选择文件。
    File,
    /// 选择文件夹。
    Folder,
}

/// 一组可以按系统分别给出的字符串。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemList {
    /// 系统名称或 `default` 及其列表。直接写成数组时只有 `default` 一项。
    listed: Vec<(String, Vec<String>)>,
}

impl From<Vec<String>> for SystemList {
    fn from(items: Vec<String>) -> Self {
        Self {
            listed: vec![("default".to_owned(), items)],
        }
    }
}

impl SystemList {
    /// 返回在系统 `platform` 上使用的列表：该系统自己的列表，没有时为 `default` 的列表。系统
    /// 未知时使用 `default` 的列表。
    pub fn on(&self, platform: Option<Platform>) -> &[String] {
        let own = platform.and_then(|platform| self.find(platform.key()));
        own.or_else(|| self.find("default")).unwrap_or_default()
    }

    /// 是否在任何系统上都没有模式。
    pub fn is_empty(&self) -> bool {
        self.listed.iter().all(|(_, items)| items.is_empty())
    }

    fn find(&self, key: &str) -> Option<&[String]> {
        let found = self.listed.iter().find(|(name, _)| name == key);
        found.map(|(_, items)| items.as_slice())
    }

    /// 读取数组或按系统取值的对象，`valid` 检查每一项，`reason` 给出不合格的原因。问题的位置
    /// 相对于该值。
    pub(super) fn parse(
        value: &Json,
        valid: fn(&str) -> bool,
        reason: fn(String) -> Reason,
    ) -> ParseList {
        let list = |items: &Json| -> Result<Vec<String>, Issue> {
            let items = (items.as_array()).ok_or(Issue::from(Reason::Type(Expected::Strings)))?;
            if items.len() > MAX_DISCOVER_PATTERNS {
                return Err(Reason::TooMany(MAX_DISCOVER_PATTERNS).into());
            }
            let mut out: Vec<String> = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let at = |reason: Reason| Issue::from(reason).index(index);
                let text = item
                    .as_str()
                    .ok_or_else(|| at(Reason::Type(Expected::String)))?;
                if !valid(text) {
                    return Err(at(reason(text.to_owned())));
                }
                if out.iter().any(|seen| seen == text) {
                    return Err(at(Reason::Duplicate(quoted(text))));
                }
                out.push(text.to_owned());
            }
            Ok(out)
        };
        let Some(object) = value.as_object() else {
            return Ok(Self::from(list(value)?));
        };
        if object.is_empty() {
            return Err(Reason::Empty.into());
        }
        let mut listed = Vec::with_capacity(object.len());
        for (key, items) in object {
            if !PLATFORM_VALUE_KEYS.contains(&key.as_str()) {
                return Err(Issue::from(Reason::BadPlatformKey(key.clone()))
                    .at(key)
                    .on_key());
            }
            listed.push((key.clone(), list(items).map_err(|issue| issue.at(key))?));
        }
        Ok(Self { listed })
    }
}

pub(super) type ParseList = Result<SystemList, Issue>;

/// 一个可以按系统分别给出的非空字符串。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemText {
    /// 系统名称或 `default` 及其值。直接写成字符串时只有 `default` 一项。
    listed: Vec<(String, String)>,
}

impl SystemText {
    /// 返回在系统 `platform` 上使用的值：该系统自己的值，没有时为 `default` 的值。系统未知时
    /// 使用 `default` 的值。
    pub fn on(&self, platform: Option<Platform>) -> Option<&str> {
        let find = |key: &str| self.listed.iter().find(|(name, _)| name == key);
        let own = platform.and_then(|platform| find(platform.key()));
        own.or_else(|| find("default"))
            .map(|(_, text)| text.as_str())
    }

    /// 读取字符串或按系统取值的对象，`valid` 检查每个值，`reason` 给出不合格的原因。问题的
    /// 位置相对于该值。
    pub(super) fn parse(
        value: &Json,
        valid: fn(&str) -> bool,
        reason: fn(String) -> Reason,
    ) -> Result<Self, Issue> {
        let text = |item: &Json| -> Result<String, Issue> {
            let text = (item.as_str())
                .filter(|text| !text.is_empty())
                .ok_or(Issue::from(Reason::Type(Expected::Text)))?;
            if !valid(text) {
                return Err(reason(text.to_owned()).into());
            }
            Ok(text.to_owned())
        };
        let Some(object) = value.as_object() else {
            if value.as_str().is_none() {
                return Err(Reason::Type(Expected::StringOrObject).into());
            }
            return Ok(Self {
                listed: vec![("default".to_owned(), text(value)?)],
            });
        };
        if object.is_empty() {
            return Err(Reason::Empty.into());
        }
        let mut listed = Vec::with_capacity(object.len());
        for (key, item) in object {
            if !PLATFORM_VALUE_KEYS.contains(&key.as_str()) {
                return Err(Issue::from(Reason::BadPlatformKey(key.clone()))
                    .at(key)
                    .on_key());
            }
            listed.push((key.clone(), text(item).map_err(|issue| issue.at(key))?));
        }
        Ok(Self { listed })
    }
}

/// 选项的候选值从哪里找。
#[derive(Debug, Clone, PartialEq)]
pub struct Discover {
    /// 文件模式：相对于项目根目录，或以 `~/` 开头相对于主目录。各段可以含有 `*` 与 `?`。
    pub files: SystemList,
    /// 程序名模式，在 `PATH` 的各目录中查找，可以含有 `*` 与 `?`。
    pub path: SystemList,
    /// 列出候选值的命令，各项适用于不同的系统。没有声明时为空。
    pub commands: Vec<Command>,
    /// 菜单中「浏览…」选择的对象，没有声明时不显示。
    pub browse: Option<Browse>,
    /// 值为空（「自动」）时引用代入的程序名或路径，按运行命令的主机的系统取值。没有声明时
    /// 照常代入空值。
    pub auto: Option<SystemText>,
    /// 运行时输入写了 `"required": true`：查找结束、一项也没有找到且值为空时，菜单与对话框
    /// 中提示所需的程序。
    pub required: bool,
    /// 清单中 `command` 的原文，读完设置与输入后由 [`parse_commands`] 换成 `commands`。
    command: Option<Json>,
}

impl Discover {
    /// 读取条目 `item` 中的 `discover`，没有写时返回 `None`。`required` 是运行时输入的
    /// `required`。问题的位置相对于条目。
    pub(super) fn parse(item: &Json, required: bool) -> Result<Option<Self>, Issue> {
        let Some(value) = item.get("discover") else {
            return Ok(None);
        };
        Self::read(value, required)
            .map(Some)
            .map_err(|issue| issue.at("discover"))
    }

    fn read(value: &Json, required: bool) -> Result<Self, Issue> {
        if value.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        if let Some(issue) = unknown_keys(value, DISCOVER_FIELDS).into_iter().next() {
            return Err(issue);
        }
        let list = |key: &str, valid, reason| match value.get(key) {
            Some(items) => SystemList::parse(items, valid, reason).map_err(|issue| issue.at(key)),
            None => Ok(SystemList::default()),
        };
        let files = list("files", valid_file_pattern, Reason::DiscoverPattern)?;
        let path = list("path", valid_name_pattern, Reason::DiscoverName)?;
        let browse = optional_choice(value, "browse", DISCOVER_BROWSE)?.map(|name| match name {
            "folder" => Browse::Folder,
            _ => Browse::File,
        });
        let auto = value.get("auto").map(|auto| {
            SystemText::parse(auto, valid_auto, Reason::DiscoverAuto).map_err(|i| i.at("auto"))
        });
        let auto = auto.transpose()?;
        let command = value.get("command").cloned();
        if command
            .as_ref()
            .is_some_and(|item| item.as_object().is_none())
        {
            return Err(Issue::from(Reason::Type(Expected::Object)).at("command"));
        }
        if files.is_empty() && path.is_empty() && command.is_none() && browse.is_none() {
            return Err(Reason::Empty.into());
        }
        Ok(Self {
            files,
            path,
            commands: Vec::new(),
            browse,
            auto,
            required,
            command,
        })
    }

    /// 返回值为空时在系统 `platform` 上代入的 `auto`，没有声明或没有该系统的值时为 `None`。
    pub fn auto_on(&self, platform: Option<Platform>) -> Option<&str> {
        self.auto.as_ref()?.on(platform)
    }

    /// 返回在系统 `platform` 上运行的列出命令。系统未知且有多项时返回 `None`。
    pub fn command_on(&self, platform: Option<Platform>) -> Option<&Command> {
        match platform {
            Some(platform) => (self.commands.iter()).find(|item| item.platforms.contains(platform)),
            None if self.commands.len() == 1 => self.commands.first(),
            None => None,
        }
    }
}

/// 读取 `discover` 中 `command` 的原文，换成适用于各系统的命令。`discover` 是设置或输入的
/// `discover`。问题的位置相对于设置或输入。
pub(super) fn parse_commands(
    discover: &mut Discover,
    scope: &Scope<'_>,
    notes: &mut Vec<Issue>,
) -> Result<(), Issue> {
    let Some(raw) = discover.command.take() else {
        return Ok(());
    };
    let at = |issue: Issue| issue.at("command").at("discover");
    if let Some(issue) = unknown_keys(&raw, DISCOVER_COMMAND_FIELDS)
        .into_iter()
        .next()
    {
        return Err(at(issue));
    }
    check_variables(&raw, scope).map_err(at)?;
    let mut item = raw;
    if let Json::Object(object) = &mut item {
        for (key, value) in [
            ("id", "discover"),
            ("title", "discover"),
            ("in", "background"),
        ] {
            object.insert(key.to_owned(), Json::String(value.to_owned()));
        }
    }
    let mut found = Vec::new();
    let commands = Command::parse(&item, scope, &mut found).map_err(at);
    notes.extend(found.into_iter().map(at));
    discover.commands = commands?;
    Ok(())
}

/// 检查列出命令中的变量：只能引用非机密设置、`${project:root}`、`${plugin:dir}` 与运行主机的
/// 系统和架构，菜单打开时不一定有当前文件，也不询问输入。
fn check_variables(raw: &Json, scope: &Scope<'_>) -> Result<(), Issue> {
    let mut texts = Vec::new();
    strings_in(raw, &mut texts);
    for reference in texts.iter().flat_map(|text| references(text)) {
        let allowed = match reference.1 {
            Some(Reference::Setting(key)) => !scope.setting(key).is_some_and(|s| s.is_secret()),
            Some(Reference::Context(variable)) => matches!(
                variable,
                ContextVariable::ProjectRoot
                    | ContextVariable::PluginDir
                    | ContextVariable::HostOs
                    | ContextVariable::HostArch
            ),
            Some(Reference::Input(_) | Reference::Nearest(_)) => false,
            Some(Reference::Unknown(_)) | None => true,
        };
        if let Some(reference) = reference.1.filter(|_| !allowed) {
            let name = written(reference);
            return Err(Issue::from(Reason::DiscoverVariable(name.clone())).marking(&name));
        }
    }
    Ok(())
}

/// 收集 `value` 中的全部字符串。
fn strings_in<'a>(value: &'a Json, out: &mut Vec<&'a str>) {
    match value {
        Json::String(text) => out.push(text),
        Json::Array(items) => items.iter().for_each(|item| strings_in(item, out)),
        Json::Object(object) => object.values().for_each(|item| strings_in(item, out)),
        _ => {}
    }
}

/// 文件模式：相对于项目根目录或以 `~/` 开头，各段不为空、`.` 或 `..`，不含变量与盘符。`/` 与
/// `\` 都是分隔符。
fn valid_file_pattern(text: &str) -> bool {
    let rest = match text.strip_prefix("~/") {
        Some(rest) => rest,
        None if text.starts_with('~') => return false,
        None => text,
    };
    !rest.is_empty()
        && !text.contains(['\0', ':'])
        && !text.contains("${")
        && rest
            .split(['/', '\\'])
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// `auto` 的值：程序名，或绝对路径、以 `~/` 开头的路径，不含变量与控制字符，至多
/// [`MAX_CHOICE_CHARS`] 个字符。
fn valid_auto(text: &str) -> bool {
    !text.contains("${")
        && !text.chars().any(char::is_control)
        && text.chars().count() <= MAX_CHOICE_CHARS
        && (permissions::valid_name(text) || check_global_path(text).is_none())
}

/// 程序名模式：一个文件名，不含分隔符、盘符与变量。
fn valid_name_pattern(text: &str) -> bool {
    !text.is_empty()
        && text != "."
        && text != ".."
        && !text.contains(['/', '\\', ':', '\0'])
        && !text.contains("${")
}

/// 名称 `name` 是否与模式 `pattern` 相符：`*` 匹配任意多个字符，`?` 匹配一个字符。
/// `ignore_case` 为真时不区分 ASCII 大小写。
pub fn glob_matches(pattern: &str, name: &str, ignore_case: bool) -> bool {
    let same = |a: char, b: char| a == b || ignore_case && a.eq_ignore_ascii_case(&b);
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    let (mut p, mut n) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        match pattern.get(p) {
            Some('*') => {
                star = Some((p, n));
                p += 1;
            }
            Some(&c) if c == '?' || same(c, name[n]) => {
                p += 1;
                n += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    p = at + 1;
                    n = from + 1;
                    star = Some((at, from + 1));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

/// 列出命令的一行输出：`值<Tab>显示文字`，显示文字可以省略。空行、含有控制字符或过长的值
/// 返回 `None`。
pub fn parse_discovered_line(line: &str) -> Option<(String, Option<String>)> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let (value, label) = match line.split_once('\t') {
        Some((value, label)) => (value, Some(label.trim())),
        None => (line, None),
    };
    let value = value.trim();
    if value.is_empty()
        || value.chars().count() > MAX_CHOICE_CHARS
        || value.chars().any(char::is_control)
    {
        return None;
    }
    let label = label
        .filter(|label| !label.is_empty() && !label.chars().any(char::is_control))
        .map(|label| label.chars().take(200).collect());
    Some((value.to_owned(), label))
}
