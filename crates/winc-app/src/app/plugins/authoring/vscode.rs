//! `winc plugin import-vscode`：把 VS Code 扩展 `package.json` 中声明式的内容转换为新的插件目录。
//!
//! 代码片段、语言及其 `language-configuration.json`、配色主题会被转换，其余的贡献点（语法文件、
//! 快捷键、命令、菜单等）和扩展代码列在汇总中。只读取扩展目录之内的文件，解析符号链接之后
//! 位于目录之外的文件不读取。写出之后按 `winc plugin check` 检查结果。

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};

use winc_backend::fs;
use winc_config::Json;
use winc_config::plugin::authoring::{MANIFEST_FILE, SCHEMA_URL};
use winc_config::plugin::valid_id;
use winc_i18n::t;

use super::check::inspect_or_report;
use super::{EXIT_FAILED, EXIT_OK, EXIT_UNREADABLE};
use crate::theme::vscode::{Source, convert_inside};

mod languages;
mod snippets;

use languages::Languages;

/// 读取扩展中单个文件的大小上限（MiB）。
const LIMIT_MIB: usize = 16;

/// 已读入的 VS Code 扩展。
struct Extension {
    /// 规范化后的扩展目录。
    root: PathBuf,
    /// `package.json` 的内容。
    manifest: Json,
    /// `package.nls.json` 中的默认文字，用于解析 `%键%` 形式的引用。
    nls: BTreeMap<String, String>,
}

impl Extension {
    /// 读取扩展目录中的 `package.json` 和 `package.nls.json`。
    ///
    /// # Errors
    ///
    /// 目录无法访问、不是目录，或 `package.json` 无法读取、不是 JSON 对象时返回原因。
    fn open(folder: &Path) -> Result<Self, String> {
        let root = winc_config::files::canonicalize(folder).map_err(|error| error.to_string())?;
        if !fs::is_dir(&root) {
            return Err(t!("cmd-cli-plugin-not-folder").to_owned());
        }
        let read =
            |file: &str| read_inside(&root, file).map_err(|error| format!("{file}: {error}"));
        let text = read("package.json")?;
        let manifest = Json::parse_jsonc(&text)
            .map(|(value, _)| value)
            .filter(|value| value.as_object().is_some())
            .ok_or_else(|| t!("cmd-cli-plugin-import-no-manifest").to_owned())?;
        let mut nls = BTreeMap::new();
        if fs::exists(root.join("package.nls.json")) {
            let text = read("package.nls.json")?;
            let table = Json::parse_jsonc(&text).map(|(value, _)| value);
            for (key, value) in table
                .as_ref()
                .and_then(Json::as_object)
                .into_iter()
                .flatten()
            {
                // 值可以是字符串，也可以是带 `message` 和 `comment` 的对象。
                let text = value.as_str().or_else(|| value.get("message")?.as_str());
                if let Some(text) = text {
                    nls.insert(key.clone(), text.to_owned());
                }
            }
        }
        Ok(Self {
            root,
            manifest,
            nls,
        })
    }

    /// 读取 `contributes` 中的一类贡献点，不是数组时返回空。
    fn contributes(&self, key: &str) -> &[Json] {
        self.manifest
            .get("contributes")
            .and_then(|contributes| contributes.get(key))
            .and_then(Json::as_array)
            .unwrap_or_default()
    }

    /// 返回清单中的字符串字段，`%键%` 形式的引用按 `package.nls.json` 解析。
    fn text(&self, value: Option<&Json>) -> Option<String> {
        let text = value?.as_str()?;
        let key = text
            .strip_prefix('%')
            .and_then(|rest| rest.strip_suffix('%'))
            .filter(|key| !key.is_empty());
        let text = key
            .and_then(|key| self.nls.get(key))
            .map_or(text, String::as_str);
        Some(text.to_owned())
    }

    /// 读取扩展目录中的文件，路径的写法见 [`read_inside`]。
    fn read(&self, relative: &str) -> Result<String, String> {
        read_inside(&self.root, relative)
    }
}

/// 读取规范化目录 `root` 之中的文件 `relative`。
///
/// 路径可以以 `./` 开头。解析符号链接之后不在 `root` 之内、不是普通文件或超过大小上限的文件
/// 不读取。
///
/// # Errors
///
/// 文件不符合上述条件、无法读取或不是 UTF-8 时返回原因。
fn read_inside(root: &Path, relative: &str) -> Result<String, String> {
    let outside = || t!("cmd-cli-plugin-import-outside").to_owned();
    let path = Path::new(relative);
    if relative.is_empty()
        || path.has_root()
        || path
            .components()
            .any(|part| matches!(part, Component::Prefix(_)))
    {
        return Err(outside());
    }
    let canonical =
        winc_config::files::canonicalize(root.join(path)).map_err(|error| error.to_string())?;
    if !canonical.starts_with(root) || !fs::is_file(&canonical) {
        return Err(outside());
    }
    let limit = LIMIT_MIB * 1024 * 1024;
    let (data, _) =
        fs::read_range(&canonical, 0, (limit + 1) as u32).map_err(|error| error.to_string())?;
    if data.len() > limit {
        return Err(t!("cmd-cli-plugin-import-too-large", limit = LIMIT_MIB));
    }
    String::from_utf8(data).map_err(|error| error.to_string())
}

