//! 清单中的语言元数据与文件类型。

use std::path::PathBuf;

use winc_syntax::{LanguageDefinition, definition::Def};

use super::issue::{Expected, Issue, Reason, optional_bool, strings, text_field, unknown_keys};
use super::keys::{LANGUAGE_DEFINITION_FIELDS, LANGUAGE_FILE_FIELDS};
use super::{FileTypes, Json, file_types, language_field, plugin_path, valid_language_id};

mod editor;

pub use editor::EditorDefaults;

/// 插件定义的一种语言及其词法规则文件。
#[derive(Debug, Clone)]
pub struct PluginLanguage {
    /// 清单给出的编辑元数据。
    pub definition: LanguageDefinition,
    /// 词法规则文件路径。路径无效时保留语言并给出错误。
    pub grammar: Option<Result<PathBuf, String>>,
    /// 清单为该语言给出的编辑器默认值。
    pub editor: EditorDefaults,
    provided: Vec<String>,
}

impl PluginLanguage {
    /// 用语法定义补齐清单未指定的编辑元数据。
    pub fn with_metadata(&self, grammar: &Def) -> LanguageDefinition {
        let mut definition = self.definition.clone();
        let editing = &grammar.editing;
        let flag = |name| editing.flags.iter().any(|flag| flag == name);
        // 清单中显式给出的空列表和布尔值也优先于语法定义。
        macro_rules! fallback {
            ($field:ident, $name:literal, $value:expr) => {
                if !self.provided.iter().any(|field| field == $name) {
                    definition.$field = $value;
                }
            };
        }
        if !grammar.name.is_empty() {
            fallback!(name, "name", grammar.name.clone());
        }
        fallback!(extensions, "extensions", grammar.extensions.clone());
        fallback!(file_names, "fileNames", grammar.files.clone());
        fallback!(line_comments, "lineComments", grammar.line_comments.clone());
        fallback!(
            block_comments,
            "blockComments",
            grammar.block_comments.clone()
        );
        fallback!(nested_comments, "nestedComments", grammar.nested_comments);
        fallback!(indent_unit, "indentUnit", editing.indent_unit.clone());
        fallback!(
            indent_after,
            "indentAfter",
            editing
                .indent_after
                .iter()
                .flat_map(|text| text.chars())
                .collect()
        );
        fallback!(single_quotes, "singleQuotes", flag("single-quotes"));
        fallback!(backticks, "backticks", flag("backticks"));
        fallback!(triple_quotes, "tripleQuotes", flag("triple-quotes"));
        fallback!(surround, "surround", editing.surround.chars().collect());
        fallback!(
            name_chars,
            "nameChars",
            editing.name_chars.chars().collect()
        );
        definition
    }
}

/// 读取 `extends` 指定的内置语言。它不能与 `grammar` 同时出现。
fn extends(item: &Json, grammar: bool) -> Result<Option<&'static winc_syntax::Language>, Issue> {
    if item.get("extends").is_none() {
        return Ok(None);
    }
    if grammar {
        return Err(Issue::from(Reason::Exclusive("extends")).at("grammar"));
    }
    let id = text_field(item, "extends")?;
    match winc_syntax::by_id(&id) {
        Some(base) => Ok(Some(base)),
        None => Err(Issue::from(Reason::NotBuiltInLanguage(id)).at("extends")),
    }
}

/// 用内置语言 `base` 补齐清单未给出的编辑元数据。缩进单位由语言实例自行沿用。
fn inherit(definition: &mut LanguageDefinition, item: &Json, base: &winc_syntax::Language) {
    macro_rules! inherit {
        ($field:ident, $name:literal, $value:expr) => {
            if item.get($name).is_none() {
                definition.$field = $value;
            }
        };
    }
    let owned = |list: &[&str]| list.iter().map(|text| (*text).to_owned()).collect();
    inherit!(line_comments, "lineComments", owned(base.line_comments));
    inherit!(
        block_comments,
        "blockComments",
        (base.block_comments.iter())
            .map(|(open, close)| ((*open).to_owned(), (*close).to_owned()))
            .collect()
    );
    inherit!(nested_comments, "nestedComments", base.nested_comments);
    inherit!(indent_after, "indentAfter", base.indent_after.to_vec());
    inherit!(single_quotes, "singleQuotes", base.single_quote_string);
    inherit!(backticks, "backticks", base.backtick_string);
    inherit!(triple_quotes, "tripleQuotes", base.triple_quotes);
    inherit!(surround, "surround", base.surround.to_vec());
    inherit!(name_chars, "nameChars", base.name_chars.to_vec());
}

