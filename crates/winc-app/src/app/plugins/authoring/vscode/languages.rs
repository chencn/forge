//! 转换 `contributes.languages` 及其 `language-configuration.json`。
//!
//! VS Code 语言标识是 Winc 内置语言时，条目只为内置语言增加文件类型。其余语言写成语言定义，
//! 包括名称、扩展名、文件名、注释符，以及引号配对、包围选区和回车缩进中 Winc 能表达的部分。

use std::collections::BTreeMap;

use winc_config::Json;
use winc_config::plugin::{relative_path, valid_id};
use winc_i18n::t;

use super::{Extension, Output, clean};

/// VS Code 语言标识与 Winc 语言标识不同的内置语言。
const ALIASES: [(&str, &str); 20] = [
    ("bat", "batch"),
    ("shellscript", "shell"),
    ("javascriptreact", "javascript"),
    ("typescriptreact", "tsx"),
    ("jsonc", "json"),
    ("json5", "json"),
    ("snippets", "json"),
    ("tex", "latex"),
    ("proto", "protobuf"),
    ("proto3", "protobuf"),
    ("terraform", "hcl"),
    ("commonlisp", "common-lisp"),
    ("lisp", "common-lisp"),
    ("dockercompose", "yaml"),
    ("github-actions-workflow", "yaml"),
    ("cuda-cpp", "cpp"),
    ("octave", "matlab"),
    ("xsl", "xml"),
    ("pwsh", "powershell"),
    ("plaintext", "text"),
];

/// 转换的 `contributes.languages` 条目中处理的字段。
const LANGUAGE_FIELDS: [&str; 5] = ["id", "aliases", "extensions", "filenames", "configuration"];

/// `language-configuration.json` 中处理的字段。
const CONFIGURATION_FIELDS: [&str; 5] = [
    "comments",
    "brackets",
    "autoClosingPairs",
    "surroundingPairs",
    "indentationRules",
];

/// 所有语言都会自动配对并包围选区的括号和引号。
const PAIRED: [char; 6] = ['(', '[', '{', '"', '\'', '`'];

/// 扩展中同一语言标识的各个条目合并后的内容。
#[derive(Default)]
struct Group {
    name: Option<String>,
    extensions: Vec<String>,
    file_names: Vec<String>,
    configuration: Option<String>,
}

/// VS Code 语言标识到 Winc 语言标识的对照，包括扩展定义的语言。
pub(super) struct Languages {
    ids: BTreeMap<String, String>,
}

impl Languages {
    /// 返回 VS Code 语言标识 `id` 对应的 Winc 语言标识。不是内置语言、也不是扩展定义的语言时
    /// 返回 `None`。
    pub(super) fn resolve(&self, id: &str) -> Option<String> {
        if let Some(winc) = self.ids.get(id) {
            return Some(winc.clone());
        }
        builtin(id).map(str::to_owned)
    }

