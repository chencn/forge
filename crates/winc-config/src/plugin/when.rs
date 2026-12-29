//! 插件界面条目、命令与对话框行的显示条件。

use std::collections::BTreeMap;

use super::inputs::{Input, InputType};
use super::issue::{Expected, Issue, Reason, optional_bool, strings, unknown_keys};
use super::keys::{ROW_WHEN_FIELDS, WHEN_FIELDS};
use super::platforms::{Platform, Platforms};
use super::settings::{Setting, SettingType};
use super::{Json, relative_path};

/// `projectFiles` 中一个路径最多包含的段数。
pub const MAX_PROJECT_FILE_SEGMENTS: usize = 8;

/// 插件界面条目与快捷键的生效条件及保存时运行命令的条件。
///
/// 各字段同时成立时条件成立，一个字段中的多个取值满足其一即可。
#[derive(Debug, Default, Clone, PartialEq)]
pub struct When {
    /// 目标语言标识。
    pub languages: Option<Vec<String>>,
    /// 目标文件扩展名。
    pub extensions: Option<Vec<String>>,
    /// 目标文件名。
    pub file_names: Option<Vec<String>>,
    /// 项目目录下的路径，各段可以用 `*` 匹配段内任意文字。
    pub project_files: Option<Vec<String>>,
    /// 项目所在 Git 仓库远程地址的主机：主机模式，或 `${setting:<id>}` 引用的本插件字符串设置。
    pub git_hosts: Option<Vec<String>>,
    /// 本插件设置的键与可取的值，当前值等于其中之一时成立。
    pub settings: Option<BTreeMap<String, Vec<Json>>>,
    /// 同一对话框中设置或输入的键与可取的值，按对话框中当前显示的值判断。
    pub values: Option<BTreeMap<String, Vec<Json>>>,
    /// 为 `true` 时只在远端项目中成立，为 `false` 时只在本机项目或没有项目时成立。
    pub remote: Option<bool>,
    /// 运行命令的主机的系统须在其中，不要求包含在插件声明的系统之内。
    pub platforms: Option<Platforms>,
}

// 条件中的数值均为有限数，比较满足自反性。
impl Eq for When {}

impl When {
    /// 判断两组条件是否因文件属性、设置、远端状态或平台而互斥。
    pub fn excludes(&self, other: &Self) -> bool {
        let disjoint = |left: &Option<Vec<String>>, right: &Option<Vec<String>>, ignore_case| {
            left.as_ref()
                .zip(right.as_ref())
                .is_some_and(|(left, right)| {
                    left.iter().all(|left| {
                        !right.iter().any(|right| {
                            left == right
                                || (ignore_case && left.to_lowercase() == right.to_lowercase())
                        })
                    })
                })
        };
        // 两组条件均允许 Windows 时，按小写比较文件名。
        let windows = [self.platforms, other.platforms]
            .into_iter()
            .flatten()
            .all(|platforms| platforms.contains(Platform::Windows));
        disjoint(&self.extensions, &other.extensions, true)
            || disjoint(&self.languages, &other.languages, false)
            || disjoint(&self.file_names, &other.file_names, windows)
            || self.settings.iter().flatten().any(|(key, values)| {
                other
                    .settings
                    .as_ref()
                    .and_then(|settings| settings.get(key))
                    .is_some_and(|other| values.iter().all(|value| !other.contains(value)))
            })
            || self
                .remote
                .zip(other.remote)
                .is_some_and(|(left, right)| left != right)
            || self
                .platforms
                .zip(other.platforms)
                .is_some_and(|(left, right)| left.without(right) == left)
    }

    /// 读取条目的 `when` 字段，没有时返回始终成立的条件。问题的位置相对于条目。
    pub(super) fn parse(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        item.get("when").map_or_else(
            || Ok(Self::default()),
            |when| Self::parse_with(when, false, "when", notes),
        )
    }

    /// 读取条目中 `field` 字段的条件对象，不接受 `values`。问题的位置相对于条目。
    pub(super) fn parse_object(
        when: &Json,
        field: &str,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        Self::parse_with(when, false, field, notes)
    }

    /// 读取只依据插件设置取值的条目（工具条目和设置项）的 `when` 字段，只接受 `settings`，
    /// 其他键作为未知键报告并忽略。问题的位置相对于条目。
    pub(super) fn parse_settings(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        let Some(when) = item.get("when") else {
            return Ok(Self::default());
        };
        if when.as_object().is_none() {
            return Err(Issue::from(Reason::Type(Expected::Object)).at("when"));
        }
        notes.extend(
            unknown_keys(when, &["settings"])
                .into_iter()
                .map(|issue| issue.at("when")),
        );
        let settings =
            value_map(when.get("settings")).map_err(|issue| issue.at("settings").at("when"))?;
        Ok(Self {
            settings,
            ..Self::default()
        })
    }

