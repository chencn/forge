//! 语言条目中的编辑器默认值（`editor`）。

use std::ops::RangeInclusive;

use crate::{Config, Json};

use regex::Regex;

use crate::plugin::constraints::regex_error;
use crate::plugin::issue::{Expected, Issue, Reason, unknown_keys};
use crate::plugin::keys::{EDITOR_FIELDS, FOLDING_FIELDS};

/// `tabWidth` 的取值范围。
const TAB_WIDTH_RANGE: RangeInclusive<usize> = 1..=16;
/// `rulers` 中每一项的取值范围。
const RULER_RANGE: RangeInclusive<usize> = 1..=400;
/// `rulers` 最多的项数。
const MAX_RULERS: usize = 4;
/// `folding.imports` 表达式的最大字节数。
const MAX_IMPORT_PATTERN: usize = 1024;

/// 插件为一种语言给出的编辑器默认值，未给出的项为 `None`。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditorDefaults {
    /// 制表符的显示宽度（`tabWidth`）。
    pub tab_width: Option<usize>,
    /// 语言没有指定缩进单位时，缩进是否使用空格（`insertSpaces`）。
    pub insert_spaces: Option<bool>,
    /// 是否自动换行（`wordWrap`）。
    pub word_wrap: Option<bool>,
    /// 长行参考线所在的列，严格递增（`rulers`）。
    pub rulers: Option<Vec<usize>>,
    /// 保存时是否先格式化（`formatOnSave`）。
    pub format_on_save: Option<bool>,
    /// 识别导入声明的正则表达式，匹配整行（`folding.imports`）。
    pub fold_imports: Option<String>,
}

impl EditorDefaults {
    /// 解析 `editor` 对象，未知的键记入 `notes`。取值不符合要求时返回原因，位置相对于该对象。
    pub(in crate::plugin) fn parse(value: &Json, notes: &mut Vec<Issue>) -> Result<Self, Issue> {
        let mut out = Self::default();
        let fields = value
            .as_object()
            .ok_or_else(|| Issue::from(Reason::Type(Expected::Object)))?;
        notes.extend(unknown_keys(value, EDITOR_FIELDS));
        let flag = |value: &Json, key: &str| {
            value
                .as_bool()
                .ok_or_else(|| Issue::from(Reason::Type(Expected::Bool)).at(key))
        };
        for (key, value) in fields {
            match key.as_str() {
                "tabWidth" => out.tab_width = Some(integer(value, TAB_WIDTH_RANGE, key)?),
                "insertSpaces" => out.insert_spaces = Some(flag(value, key)?),
                "wordWrap" => out.word_wrap = Some(flag(value, key)?),
                "rulers" => {
                    let items = value
                        .as_array()
                        .ok_or_else(|| Issue::from(Reason::Type(Expected::Array)).at(key))?;
                    if items.len() > MAX_RULERS {
                        return Err(Issue::from(Reason::TooMany(MAX_RULERS)).at(key));
                    }
                    let columns = (items.iter().enumerate())
                        .map(|(index, item)| {
                            integer(item, RULER_RANGE, key)
                                .map_err(|issue| Issue::from(issue.reason).index(index).at(key))
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    if !columns.is_sorted_by(|a, b| a < b) {
                        return Err(Issue::from(Reason::NotIncreasing).at(key));
                    }
                    out.rulers = Some(columns);
                }
                "formatOnSave" => out.format_on_save = Some(flag(value, key)?),
                _ => {}
            }
        }
        Ok(out)
    }

    /// 解析 `folding` 对象，把 `imports` 记入 `fold_imports`。
    ///
    /// 取值无效时只忽略 `folding`，原因记入 `notes`，位置相对于该对象。
    pub(in crate::plugin) fn parse_folding(&mut self, value: &Json, notes: &mut Vec<Issue>) {
        match folding_imports(value, notes) {
            Ok(imports) => self.fold_imports = imports,
            Err(issue) => notes.push(issue),
        }
    }

    /// 是否没有给出任何一项。
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// 返回给出了值的各项在清单中的键名（含所在的对象），按固定顺序排列。
    pub fn keys(&self) -> impl Iterator<Item = &'static str> {
        [
            ("editor.tabWidth", self.tab_width.is_some()),
            ("editor.insertSpaces", self.insert_spaces.is_some()),
            ("editor.wordWrap", self.word_wrap.is_some()),
            ("editor.rulers", self.rulers.is_some()),
            ("editor.formatOnSave", self.format_on_save.is_some()),
            ("folding.imports", self.fold_imports.is_some()),
        ]
        .into_iter()
        .filter_map(|(key, given)| given.then_some(key))
    }

    /// 用 `other` 中给出的项补上本对象未给出的项，返回 `other` 中因本对象已给出而未采用的键名（含所在的对象）。
    pub fn merge(&mut self, other: &Self) -> Vec<&'static str> {
        let mut taken = Vec::new();
        macro_rules! fill {
            ($field:ident, $key:literal) => {
                if let Some(value) = &other.$field {
                    if self.$field.is_some() {
                        taken.push($key);
                    } else {
                        self.$field = Some(value.clone());
                    }
                }
            };
        }
        fill!(tab_width, "editor.tabWidth");
        fill!(insert_spaces, "editor.insertSpaces");
        fill!(word_wrap, "editor.wordWrap");
        fill!(rulers, "editor.rulers");
        fill!(format_on_save, "editor.formatOnSave");
        fill!(fold_imports, "folding.imports");
        taken
    }

