//! 插件多语言翻译表的解析与清单引用替换。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use winc_i18n::{Locale, t};

use crate::Json;

use super::dialogs::{DialogField, DialogFooterButton};
use super::{MAX_CONFIRM_CHARS, MAX_REQUIREMENT_MESSAGE_CHARS, Plugin, relative_path, valid_key};

/// 单个语言文件的字节上限（64 KiB）。
pub const MAX_LOCALE_BYTES: usize = 64 * 1024;

/// 单个插件最多读取的语言文件数。
pub const MAX_LOCALE_FILES: usize = 32;

/// 单个语言文件中的键值映射。
pub type LocaleTable = BTreeMap<String, String>;

/// 插件全部有效语言文件的翻译表集合，按规范化后的语言标签索引。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LocaleTables {
    tables: BTreeMap<String, LocaleTable>,
}

impl LocaleTables {
    /// 写入一份已解析的语言表。标签无效或已存在时忽略并返回 `false`。
    pub fn insert(&mut self, tag: &str, table: LocaleTable) -> bool {
        let Some(tag) = parse_locale_tag(tag) else {
            return false;
        };
        if self.tables.contains_key(&tag) {
            return false;
        }
        self.tables.insert(tag, table);
        true
    }

    /// 集合中是否没有任何语言表。
    pub fn is_empty(&self) -> bool {
        self.tables.is_empty()
    }

    /// 按界面语言 `locale` 的回退顺序查找 `key` 对应的翻译文字。
    pub fn lookup(&self, locale: Locale, key: &str) -> Option<&str> {
        self.chain(locale)
            .into_iter()
            .find_map(|table| table.get(key))
            .map(String::as_str)
    }

    fn chain(&self, locale: Locale) -> Vec<&LocaleTable> {
        let tags = self.tables.keys().map(String::as_str);
        fallback_tags(tags, locale)
            .into_iter()
            .filter_map(|tag| self.tables.get(tag))
            .collect()
    }
}

/// 按界面语言 `locale` 的回退顺序排列规范化后的语言标签 `tags`。
///
/// 顺序为与界面语言完全相同的标签、仅主语言的标签、同一语言的其他标签（先取文字相同的，
/// 再取地区相同的，其余按标签顺序），最后是 `en-US` 与 `en`。其他语言的标签不在结果中，
/// 重复的标签只保留一次。
pub fn fallback_tags<'a>(tags: impl IntoIterator<Item = &'a str>, locale: Locale) -> Vec<&'a str> {
    let tags: BTreeSet<&str> = tags.into_iter().collect();
    let exact = locale.tag();
    let language = exact.split('-').next().unwrap_or(exact);
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    for tag in [exact, language] {
        if let Some(stored) = tags.get(tag)
            && seen.insert(*stored)
        {
            order.push(*stored);
        }
    }
    let mut related: Vec<&str> = (tags.iter().copied())
        .filter(|tag| tag.split('-').next() == Some(language))
        .collect();
    related.sort_by_key(|tag| {
        (
            script_of(tag) != script_of(exact),
            region_of(tag) != region_of(exact),
        )
    });
    for tag in related {
        if seen.insert(tag) {
            order.push(tag);
        }
    }
    for tag in ["en-US", "en"] {
        if let Some(stored) = tags.get(tag)
            && seen.insert(*stored)
        {
            order.push(*stored);
        }
    }
    order
}

/// 返回规范化标签的文字。没有写出文字时，中文按地区推断为简体或繁体，其他语言返回 `None`。
fn script_of(tag: &str) -> Option<&str> {
    let mut parts = tag.split('-');
    let language = parts.next()?;
    let rest: Vec<&str> = parts.collect();
    if let Some(script) = rest
        .first()
        .filter(|part| part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return Some(script);
    }
    (language == "zh").then(|| match region_of(tag) {
        Some("TW" | "HK" | "MO") => "Hant",
        _ => "Hans",
    })
}

