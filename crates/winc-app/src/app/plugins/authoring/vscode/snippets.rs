//! 转换 `contributes.snippets`。
//!
//! Winc 的片段文件沿用 VS Code 的格式，片段按 Winc 语言标识合并为 `snippets/<语言>.json`。
//! 每个片段按插件加载时的规则检查，字段无效或正文使用 Winc 不支持的语法的片段被跳过。

use std::collections::{BTreeMap, BTreeSet};

use winc_config::Json;
use winc_config::plugin::parse_snippets;
use winc_editor::snippet::Snippet;
use winc_i18n::t;

use super::languages::Languages;
use super::{Extension, Output, clean, unique};

/// 插件片段文件的大小上限，超出时同一语言的片段分到多个文件。
const FILE_LIMIT: usize = winc_syntax::runtime::MAX_DEFINITION_BYTES;

/// 转换扩展的代码片段，加入 `result`。
pub(super) fn convert(extension: &Extension, languages: &Languages, result: &mut Output) {
    let mut by_language: BTreeMap<String, BTreeMap<String, Json>> = BTreeMap::new();
    for item in extension.contributes("snippets") {
        let Some(path) = item.get("path").and_then(Json::as_str).map(clean) else {
            continue;
        };
        let vscode = item.get("language").and_then(Json::as_str).unwrap_or("");
        let Some(language) = languages.resolve(vscode) else {
            let message = t!(
                "cmd-cli-plugin-import-language",
                file = path,
                language = vscode
            );
            result.notes.push(message);
            continue;
        };
        let parsed = extension.read(path).and_then(|text| {
            let value = Json::parse_jsonc(&text).map(|(value, _)| value);
            value
                .and_then(|value| value.as_object().cloned())
                .ok_or_else(|| t!("settings-plugin-snippet-json").to_owned())
        });
        let items = match parsed {
            Ok(items) => items,
            Err(error) => {
                let message = t!(
                    "cmd-cli-plugin-import-file-skipped",
                    file = path,
                    error = error
                );
                result.notes.push(message);
                continue;
            }
        };
        let snippets = by_language.entry(language).or_default();
        for (name, item) in items {
            let Some(item) = snippet(&name, item, languages, path, result) else {
                continue;
            };
            let mut key = name.clone();
            let mut number = 2;
            while snippets.contains_key(&key) {
                key = format!("{name} ({number})");
                number += 1;
            }
            snippets.insert(key, item);
            result.snippets += 1;
        }
    }
    let mut used = BTreeSet::new();
    for (language, snippets) in by_language {
        for text in split(&snippets) {
            let file = unique(&mut used, "snippets", &language);
            result.files.push((file.clone(), text));
            let entry = [
                ("language", Json::String(language.clone())),
                ("path", Json::String(file)),
            ];
            result.contribute("snippets", Json::object(entry));
        }
    }
}

/// 检查并转换一个片段：只保留 Winc 读取的字段，`scope` 中的语言标识换成 Winc 语言标识。
///
/// 片段无效或正文无法解析时记入 `result` 并返回 `None`。
fn snippet(
    name: &str,
    item: Json,
    languages: &Languages,
    file: &str,
    result: &mut Output,
) -> Option<Json> {
    let mut fields = BTreeMap::new();
    for key in ["prefix", "body", "description"] {
        if let Some(value) = item.get(key) {
            fields.insert(key.to_owned(), value.clone());
        }
    }
    if let Some(scope) = item.get("scope").and_then(Json::as_str) {
        let ids: Vec<String> = scope
            .split(',')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(|id| languages.resolve(id).unwrap_or_else(|| id.to_owned()))
            .collect();
        fields.insert("scope".to_owned(), Json::String(ids.join(",")));
    }
    let item = Json::Object(fields);
    // 按插件加载时的规则检查：单独一项写成片段文件交给同一解析函数。
    let single = Json::object([(name, item.clone())]).compact();
    let spec = match parse_snippets(&single).ok()?.pop() {
        Some(Ok(spec)) => spec,
        _ => {
            let message = t!(
                "cmd-cli-plugin-import-snippet-fields",
                name = name,
                file = file
            );
            result.notes.push(message);
            return None;
        }
    };
    if Snippet::parse_checked(&spec.body).is_none() {
        let message = t!(
            "cmd-cli-plugin-import-snippet-syntax",
            name = name,
            file = file
        );
        result.notes.push(message);
        return None;
    }
    Some(item)
}

/// 把同一语言的片段写成一个或多个不超过大小上限的片段文件。
fn split(snippets: &BTreeMap<String, Json>) -> Vec<String> {
    let mut files = Vec::new();
    let mut entries: Vec<String> = Vec::new();
    let mut size = 0;
    let text = |entries: &[String]| format!("{{\n{}\n}}\n", entries.join(",\n"));
    for (name, item) in snippets {
        let entry = format!(
            "  {}: {}",
            Json::String(name.clone()).compact(),
            item.write(1)
        );
        // `size` 含每项之后的逗号和换行，加入这一项后文件长度为 size + entry.len() + 5。
        if !entries.is_empty() && size + entry.len() + 5 > FILE_LIMIT {
            files.push(text(&entries));
            entries.clear();
            size = 0;
        }
        size += entry.len() + 2;
        entries.push(entry);
    }
    if !entries.is_empty() {
        files.push(text(&entries));
    }
    files
}
