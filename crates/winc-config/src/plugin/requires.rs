//! 插件或命令运行前须能找到的程序（`requires`）。
//!
//! 清单只声明程序，不运行它们。检查在用户运行命令、打开插件页，以及格式化、修复和语言服务器
//! 将要使用插件的工具时进行，见各调用方。

use crate::Json;

use super::discover::SystemText;
use super::issue::{Expected, Issue, Reason, optional_text, text, unknown_keys};
use super::keys::REQUIREMENT_FIELDS;
use super::{
    Platform, Setting, SettingType, check_global_path, permissions, valid_git_url, valid_key,
};

/// 一个 `requires` 列表最多的项数。
pub const MAX_REQUIREMENTS: usize = 16;

/// `message` 的字符数上限，按翻译前后的文字分别检查。
pub const MAX_REQUIREMENT_MESSAGE_CHARS: usize = 500;

/// 运行前须能找到的一个程序。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    /// 清单中写的 `program`：程序名，或引用设置的 `${setting:<key>}`。判断重复时按它比较。
    pub program: String,
    /// `program` 引用的设置的键，`program` 是程序名时为 `None`。
    pub setting: Option<String>,
    /// 引用的设置为空时查找的程序名，可以按系统分别给出。
    pub fallback: Option<SystemText>,
    /// 引用的选项设置的 `discover.auto`：设置为空、在该系统上又没有 `fallback` 时查找它。
    pub auto: Option<SystemText>,
    /// 找不到程序时显示的说明，可以引用翻译表。
    pub message: Option<String>,
    /// 安装或帮助页面的 `https://` 地址。
    pub url: Option<String>,
    /// 安装该程序的本插件命令的标识，不含插件标识。命令是否存在由清单检查报告。
    pub install: Option<String>,
}

/// 检查一项需要的程序时查找的对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    /// 按程序名查找：先在项目中存放程序的目录，再在 `PATH` 中。
    Program(String),
    /// 设置给出的路径，须存在且是文件。以 `~/` 开头时相对于运行主机上用户的主目录。
    Path(String),
}

impl Wanted {
    /// 提示和插件页中显示的名称：程序名或路径。
    pub fn name(&self) -> &str {
        match self {
            Self::Program(name) | Self::Path(name) => name,
        }
    }
}

impl Requirement {
    /// 返回在系统 `platform` 的主机上要查找的对象。`value` 返回设置的当前值，只对引用设置的项
    /// 调用。设置为空时查找 [`Requirement::unset`]，没有时无需查找，返回 `None`。
    pub fn wanted<'a>(
        &self,
        value: impl FnOnce(&str) -> Option<&'a str>,
        platform: Option<Platform>,
    ) -> Option<Wanted> {
        match &self.setting {
            None => Some(Wanted::Program(self.program.clone())),
            Some(key) => setting_program(value(key).unwrap_or_default(), self.unset(platform)),
        }
    }

    /// 返回引用的设置为空时在系统 `platform` 上查找的程序或路径：`fallback` 在该系统上的值，
    /// 没有时为设置的 `discover.auto` 在该系统上的值。
    pub fn unset(&self, platform: Option<Platform>) -> Option<&str> {
        let auto = || self.auto.as_ref()?.on(platform);
        (self.fallback.as_ref())
            .and_then(|fallback| fallback.on(platform))
            .or_else(auto)
    }
}

/// 把设置中给出的程序 `value` 换成查找的对象：程序名按名称查找，其余按路径检查。值为空时按
/// 同样的规则查找 `unset`，没有 `unset` 时返回 `None`。
pub fn setting_program(value: &str, unset: Option<&str>) -> Option<Wanted> {
    let value = match value.trim() {
        "" => unset?.trim(),
        value => value,
    };
    Some(if permissions::valid_name(value) {
        Wanted::Program(value.to_owned())
    } else {
        Wanted::Path(value.to_owned())
    })
}

/// 返回命令实际要求的程序：先是插件的列表，再是命令自己的列表。命令写了与插件相同的 `program`
/// 时，以命令的这一项代替插件的那一项，使命令可以给出更具体的说明。
pub fn merged(plugin: &[Requirement], own: &[Requirement]) -> Vec<Requirement> {
    let mut out: Vec<Requirement> = plugin.to_vec();
    for requirement in own {
        match out
            .iter_mut()
            .find(|item| item.program == requirement.program)
        {
            Some(item) => *item = requirement.clone(),
            None => out.push(requirement.clone()),
        }
    }
    out
}