    /// 读取对话框行的 `when` 字段，接受 `values`。问题的位置相对于行。
    pub(super) fn parse_row(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        item.get("when").map_or_else(
            || Ok(Self::default()),
            |when| Self::parse_with(when, true, "when", notes),
        )
    }

    fn parse_with(
        when: &Json,
        allow_values: bool,
        field: &str,
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        if when.as_object().is_none() {
            return Err(Issue::from(Reason::Type(Expected::Object)).at(field));
        }
        let allowed = if allow_values {
            ROW_WHEN_FIELDS
        } else {
            WHEN_FIELDS
        };
        if !allow_values
            && when
                .as_object()
                .is_some_and(|object| object.contains_key("values"))
        {
            return Err(Issue::from(Reason::RowOnly).at("values").at(field).on_key());
        }
        notes.extend(
            unknown_keys(when, allowed)
                .into_iter()
                .map(|issue| issue.at(field)),
        );
        Self::read(when, allow_values).map_err(|issue| issue.at(field))
    }

    fn read(when: &Json, allow_values: bool) -> Result<Self, Issue> {
        let list = |key: &'static str, check: &dyn Fn(&str) -> Option<Reason>| {
            let values = strings(when, key)?;
            for (index, value) in values.iter().enumerate() {
                if let Some(reason) = check(value) {
                    return Err(Issue::from(reason).index(index).at(key));
                }
            }
            Ok(when.get(key).map(|_| values))
        };
        let language =
            |id: &str| (!super::valid_language_id(id)).then(|| Reason::BadLanguage(id.to_owned()));
        let extension = |ext: &str| {
            (!super::valid_extension(ext)).then(|| Reason::BadExtension(ext.to_owned()))
        };
        let file_name = |name: &str| {
            (!super::valid_file_name(name)).then(|| Reason::BadFileName(name.to_owned()))
        };
        let project_file = |path: &str| {
            (!valid_project_file(path))
                .then(|| Reason::BadProjectFile(path.to_owned(), MAX_PROJECT_FILE_SEGMENTS))
        };
        let host = |host: &str| {
            (git_host_setting(host).is_none() && !valid_host_pattern(host))
                .then(|| Reason::BadHost(host.to_owned()))
        };
        Ok(Self {
            languages: list("languages", &language)?,
            extensions: list("extensions", &extension)?,
            file_names: list("fileNames", &file_name)?,
            project_files: list("projectFiles", &project_file)?,
            git_hosts: list("gitHosts", &host)?,
            settings: value_map(when.get("settings")).map_err(|issue| issue.at("settings"))?,
            values: if allow_values {
                value_map(when.get("values")).map_err(|issue| issue.at("values"))?
            } else {
                None
            },
            remote: optional_bool(when, "remote")?,
            platforms: match when.get("platforms") {
                Some(_) => Some(Platforms::read(when, Platforms::ALL)?),
                None => None,
            },
        })
    }

    /// 检查 `settings` 与 `gitHosts` 引用的设置：须为本插件的非机密设置，取值须符合设置的
    /// 声明，`gitHosts` 引用的须为字符串设置。问题的位置相对于条件对象。
    pub(super) fn check_settings(&self, settings: &[Setting]) -> Result<(), Issue> {
        self.check_settings_for(settings, None)
    }

    pub(super) fn check_settings_for(
        &self,
        settings: &[Setting],
        self_key: Option<&str>,
    ) -> Result<(), Issue> {
        for (key, values) in self.settings.iter().flatten() {
            let at = |reason: Reason| Issue::from(reason).at(key).at("settings");
            let Some(setting) = settings
                .iter()
                .find(|setting| setting.key == *key && self_key != Some(setting.key.as_str()))
            else {
                return Err(at(Reason::UnknownSetting(key.clone())).on_key());
            };
            if setting.is_secret() {
                return Err(at(Reason::SecretCondition(key.clone())).on_key());
            }
            if setting.kind == SettingType::Flags {
                return Err(at(Reason::FlagsCondition(key.clone())).on_key());
            }
            for value in values {
                setting.check(value).map_err(at)?;
            }
        }
        for (index, host) in self.git_hosts.iter().flatten().enumerate() {
            let Some(key) = git_host_setting(host) else {
                continue;
            };
            let at = |reason: Reason| Issue::from(reason).index(index).at("gitHosts");
            match settings.iter().find(|setting| setting.key == key) {
                None => return Err(at(Reason::UnknownSetting(key.to_owned()))),
                Some(setting) if setting.kind != SettingType::String => {
                    return Err(at(Reason::HostSetting(key.to_owned())));
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    /// 检查 `values` 引用的键：须为对话框中显示的非机密设置或输入，取值须符合其声明。问题的
    /// 位置相对于条件对象。
    pub(super) fn check_values(
        &self,
        settings: &[&Setting],
        inputs: &[&Input],
    ) -> Result<(), Issue> {
        for (key, values) in self.values.iter().flatten() {
            let at = |reason: Reason| Issue::from(reason).at(key).at("values");
            let setting = settings.iter().find(|setting| setting.key == *key);
            let input = inputs.iter().find(|input| input.key == *key);
            if setting.is_some_and(|setting| setting.kind == SettingType::Flags)
                || input.is_some_and(|input| input.kind == InputType::Flags)
            {
                return Err(at(Reason::FlagsCondition(key.clone())).on_key());
            }
            for value in values {
                match (setting, input) {
                    (Some(setting), _) if !setting.is_secret() => {
                        setting.check(value).map_err(at)?;
                    }
                    (_, Some(input)) if !input.is_secret() => {
                        input.check_value(value).map_err(at)?;
                    }
                    (Some(_), _) | (_, Some(_)) => {
                        return Err(at(Reason::SecretCondition(key.clone())).on_key());
                    }
                    (None, None) => {
                        return Err(at(Reason::UnshownValue(key.clone())).on_key());
                    }
                }
            }
        }
        Ok(())
    }

    /// 按设置的当前值判断 `settings` 是否成立。
    pub fn settings_hold<'a>(&self, current: impl Fn(&str) -> Option<&'a Json>) -> bool {
        self.settings.iter().flatten().all(|(key, values)| {
            current(key).is_some_and(|value| values.iter().any(|candidate| candidate == value))
        })
    }

    /// 按对话框中当前显示的值判断 `values` 是否成立。
    pub fn values_hold(&self, current: impl Fn(&str) -> Option<Json>) -> bool {
        self.values
            .iter()
            .flatten()
            .all(|(key, values)| current(key).is_some_and(|value| values.contains(&value)))
    }
}

/// 读取键到一个值或一组值的对象，值只能是布尔、有限数或字符串。问题的位置相对于该对象。
fn value_map(value: Option<&Json>) -> Result<Option<BTreeMap<String, Vec<Json>>>, Issue> {
    let Some(value) = value else {
        return Ok(None);
    };
    let object = value
        .as_object()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Object)))?;
    let scalar = |value: &Json| match value {
        Json::Bool(_) | Json::String(_) => Some(value.clone()),
        Json::Number(number) if number.is_finite() => Some(value.clone()),
        _ => None,
    };
    let mut map = BTreeMap::new();
    for (key, entry) in object {
        let invalid = || Issue::from(Reason::Type(Expected::Scalars)).at(key);
        let values = match entry.as_array() {
            Some([]) => return Err(Issue::from(Reason::Empty).at(key)),
            Some(items) => items
                .iter()
                .map(scalar)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(invalid)?,
            None => vec![scalar(entry).ok_or_else(invalid)?],
        };
        map.insert(key.clone(), values);
    }
    Ok(Some(map))
}

/// `projectFiles` 中的路径：不以 `/` 开头，不含 `\`、`.`、`..` 或空段，至多 8 段。
pub(super) fn valid_project_file(text: &str) -> bool {
    text.split('/').count() <= MAX_PROJECT_FILE_SEGMENTS
        && relative_path(&text.replace('*', "x")).is_some()
}

/// `gitHosts` 中的主机模式：非空，只含小写 ASCII 字母、数字、`.`、`-` 与 `*`。
fn valid_host_pattern(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-*".contains(&b))
}

/// 返回 `gitHosts` 中 `${setting:<id>}` 写法引用的设置键，其他写法返回 `None`。
pub fn git_host_setting(value: &str) -> Option<&str> {
    let key = value.strip_prefix("${setting:")?.strip_suffix('}')?;
    (!key.is_empty() && !key.contains(['$', '{', '}'])).then_some(key)
}

/// 名称是否匹配路径的一段，`*` 匹配任意长度的文字。
pub fn segment_matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.len() >= last.len() && rest.ends_with(last)
}
