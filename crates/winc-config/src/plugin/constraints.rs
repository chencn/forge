//! 插件设置与运行时输入共用的取值约束：数值范围、整数、文本模式与路径形式。

use regex::Regex;

use crate::Json;

use super::issue::{Expected, Issue, Reason, optional_bool, optional_string};

/// 文本模式表达式的最大字节数。
const MAX_PATTERN_BYTES: usize = 1024;

/// 整个值都必须匹配的文本模式。
#[derive(Debug, Clone)]
pub struct TextPattern {
    source: String,
    regexp: Regex,
}

impl PartialEq for TextPattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl TextPattern {
    /// 编译清单中的表达式，超过长度上限或语法无效时返回原因。
    ///
    /// 表达式先单独编译，保证其中的括号与分支完整，再加上首尾锚点，使整个值都须匹配。
    fn parse(source: &str) -> Result<Self, Reason> {
        if source.len() > MAX_PATTERN_BYTES {
            return Err(Reason::TooLong(MAX_PATTERN_BYTES));
        }
        if source.contains('\0') {
            return Err(Reason::Type(Expected::String));
        }
        Regex::new(source).map_err(|error| Reason::BadRegex(regex_error(&error)))?;
        let regexp = Regex::new(&format!("^(?:{source})$"))
            .map_err(|error| Reason::BadRegex(regex_error(&error)))?;
        Ok(Self {
            source: source.to_owned(),
            regexp,
        })
    }

    /// 返回清单中的原始表达式。
    pub fn source(&self) -> &str {
        &self.source
    }

    /// 返回整个文本是否匹配。
    pub fn matches(&self, text: &str) -> bool {
        self.regexp.is_match(text)
    }
}

/// 值不满足约束的原因。
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Violation {
    /// 数值超出范围，两端为声明的上下限。
    Range(Option<f64>, Option<f64>),
    /// 数值不是整数。
    Integer,
    /// 文本不匹配模式。
    Pattern,
    /// 路径既不是绝对路径也不以 `~/` 开头。
    Path,
}

/// 数值与文本字段的约束声明。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Constraints {
    /// 数值下限。
    pub min: Option<f64>,
    /// 数值上限。
    pub max: Option<f64>,
    /// 数值是否必须为整数。
    pub integer: bool,
    /// 文本必须整体匹配的模式。
    pub pattern: Option<TextPattern>,
    /// 文本不匹配模式时显示的说明，为空时使用通用说明。
    pub pattern_message: String,
}

impl Constraints {
    /// 读取 `min`、`max`、`integer`、`pattern` 与 `patternMessage`。
    ///
    /// `numeric` 与 `textual` 指出类型为 `kind` 的字段允许哪一组键，出现不允许的键或取值无效时
    /// 返回原因。
    pub(super) fn parse(
        item: &Json,
        numeric: bool,
        textual: bool,
        kind: &str,
    ) -> Result<Self, Issue> {
        let not_for = |key: &str| Issue::from(Reason::NotForType(kind.to_owned())).at(key);
        let number = |field: &str| match item.get(field) {
            Some(_) if !numeric => Err(not_for(field)),
            Some(value) => value
                .as_number()
                .filter(|n| n.is_finite())
                .map(Some)
                .ok_or_else(|| Issue::from(Reason::Type(Expected::Number)).at(field)),
            None => Ok(None),
        };
        let min = number("min")?;
        let max = number("max")?;
        if let (Some(min), Some(max)) = (min, max)
            && min > max
        {
            return Err(Issue::from(Reason::MinAboveMax).at("min"));
        }
        let integer = match item.get("integer") {
            Some(_) if !numeric => return Err(not_for("integer")),
            _ => optional_bool(item, "integer")?.unwrap_or(false),
        };
        let pattern = match item.get("pattern") {
            Some(_) if !textual => return Err(not_for("pattern")),
            Some(value) => {
                let at = |reason: Reason| Issue::from(reason).at("pattern");
                let source = value
                    .as_str()
                    .ok_or_else(|| at(Reason::Type(Expected::String)))?;
                Some(TextPattern::parse(source).map_err(at)?)
            }
            None => None,
        };
        let pattern_message = match item.get("patternMessage") {
            Some(_) if pattern.is_none() => {
                return Err(Issue::from(Reason::Requires("pattern")).at("patternMessage"));
            }
            _ => optional_string(item, "patternMessage")?,
        };
        Ok(Self {
            min,
            max,
            integer,
            pattern,
            pattern_message,
        })
    }

    /// 检查数值，返回第一个不满足的约束。
    pub fn check_number(&self, value: f64) -> Option<Violation> {
        if self.min.is_some_and(|min| value < min) || self.max.is_some_and(|max| value > max) {
            return Some(Violation::Range(self.min, self.max));
        }
        (self.integer && value.fract() != 0.0).then_some(Violation::Integer)
    }

    /// 检查文本是否匹配模式。
    pub fn check_text(&self, text: &str) -> Option<Violation> {
        self.pattern
            .as_ref()
            .is_some_and(|pattern| !pattern.matches(text))
            .then_some(Violation::Pattern)
    }
}

/// 检查全局路径设置的文字：空文字、绝对路径或以 `~/` 开头的路径。
///
/// 设置可能用于其他系统的远端主机，绝对路径不按本机系统判断：以 `/` 或 `\\` 开头，或以盘符
/// 加 `\` 或 `/` 开头的路径都是绝对路径。
pub fn check_global_path(text: &str) -> Option<Violation> {
    let bytes = text.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    let valid = text.is_empty()
        || text.starts_with("~/")
        || text.starts_with('/')
        || text.starts_with("\\\\")
        || drive;
    (!valid).then_some(Violation::Path)
}

/// 返回正则表达式错误的一行说明。
pub(super) fn regex_error(error: &regex::Error) -> String {
    let text = error.to_string();
    text.lines()
        .find_map(|line| line.trim().strip_prefix("error: "))
        .map_or_else(
            || text.split_whitespace().collect::<Vec<_>>().join(" "),
            str::to_owned,
        )
}