    /// 转换扩展的语言条目，加入 `result`。
    pub(super) fn convert(extension: &Extension, result: &mut Output) -> Self {
        let mut order = Vec::new();
        let mut groups: BTreeMap<String, Group> = BTreeMap::new();
        for item in extension.contributes("languages") {
            let Some(id) = item.get("id").and_then(Json::as_str) else {
                continue;
            };
            for key in item.as_object().into_iter().flat_map(BTreeMap::keys) {
                if !LANGUAGE_FIELDS.contains(&key.as_str()) {
                    result.unconverted.insert(format!("languages.{key}"));
                }
            }
            if !groups.contains_key(id) {
                order.push(id.to_owned());
            }
            let group = groups.entry(id.to_owned()).or_default();
            if group.name.is_none() {
                let aliases = item.get("aliases").and_then(Json::as_array);
                group.name = extension.text(aliases.and_then(|list| list.first()));
            }
            group.extensions.extend(strings(item.get("extensions")));
            group.file_names.extend(strings(item.get("filenames")));
            if group.configuration.is_none() {
                group.configuration = item
                    .get("configuration")
                    .and_then(Json::as_str)
                    .map(|path| clean(path).to_owned());
            }
        }
        let mut ids = BTreeMap::new();
        for id in order {
            let group = &groups[&id];
            let winc = builtin(&id).map_or_else(|| sanitize(&id), str::to_owned);
            ids.insert(id.clone(), winc.clone());
            let extensions = extensions(&winc, &group.extensions, result);
            let file_names: Vec<Json> = (group.file_names.iter())
                .filter(|name| !name.contains('/') && relative_path(name).is_some())
                .map(|name| Json::String(name.clone()))
                .collect();
            let mut fields = BTreeMap::new();
            if !extensions.is_empty() {
                fields.insert("extensions".to_owned(), Json::Array(extensions));
            }
            if !file_names.is_empty() {
                fields.insert("fileNames".to_owned(), Json::Array(file_names));
            }
            if winc_syntax::by_id(&winc).is_some() {
                // 内置语言的注释和编辑行为不能由插件更改，只增加文件类型。
                if !fields.is_empty() {
                    fields.insert("language".to_owned(), Json::String(winc));
                    result.contribute("languages", Json::Object(fields));
                }
                continue;
            }
            let name = group.name.clone().filter(|name| !name.trim().is_empty());
            fields.insert("id".to_owned(), Json::String(winc));
            fields.insert("name".to_owned(), Json::String(name.unwrap_or(id)));
            if let Some(path) = &group.configuration {
                match extension.read(path) {
                    Ok(text) => configure(&mut fields, path, &text, result),
                    Err(error) => {
                        let message = t!(
                            "cmd-cli-plugin-import-file-skipped",
                            file = path,
                            error = error
                        );
                        result.notes.push(message);
                    }
                }
            }
            result.contribute("languages", Json::Object(fields));
        }
        Self { ids }
    }
}

/// VS Code 语言标识对应的 Winc 内置语言标识。
fn builtin(id: &str) -> Option<&'static str> {
    let id = ALIASES
        .iter()
        .find(|(vscode, _)| *vscode == id)
        .map_or(id, |(_, winc)| winc);
    winc_syntax::by_id(id).map(|language| language.id)
}

/// 把扩展定义的语言标识转为合法的 Winc 语言标识：转为小写，不允许的字符换成 `-`。
fn sanitize(id: &str) -> String {
    let mut winc: String = id
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '-',
        })
        .collect();
    while winc.ends_with('.') {
        winc.pop();
    }
    if valid_id(&winc) {
        winc
    } else {
        format!("vscode-{winc}")
    }
}

/// 读取字符串数组，跳过其中不是字符串的项。
fn strings(value: Option<&Json>) -> impl Iterator<Item = String> + '_ {
    value
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(Json::as_str)
        .map(str::to_owned)
}

