//! 插件声明的设置及其默认值。

use std::collections::BTreeMap;

use crate::Json;

use super::arguments::{Flag, MAX_FLAG_ITEMS, argument, check_picked, picked};
use super::constraints::{Constraints, Violation, check_global_path};
use super::discover::{Discover, MAX_CHOICE_CHARS};
use super::inputs::parse_extensions;
use super::issue::{
    Expected, Issue, Reason, optional_bool, optional_choice, optional_string, quoted, required,
    string, strings, text_field, unknown_keys,
};
use super::keys::{SETTING_FIELDS, SETTING_PAGES, SETTING_TYPES};
use super::when::When;

pub(crate) fn valid_key(key: &str) -> bool {
    key.as_bytes().split_first().is_some_and(|(first, rest)| {
        first.is_ascii_alphabetic()
            && rest
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || b".-_".contains(byte))
    })
}

/// 设置所用的控件和值类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingType {
    /// 字符串。
    String,
    /// 开关。
    Boolean,
    /// 有限数值。
    Number,
    /// 从固定选项中选择字符串。
    Choice,
    /// 从固定选项中勾选任意几项，值为所选选项的数组，每项一个参数。
    Flags,
    /// 文件路径，绝对路径或以 `~/` 开头。
    File,
    /// 文件夹路径，绝对路径或以 `~/` 开头。
    Folder,
    /// 只保存在系统凭据存储中的机密文本。
    Secret,
}

/// 一个插件声明的设置。
#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    /// 插件内的设置标识。
    pub key: String,
    /// 设置标题。
    pub title: String,
    /// 设置说明。
    pub description: String,
    /// 设置类型。
    pub kind: SettingType,
    /// 初始值。
    pub default: Json,
    /// 可选的字符串，按清单中的顺序排列。
    pub options: Vec<String>,
    /// 与 `options` 对应的可选显示标签，未提供时为空。
    pub option_labels: Vec<String>,
    /// 文本、路径与机密字段的占位提示。
    pub placeholder: String,
    /// 数值与文本的取值约束。
    pub constraints: Constraints,
    /// 文本设置是否使用多行输入框。
    pub multiline: bool,
    /// 文件设置允许的扩展名，均为不含点号的小写字符串。
    pub extensions: Vec<String>,
    /// 布尔设置作为整个参数引用时代入的参数，未声明时按文字代入 `true` 或 `false`。
    pub flag: Option<Flag>,
    /// 选项设置打开菜单时列出候选值的方式，没有声明时只有 `options`。
    pub discover: Option<Discover>,
    /// 是否同时列在设置的语言服务器页中。
    pub lsp_page: bool,
    /// 显示条件。只读取 `settings`，为空时始终显示。
    pub when: When,
}