/// 去掉路径开头的 `./`，作为显示的文件名和读取时的相对路径。
fn clean(relative: &str) -> &str {
    let mut text = relative;
    while let Some(rest) = text.strip_prefix("./") {
        text = rest;
    }
    text
}

/// 转换的结果：要写出的文件、清单中的贡献点和要告诉用户的事项。
#[derive(Default)]
struct Output {
    /// 相对于输出目录的文件路径及其内容。
    files: Vec<(String, String)>,
    /// 清单 `contributes` 中的各类贡献点。
    contributes: BTreeMap<String, Vec<Json>>,
    /// 跳过的内容，每项一行。
    notes: Vec<String>,
    /// 没有转换的贡献点和字段。
    unconverted: BTreeSet<String>,
    /// 转换的代码片段数。
    snippets: usize,
}

impl Output {
    /// 向贡献点 `key` 添加一项。
    fn contribute(&mut self, key: &str, item: Json) {
        self.contributes
            .entry(key.to_owned())
            .or_default()
            .push(item);
    }

    /// 贡献点 `key` 中的项数。
    fn count(&self, key: &str) -> usize {
        self.contributes.get(key).map_or(0, Vec::len)
    }
}

/// 把扩展目录 `folder` 转换为插件目录 `output`（未给出时为当前目录中的 `<标识>-winc`），
/// 检查转换结果，返回退出码。
pub(super) fn run(
    folder: &Path,
    output: Option<&Path>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let extension = match Extension::open(folder) {
        Ok(extension) => extension,
        Err(error) => {
            let path = folder.display().to_string();
            let message = t!(
                "cmd-cli-plugin-import-unreadable",
                path = path,
                error = error
            );
            let _ = writeln!(err, "{message}");
            return EXIT_UNREADABLE;
        }
    };
    let id = plugin_id(&extension);
    let output = output.map_or_else(|| PathBuf::from(format!("{id}-winc")), Path::to_path_buf);
    if let Err(message) = vacant(&output) {
        let _ = writeln!(err, "{message}");
        return EXIT_UNREADABLE;
    }
    let mut result = Output::default();
    let languages = Languages::convert(&extension, &mut result);
    snippets::convert(&extension, &languages, &mut result);
    themes(&extension, &id, &mut result);
    unconverted(&extension, &mut result);
    let manifest = manifest(&extension, &id, &result);
    result.files.push((MANIFEST_FILE.to_owned(), manifest));
    if let Err(error) = write_files(&output, &result.files) {
        let path = output.display().to_string();
        let message = t!(
            "cmd-cli-plugin-write-failed",
            path = path,
            error = error.to_string()
        );
        let _ = writeln!(err, "{message}");
        return EXIT_FAILED;
    }
    let _ = summarize(&output, &result, out);
    let Some(report) = inspect_or_report(Some(&output), err) else {
        return EXIT_UNREADABLE;
    };
    let _ = report.print(Some(&output), out);
    if report.errors() == 0 {
        EXIT_OK
    } else {
        EXIT_FAILED
    }
}

/// 输出目录不存在或为空时返回 `Ok`。
///
/// # Errors
///
/// 目录不为空、路径上是文件或无法读取时返回说明。
fn vacant(output: &Path) -> Result<(), String> {
    let path = output.display().to_string();
    let occupied = || t!("cmd-cli-plugin-import-occupied", path = path.as_str());
    match fs::read_dir(output).map(|mut entries| entries.next().is_some()) {
        Ok(false) => Ok(()),
        Ok(true) => Err(occupied()),
        // 读不了目录时，路径上的文件或指向不存在之处的链接也算占用。
        Err(_) if fs::symlink_metadata(output).is_ok() => Err(occupied()),
        Err(error) if fs::is_absent(&error) => Ok(()),
        Err(error) => {
            let error = error.to_string();
            Err(t!(
                "cmd-cli-plugin-write-failed",
                path = path,
                error = error
            ))
        }
    }
}

/// 由发布者和名称得出插件标识：转为小写，不允许的字符换成 `-`。
fn plugin_id(extension: &Extension) -> String {
    let field = |key| extension.manifest.get(key).and_then(Json::as_str);
    let name = [field("publisher"), field("name")]
        .into_iter()
        .flatten()
        .filter(|part| !part.trim().is_empty())
        .collect::<Vec<_>>()
        .join(".");
    let mut id: String = name
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '-',
        })
        .collect();
    while id.ends_with('.') {
        id.pop();
    }
    if valid_id(&id) {
        return id;
    }
    // 为空或第一段是 Windows 保留名时加上前缀。
    let prefixed = format!("vscode-{id}");
    if valid_id(&prefixed) {
        prefixed
    } else {
        "vscode-extension".to_owned()
    }
}