pub(super) enum Entry {
    Files(FileTypes),
    Definition(Box<PluginLanguage>),
}

pub(super) fn parse(item: &Json, notes: &mut Vec<Issue>) -> Result<Entry, Issue> {
    if item.as_object().is_none() {
        return Err(Reason::Type(Expected::Object).into());
    }
    if item.get("id").is_none() {
        if item.get("grammar").is_some() {
            return Err(Issue::from(Reason::Requires("id")).at("grammar"));
        }
        notes.extend(unknown_keys(item, LANGUAGE_FILE_FIELDS));
        let language = language_field(item, "language")?;
        return Ok(Entry::Files(file_types(item, language, notes)?));
    }
    notes.extend(unknown_keys(item, LANGUAGE_DEFINITION_FIELDS));
    let id = text_field(item, "id")?;
    if !valid_language_id(&id) {
        return Err(Issue::from(Reason::BadLanguage(id)).at("id"));
    }
    if winc_syntax::by_id(&id).is_some() {
        return Err(Issue::from(Reason::BuiltInLanguage(id)).at("id"));
    }
    if item.get("language").is_some() {
        return Err(Issue::from(Reason::Exclusive("id")).at("language"));
    }
    let FileTypes {
        language: id,
        extensions,
        file_names,
        editor,
    } = file_types(item, id, notes)?;
    let grammar = item
        .get("grammar")
        .map(|value| plugin_path(value).map_err(|issue| issue.at("grammar").text()));
    let base = extends(item, grammar.is_some())?;
    let name = if grammar.is_some() && item.get("name").is_none() {
        id.clone()
    } else {
        text_field(item, "name")?
    };
    let provided = if grammar.is_some() {
        item.as_object()
            .map(|object| object.keys().cloned().collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut block_comments = Vec::new();
    if let Some(blocks) = item.get("blockComments") {
        let at = |issue: Issue| issue.at("blockComments");
        let pairs = blocks
            .as_array()
            .ok_or_else(|| at(Reason::Type(Expected::Array).into()))?;
        for (index, pair) in pairs.iter().enumerate() {
            let text = |value: &Json| crate::run::text(value).filter(|text| !text.is_empty());
            let found = match pair.as_array() {
                Some([open, close]) => text(open).zip(text(close)),
                _ => None,
            };
            let pair =
                found.ok_or_else(|| at(Issue::from(Reason::Type(Expected::Pair)).index(index)))?;
            block_comments.push(pair);
        }
    }
    let flag = |field: &'static str| optional_bool(item, field).map(Option::unwrap_or_default);
    let chars = |field: &'static str| {
        strings(item, field)?
            .iter()
            .enumerate()
            .map(|(index, text)| {
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) => Ok(c),
                    _ => Err(Issue::from(Reason::Type(Expected::Char))
                        .index(index)
                        .at(field)),
                }
            })
            .collect::<Result<Vec<_>, Issue>>()
    };
    let line_comments = strings(item, "lineComments")?;
    if line_comments
        .iter()
        .any(|text| text.is_empty() || text.contains(['\r', '\n']))
    {
        return Err(Issue::from(Reason::LineBreak).at("lineComments"));
    }
    let indent_unit = match item.get("indentUnit") {
        Some(unit) => {
            let unit = crate::run::text(unit)
                .filter(|s| !s.is_empty() && s.chars().all(|c| matches!(c, ' ' | '\t')))
                .ok_or_else(|| Issue::from(Reason::Indent).at("indentUnit"))?;
            Some(unit)
        }
        None => None,
    };
    let mut definition = LanguageDefinition {
        id,
        name,
        extends: base.map(|base| base.id.to_owned()),
        extensions,
        file_names,
        line_comments,
        block_comments,
        nested_comments: flag("nestedComments")?,
        indent_unit,
        indent_after: chars("indentAfter")?,
        single_quotes: flag("singleQuotes")?,
        backticks: flag("backticks")?,
        triple_quotes: flag("tripleQuotes")?,
        surround: chars("surround")?,
        name_chars: chars("nameChars")?,
    };
    if let Some(base) = base {
        inherit(&mut definition, item, base);
    }
    Ok(Entry::Definition(Box::new(PluginLanguage {
        definition,
        grammar,
        editor,
        provided,
    })))
}