/// 去掉扩展名开头的点号。多段扩展名（如 `.d.ts`）和不合规的扩展名记为跳过。
fn extensions(language: &str, list: &[String], result: &mut Output) -> Vec<Json> {
    let mut out = Vec::new();
    for extension in list {
        let bare = extension.strip_prefix('.').unwrap_or(extension);
        if bare.contains(['.', '/']) || relative_path(bare).is_none() {
            let message = t!(
                "cmd-cli-plugin-import-extension",
                extension = extension.as_str(),
                language = language
            );
            result.notes.push(message);
            continue;
        }
        let item = Json::String(bare.to_owned());
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// 按 `language-configuration.json` 的内容补充语言定义的字段。
fn configure(fields: &mut BTreeMap<String, Json>, path: &str, text: &str, result: &mut Output) {
    let Some(config) = Json::parse_jsonc(text).map(|(value, _)| value) else {
        let error = t!("settings-plugin-snippet-json");
        let message = t!(
            "cmd-cli-plugin-import-file-skipped",
            file = path,
            error = error
        );
        result.notes.push(message);
        return;
    };
    for key in config.as_object().into_iter().flat_map(BTreeMap::keys) {
        if !CONFIGURATION_FIELDS.contains(&key.as_str()) {
            result
                .unconverted
                .insert(format!("language-configuration.{key}"));
        }
    }
    let comments = config.get("comments");
    // 行注释可以写作字符串，也可以写作带 `comment` 的对象。
    let line = comments.and_then(|c| c.get("lineComment"));
    let line = line.and_then(|l| l.as_str().or_else(|| l.get("comment")?.as_str()));
    if let Some(line) = line.filter(|text| !text.is_empty() && !text.contains(['\r', '\n'])) {
        let list = Json::Array(vec![Json::String(line.to_owned())]);
        fields.insert("lineComments".to_owned(), list);
    }
    if let Some([open, close]) = comments
        .and_then(|c| c.get("blockComment"))
        .and_then(Json::as_array)
        && let (Some(open), Some(close)) = (open.as_str(), close.as_str())
        && !open.is_empty()
        && !close.is_empty()
    {
        let pair = Json::Array(vec![Json::String(open.into()), Json::String(close.into())]);
        fields.insert("blockComments".to_owned(), Json::Array(vec![pair]));
    }

    let closing = pairs(config.get("autoClosingPairs"));
    let opens = |text: &str| closing.iter().any(|(open, _)| open == text);
    for (field, quotes) in [
        ("singleQuotes", &["'"][..]),
        ("backticks", &["`"]),
        ("tripleQuotes", &["\"\"\"", "'''"]),
    ] {
        if quotes.iter().any(|quote| opens(quote)) {
            fields.insert(field.to_owned(), Json::Bool(true));
        }
    }

    // 括号和引号总会包围选区。其余开头与结尾相同的单个字符写入 `surround`。
    let mut surround = Vec::new();
    for (open, close) in pairs(config.get("surroundingPairs")) {
        let mut chars = open.chars();
        if let (Some(c), None) = (chars.next(), chars.next())
            && open == close
            && !PAIRED.contains(&c)
            && !surround.contains(&c)
        {
            surround.push(c);
        }
    }
    if !surround.is_empty() {
        fields.insert("surround".to_owned(), char_list(&surround));
    }

    let indent = indent_after(&config);
    if !indent.is_empty() {
        fields.insert("indentAfter".to_owned(), char_list(&indent));
    }
}

/// 读取写作 `["(", ")"]` 或 `{ "open": "(", "close": ")" }` 的字符对列表。
fn pairs(value: Option<&Json>) -> Vec<(String, String)> {
    let items = value.and_then(Json::as_array).unwrap_or_default();
    items
        .iter()
        .filter_map(|item| {
            let (open, close) = match item.as_array() {
                Some([open, close]) => (open.as_str()?, close.as_str()?),
                _ => (item.get("open")?.as_str()?, item.get("close")?.as_str()?),
            };
            Some((open.to_owned(), close.to_owned()))
        })
        .collect()
}

/// 回车时多缩进一级所跟随的字符。
///
/// VS Code 在行尾是开括号时缩进下一行，因此取 `brackets` 中单个字符的开括号。
/// `indentationRules.increaseIndentPattern` 中以 `\{`、`\[`、`\(` 写出的括号，以及在行尾匹配的
/// 冒号（`:$`、`:\s*$`）同样加入。正则表达式的其余部分无法用字符列表表达。
fn indent_after(config: &Json) -> Vec<char> {
    let mut chars = Vec::new();
    let mut add = |c: char| {
        if !chars.contains(&c) {
            chars.push(c);
        }
    };
    let brackets = config.get("brackets").and_then(Json::as_array);
    for pair in brackets.unwrap_or_default() {
        if let Some([open, _]) = pair.as_array()
            && let Some(open) = open.as_str()
            && let [c] = open.chars().collect::<Vec<_>>()[..]
            && "([{".contains(c)
        {
            add(c);
        }
    }
    let rules = config.get("indentationRules");
    let pattern = rules
        .and_then(|rules| rules.get("increaseIndentPattern"))
        .and_then(|value| value.as_str().or_else(|| value.get("pattern")?.as_str()))
        .unwrap_or_default();
    for c in ['{', '[', '('] {
        if pattern.contains(&format!("\\{c}")) {
            add(c);
        }
    }
    if [":$", r":\s*$", r":\s*(#.*)?$"]
        .iter()
        .any(|end| pattern.contains(end))
    {
        add(':');
    }
    chars
}

/// 把字符列表写成每项一个字符的字符串数组。
fn char_list(chars: &[char]) -> Json {
    Json::Array(chars.iter().map(|c| Json::String(c.to_string())).collect())
}
