//! 插件声明的运行时输入及其默认值与校验。

use crate::Json;

use super::arguments::{Flag, check_picked, picked};
use super::constraints::Constraints;
use super::discover::{Discover, MAX_CHOICE_CHARS};
use super::issue::{
    Expected, Issue, Reason, optional_bool, optional_choice, optional_string, quoted, text_field,
    unknown_keys,
};
use super::keys::{INPUT_FIELDS, INPUT_TYPES, input_accepts};
use super::settings::{
    Setting, SettingType, discovered_only, parse_options, valid_key, violation_reason,
};
use super::variables::{ContextVariable, Reference, references};
use super::when::{MAX_PROJECT_FILE_SEGMENTS, valid_project_file};

/// 单个插件最多声明的输入字段数。
pub const MAX_INPUTS: usize = 16;

/// `file` 与 `folder` 输入的 `default` 写成数组时最多列出的候选路径数。
pub const MAX_DEFAULT_CANDIDATES: usize = 16;

/// 运行时输入字段的类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputType {
    /// 单行文本。
    Text,
    /// 有限数值。
    Number,
    /// 布尔值。
    Boolean,
    /// 从固定选项中选择字符串。
    Choice,
    /// 从固定选项中勾选任意几项，值为所选选项的数组，每项一个参数。
    Flags,
    /// 已有文件的路径。
    File,
    /// 已有文件夹的路径。
    Folder,
    /// 将要创建或覆盖的文件路径。
    SaveFile,
    /// 机密文本，不记住也不预填。
    Secret,
}

/// 插件声明的一个运行时输入字段。
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    /// 插件内的输入标识。
    pub key: String,
    /// 显示在对话框中的标题。
    pub title: String,
    /// 可选的说明文字。
    pub description: String,
    /// 输入类型。
    pub kind: InputType,
    /// 可选的默认值。
    pub default: Option<Json>,
    /// 文本与路径字段是否必填。
    pub required: bool,
    /// 是否允许按项目记住该字段的值。
    pub remember: bool,
    /// 文本字段的占位提示。
    pub placeholder: String,
    /// 数值与文本的取值约束。
    pub constraints: Constraints,
    /// 选项字段的可选值列表。
    pub options: Vec<String>,
    /// 与 `options` 对应的可选显示标签，未提供时为空。
    pub option_labels: Vec<String>,
    /// 文件字段允许的扩展名，均为不含点号的小写字符串。
    pub extensions: Vec<String>,
    /// 布尔字段作为整个参数引用时代入的参数，未声明时按文字代入 `true` 或 `false`。
    pub flag: Option<Flag>,
    /// 选项字段打开菜单时列出候选值的方式，没有声明时只有 `options`。
    pub discover: Option<Discover>,
}