/// 返回规范化标签的地区，没有时返回 `None`。
fn region_of(tag: &str) -> Option<&str> {
    tag.split('-').skip(1).take(2).find(|part| {
        (part.len() == 2 && part.bytes().all(|b| b.is_ascii_uppercase()))
            || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// 从 `locales/` 下的文件名提取并规范化语言标签，例如 `zh-CN.json` 返回 `zh-CN`。
///
/// 不以 `.json` 结尾、路径不合规或主干不是有效语言标签时返回 `None`。
pub fn locale_tag_from_file_name(name: &str) -> Option<String> {
    if name.contains('/') || relative_path(name).is_none() {
        return None;
    }
    let stem = name.strip_suffix(".json")?;
    parse_locale_tag(stem)
}

/// 校验并规范化 BCP 47 语言标签（主语言、可选文字、可选地区与可选变体）。
pub fn parse_locale_tag(tag: &str) -> Option<String> {
    #[derive(Clone, Copy)]
    enum Stage {
        Language,
        Script,
        Region,
        Variant,
    }

    let mut parts = tag.split('-');
    let language = parts.next()?;
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut normalized = language.to_ascii_lowercase();
    let mut stage = Stage::Language;
    let mut variants = BTreeSet::new();

    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return None;
        }
        let is_script = part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic());
        let is_region = (part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()))
            || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()));
        let is_variant = (5..=8).contains(&part.len())
            || (part.len() == 4 && part.as_bytes()[0].is_ascii_digit());

        match stage {
            Stage::Language if is_script => {
                normalized.push('-');
                let mut bytes = part.bytes();
                if let Some(first) = bytes.next() {
                    normalized.push(first.to_ascii_uppercase() as char);
                }
                for byte in bytes {
                    normalized.push(byte.to_ascii_lowercase() as char);
                }
                stage = Stage::Script;
            }
            Stage::Language | Stage::Script if is_region => {
                normalized.push('-');
                normalized.push_str(&part.to_ascii_uppercase());
                stage = Stage::Region;
            }
            Stage::Language | Stage::Script | Stage::Region | Stage::Variant if is_variant => {
                let lower = part.to_ascii_lowercase();
                if !variants.insert(lower.clone()) {
                    return None;
                }
                normalized.push('-');
                normalized.push_str(&lower);
                stage = Stage::Variant;
            }
            _ => return None,
        }
    }
    Some(normalized)
}

/// 解析单个语言文件（JSONC 扁平字符串映射）。
///
/// 不是有效 JSONC、顶层不是对象、含有非法键或非字符串值时返回 `None`。
pub fn parse_locale_table(text: &str) -> Option<LocaleTable> {
    let (root, _) = Json::parse_jsonc(text)?;
    let object = root.as_object()?;
    let mut table = LocaleTable::new();
    for (key, value) in object {
        if !valid_key(key) {
            return None;
        }
        let value = crate::run::text(value)?;
        table.insert(key.clone(), value);
    }
    Some(table)
}

/// 若整段文字恰为 `%<key>%` 引用则返回其中的键。
pub fn locale_reference(text: &str) -> Option<&str> {
    let key = text.strip_prefix('%')?.strip_suffix('%')?;
    valid_key(key).then_some(key)
}

/// 必需文字的译文要求：不能是空白，没有字符数上限。
const REQUIRED: Option<usize> = Some(usize::MAX);