impl Setting {
    pub(super) fn parse(item: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        if item.as_object().is_none() {
            return Err(Reason::Type(Expected::Object).into());
        }
        notes.extend(unknown_keys(item, SETTING_FIELDS));
        let key = text_field(item, "key")?;
        if !valid_key(&key) {
            return Err(Issue::from(Reason::BadKey(key)).at("key"));
        }
        let title = text_field(item, "title")?;
        let description = optional_string(item, "description")?;
        let type_name = optional_choice(item, "type", SETTING_TYPES)?
            .ok_or(Reason::MissingOneOf("type", SETTING_TYPES))?;
        let kind = match type_name {
            "string" => SettingType::String,
            "boolean" => SettingType::Boolean,
            "number" => SettingType::Number,
            "choice" => SettingType::Choice,
            "flags" => SettingType::Flags,
            "file" => SettingType::File,
            "folder" => SettingType::Folder,
            _ => SettingType::Secret,
        };
        let not_for = |key: &str| Issue::from(Reason::NotForType(type_name.to_owned())).at(key);
        let textual = matches!(kind, SettingType::String | SettingType::Secret);
        let constraints =
            Constraints::parse(item, kind == SettingType::Number, textual, type_name)?;
        let placeholder = match item.get("placeholder") {
            Some(_) if !textual && !matches!(kind, SettingType::File | SettingType::Folder) => {
                return Err(not_for("placeholder"));
            }
            _ => optional_string(item, "placeholder")?,
        };
        let multiline = match item.get("multiline") {
            Some(_) if kind != SettingType::String => return Err(not_for("multiline")),
            _ => optional_bool(item, "multiline")?.unwrap_or(false),
        };
        let extensions = match item.get("extensions") {
            Some(_) if kind != SettingType::File => return Err(not_for("extensions")),
            Some(value) => parse_extensions(value).map_err(|issue| issue.at("extensions"))?,
            None => Vec::new(),
        };
        let flag = match ["flag", "offFlag"]
            .into_iter()
            .find(|key| item.get(key).is_some())
        {
            Some(key) if kind != SettingType::Boolean => return Err(not_for(key)),
            _ => Flag::parse(item)?,
        };
        let discover = match item.get("discover") {
            Some(_) if kind != SettingType::Choice => return Err(not_for("discover")),
            _ => Discover::parse(item, false)?,
        };
        let lsp_page = optional_choice(item, "page", SETTING_PAGES)?.is_some();
        let when = When::parse_settings(item, notes)?;
        let default = match (kind, item.get("default")) {
            (SettingType::Secret, None) => Json::String(String::new()),
            (SettingType::Choice, None) if discover.is_some() => Json::String(String::new()),
            (SettingType::Secret, Some(_)) => {
                return Err(Issue::from(Reason::NotForSecret).at("default"));
            }
            (_, None) => return Err(Reason::Missing("default").into()),
            (_, Some(value)) => value.clone(),
        };
        let (options, option_labels) = if discover.is_some() && item.get("options").is_none() {
            discovered_only(item)?
        } else if matches!(kind, SettingType::Choice | SettingType::Flags) {
            parse_options(item, kind == SettingType::Flags)?
        } else if item.get("options").is_some() {
            return Err(not_for("options"));
        } else if item.get("optionLabels").is_some() {
            return Err(not_for("optionLabels"));
        } else {
            (Vec::new(), Vec::new())
        };
        let mut setting = Self {
            key,
            title,
            description,
            kind,
            default,
            options,
            option_labels,
            placeholder,
            constraints,
            multiline,
            extensions,
            flag,
            discover,
            lsp_page,
            when,
        };
        if !setting.is_secret() {
            setting
                .check(&setting.default)
                .map_err(|reason| Issue::from(reason).at("default"))?;
        }
        // 多选的默认值按 `options` 的顺序保存，与界面写出的值可以直接比较。
        if let Some(items) = setting
            .arguments(&setting.default)
            .filter(|_| kind == SettingType::Flags)
        {
            setting.default = Json::Array(items.into_iter().map(Json::String).collect());
        }
        Ok(setting)
    }

    /// 检查值是否符合设置声明，返回不符合的原因。
    pub(super) fn check(&self, value: &Json) -> Result<(), Reason> {
        if !self.accepts_type(value) {
            return Err(Reason::Type(match self.kind {
                SettingType::Boolean => Expected::Bool,
                SettingType::Number => Expected::Number,
                SettingType::Flags => Expected::Strings,
                _ => Expected::String,
            }));
        }
        if self.kind == SettingType::Flags {
            return check_picked(value, &self.options);
        }
        let shown = value.compact();
        if self.kind == SettingType::Choice && !self.offers(value.as_str().unwrap_or_default()) {
            return Err(Reason::NotAnOption(shown, self.options.clone()));
        }
        if let Some(violation) = self.violation(value) {
            return Err(violation_reason(violation, shown));
        }
        if self.kind == SettingType::File
            && value
                .as_str()
                .is_some_and(|path| !path.is_empty() && !self.matches_extension(path))
        {
            return Err(Reason::ExtensionMismatch(shown));
        }
        Ok(())
    }

    /// 值的类型是否与设置声明一致。
    pub fn accepts_type(&self, value: &Json) -> bool {
        match self.kind {
            SettingType::Boolean => value.as_bool().is_some(),
            SettingType::Number => value.as_number().is_some_and(f64::is_finite),
            SettingType::Flags => value.as_array().is_some_and(|items| {
                (items.iter()).all(|item| item.as_str().is_some_and(|s| !s.contains('\0')))
            }),
            _ => value.as_str().is_some_and(|s| !s.contains('\0')),
        }
    }