/// 读取 `requires` 列表，`settings` 是插件声明的设置。问题的位置相对于列表。
pub(super) fn parse_list(value: &Json, settings: &[Setting]) -> Result<Vec<Requirement>, Issue> {
    let items = value
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Array)))?;
    if items.len() > MAX_REQUIREMENTS {
        return Err(Reason::TooMany(MAX_REQUIREMENTS).into());
    }
    let mut out: Vec<Requirement> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let requirement = parse(item, settings).map_err(|issue| issue.index(index))?;
        if out.iter().any(|seen| seen.program == requirement.program) {
            let issue = Issue::from(Reason::RepeatedProgram(requirement.program));
            return Err(issue.at("program").index(index));
        }
        out.push(requirement);
    }
    Ok(out)
}

/// 逐项读取清单顶层的 `requires`，跳过无效的项。`report` 收到每项的问题，位置相对于列表。
pub(super) fn parse_each(
    value: &Json,
    settings: &[Setting],
    mut report: impl FnMut(Issue),
) -> Vec<Requirement> {
    let Some(items) = value.as_array() else {
        report(Reason::Type(Expected::Array).into());
        return Vec::new();
    };
    let mut out: Vec<Requirement> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if index == MAX_REQUIREMENTS {
            report(Issue::from(Reason::TooMany(MAX_REQUIREMENTS)));
            break;
        }
        match parse(item, settings) {
            Ok(requirement) if out.iter().any(|seen| seen.program == requirement.program) => {
                let issue = Issue::from(Reason::RepeatedProgram(requirement.program));
                report(issue.at("program").index(index));
            }
            Ok(requirement) => out.push(requirement),
            Err(issue) => report(issue.index(index)),
        }
    }
    out
}

/// 读取一项需要的程序，问题的位置相对于该项。
fn parse(item: &Json, settings: &[Setting]) -> Result<Requirement, Issue> {
    if item.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    if let Some(issue) = unknown_keys(item, REQUIREMENT_FIELDS).into_iter().next() {
        return Err(issue);
    }
    let at = |reason: Reason, key: &str| Issue::from(reason).at(key);
    let program = match item.get("program") {
        None => return Err(Reason::Missing("program").into()),
        Some(Json::String(text)) if text.is_empty() => return Err(at(Reason::Empty, "program")),
        Some(value) => text(value).map_err(|issue| issue.at("program"))?,
    };
    let setting = if program.contains("${") {
        let key = program
            .strip_prefix("${setting:")
            .and_then(|rest| rest.strip_suffix('}'))
            .filter(|key| valid_key(key))
            .ok_or_else(|| at(Reason::ProgramReference(program.clone()), "program"))?;
        let declared = (settings.iter().find(|setting| setting.key == key))
            .ok_or_else(|| at(Reason::UnknownSetting(key.to_owned()), "program"))?;
        if !names_programs(declared) {
            return Err(at(Reason::ProgramSetting(key.to_owned()), "program"));
        }
        Some(key.to_owned())
    } else if permissions::valid_name(&program) {
        None
    } else {
        return Err(at(Reason::BadProgram(program), "program"));
    };
    let fallback = item.get("fallback").map(|value| {
        SystemText::parse(value, permissions::valid_name, Reason::BadProgram)
            .map_err(|issue| issue.at("fallback"))
    });
    let fallback = fallback.transpose()?;
    let auto = (setting.as_ref())
        .and_then(|key| settings.iter().find(|declared| declared.key == *key))
        .and_then(|declared| declared.discover.as_ref()?.auto.clone());
    if fallback.is_some() && setting.is_none() {
        return Err(Issue::from(Reason::FallbackNeedsSetting)
            .at("fallback")
            .on_key());
    }
    let message = optional_text(item, "message")?;
    if message
        .as_deref()
        .is_some_and(|text| text.chars().count() > MAX_REQUIREMENT_MESSAGE_CHARS)
    {
        let reason = Reason::TooManyChars(MAX_REQUIREMENT_MESSAGE_CHARS);
        return Err(at(reason, "message"));
    }
    let url = optional_text(item, "url")?;
    if let Some(url) = url.as_deref().filter(|url| !valid_git_url(url)) {
        return Err(at(Reason::BadUrl(url.to_owned()), "url"));
    }
    let install = optional_text(item, "install")?
        .map(|id| super::check_local_id(id, "install"))
        .transpose()?;
    Ok(Requirement {
        program,
        setting,
        fallback,
        auto,
        message,
        url,
        install,
    })
}

/// 设置的值是否可以是程序：文件设置，或每个选项都是空文字、程序名或路径的选择设置。
fn names_programs(setting: &Setting) -> bool {
    match setting.kind {
        SettingType::File => true,
        SettingType::Choice => setting.options.iter().all(|option| {
            option.is_empty()
                || permissions::valid_name(option)
                || check_global_path(option).is_none()
        }),
        _ => false,
    }
}