/// 转换 `contributes.themes` 中的配色主题，写到 `themes/` 下。
fn themes(extension: &Extension, id: &str, result: &mut Output) {
    let mut used = BTreeSet::new();
    for theme in extension.contributes("themes") {
        let Some(path) = theme.get("path").and_then(Json::as_str).map(clean) else {
            continue;
        };
        let label = extension
            .text(theme.get("label"))
            .or_else(|| extension.text(theme.get("id")))
            .filter(|label| !label.trim().is_empty());
        let source = Source {
            name: label.unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_owned()),
            extension: id.to_owned(),
            path: extension.root.join(path),
            dark: !matches!(
                theme.get("uiTheme").and_then(Json::as_str),
                Some("vs" | "hc-light")
            ),
        };
        let theme = match convert_inside(&extension.root, &source.path, &source) {
            Ok(theme) => theme,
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
        if theme.skipped > 0 {
            let skipped = t!("theme-import-skipped", count = theme.skipped);
            result.notes.push(format!("{}: {skipped}", theme.name));
        }
        let file = unique(&mut used, "themes", &slug(&theme.name));
        result.files.push((file.clone(), theme.file(&theme.name)));
        result.contribute("themes", Json::String(file));
    }
}

/// 把显示名称转为文件名：保留小写字母和数字，其余字符换成 `-`。
fn slug(name: &str) -> String {
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("theme");
    }
    slug
}

/// 返回目录 `folder` 中以 `stem` 为名、尚未使用的 `.json` 文件路径，重名时加上序号。
fn unique(used: &mut BTreeSet<String>, folder: &str, stem: &str) -> String {
    let mut file = format!("{folder}/{stem}.json");
    let mut number = 2;
    while !used.insert(file.clone()) {
        file = format!("{folder}/{stem}-{number}.json");
        number += 1;
    }
    file
}

/// 记下没有转换的贡献点和扩展代码。
fn unconverted(extension: &Extension, result: &mut Output) {
    let contributes = extension
        .manifest
        .get("contributes")
        .and_then(Json::as_object);
    for key in contributes.into_iter().flat_map(BTreeMap::keys) {
        if !matches!(key.as_str(), "snippets" | "languages" | "themes") {
            result.unconverted.insert(key.clone());
        }
    }
    for key in ["main", "browser"] {
        if extension.manifest.get(key).is_some() {
            result.unconverted.insert(key.to_owned());
        }
    }
}

/// 生成插件清单。
fn manifest(extension: &Extension, id: &str, result: &Output) -> String {
    let field = |key| extension.text(extension.manifest.get(key));
    let quote = |text: String| Json::String(text).compact();
    let name = field("displayName")
        .filter(|name| !name.trim().is_empty())
        .or_else(|| field("name"))
        .unwrap_or_else(|| id.to_owned());
    let version = field("version").unwrap_or_else(|| "0.1.0".to_owned());
    let mut lines = vec![
        format!("  \"$schema\": {}", quote(SCHEMA_URL.to_owned())),
        "  \"manifestVersion\": 1".to_owned(),
        "  \"type\": \"declarative\"".to_owned(),
        format!("  \"id\": {}", quote(id.to_owned())),
        format!("  \"name\": {}", quote(name)),
        format!("  \"version\": {}", quote(version)),
        format!("  \"winc\": \">={}\"", winc_version::VERSION),
    ];
    if let Some(description) = field("description").filter(|text| !text.trim().is_empty()) {
        lines.push(format!("  \"description\": {}", quote(description)));
    }
    let contributes = Json::object(
        result
            .contributes
            .iter()
            .map(|(key, items)| (key.as_str(), Json::Array(items.clone()))),
    );
    lines.push(format!("  \"contributes\": {}", contributes.write(1)));
    format!("{{\n{}\n}}\n", lines.join(",\n"))
}

/// 在 `output` 中写出 `files`。
///
/// # Errors
///
/// 目录无法创建或文件无法写入时返回错误。
fn write_files(output: &Path, files: &[(String, String)]) -> io::Result<()> {
    fs::create_dir_all(output)?;
    for (relative, contents) in files {
        let path = output.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::create_new(&path, contents.as_bytes())?;
    }
    Ok(())
}

/// 写出转换的数量、跳过的内容和没有转换的贡献点。
fn summarize(output: &Path, result: &Output, out: &mut dyn Write) -> io::Result<()> {
    let path = output.display().to_string();
    let converted = t!(
        "cmd-cli-plugin-import-converted",
        path = path,
        snippets = result.snippets,
        languages = result.count("languages"),
        themes = result.count("themes")
    );
    writeln!(out, "{converted}")?;
    for note in &result.notes {
        writeln!(out, "{note}")?;
    }
    if !result.unconverted.is_empty() {
        let items = result
            .unconverted
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            out,
            "{}",
            t!("cmd-cli-plugin-import-not-converted", items = items)
        )?;
    }
    Ok(())
}