    /// 返回类型相符的值不满足的约束。
    pub fn violation(&self, value: &Json) -> Option<Violation> {
        match self.kind {
            SettingType::Number => self.constraints.check_number(value.as_number()?),
            SettingType::String | SettingType::Secret => {
                self.constraints.check_text(value.as_str()?)
            }
            SettingType::File | SettingType::Folder => check_global_path(value.as_str()?),
            SettingType::Boolean | SettingType::Choice | SettingType::Flags => None,
        }
    }

    /// 值是否符合设置声明。
    pub fn accepts(&self, value: &Json) -> bool {
        if !self.accepts_type(value) {
            return false;
        }
        match self.kind {
            SettingType::Choice => value.as_str().is_some_and(|value| self.offers(value)),
            SettingType::Flags => check_picked(value, &self.options).is_ok(),
            SettingType::File => {
                self.violation(value).is_none()
                    && value
                        .as_str()
                        .is_some_and(|path| path.is_empty() || self.matches_extension(path))
            }
            _ => self.violation(value).is_none(),
        }
    }

    /// 返回值 `value` 作为整个参数引用时代入的参数，按文字代入一个参数时返回 `None`。选中空
    /// 选项的单选字段不代入任何参数，多选按选项的顺序代入勾选的各项。
    pub fn arguments(&self, value: &Json) -> Option<Vec<String>> {
        match self.kind {
            SettingType::Boolean => Some(self.flag.as_ref()?.items(value.as_bool()?).to_vec()),
            SettingType::Choice => value.as_str()?.is_empty().then(Vec::new),
            SettingType::Flags => picked(value, &self.options),
            _ => None,
        }
    }

    /// 返回是否只能作为整个参数引用：多选，或声明了 `flag` 的布尔设置。
    pub fn whole_only(&self) -> bool {
        self.flag.is_some() || self.kind == SettingType::Flags
    }

    /// 选项设置可以取文字 `value`：`options` 中的一项。有 `discover` 时还可以是空文字和查找或
    /// 浏览得到的任何不太长的文字。
    pub fn offers(&self, value: &str) -> bool {
        self.options.iter().any(|option| option == value)
            || self.discover.is_some() && value.chars().count() <= MAX_CHOICE_CHARS
    }

    /// 返回是否为机密设置。
    pub fn is_secret(&self) -> bool {
        self.kind == SettingType::Secret
    }

    /// 返回设置值是否为路径。
    pub fn is_path(&self) -> bool {
        matches!(self.kind, SettingType::File | SettingType::Folder)
    }

    /// 保存的值 `value` 能否沿用：符合声明，或是多选设置的字符串数组。多选的值中已不是选项的项
    /// （例如插件更新后删去的选项）在代入参数和显示勾选时略去，其余勾选的项照常使用。
    fn keeps(&self, value: &Json) -> bool {
        match self.kind {
            SettingType::Flags => self.accepts_type(value),
            _ => self.accepts(value),
        }
    }

    /// 返回已保存但不能沿用的值。机密设置不读取配置中的值。
    pub fn rejected<'a>(&self, settings: Option<&'a BTreeMap<String, Json>>) -> Option<&'a Json> {
        if self.is_secret() {
            return None;
        }
        settings
            .and_then(|values| values.get(&self.key))
            .filter(|value| !self.keeps(value))
    }

    /// 返回有效的用户值，缺少或不能沿用时采用默认值。机密设置总是返回空文字。
    pub fn value<'a>(&'a self, settings: Option<&'a BTreeMap<String, Json>>) -> &'a Json {
        if self.is_secret() {
            return &self.default;
        }
        settings
            .and_then(|values| values.get(&self.key))
            .filter(|value| self.keeps(value))
            .unwrap_or(&self.default)
    }

    /// 读取输入框中的文本，返回符合声明的值。
    ///
    /// # Errors
    ///
    /// 文本不满足约束时返回该约束，类型不符或扩展名不符时返回 `None`。
    pub fn parse_input(&self, text: &str) -> Result<Json, Option<Violation>> {
        let value = match self.kind {
            SettingType::Number => Json::Number(text.trim().parse().map_err(|_| None)?),
            SettingType::File | SettingType::Folder => Json::String(text.trim().to_owned()),
            SettingType::String | SettingType::Secret => Json::String(text.to_owned()),
            SettingType::Boolean | SettingType::Choice | SettingType::Flags => return Err(None),
        };
        if let Some(violation) = self.violation(&value) {
            return Err(Some(violation));
        }
        self.accepts(&value).then_some(value).ok_or(None)
    }

    /// 读取输入框中的文本。
    pub fn from_input(&self, text: &str) -> Option<Json> {
        self.parse_input(text).ok()
    }

    /// 检查文件路径是否满足扩展名限制，未声明扩展名时始终通过。
    pub fn matches_extension(&self, path: &str) -> bool {
        super::inputs::matches_extension(&self.extensions, path)
    }

    /// 返回第 `index` 个选项显示的标签，未提供 `optionLabels` 时返回选项值。
    pub fn option_label(&self, index: usize) -> Option<&str> {
        self.option_labels
            .get(index)
            .or_else(|| self.options.get(index))
            .map(String::as_str)
    }

    /// 返回选项值 `value` 对应的显示标签，未提供 `optionLabels` 或未匹配时返回 `value`。
    pub fn label_for<'a>(&'a self, value: &'a str) -> &'a str {
        self.options
            .iter()
            .position(|option| option == value)
            .and_then(|index| self.option_labels.get(index))
            .map_or(value, String::as_str)
    }
}