    /// 返回去掉用户已在 `config` 中设置的项之后的默认值。
    ///
    /// `config` 中的 `tab_width`、`insert_spaces`、`word_wrap`、`format_on_save` 为 `None` 表示
    /// 用户没有设置。`editor_rulers` 不是可选值，为空表示没有设置：读取配置时空数组得到同样的
    /// 结果，写回配置时空数组也不写出，因此空数组与没有写这一项无法区分。
    pub fn unset_in(&self, config: &Config) -> Self {
        Self {
            tab_width: self.tab_width.filter(|_| config.tab_width.is_none()),
            insert_spaces: self
                .insert_spaces
                .filter(|_| config.insert_spaces.is_none()),
            word_wrap: self.word_wrap.filter(|_| config.word_wrap.is_none()),
            rulers: (self.rulers.clone()).filter(|_| config.editor_rulers.is_empty()),
            format_on_save: self
                .format_on_save
                .filter(|_| config.format_on_save.is_none()),
            fold_imports: self.fold_imports.clone(),
        }
    }
}

/// 读取 `folding` 对象中的 `imports`：长度受限且能编译的正则表达式。
fn folding_imports(value: &Json, notes: &mut Vec<Issue>) -> Result<Option<String>, Issue> {
    let fields = value
        .as_object()
        .ok_or_else(|| Issue::from(Reason::Type(Expected::Object)))?;
    notes.extend(unknown_keys(value, FOLDING_FIELDS));
    let at = |reason: Reason| Issue::from(reason).at("imports");
    let Some(pattern) = fields.get("imports") else {
        return Ok(None);
    };
    let pattern = pattern
        .as_str()
        .ok_or_else(|| at(Reason::Type(Expected::String)))?;
    if pattern.len() > MAX_IMPORT_PATTERN {
        return Err(at(Reason::TooLong(MAX_IMPORT_PATTERN)));
    }
    Regex::new(pattern).map_err(|error| at(Reason::BadRegex(regex_error(&error))))?;
    Ok(Some(pattern.to_owned()))
}

/// 读取 `range` 范围内的整数，问题的位置为 `key`。带小数部分的数不算整数。
fn integer(value: &Json, range: RangeInclusive<usize>, key: &str) -> Result<usize, Issue> {
    let valid = value.as_number().filter(|number| {
        number.fract() == 0.0 && *number >= *range.start() as f64 && *number <= *range.end() as f64
    });
    valid
        .map(|number| number as usize)
        .ok_or_else(|| Issue::from(Reason::Range(*range.start(), *range.end())).at(key))
}