impl Input {
    pub(super) fn parse(
        item: &Json,
        settings: &[Setting],
        notes: &mut Vec<Issue>,
    ) -> Result<Self, Issue> {
        let object = item
            .as_object()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Object)))?;
        notes.extend(unknown_keys(item, INPUT_FIELDS));
        let key = text_field(item, "key")?;
        if !valid_key(&key) {
            return Err(Issue::from(Reason::BadKey(key)).at("key"));
        }
        let title = text_field(item, "title")?;
        let description = optional_string(item, "description")?;
        let type_name = optional_choice(item, "type", INPUT_TYPES)?
            .ok_or(Reason::MissingOneOf("type", INPUT_TYPES))?;
        let kind = match type_name {
            "text" => InputType::Text,
            "number" => InputType::Number,
            "boolean" => InputType::Boolean,
            "choice" => InputType::Choice,
            "flags" => InputType::Flags,
            "file" => InputType::File,
            "folder" => InputType::Folder,
            "saveFile" => InputType::SaveFile,
            _ => InputType::Secret,
        };
        if let Some(field) = object.keys().find(|field| {
            INPUT_FIELDS.contains(&field.as_str()) && !input_accepts(type_name, field)
        }) {
            return Err(Issue::from(Reason::NotForType(type_name.to_owned())).at(field));
        }
        let required_flag = optional_bool(item, "required")?;
        let required = match kind {
            InputType::Text
            | InputType::File
            | InputType::Folder
            | InputType::SaveFile
            | InputType::Secret => required_flag.unwrap_or(true),
            InputType::Boolean | InputType::Choice | InputType::Flags | InputType::Number => false,
        };
        let remember = optional_bool(item, "remember")?.unwrap_or(kind != InputType::Secret);
        if kind == InputType::Secret {
            if item.get("default").is_some() {
                return Err(Issue::from(Reason::NotForSecret).at("default"));
            }
            if remember {
                return Err(Issue::from(Reason::NotForSecret).at("remember"));
            }
        }
        let placeholder = optional_string(item, "placeholder")?;
        let constraints = Constraints::parse(
            item,
            kind == InputType::Number,
            matches!(kind, InputType::Text | InputType::Secret),
            type_name,
        )?;
        let discover = Discover::parse(item, required_flag.unwrap_or(false))?;
        let (options, option_labels) = if discover.is_some() && item.get("options").is_none() {
            discovered_only(item)?
        } else if matches!(kind, InputType::Choice | InputType::Flags) {
            parse_options(item, kind == InputType::Flags)?
        } else {
            (Vec::new(), Vec::new())
        };
        let extensions = match item.get("extensions") {
            Some(value) => parse_extensions(value).map_err(|issue| issue.at("extensions"))?,
            None => Vec::new(),
        };
        let default = item.get("default").cloned();
        let flag = Flag::parse(item)?;
        let input = Self {
            key,
            title,
            description,
            kind,
            default,
            required,
            remember,
            placeholder,
            constraints,
            options,
            option_labels,
            extensions,
            flag,
            discover,
        };
        if let Some(default) = &input.default {
            input
                .check_default(default, settings)
                .map_err(|issue| issue.at("default"))?;
        }
        Ok(input)
    }

    /// 检查默认值，问题的位置相对于 `default`。
    fn check_default(&self, value: &Json, settings: &[Setting]) -> Result<(), Issue> {
        if let Some(items) = value.as_array().filter(|_| self.kind != InputType::Flags) {
            if !matches!(self.kind, InputType::File | InputType::Folder) {
                return Err(Reason::Type(self.expected()).into());
            }
            return match candidates_problem(items) {
                None => Ok(()),
                Some(CandidateProblem::Count) => {
                    Err(Reason::CandidateCount(MAX_DEFAULT_CANDIDATES).into())
                }
                Some(CandidateProblem::Path(index, path)) => {
                    let text = path.as_str().map_or_else(|| path.compact(), quoted);
                    let reason = Reason::CandidatePath(text, MAX_PROJECT_FILE_SEGMENTS);
                    Err(Issue::from(reason).index(index))
                }
            };
        }
        if let Some(key) = setting_reference(self.kind, value) {
            return if settings
                .iter()
                .any(|setting| setting.key == key && self.takes_setting(setting.kind))
            {
                Ok(())
            } else {
                Err(Reason::DefaultSetting(key.to_owned()).into())
            };
        }
        if !self.accepts_type(value) {
            return Err(Reason::Type(self.expected()).into());
        }
        let template = self.is_text_like()
            && value
                .as_str()
                .is_some_and(|text| references(text).any(|(_, reference)| reference.is_some()));
        if !template {
            return self.check_value(value).map_err(Issue::from);
        }
        for (_, reference) in references(value.as_str().unwrap_or_default()) {
            let Some(reference) = reference else {
                continue;
            };
            match reference {
                Reference::Setting(key) => match settings.iter().find(|setting| setting.key == key)
                {
                    None => return Err(Reason::UnknownSetting(key.to_owned()).into()),
                    Some(setting) if setting.is_secret() => {
                        return Err(Reason::SecretReference.into());
                    }
                    Some(setting) if setting.whole_only() => {
                        let name = super::variables::written(reference);
                        return Err(Issue::from(Reason::WholeArgument(name.clone())).marking(&name));
                    }
                    Some(_) => {}
                },
                Reference::Context(
                    variable @ (ContextVariable::SelectionText
                    | ContextVariable::FilesPaths
                    | ContextVariable::FilesNames
                    | ContextVariable::PluginDir),
                ) => {
                    let name = format!("${{{}}}", super::variables::variable_name(variable));
                    return Err(Reason::UnknownVariable(name).into());
                }
                Reference::Input(_) => return Err(Reason::InputReference.into()),
                Reference::Nearest(name) => {
                    let name = format!("${{file:nearest:{name}}}");
                    return Err(Reason::UnknownVariable(name).into());
                }
                Reference::Unknown(name) => {
                    return Err(Reason::UnknownVariable(format!("${{{name}}}")).into());
                }
                Reference::Context(_) => {}
            }
        }
        Ok(())
    }

    /// 检查值是否满足类型、数值范围与选项列表约束，返回不满足的原因。
    pub(super) fn check_value(&self, value: &Json) -> Result<(), Reason> {
        if !self.accepts_type(value) {
            return Err(Reason::Type(self.expected()));
        }
        let shown = value.compact();
        let violation = match self.kind {
            InputType::Text | InputType::Secret => self
                .constraints
                .check_text(value.as_str().unwrap_or_default()),
            InputType::Number => self
                .constraints
                .check_number(value.as_number().unwrap_or_default()),
            InputType::Choice => {
                let text = value.as_str().unwrap_or_default();
                if !self.offers(text) {
                    return Err(Reason::NotAnOption(shown, self.options.clone()));
                }
                None
            }
            InputType::Flags => return check_picked(value, &self.options),
            _ => None,
        };
        violation.map_or(Ok(()), |violation| Err(violation_reason(violation, shown)))
    }

    /// 返回值应有的类型。
    fn expected(&self) -> Expected {
        match self.kind {
            InputType::Number => Expected::Number,
            InputType::Boolean => Expected::Bool,
            InputType::Flags => Expected::Strings,
            _ => Expected::String,
        }
    }

    fn takes_setting(&self, kind: SettingType) -> bool {
        match self.kind {
            InputType::Number => kind == SettingType::Number,
            InputType::Boolean => kind == SettingType::Boolean,
            InputType::Choice => matches!(kind, SettingType::Choice | SettingType::String),
            InputType::Flags => kind == SettingType::Flags,
            InputType::Text
            | InputType::File
            | InputType::Folder
            | InputType::SaveFile
            | InputType::Secret => false,
        }
    }

    fn is_text_like(&self) -> bool {
        matches!(
            self.kind,
            InputType::Text | InputType::File | InputType::Folder | InputType::SaveFile
        )
    }

    /// 返回当前生效的默认值。
    ///
    /// 文本与路径字段的默认值是模板，由 `expand` 展开。数值、布尔、选项与多选字段的默认值为
    /// `${setting:<key>}` 时，由 `setting` 给出该设置的文字后按字段类型读取，多选设置的文字是
    /// JSON 数组。
    /// 没有默认值或结果不满足字段约束时返回 `None`。
    pub fn resolve_default(
        &self,
        setting: impl FnOnce(&str) -> Option<String>,
        expand: impl FnOnce(&str) -> String,
    ) -> Option<Json> {
        let default = self.default.as_ref()?;
        let value = if let Some(key) = setting_reference(self.kind, default) {
            let text = setting(key)?;
            match self.kind {
                InputType::Number => Json::Number(text.trim().parse().ok()?),
                InputType::Boolean => Json::Bool(text.parse().ok()?),
                InputType::Flags => Json::parse(&text)?,
                _ => Json::String(text),
            }
        } else if self.is_text_like() {
            Json::String(expand(default.as_str()?))
        } else {
            default.clone()
        };
        self.accepts_value(&value).then_some(value)
    }

    /// `default` 写成候选路径数组时按顺序返回各候选路径，否则不返回任何内容。
    pub fn default_candidates(&self) -> impl Iterator<Item = &str> {
        self.default
            .as_ref()
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
    }

    /// 返回该字段是否为文件或文件夹路径类型。
    pub fn is_path(&self) -> bool {
        matches!(
            self.kind,
            InputType::File | InputType::Folder | InputType::SaveFile
        )
    }

    /// 检查 JSON 值的类型是否与字段声明一致。
    pub fn accepts_type(&self, value: &Json) -> bool {
        match self.kind {
            InputType::Text
            | InputType::Choice
            | InputType::File
            | InputType::Folder
            | InputType::SaveFile
            | InputType::Secret => value.as_str().is_some_and(|s| !s.contains('\0')),
            InputType::Number => value.as_number().is_some_and(f64::is_finite),
            InputType::Boolean => value.as_bool().is_some(),
            InputType::Flags => value.as_array().is_some_and(|items| {
                (items.iter()).all(|item| item.as_str().is_some_and(|s| !s.contains('\0')))
            }),
        }
    }

    /// 检查 JSON 值是否满足类型、数值范围与选项列表约束。
    pub fn accepts_value(&self, value: &Json) -> bool {
        match self.kind {
            InputType::Text | InputType::Secret => value
                .as_str()
                .is_some_and(|s| !s.contains('\0') && self.constraints.check_text(s).is_none()),
            InputType::File | InputType::Folder | InputType::SaveFile => {
                value.as_str().is_some_and(|s| !s.contains('\0'))
            }
            InputType::Boolean => value.as_bool().is_some(),
            InputType::Number => value
                .as_number()
                .is_some_and(|n| n.is_finite() && self.constraints.check_number(n).is_none()),
            InputType::Choice => value.as_str().is_some_and(|text| self.offers(text)),
            InputType::Flags => check_picked(value, &self.options).is_ok(),
        }
    }

    /// 数值、布尔、选项与多选字段的默认值恰为 `${setting:<key>}` 时返回所跟随的设置标识。
    pub fn default_setting(&self) -> Option<&str> {
        setting_reference(self.kind, self.default.as_ref()?)
    }

    /// 选项字段可以取文字 `value`：`options` 中的一项。有 `discover` 时还可以是空文字和查找或
    /// 浏览得到的任何不太长的文字。
    pub fn offers(&self, value: &str) -> bool {
        self.options.iter().any(|option| option == value)
            || self.discover.is_some() && value.chars().count() <= MAX_CHOICE_CHARS
    }

    /// 检查文件路径是否满足扩展名限制，未声明扩展名时始终通过。
    pub fn matches_extension(&self, path: &str) -> bool {
        matches_extension(&self.extensions, path)
    }

    /// 返回值 `value` 作为整个参数引用时代入的参数，按文字代入一个参数时返回 `None`。选中空
    /// 选项的单选字段不代入任何参数，多选按选项的顺序代入勾选的各项。
    pub fn arguments(&self, value: &Json) -> Option<Vec<String>> {
        match self.kind {
            InputType::Boolean => Some(self.flag.as_ref()?.items(value.as_bool()?).to_vec()),
            InputType::Choice => value.as_str()?.is_empty().then(Vec::new),
            InputType::Flags => picked(value, &self.options),
            _ => None,
        }
    }

    /// 返回是否只能作为整个参数引用：多选，或声明了 `flag` 的布尔字段。
    pub fn whole_only(&self) -> bool {
        self.flag.is_some() || self.kind == InputType::Flags
    }

    /// 返回是否为机密输入。
    pub fn is_secret(&self) -> bool {
        self.kind == InputType::Secret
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

/// 数值、布尔、选项与多选字段的默认值恰为 `${setting:<key>}` 时返回其中的设置标识。
fn setting_reference(kind: InputType, value: &Json) -> Option<&str> {
    if !matches!(
        kind,
        InputType::Number | InputType::Boolean | InputType::Choice | InputType::Flags
    ) {
        return None;
    }
    let key = value
        .as_str()?
        .strip_prefix("${setting:")?
        .strip_suffix('}')?;
    valid_key(key).then_some(key)
}

/// 读取小写扩展名列表，问题的位置相对于列表。
pub(super) fn parse_extensions(value: &Json) -> Result<Vec<String>, Issue> {
    let values = value
        .as_array()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Strings)))?;
    let mut extensions = Vec::with_capacity(values.len());
    for (index, item) in values.iter().enumerate() {
        let at = |reason: Reason| Issue::from(reason).index(index);
        let ext = crate::run::text(item).ok_or_else(|| at(Reason::Type(Expected::String)))?;
        if !super::valid_extension(&ext) || ext.chars().any(char::is_whitespace) {
            return Err(at(Reason::BadExtension(ext)));
        }
        if ext != ext.to_lowercase() {
            return Err(at(Reason::UpperExtension(ext)));
        }
        if extensions.contains(&ext) {
            return Err(at(Reason::Duplicate(quoted(&ext))));
        }
        extensions.push(ext);
    }
    Ok(extensions)
}