/// 读取选项字段的 `options` 与 `optionLabels`。多选（`flags` 为真）的每个选项是按原文传递的
/// 一个参数，最多 [`MAX_FLAG_ITEMS`] 项。
pub(super) fn parse_options(item: &Json, flags: bool) -> Result<(Vec<String>, Vec<String>), Issue> {
    let values = required(item, "options")?
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Strings)).at("options"))?;
    if values.is_empty() {
        return Err(Issue::from(Reason::Empty).at("options"));
    }
    if flags && values.len() > MAX_FLAG_ITEMS {
        return Err(Issue::from(Reason::TooMany(MAX_FLAG_ITEMS)).at("options"));
    }
    let mut options = Vec::with_capacity(values.len());
    for (index, value) in values.iter().enumerate() {
        let at = |issue: Issue| issue.index(index).at("options");
        if flags {
            argument(value).map_err(at)?;
        }
        let value = string(value).map_err(at)?;
        if options.contains(&value) {
            return Err(at(Reason::Duplicate(quoted(&value)).into()));
        }
        options.push(value);
    }
    let option_labels = strings(item, "optionLabels")?;
    if item.get("optionLabels").is_some() && option_labels.len() != options.len() {
        return Err(Issue::from(Reason::OptionLabels(options.len())).at("optionLabels"));
    }
    Ok((options, option_labels))
}

/// 带有 `discover` 而没有写 `options` 的选项字段：选项为空，此时不能写 `optionLabels`。
pub(super) fn discovered_only(item: &Json) -> Result<(Vec<String>, Vec<String>), Issue> {
    match item.get("optionLabels") {
        Some(_) => Err(Reason::Missing("options").into()),
        None => Ok((Vec::new(), Vec::new())),
    }
}

/// 把不满足的约束转成原因，`shown` 是值的清单写法。
pub(super) fn violation_reason(violation: Violation, shown: String) -> Reason {
    match violation {
        Violation::Range(min, max) => {
            let range = match (min, max) {
                (Some(min), Some(max)) => format!("[{min}, {max}]"),
                (Some(min), None) => format!(">= {min}"),
                (None, Some(max)) => format!("<= {max}"),
                (None, None) => String::new(),
            };
            Reason::OutOfRange(shown, range)
        }
        Violation::Integer => Reason::NotInteger(shown),
        Violation::Pattern => Reason::PatternMismatch(shown),
        Violation::Path => Reason::NotGlobalPath(shown),
    }
}

/// 把以 `~/` 开头的路径设置展开到 `home` 之下，其他文字保持不变。
pub fn expand_home(text: &str, home: &str) -> String {
    match text.strip_prefix("~/") {
        Some(rest) => format!("{}/{rest}", home.trim_end_matches(['/', '\\'])),
        None => text.to_owned(),
    }
}

/// 返回传给程序的设置文字。
pub fn setting_text(value: &Json) -> String {
    match value {
        Json::String(text) => text.clone(),
        Json::Number(number) => number.to_string(),
        other => other.compact(),
    }
}
