//! 插件语言的编辑元数据及其驻留存储。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use super::{DEFAULT, Language};

/// 一种没有高亮规则的插件语言声明。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct LanguageDefinition {
    /// 语言标识。
    pub id: String,
    /// 显示名称。
    pub name: String,
    /// 复用其着色规则的内置语言标识。未知的标识按没有处理。
    pub extends: Option<String>,
    /// 可识别的扩展名。
    pub extensions: Vec<String>,
    /// 可识别的完整文件名。
    pub file_names: Vec<String>,
    /// 行注释符。
    pub line_comments: Vec<String>,
    /// 块注释的开头和结尾。
    pub block_comments: Vec<(String, String)>,
    /// 块注释是否可以嵌套。
    pub nested_comments: bool,
    /// 一级缩进。
    pub indent_unit: Option<String>,
    /// 增加缩进的行末字符。
    pub indent_after: Vec<char>,
    /// 单引号是否界定字符串。
    pub single_quotes: bool,
    /// 反引号是否界定字符串。
    pub backticks: bool,
    /// 是否支持三引号字符串。
    pub triple_quotes: bool,
    /// 包围选区的额外字符。
    pub surround: Vec<char>,
    /// 名字中间允许的额外字符。
    pub name_chars: Vec<char>,
}

#[derive(Default)]
struct Interned {
    used: usize,
    definitions: HashMap<LanguageDefinition, &'static Language>,
}

static INTERNED: LazyLock<Mutex<Interned>> = LazyLock::new(Mutex::default);
const MAX_BYTES: usize = 1024 * 1024;

impl LanguageDefinition {
    /// 复用相同定义的静态数据。容量用尽时返回 `None`。
    pub fn intern(&self) -> Option<&'static Language> {
        let mut cache = INTERNED.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(&language) = cache.definitions.get(self) {
            return Some(language);
        }
        let strings = self
            .extensions
            .iter()
            .chain(&self.file_names)
            .chain(&self.line_comments)
            .chain(
                self.block_comments
                    .iter()
                    .flat_map(|(open, close)| [open, close]),
            )
            .chain(self.indent_unit.iter())
            .chain([&self.id, &self.name]);
        let size = std::mem::size_of::<Language>()
            + std::mem::size_of::<Self>() * 2
            + strings
                .map(|text| 2 * (text.len() + std::mem::size_of::<String>()))
                .sum::<usize>()
            + 8 * (self.indent_after.len() + self.surround.len() + self.name_chars.len());
        if size > MAX_BYTES - cache.used {
            return None;
        }
        cache.used += size;
        let base = self.extends.as_deref().and_then(super::by_id);
        let template = base.map_or(DEFAULT, |base| Language {
            name_prefixes: &[],
            interpreters: &[],
            base: Some(base),
            ..*base
        });
        let language = Box::leak(Box::new(Language {
            id: string(&self.id),
            name: string(&self.name),
            extensions: strings_slice(&self.extensions),
            file_names: strings_slice(&self.file_names),
            line_comments: strings_slice(&self.line_comments),
            block_comments: Vec::leak(
                self.block_comments
                    .iter()
                    .map(|(open, close)| (string(open), string(close)))
                    .collect(),
            ),
            nested_comments: self.nested_comments,
            indent_unit: self
                .indent_unit
                .as_deref()
                .map_or(template.indent_unit, string),
            indent_after: self.indent_after.clone().leak(),
            single_quote_string: self.single_quotes,
            backtick_string: self.backticks,
            triple_quotes: self.triple_quotes,
            surround: self.surround.clone().leak(),
            name_chars: self.name_chars.clone().leak(),
            ..template
        }));
        cache.definitions.insert(self.clone(), language);
        Some(language)
    }
}

fn string(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

fn strings_slice(list: &[String]) -> &'static [&'static str] {
    Vec::leak(list.iter().map(|text| string(text)).collect())
}