/// 候选路径数组中的问题。
enum CandidateProblem<'a> {
    /// 数组为空或超过 [`MAX_DEFAULT_CANDIDATES`] 项。
    Count,
    /// 不是字符串或不符合 `projectFiles` 路径写法的一项及其序号。
    Path(usize, &'a Json),
}

/// 候选路径：符合 `projectFiles` 的路径写法，且不含变量，不以 `~` 段开头。
fn valid_candidate(text: &str) -> bool {
    valid_project_file(text) && !text.contains("${") && text.split('/').next() != Some("~")
}

fn candidates_problem(items: &[Json]) -> Option<CandidateProblem<'_>> {
    if items.is_empty() || items.len() > MAX_DEFAULT_CANDIDATES {
        return Some(CandidateProblem::Count);
    }
    items
        .iter()
        .enumerate()
        .find(|(_, item)| !item.as_str().is_some_and(valid_candidate))
        .map(|(index, item)| CandidateProblem::Path(index, item))
}

/// 检查路径的扩展名是否在 `extensions` 中，列表为空时始终通过。
///
/// 扩展名可以含多段（如 `blade.php`），文件名以其结尾，且之前的部分不为空。
pub fn matches_extension(extensions: &[String], path: &str) -> bool {
    if extensions.is_empty() {
        return true;
    }
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower = name.to_lowercase();
    extensions.iter().any(|ext| has_extension(&lower, ext))
}

/// 小写文件名 `name` 是否以 `.{ext}` 结尾，且点号之前的部分不为空。`ext` 为小写。
pub fn has_extension(name: &str, ext: &str) -> bool {
    name.strip_suffix(ext)
        .and_then(|stem| stem.strip_suffix('.'))
        .is_some_and(|stem| !stem.is_empty())
}

#[cfg(test)]
mod tests;