pub(super) fn apply(plugin: &mut Plugin, locales: &LocaleTables, locale: Locale) {
    let chain = locales.chain(locale);
    let mut reported = BTreeSet::new();
    // `required` 不为空时译文不能是空白，字符数也不能超过其中的上限，否则保留引用。
    let mut resolve = |text: &mut String, required: Option<usize>, problems: &mut Vec<String>| {
        let Some(key) = locale_reference(text) else {
            return;
        };
        let problem = match chain.iter().find_map(|table| table.get(key)) {
            None => t!("config-plugin-locale-missing-key", key = key),
            Some(value) if required.is_some() && value.trim().is_empty() => {
                t!("config-plugin-locale-blank", key = key)
            }
            Some(value) if required.is_some_and(|limit| value.chars().count() > limit) => {
                let limit = required.unwrap_or_default();
                t!("config-plugin-locale-too-long", key = key, limit = limit)
            }
            Some(value) => {
                value.clone_into(text);
                return;
            }
        };
        if reported.insert(key.to_owned()) {
            problems.push(problem);
        }
    };

    let problems = &mut plugin.problems;
    resolve(&mut plugin.name, REQUIRED, problems);
    resolve(&mut plugin.description, None, problems);
    let message = Some(MAX_REQUIREMENT_MESSAGE_CHARS);
    let accepts = plugin.pickers.iter_mut().flat_map(|p| &mut p.accept);
    let own = (plugin.commands.iter_mut().chain(accepts)).flat_map(|command| &mut command.requires);
    for requirement in plugin.requires.iter_mut().chain(own) {
        if let Some(text) = &mut requirement.message {
            resolve(text, message, problems);
        }
    }
    let servers = plugin.language_servers.iter_mut();
    for server in servers.filter_map(|tool| tool.server.as_mut()) {
        for text in Arc::make_mut(server).texts() {
            resolve(text, REQUIRED, problems);
        }
    }
    for setting in &mut plugin.settings {
        resolve(&mut setting.title, REQUIRED, problems);
        resolve(&mut setting.description, None, problems);
        resolve(&mut setting.placeholder, None, problems);
        resolve(&mut setting.constraints.pattern_message, None, problems);
        for label in &mut setting.option_labels {
            resolve(label, None, problems);
        }
    }
    for input in &mut plugin.inputs {
        resolve(&mut input.title, REQUIRED, problems);
        resolve(&mut input.description, None, problems);
        resolve(&mut input.placeholder, None, problems);
        resolve(&mut input.constraints.pattern_message, None, problems);
        for label in &mut input.option_labels {
            resolve(label, None, problems);
        }
    }
    for command in &mut plugin.commands {
        resolve(&mut command.run.name, REQUIRED, problems);
        if let Some(confirm) = &mut command.confirm {
            resolve(confirm, Some(MAX_CONFIRM_CHARS), problems);
        }
    }
    for picker in &mut plugin.pickers {
        resolve(&mut picker.title, REQUIRED, problems);
        for command in picker.commands.iter_mut().chain(&mut picker.accept) {
            command.run.name.clone_from(&picker.title);
            if let Some(confirm) = &mut command.confirm {
                resolve(confirm, Some(MAX_CONFIRM_CHARS), problems);
            }
        }
    }
    for menu in &mut plugin.menus {
        if let Some(title) = &mut menu.title {
            resolve(title, REQUIRED, problems);
        }
    }
    for button in &mut plugin.buttons {
        resolve(&mut button.title, REQUIRED, problems);
    }
    for page in &mut plugin.pages {
        resolve(&mut page.title, REQUIRED, problems);
    }
    for dialog in &mut plugin.dialogs {
        resolve(&mut dialog.title, REQUIRED, problems);
        resolve(&mut dialog.description, None, problems);
        for field in &mut dialog.fields {
            if let DialogField::Button(row) = field {
                resolve(&mut row.title, REQUIRED, problems);
                resolve(&mut row.description, None, problems);
                resolve(&mut row.label, REQUIRED, problems);
            }
        }
        if let Some(button) = &mut dialog.footer.left {
            resolve_footer_button(button, &mut resolve, problems);
        }
        for button in &mut dialog.footer.right {
            resolve_footer_button(button, &mut resolve, problems);
        }
    }
}

fn resolve_footer_button(
    button: &mut DialogFooterButton,
    resolve: &mut impl FnMut(&mut String, Option<usize>, &mut Vec<String>),
    problems: &mut Vec<String>,
) {
    match button {
        DialogFooterButton::Apply { title: Some(title) }
        | DialogFooterButton::Command { title, .. } => resolve(title, REQUIRED, problems),
        DialogFooterButton::Apply { title: None } => {}
    }
}
