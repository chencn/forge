//! 从项目文件识别常用运行配置。
//!
//! 只读取项目文件，不执行任何程序；项目可以在本机，也可以在远端主机上（经 `winc_backend::fs`）。
//! 结果只作为建议，运行前仍由用户确认。来自仓库文件的名字都先过白名单再拼进命令行。

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};

use regex::Regex;
use winc_backend::fs::Kind as FsKind;

use crate::json::Json;

use super::RunConfig;

/// 找构建文件的最大深度。
const MAX_DEPTH: usize = 4;
/// 整棵剪掉的目录名。
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    ".git",
    ".idea",
    ".gradle",
    ".mvn",
    ".venv",
    "__pycache__",
    "bin",
    "build",
    "dist",
    "out",
    "target",
    "vendor",
];
/// 一颗源码树最多翻多少个源文件。
const MAX_SOURCE_FILES: usize = 4000;
/// 单个源文件最多读这么多字节。
const MAX_FILE_BYTES: u64 = 64 * 1024;
/// 单文件启动器要求的最低 JDK 大版本（本应用不判版本，保留说明）。
const _MIN_SINGLE_FILE_JDK: u16 = 11;

/// 根目录下决定识别结果的文件名；这些文件变化时要重新识别。
const MARKERS: &[&str] = &[
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "bun.lock",
    "bun.lockb",
    "deno.json",
    "deno.jsonc",
    "Cargo.toml",
    "go.mod",
    "wails.json",
    "pyproject.toml",
    "requirements.txt",
    "setup.py",
    "setup.cfg",
    "Pipfile",
    "manage.py",
    "main.py",
    "app.py",
    "run.py",
    "uv.lock",
    "poetry.lock",
    "pytest.ini",
    "conftest.py",
    "pom.xml",
    "mvnw",
    "mvnw.cmd",
    "build.gradle",
    "build.gradle.kts",
    "gradlew",
    "gradlew.bat",
    "build.sbt",
    "project.clj",
    "deps.edn",
    "stack.yaml",
    "package.yaml",
    "Project.toml",
    "conf.lua",
    "main.lua",
    "Gemfile",
    "Rakefile",
    "composer.json",
    "artisan",
    "Package.swift",
    "pubspec.yaml",
    "mix.exs",
    "build.zig",
    "CMakeLists.txt",
    "Makefile",
    "makefile",
    "justfile",
    "run.sh",
    "start.sh",
    "dev.sh",
];

/// 根目录下决定识别结果的文件扩展名。
const MARKER_EXTENSIONS: &[&str] = &["csproj", "fsproj", "vbproj", "sln", "cabal"];

/// `path` 是否是项目根目录 `root` 下决定识别结果的文件。
pub(super) fn is_marker(root: &Path, path: &Path) -> bool {
    if path.parent() != Some(root) {
        return false;
    }
    let named = (path.file_name().and_then(|name| name.to_str()))
        .is_some_and(|name| MARKERS.contains(&name));
    let extension = path.extension().and_then(|extension| extension.to_str());
    named || extension.is_some_and(|extension| MARKER_EXTENSIONS.contains(&extension))
}

/// 运行类型的内部枚举，用于排序后丢弃。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Spring,
    Npm,
    Java,
    Maven,
    Gradle,
    Go,
    Wails,
    Rust,
    Python,
    DotNet,
    Clojure,
    Cpp,
    Dart,
    Deno,
    Elixir,
    Haskell,
    Julia,
    Lua,
    Php,
    Ruby,
    Scala,
    Swift,
    Zig,
    Shell,
}

/// 分组顺序：Spring 与常用体系在前，长尾体系按字母排，手写命令行垫底。
fn kind_rank(kind: Kind) -> u8 {
    match kind {
        Kind::Spring => 0,
        Kind::Npm => 1,
        Kind::Java => 2,
        Kind::Maven => 3,
        Kind::Gradle => 4,
        Kind::Go => 5,
        Kind::Wails => 6,
        Kind::Rust => 7,
        Kind::Python => 8,
        Kind::DotNet => 9,
        Kind::Clojure => 10,
        Kind::Cpp => 11,
        Kind::Dart => 12,
        Kind::Deno => 13,
        Kind::Elixir => 14,
        Kind::Haskell => 15,
        Kind::Julia => 16,
        Kind::Lua => 17,
        Kind::Php => 18,
        Kind::Ruby => 19,
        Kind::Scala => 20,
        Kind::Swift => 21,
        Kind::Zig => 22,
        Kind::Shell => 23,
    }
}

/// 一条识别出的配置，附带排序用的类型和工作目录。
struct Found {
    config: RunConfig,
    kind: Kind,
    working_dir: String,
}

/// 按字面模式取正则，编译一次复用。
fn regex(pattern: &str) -> Option<Regex> {
    fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    static CACHE: OnceLock<Mutex<HashMap<String, Regex>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(built) = lock(cache).get(pattern) {
        return Some(built.clone());
    }
    let built = Regex::new(pattern).ok()?;
    let mut cache = lock(cache);
    if cache.len() >= 512 {
        cache.clear();
    }
    cache.insert(pattern.to_string(), built.clone());
    Some(built)
}

fn capture(text: &str, pattern: &str) -> Option<String> {
    regex(pattern)?
        .captures(text)
        .and_then(|caps| caps.get(1))
        .map(|found| found.as_str().trim().to_string())
        .filter(|value| !value.is_empty())
}

/// `parent` 那个对象一开头的 `{`。
///
/// 模式固定、键名从捕获里比对，不把父名拼进 pattern。
fn object_open(text: &str, parent: &str) -> Option<usize> {
    let pattern = regex(r#""([^"]*)"\s*:\s*\{"#)?;
    for cap in pattern.captures_iter(text) {
        if &cap[1] == parent {
            return Some(cap.get(0)?.end() - 1);
        }
    }
    None
}

/// `parent` 那个对象直接下一层的键，按它们在源文件里出现的次序（重复的键重复列出）。
///
/// JSON 解析完次序就没了（[`crate::json::Json`] 的对象是 `BTreeMap`，迭代出来是字典序），
/// 所以文本再走一遍：串里的花括号与转义都要跳过，不然一个脚本正文里带了 `{` 就把后面整份
/// 文件的层数带歪。
fn object_keys_in_order(text: &str, parent: &str) -> Vec<String> {
    let Some(open) = object_open(text, parent) else {
        return Vec::new();
    };
    let tail = &text[open + 1..];
    let mut out: Vec<String> = Vec::new();
    let mut depth = 1usize;
    let mut chars = tail.char_indices();
    while let Some((at, ch)) = chars.next() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            '"' => {
                let key_start = at + 1;
                loop {
                    match chars.next() {
                        Some((_, '\\')) => {
                            chars.next();
                        }
                        Some((end, '"')) => {
                            let after = tail[end + 1..].trim_start();
                            if depth == 1 && after.starts_with(':') {
                                out.push(tail[key_start..end].to_string());
                            }
                            break;
                        }
                        Some(_) => continue,
                        None => break,
                    };
                }
            }
            _ => {}
        }
    }
    out
}

fn strip_first(text: &str, pattern: &str) -> String {
    let Some(found) = regex(pattern).and_then(|re| re.find(text).map(|m| (m.start(), m.end()))) else {
        return text.to_string();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..found.0]);
    out.push_str(&text[found.1..]);
    out
}

fn needs_quote(value: &str) -> bool {
    value
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, '&' | '(' | ')' | '%' | '^' | '<' | '>' | '|'))
}

fn quote(path: &str) -> String {
    if path.is_empty() || path.starts_with('"') || !needs_quote(path) {
        return path.to_string();
    }
    format!("\"{path}\"")
}

fn line(parts: &[&str]) -> String {
    parts
        .iter()
        .filter(|part| !part.is_empty())
        .copied()
        .collect::<Vec<&str>>()
        .join(" ")
}

fn slashes(path: &str) -> String {
    path.replace('\\', "/")
}

fn rel_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

fn dir_name(dir: &Path) -> String {
    dir.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.display().to_string())
}

fn short_name(fqcn: &str) -> &str {
    fqcn.rsplit('.').next().unwrap_or(fqcn)
}

fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_alphabetic() || first == '_' || first == '$' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
}

/// 仓库文件里读来的名字能不能原样拼进一行 shell 命令。
fn safe_component(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let allowed = s
        .chars()
        .all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.' | '/' | '@' | ':'));
    allowed
        && !s.starts_with('-')
        && s != "."
        && s != ".."
        && !s.split('/').any(|seg| seg == "..")
}

fn mentions_word(text: &str, name: &str) -> bool {
    let word_char = |ch: char| ch.is_alphanumeric() || ch == '_';
    let mut from = 0;
    while let Some(offset) = text[from..].find(name) {
        let start = from + offset;
        let end = start + name.len();
        let before_free = text[..start].chars().next_back().is_none_or(|ch| !word_char(ch));
        let after_free = text[end..].chars().next().is_none_or(|ch| !word_char(ch));
        if before_free && after_free {
            return true;
        }
        from = end;
    }
    false
}

fn read_text(path: &Path) -> Option<String> {
    winc_backend::fs::read_to_string(path).ok()
}

fn file_size_ok(path: &Path) -> bool {
    winc_backend::fs::metadata(path)
        .map(|meta| meta.len <= MAX_FILE_BYTES)
        .unwrap_or(false)
}

fn has_file(dir: &Path, name: &str) -> bool {
    winc_backend::fs::metadata(dir.join(name))
        .map(|meta| meta.is_file())
        .unwrap_or(false)
}


fn is_file(path: &Path) -> bool {
    winc_backend::fs::metadata(path)
        .map(|meta| meta.is_file())
        .unwrap_or(false)
}

fn is_dir(path: &Path) -> bool {
    winc_backend::fs::metadata(path)
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

fn skipped_name(name: &std::ffi::OsStr) -> bool {
    SKIP_DIRS
        .iter()
        .any(|skip| name.eq_ignore_ascii_case(std::ffi::OsStr::new(skip)))
}

fn sorted_entries(dir: &Path) -> Vec<(std::ffi::OsString, FsKind)> {
    let mut entries: Vec<(std::ffi::OsString, FsKind)> = winc_backend::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| (entry.name, entry.kind))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
}

fn first_file<'a>(dir: &Path, names: &'a [&'a str]) -> Option<&'a str> {
    names.iter().copied().find(|name| has_file(dir, name))
}

fn typed_files(dir: &Path, extensions: &[&str]) -> Vec<String> {
    sorted_entries(dir)
        .into_iter()
        .filter(|(_, kind)| *kind == FsKind::File)
        .filter_map(|(name, _)| {
            let name = name.to_string_lossy().into_owned();
            let extension = Path::new(&name).extension()?.to_str()?;
            extensions.contains(&extension).then_some(name)
        })
        .collect()
}

/// 返回根和它下面的所有目录（深度受限、按目录名剪枝）。
fn sub_dirs(root: &Path) -> Vec<PathBuf> {
    fn visit(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > MAX_DEPTH + 1 {
            return;
        }
        for (name, kind) in sorted_entries(dir) {
            if kind == FsKind::Dir && !skipped_name(&name) {
                let path = dir.join(&name);
                out.push(path.clone());
                visit(&path, depth + 1, out);
            }
        }
    }
    let mut out = vec![root.to_path_buf()];
    visit(root, 1, &mut out);
    out
}

/// 深度受限地收集文件，超过 `limit` 时停止并返回是否截断。
fn collect_files(
    root: &Path,
    max_depth: usize,
    limit: usize,
    accept: impl Fn(&Path) -> bool + Copy,
) -> (Vec<PathBuf>, bool) {
    fn visit(
        dir: &Path,
        depth: usize,
        max_depth: usize,
        limit: usize,
        accept: impl Fn(&Path) -> bool + Copy,
        out: &mut Vec<PathBuf>,
    ) -> bool {
        if depth > max_depth {
            return false;
        }
        for (name, kind) in sorted_entries(dir) {
            match kind {
                FsKind::Dir if !skipped_name(&name) => {
                    if visit(&dir.join(&name), depth + 1, max_depth, limit, accept, out) {
                        return true;
                    }
                }
                FsKind::File => {
                    let path = dir.join(&name);
                    if accept(&path) {
                        if out.len() >= limit {
                            return true;
                        }
                        out.push(path);
                    }
                }
                _ => {}
            }
        }
        false
    }
    let mut out = Vec::new();
    let truncated = visit(root, 0, max_depth, limit, accept, &mut out);
    (out, truncated)
}

/// 在 `dir` 到 `root` 之间往上找文件名 `names`，返回所在目录和命中的文件名。
fn nearest_ancestor_with(dir: &Path, root: &Path, names: &[&str]) -> Option<(PathBuf, String)> {
    let mut at = Some(dir);
    while let Some(current) = at {
        if let Some(name) = names.iter().find(|name| has_file(current, name)) {
            return Some((current.to_path_buf(), (*name).to_string()));
        }
        if current == root {
            break;
        }
        at = current.parent();
    }
    None
}

/// 包管理器：从脚本所在目录往上找到根。
fn npm_client(dir: &Path, root: &Path) -> &'static str {
    for (lock, client) in [
        ("bun.lockb", "bun"),
        ("bun.lock", "bun"),
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "yarn"),
        ("package-lock.json", "npm"),
    ] {
        if nearest_ancestor_with(dir, root, &[lock]).is_some() {
            return client;
        }
    }
    "npm"
}

fn has_main_method(text: &str) -> bool {
    static JAVA_MAIN: &str = r"\bvoid\s+main\s*\(";
    static KOTLIN_MAIN: &str = r"\bfun\s+main\s*[(<]";
    static JAVA: OnceLock<Regex> = OnceLock::new();
    static KOTLIN: OnceLock<Regex> = OnceLock::new();
    let java = JAVA.get_or_init(|| Regex::new(JAVA_MAIN).expect("Java main 正则"));
    let kotlin = KOTLIN.get_or_init(|| Regex::new(KOTLIN_MAIN).expect("Kotlin main 正则"));
    java.is_match(text) || kotlin.is_match(text)
}

fn is_go_main_package(text: &str) -> bool {
    static PACKAGE: OnceLock<Regex> = OnceLock::new();
    static MAIN: OnceLock<Regex> = OnceLock::new();
    let package = PACKAGE.get_or_init(|| Regex::new(r"(?m)^package[ \t]+main\b").expect("Go 包"));
    let main = MAIN.get_or_init(|| Regex::new(r"(?m)^func[ \t]+main[ \t]*\(").expect("Go main"));
    package.is_match(text) && main.is_match(text)
}

fn is_python_entry(text: &str) -> bool {
    text.lines().any(|line| {
        let line = line.trim_start();
        line.starts_with("if __name__") && line.contains("__main__")
    })
}

fn toml_tables(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("[[") {
            if let Some(name) = rest.strip_suffix("]]") {
                out.push((name.trim().to_string(), Vec::new()));
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix('[') {
            if let Some(name) = rest.strip_suffix(']') {
                out.push((name.trim().to_string(), Vec::new()));
                continue;
            }
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || out.is_empty() {
            continue;
        }
        let value = value.trim().trim_matches(|ch| ch == '"' || ch == '\'').to_string();
        if let Some((_, entries)) = out.last_mut() {
            entries.push((key.to_string(), value));
        }
    }
    out
}

fn toml_value(tables: &[(String, Vec<(String, String)>)], table: &str, key: &str) -> Option<String> {
    tables
        .iter()
        .find(|(name, _)| name == table)
        .and_then(|(_, entries)| entries.iter().find(|(k, _)| k == key))
        .map(|(_, value)| value.clone())
}

fn toml_values(tables: &[(String, Vec<(String, String)>)], table: &str, key: &str) -> Vec<String> {
    tables
        .iter()
        .filter(|(name, _)| name == table)
        .filter_map(|(_, entries)| {
            entries
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, value)| value.clone())
        })
        .collect()
}

fn mentions_plugin(text: &str, name: &str) -> bool {
    if text.contains(&format!("org.gradle.{name}"))
        || text.contains(&format!("\"{name}\""))
        || text.contains(&format!("'{name}'"))
    {
        return true;
    }
    regex(r"(?s)plugins\s*\{([^}]*)\}")
        .and_then(|regex| regex.captures(text).map(|cap| cap[1].to_string()))
        .is_some_and(|block| mentions_word(&block, name))
}

/// Python 解释器名的选择（沿用原实现：Windows 用 python，其它用 python3；uv/poetry 锁文件优先）。
fn python_program(root: &Path, windows: bool) -> String {
    let exists = |name: &str| is_file(&root.join(name));
    if exists("uv.lock") {
        return "uv run python".to_string();
    }
    if exists("poetry.lock") {
        return "poetry run python".to_string();
    }
    if windows { "python" } else { "python3" }.to_string()
}

/// 名字能否不加引号拼进命令行：只含字母、数字和常见的分隔符，且不以 `-` 开头。
pub(super) fn safe_name(name: &str) -> bool {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "_-:.+/@".contains(c);
    !name.is_empty() && !name.starts_with('-') && name.chars().all(allowed)
}

/// 返回 `[package]` 一节里的 `name`。
pub(super) fn package_name(text: &str) -> Option<String> {
    let section = text.split_once("[package]")?.1;
    let line = section.lines().find(|line| {
        let name = line.trim_start().strip_prefix("name");
        name.is_some_and(|name| name.trim_start().starts_with('='))
    })?;
    line.split('"').nth(1).map(str::to_owned)
}

/// 返回项目 `root` 管理 Python 环境的工具运行解释器的命令。
pub fn python_tool(root: &Path) -> Option<&'static str> {
    let exists = |name: &str| winc_backend::fs::exists(root.join(name));
    if exists("uv.lock") {
        Some("uv run python")
    } else if exists("poetry.lock") {
        Some("poetry run python")
    } else {
        None
    }
}

/// 返回 `root` 的常用命令（名称、命令行），由运行配置识别结果派生。
pub(super) fn detect_commands(root: &Path) -> Vec<(String, String)> {
    detect_all(root)
        .into_iter()
        .map(|found| (found.config.name, found.config.command))
        .collect()
}

/// 返回从项目文件识别出的完整运行配置。
pub(super) fn detect_configs(root: &Path) -> Vec<RunConfig> {
    detect_all(root)
        .into_iter()
        .map(|found| found.config)
        .collect()
}

fn fnv1a(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn groovy_text(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

struct MainClass {
    name: String,
    spring: bool,
}

struct Detector {
    root: PathBuf,
    windows: bool,
    configs: Vec<Found>,
    owned: Vec<PathBuf>,
    wails: Vec<PathBuf>,
}

impl Detector {
    fn new(root: &Path) -> Self {
        let host = winc_backend::locate(root).and_then(|at| winc_backend::remote::host(&at.target));
        let windows = host.map_or(cfg!(windows), winc_backend::remote::Host::is_windows);
        Self {
            root: root.to_path_buf(),
            windows,
            configs: Vec::new(),
            owned: Vec::new(),
            wails: Vec::new(),
        }
    }

    fn workdir(&self, dir: &Path) -> String {
        rel_path(&self.root, dir)
    }

    fn push(
        &mut self,
        kind: Kind,
        name: String,
        command: String,
        cwd: &Path,
    ) {
        let working_dir = self.workdir(cwd);
        let cwd_value = (working_dir != "." && !working_dir.is_empty()).then_some(working_dir);
        self.configs.push(Found {
            config: RunConfig {
                name,
                command,
                args: Vec::new(),
                cwd: cwd_value,
                env: Vec::new(),
            },
            kind,
            working_dir: self.workdir(cwd),
        });
    }

    /// 「一个工程就一条起跑命令」那几族共用这一口。
    fn push_simple(&mut self, kind: Kind, dir: &Path, goal: &str, command: String) {
        self.owned.push(dir.to_path_buf());
        self.push(
            kind,
            format!("{} [{goal}]", dir_name(dir)),
            command,
            dir,
        );
    }

    /// 工程自带的 Maven 包装脚本；没有时返回 None。返回（包装脚本所在目录，调用写法，模块相对该目录的命令行参数前缀）。
    fn maven_tool(&self, dir: &Path) -> (PathBuf, String, String) {
        let names: &[&str] = if self.windows {
            &["mvnw.cmd", "mvnw"]
        } else {
            &["mvnw"]
        };
        if let Some((at, name)) = nearest_ancestor_with(dir, &self.root, names) {
            let invoke = format!("./{name}");
            let location = if at == dir {
                String::new()
            } else {
                let rel = slashes(&rel_path(&at, &dir.join("pom.xml")));
                format!("-f {}", quote(&rel))
            };
            return (at, invoke, location);
        }
        (dir.to_path_buf(), "mvn".to_string(), String::new())
    }

    fn gradle_tool(&self, dir: &Path) -> (PathBuf, String, String) {
        let names: &[&str] = if self.windows {
            &["gradlew.bat", "gradlew"]
        } else {
            &["gradlew"]
        };
        if let Some((at, name)) = nearest_ancestor_with(dir, &self.root, names) {
            let invoke = format!("./{name}");
            let location = if at == dir {
                String::new()
            } else {
                let rel = slashes(&rel_path(&at, dir));
                format!("-p {}", quote(&rel))
            };
            return (at, invoke, location);
        }
        (dir.to_path_buf(), "gradle".to_string(), String::new())
    }

    fn source_where<F>(&self, dir: &Path, extension: &str, accept: F) -> Option<String>
    where
        F: Fn(&str) -> bool + Copy,
    {
        let (files, _) = collect_files(dir, 12, MAX_SOURCE_FILES, |path| {
            path.extension().and_then(|ext| ext.to_str()) == Some(extension)
        });
        for path in files {
            if !file_size_ok(&path) {
                continue;
            }
            let Some(text) = read_text(&path) else {
                continue;
            };
            if accept(&text) {
                return Some(slashes(&rel_path(dir, &path)));
            }
        }
        None
    }

    /// 扫一个目录里的 `package.json`。
    fn npm(&mut self, dir: &Path) {
        if self.wails.iter().any(|at| dir.starts_with(at)) {
            return;
        }
        if !has_file(dir, "package.json") {
            return;
        }
        self.owned.push(dir.to_path_buf());
        let path = dir.join("package.json");
        let Some(text) = read_text(&path) else {
            return;
        };
        let Some((value, _)) = Json::parse_jsonc(&text) else {
            return;
        };
        let Some(scripts) = value
            .as_object()
            .and_then(|object| object.get("scripts"))
            .and_then(Json::as_object)
        else {
            return;
        };
        // 脚本键按它在 `package.json` 里书写的次序排：`Json` 的对象底下是 `BTreeMap`，直接迭代
        // `scripts` 出来的是字典序，和文件里写的对不上。
        let mut keys: Vec<String> = Vec::new();
        for name in object_keys_in_order(&text, "scripts") {
            // 成员资格以解析出来的 `scripts` 为准；重复的键（JSON 允许）只留头一次。
            if scripts.contains_key(&name) && !keys.contains(&name) {
                keys.push(name);
            }
        }
        // 文本扫描理论上不会漏键，真漏了也不能把脚本吞掉：补在末尾，次序差一条比少一条强。
        for name in scripts.keys() {
            if !keys.contains(name) {
                keys.push(name.clone());
            }
        }
        let client = npm_client(dir, &self.root);
        for name in keys {
            if !safe_component(&name) {
                continue;
            }
            let command = line(&[client, "run", &name]);
            self.push(Kind::Npm, name, command, dir);
        }
    }

    fn main_classes_in(&self, source: &Path) -> Vec<MainClass> {
        let (files, _) = collect_files(source, 24, MAX_SOURCE_FILES, |path| {
            matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("java" | "kt" | "groovy")
            )
        });
        let mut found = Vec::new();
        for path in files {
            if !file_size_ok(&path) {
                continue;
            }
            let Some(text) = read_text(&path) else {
                continue;
            };
            if !has_main_method(&text) {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            if !is_identifier(&stem) {
                continue;
            }
            let package = capture(&text, r"(?m)^\s*package\s+([A-Za-z_][\w.]*)");
            let name = match package {
                Some(package) => format!("{package}.{stem}"),
                None => stem.clone(),
            };
            found.push(MainClass {
                name,
                spring: text.contains("@SpringBootApplication"),
            });
        }
        found
    }

    fn main_classes(&self, module: &Path) -> Vec<MainClass> {
        let mut found = Vec::new();
        for language in ["java", "kotlin", "groovy"] {
            let source = module.join("src").join("main").join(language);
            if is_dir(&source) {
                found.extend(self.main_classes_in(&source));
            }
        }
        found
    }

    /// 扫一个目录里的 `pom.xml`。
    fn maven(&mut self, dir: &Path) {
        let pom = dir.join("pom.xml");
        if !has_file(dir, "pom.xml") {
            return;
        }
        self.owned.push(dir.to_path_buf());
        let Some(text) = read_text(&pom) else {
            return;
        };
        let aggregator = capture(&text, r"(?s)<packaging>\s*([^<]+?)\s*</packaging>").as_deref()
            == Some("pom")
            || text.contains("<modules>");
        let stripped = strip_first(&text, r"(?s)<parent>.*?</parent>");
        let artifact = capture(&stripped, r"(?s)<artifactId>\s*([^<]+?)\s*</artifactId>")
            .unwrap_or_else(|| dir_name(dir));
        let spring = text.contains("spring-boot-maven-plugin");
        let declared_main = capture(&text, r"(?s)<mainClass>\s*([^<]+?)\s*</mainClass>");
        let (tool_dir, invoke, location) = self.maven_tool(dir);
        let classes = if aggregator { Vec::new() } else { self.main_classes(dir) };
        let (goals, kind) = if !aggregator && spring {
            ("spring-boot:run", Kind::Spring)
        } else {
            ("clean package", Kind::Maven)
        };
        let command = line(&[&invoke, &location, goals]);
        self.push(
            kind,
            format!("{artifact} [{goals}]"),
            command,
            &tool_dir,
        );
        if aggregator {
            return;
        }
        for class in classes {
            if (spring && class.spring) || declared_main.as_deref() == Some(class.name.as_str()) {
                continue;
            }
            let fqcn = class.name;
            let property = format!("-Dexec.mainClass={fqcn}");
            let command = line(&[&invoke, &location, "compile", "exec:java", &property]);
            self.push(
                Kind::Java,
                format!("{}.main()", short_name(&fqcn)),
                command,
                &tool_dir,
            );
        }
    }

    fn write_gradle_helper(&self, module: &Path, task: &str, main_class: &str) -> Option<PathBuf> {
        if winc_backend::is_remote(&self.root) {
            return None;
        }
        let body = format!(
            "def moduleDir = new File(\"{module}\")\n\
             def mainClassToRun = \"{main}\"\n\
             def taskName = \"{task}\"\n\n\
             gradle.afterProject {{ project ->\n\
             \x20 if (project.projectDir.canonicalFile == moduleDir.canonicalFile && project.plugins.hasPlugin('java')) {{\n\
             \x20\x20 project.tasks.create(name: taskName, type: JavaExec) {{ exec ->\n\
             \x20\x20\x20 exec.classpath = project.sourceSets.main.runtimeClasspath\n\
             \x20\x20\x20 exec.mainClass = mainClassToRun\n\
             \x20\x20\x20 exec.standardInput = System.in\n\
             \x20\x20 }}\n\
             \x20 }}\n\
             }}\n",
            module = groovy_text(&module.display().to_string()),
            main = groovy_text(main_class),
            task = groovy_text(task),
        );
        let dir = std::env::temp_dir().join("winc-run");
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(format!("run-{}.gradle", fnv1a(task)));
        std::fs::write(&path, body).ok()?;
        Some(path)
    }

    /// 扫一个目录里的 `build.gradle` / `build.gradle.kts`。
    fn gradle(&mut self, dir: &Path) {
        let Some(name) = first_file(dir, &["build.gradle.kts", "build.gradle"]) else {
            return;
        };
        let script = dir.join(name);
        self.owned.push(dir.to_path_buf());
        let Some(text) = read_text(&script) else {
            return;
        };
        if text.contains("com.android.application") || text.contains("com.android.library") {
            return;
        }
        let module = dir_name(dir);
        let spring = mentions_plugin(&text, "org.springframework.boot");
        let application = mentions_plugin(&text, "application");
        let java_like = spring
            || application
            || mentions_plugin(&text, "java")
            || mentions_plugin(&text, "groovy")
            || text.contains("org.jetbrains.kotlin.jvm")
            || text.contains("kotlin(\"jvm\")")
            || text.contains("kotlin-jvm");
        let (tool_dir, invoke, location) = self.gradle_tool(dir);
        let goal = match (spring, application) {
            (true, _) => Some(("bootRun", Kind::Spring)),
            (false, true) => Some(("run", Kind::Gradle)),
            (false, false) if java_like => Some(("build", Kind::Gradle)),
            (false, false) => None,
        };
        let classes = if java_like { self.main_classes(dir) } else { Vec::new() };
        if let Some((goal, kind)) = goal {
            let command = line(&[&invoke, &location, goal]);
            self.push(kind, format!("{module} [{goal}]"), command, &tool_dir);
        }
        if !java_like {
            return;
        }
        for class in classes {
            if spring && class.spring {
                continue;
            }
            let fqcn = class.name;
            let task = format!("{fqcn}.main()");
            let Some(helper) = self.write_gradle_helper(dir, &task, &fqcn) else {
                continue;
            };
            let helper_text = helper.display().to_string();
            let flag = format!("--init-script {}", quote(&helper_text));
            let command = line(&[&invoke, &location, &flag, &quote(&task)]);
            self.push(
                Kind::Java,
                format!("{}.main()", short_name(&fqcn)),
                command,
                &tool_dir,
            );
        }
    }

    /// 没有构建文件的工程：把带 main 的源文件交给 JDK 的单文件启动器。
    fn bare_java(&mut self) {
        let mut roots = vec![
            self.root.join("src").join("main").join("java"),
            self.root.clone(),
        ];
        roots.retain(|root| is_dir(root));
        for source in roots {
            if self.main_classes_in(&source).is_empty() {
                continue;
            }
            let (files, _) = collect_files(&source, 24, MAX_SOURCE_FILES, |path| {
                path.extension().and_then(|ext| ext.to_str()) == Some("java")
            });
            for path in files {
                if !file_size_ok(&path) {
                    continue;
                }
                let Some(text) = read_text(&path) else {
                    continue;
                };
                if !has_main_method(&text) {
                    continue;
                }
                let stem = path
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if !is_identifier(&stem) {
                    continue;
                }
                let file = slashes(&rel_path(&self.root, &path));
                let root = self.root.clone();
                self.push(
                    Kind::Java,
                    format!("{stem}.main()"),
                    line(&["java", &quote(&file)]),
                    &root,
                );
            }
            break;
        }
    }

    fn go_main_packages(&self, module: &Path) -> Vec<String> {
        let (files, _) = collect_files(module, 24, MAX_SOURCE_FILES, |path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            name.ends_with(".go") && !name.ends_with("_test.go")
        });
        let mut found: BTreeMap<String, ()> = BTreeMap::new();
        for path in files {
            if !file_size_ok(&path) {
                continue;
            }
            let Some(parent) = path.parent() else {
                continue;
            };
            let mut nested = false;
            let mut at = Some(parent);
            while let Some(current) = at {
                if current == module {
                    break;
                }
                if has_file(current, "go.mod") {
                    nested = true;
                    break;
                }
                at = current.parent();
            }
            if nested {
                continue;
            }
            let Some(text) = read_text(&path) else {
                continue;
            };
            if !is_go_main_package(&text) {
                continue;
            }
            let rel = slashes(&rel_path(module, parent));
            let dir = if rel.is_empty() { ".".to_string() } else { rel };
            found.entry(dir).or_default();
        }
        found.into_keys().collect()
    }

    /// 扫一个目录里的 `go.mod`。
    fn golang(&mut self, dir: &Path) {
        if !has_file(dir, "go.mod") {
            return;
        }
        self.owned.push(dir.to_path_buf());
        let Some(text) = read_text(&dir.join("go.mod")) else {
            return;
        };
        let module = capture(&text, r"(?m)^module[ \t]+(\S+)").unwrap_or_else(|| dir_name(dir));
        let base = module
            .rsplit('/')
            .next()
            .unwrap_or(module.as_str())
            .to_string();
        if has_file(dir, "wails.json") {
            self.wails.push(dir.to_path_buf());
            self.push(
                Kind::Wails,
                format!("{base} [wails dev]"),
                "wails dev".to_string(),
                dir,
            );
            return;
        }
        for pkg in self.go_main_packages(dir) {
            let (name, target) = if pkg == "." {
                (base.clone(), ".".to_string())
            } else {
                if !safe_component(&pkg) {
                    continue;
                }
                (pkg.clone(), format!("./{pkg}"))
            };
            self.push(
                Kind::Go,
                format!("{name} [go run]"),
                format!("go run {target}"),
                dir,
            );
        }
    }

    /// 扫一个目录里的 `Cargo.toml`。
    fn rust(&mut self, dir: &Path) {
        if !has_file(dir, "Cargo.toml") {
            return;
        }
        self.owned.push(dir.to_path_buf());
        let Some(text) = read_text(&dir.join("Cargo.toml")) else {
            return;
        };
        let tables = toml_tables(&text);
        let Some(package) = toml_value(&tables, "package", "name") else {
            return;
        };
        if !safe_component(&package) {
            return;
        }
        let mut bins = toml_values(&tables, "bin", "name");
        if bins.is_empty() {
            if is_file(&dir.join("src").join("main.rs")) {
                bins.push(package.clone());
            }
            if let Ok(entries) = winc_backend::fs::read_dir(dir.join("src").join("bin")) {
                for entry in entries.flatten() {
                    let name = entry.name.to_string_lossy().into_owned();
                    if name.ends_with(".rs") {
                        if let Some(stem) = name.strip_suffix(".rs") {
                            bins.push(stem.to_string());
                        }
                    }
                }
            }
        }
        if bins.is_empty() {
            return;
        }
        let multiple = bins.len() > 1;
        for bin in bins {
            if !safe_component(&bin) {
                continue;
            }
            let flag = if multiple && bin != package {
                format!(" --bin {bin}")
            } else {
                String::new()
            };
            self.push(
                Kind::Rust,
                format!("{bin} [cargo run]"),
                format!("cargo run -p {package}{flag}"),
                dir,
            );
        }
    }

    fn python_package_entry(&self, dir: &Path) -> Option<String> {
        let (files, _) = collect_files(dir, 8, MAX_SOURCE_FILES, |path| {
            path.file_name().and_then(|n| n.to_str()) == Some("__main__.py")
        });
        let found = files.into_iter().next()?;
        let package = found.parent()?.file_name()?.to_string_lossy().into_owned();
        Some(package)
    }

    /// 扫一个目录里的 Python 工程标志。
    fn python(&mut self, dir: &Path) {
        let mut manifests: Vec<PathBuf> = Vec::new();
        for name in [
            "pyproject.toml",
            "setup.py",
            "setup.cfg",
            "Pipfile",
            "requirements.txt",
        ] {
            if has_file(dir, name) {
                manifests.push(dir.join(name));
            }
        }
        if manifests.is_empty() {
            return;
        }
        self.owned.push(dir.to_path_buf());
        let mut deps = String::new();
        for path in &manifests {
            if let Some(text) = read_text(path) {
                deps.push_str(&text.to_lowercase());
            }
        }
        let program = python_program(&self.root, self.windows);
        let base = dir_name(dir);
        let entry: Option<(String, String)> = if has_file(dir, "manage.py") {
            Some((
                "runserver".to_string(),
                format!("{program} manage.py runserver"),
            ))
        } else if deps.contains("fastapi") {
            self.source_where(dir, "py", |text| text.to_lowercase().contains("fastapi("))
                .map(|file| ("fastapi dev".to_string(), format!("fastapi dev {file}")))
        } else if deps.contains("streamlit") {
            self.source_where(dir, "py", |text| {
                let lower = text.to_lowercase();
                lower.contains("streamlit") || text.contains("st.")
            })
            .map(|file| ("streamlit run".to_string(), format!("streamlit run {file}")))
        } else if deps.contains("flask") {
            match self.source_where(dir, "py", |text| text.to_lowercase().contains("flask(")) {
                Some(file) => Some((
                    "flask run".to_string(),
                    format!("flask --app {file} run"),
                )),
                None => Some(("flask run".to_string(), "flask run".to_string())),
            }
        } else {
            None
        };
        let entry = entry
            .or_else(|| {
                self.python_package_entry(dir)
                    .map(|package| (format!("-m {package}"), format!("{program} -m {package}")))
            })
            .or_else(|| {
                self.source_where(dir, "py", is_python_entry)
                    .map(|file| (file.clone(), format!("{program} {file}")))
            });
        let Some((goal, command)) = entry else {
            return;
        };
        self.push(Kind::Python, format!("{base} [{goal}]"), command, dir);
    }

    /// 什么构建文件都没有的目录：根上有常用入口名的 `.py` 就交给解释器直接跑那个文件。
    fn bare_python(&mut self) {
        let program = python_program(&self.root, self.windows);
        for name in ["main.py", "app.py", "run.py"] {
            let root = self.root.clone();
            if has_file(&root, name) {
                self.push(
                    Kind::Python,
                    name.to_string(),
                    format!("{program} {name}"),
                    &root,
                );
                return;
            }
        }
    }

    /// 扫一个目录里的 `.csproj` / `.fsproj`。
    fn dotnet(&mut self, dir: &Path) {
        let mut projects: Vec<PathBuf> = typed_files(dir, &["csproj", "fsproj"])
            .into_iter()
            .map(|name| dir.join(name))
            .collect();
        if projects.is_empty() {
            return;
        }
        projects.sort();
        self.owned.push(dir.to_path_buf());
        for path in projects {
            let Some(text) = read_text(&path) else {
                continue;
            };
            let executable = text.contains("Microsoft.NET.Sdk.Web")
                || text.contains("BlazorWebAssembly")
                || capture(&text, r"(?is)<OutputType>\s*([^<]+?)\s*</OutputType>")
                    .is_some_and(|kind| matches!(kind.to_lowercase().as_str(), "exe" | "winexe"));
            if !executable {
                continue;
            }
            let stem = path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default();
            let rel = slashes(&rel_path(&self.root, &path));
            let root = self.root.clone();
            self.push(
                Kind::DotNet,
                format!("{stem} [dotnet run]"),
                format!("dotnet run --project {rel}"),
                &root,
            );
        }
    }

    /// `composer.json`：Laravel、composer 脚本、内置服务器。
    fn php(&mut self, dir: &Path) {
        if !has_file(dir, "composer.json") {
            return;
        }
        if has_file(dir, "artisan") {
            self.push_simple(Kind::Php, dir, "artisan serve", "php artisan serve".into());
            return;
        }
        let Some(text) = read_text(&dir.join("composer.json")) else {
            return;
        };
        let parsed = Json::parse_jsonc(&text).map(|(value, _)| value);
        let keys = parsed
            .and_then(|value| value.as_object().and_then(|o| o.get("scripts").cloned()))
            .and_then(|scripts| scripts.as_object().map(|scripts| {
                scripts.keys().cloned().collect::<Vec<String>>()
            }));
        if let Some(keys) = keys {
            for name in ["serve", "start", "dev", "watch", "run"] {
                if keys.iter().any(|key| key == name) {
                    self.push_simple(Kind::Php, dir, name, format!("composer {name}"));
                    return;
                }
            }
        }
        if is_file(&dir.join("public").join("index.php")) {
            self.push_simple(
                Kind::Php,
                dir,
                "serve",
                "php -S localhost:8000 -t public".into(),
            );
        }
    }

    /// `Gemfile`：Rails / rackup / Sinatra。
    fn ruby(&mut self, dir: &Path) {
        if !has_file(dir, "Gemfile") {
            return;
        }
        let Some(text) = read_text(&dir.join("Gemfile")) else {
            return;
        };
        if is_file(&dir.join("bin").join("rails")) {
            self.push_simple(Kind::Ruby, dir, "rails server", "bin/rails server".into());
            return;
        }
        let rails = text.contains("\"rails\"") || text.contains("'rails'");
        if rails {
            self.push_simple(
                Kind::Ruby,
                dir,
                "rails server",
                "bundle exec rails server".into(),
            );
        } else if has_file(dir, "config.ru") {
            self.push_simple(Kind::Ruby, dir, "rackup", "bundle exec rackup".into());
        } else if let Some(file) = self.source_where(dir, "rb", |text| text.contains("Sinatra")) {
            self.push_simple(
                Kind::Ruby,
                dir,
                "ruby",
                format!("bundle exec ruby {file}"),
            );
        }
    }

    /// `pubspec.yaml`：Flutter 或 Dart。
    fn dart(&mut self, dir: &Path) {
        if !has_file(dir, "pubspec.yaml") {
            return;
        }
        let Some(text) = read_text(&dir.join("pubspec.yaml")) else {
            return;
        };
        if text.contains("flutter:") || text.contains("sdk: flutter") {
            self.push_simple(Kind::Dart, dir, "flutter run", "flutter run".into());
        } else {
            self.push_simple(Kind::Dart, dir, "dart run", "dart run".into());
        }
    }

    /// `build.sbt`。
    fn scala(&mut self, dir: &Path) {
        if has_file(dir, "build.sbt") {
            self.push_simple(Kind::Scala, dir, "sbt run", "sbt run".into());
        }
    }

    /// `mix.exs`：Phoenix 或普通 OTP 应用。
    fn elixir(&mut self, dir: &Path) {
        if !has_file(dir, "mix.exs") {
            return;
        }
        let Some(text) = read_text(&dir.join("mix.exs")) else {
            return;
        };
        if text.contains("phoenix") {
            self.push_simple(Kind::Elixir, dir, "phx.server", "mix phx.server".into());
        } else {
            self.push_simple(Kind::Elixir, dir, "run", "mix run --no-halt".into());
        }
    }

    /// C / C++：CMake 先配再编；只有 Makefile 的目录才喊 make。
    fn native(&mut self, dir: &Path) {
        if has_file(dir, "CMakeLists.txt") {
            self.push_simple(
                Kind::Cpp,
                dir,
                "cmake build",
                "cmake -S . -B build && cmake --build build".into(),
            );
            return;
        }
        let Some(name) = first_file(dir, &["Makefile", "makefile"]) else {
            return;
        };
        if self.owned.iter().any(|at| at == dir) {
            return;
        }
        let Some(text) = read_text(&dir.join(name)) else {
            return;
        };
        let has_run = regex(r"(?m)^[\w./-]*\brun\s*:")
            .map(|regex| regex.is_match(&text))
            .unwrap_or(false);
        let command = if has_run { "make run" } else { "make" };
        self.push_simple(Kind::Cpp, dir, command, command.to_string());
    }

    /// `build.zig`。
    fn zig(&mut self, dir: &Path) {
        if !has_file(dir, "build.zig") {
            return;
        }
        let Some(text) = read_text(&dir.join("build.zig")) else {
            return;
        };
        let goal = if text.contains("b.step(\"run\"") {
            "run"
        } else {
            "build"
        };
        self.push_simple(Kind::Zig, dir, goal, format!("zig build {goal}"));
    }

    /// `deno.json` / `deno.jsonc` 的 `tasks`。
    fn deno(&mut self, dir: &Path) {
        let Some(name) = first_file(dir, &["deno.json", "deno.jsonc"]) else {
            return;
        };
        self.owned.push(dir.to_path_buf());
        let Some(text) = read_text(&dir.join(name)) else {
            return;
        };
        let Some((value, _)) = Json::parse_jsonc(&text) else {
            return;
        };
        let keys = value
            .as_object()
            .and_then(|object| object.get("tasks"))
            .and_then(Json::as_object)
            .map_or_else(Vec::new, |tasks| tasks.keys().cloned().collect());
        for name in keys {
            if !safe_component(&name) {
                continue;
            }
            self.push(
                Kind::Deno,
                name.clone(),
                format!("deno task {name}"),
                dir,
            );
        }
    }

    /// Clojure：Leiningen 或 deps.edn。
    fn clojure(&mut self, dir: &Path) {
        if has_file(dir, "project.clj") {
            self.push_simple(Kind::Clojure, dir, "lein run", "lein run".into());
            return;
        }
        if !has_file(dir, "deps.edn") {
            return;
        }
        let Some(text) = read_text(&dir.join("deps.edn")) else {
            return;
        };
        let command = if text.contains(":dev") {
            "clojure -M:dev"
        } else {
            "clojure -M"
        };
        self.push_simple(Kind::Clojure, dir, command, command.into());
    }

    /// Haskell：Stack 或 cabal。
    fn haskell(&mut self, dir: &Path) {
        let stack = has_file(dir, "stack.yaml") || has_file(dir, "package.yaml");
        let cabal = !typed_files(dir, &["cabal"]).is_empty();
        if stack {
            self.push_simple(Kind::Haskell, dir, "stack run", "stack run".into());
        } else if cabal {
            self.push_simple(Kind::Haskell, dir, "cabal run", "cabal run".into());
        }
    }

    /// Julia：`Project.toml` 那层找 `src/main.jl` 或 `main.jl`。
    fn julia(&mut self, dir: &Path) {
        if !has_file(dir, "Project.toml") {
            return;
        }
        for name in ["src/main.jl", "main.jl"] {
            if has_file(dir, name) {
                self.push_simple(
                    Kind::Julia,
                    dir,
                    name,
                    format!("julia --project=. {name}"),
                );
                return;
            }
        }
    }

    /// Lua：LÖVE 或根上的 `main.lua`。
    fn lua(&mut self, dir: &Path) {
        if has_file(dir, "conf.lua") {
            self.push_simple(Kind::Lua, dir, "love", "love .".into());
            return;
        }
        if dir == self.root
            && has_file(&self.root, "main.lua")
            && !self.owned.iter().any(|at| at == dir)
        {
            self.push_simple(Kind::Lua, dir, "main.lua", "lua main.lua".into());
        }
    }

    /// `Package.swift`。
    fn swift(&mut self, dir: &Path) {
        if !has_file(dir, "Package.swift") {
            return;
        }
        let Some(text) = read_text(&dir.join("Package.swift")) else {
            return;
        };
        let targets: Vec<String> = regex(r#"executableTarget\(\s*name:\s*"([^"]+)""#)
            .map(|regex| {
                regex
                    .captures_iter(&text)
                    .filter_map(|cap| cap.get(1))
                    .map(|found| found.as_str().to_string())
                    .collect()
            })
            .unwrap_or_default();
        if targets.is_empty() {
            self.push_simple(Kind::Swift, dir, "swift run", "swift run".into());
            return;
        }
        self.owned.push(dir.to_path_buf());
        let count = targets.len();
        for target in targets {
            if !safe_component(&target) {
                continue;
            }
            let command = if count == 1 {
                "swift run".to_string()
            } else {
                format!("swift run {target}")
            };
            self.push(
                Kind::Swift,
                format!("{target} [swift run]"),
                command,
                dir,
            );
        }
    }

    /// 整棵树没有构建文件、根上却有常用名字的脚本。
    fn bare_shell(&mut self) {
        let program = if self.windows { "bash" } else { "sh" };
        for name in ["run.sh", "start.sh", "dev.sh"] {
            let root = self.root.clone();
            if !has_file(&root, name) {
                continue;
            }
            self.push(
                Kind::Shell,
                name.to_string(),
                format!("{program} {name}"),
                &root,
            );
            return;
        }
    }
}

fn detect_all(root: &Path) -> Vec<Found> {
    let mut detector = Detector::new(root);
    for dir in sub_dirs(root) {
        detector.golang(&dir);
        detector.rust(&dir);
        detector.python(&dir);
        detector.dotnet(&dir);
        detector.php(&dir);
        detector.ruby(&dir);
        detector.dart(&dir);
        detector.scala(&dir);
        detector.elixir(&dir);
        detector.zig(&dir);
        detector.deno(&dir);
        detector.clojure(&dir);
        detector.haskell(&dir);
        detector.julia(&dir);
        detector.swift(&dir);
        detector.npm(&dir);
        detector.maven(&dir);
        detector.gradle(&dir);
        detector.native(&dir);
        detector.lua(&dir);
    }
    if detector.owned.is_empty() {
        detector.bare_java();
        detector.bare_python();
        detector.bare_shell();
    }
    detector.configs.sort_by(|a, b| {
        kind_rank(a.kind)
            .cmp(&kind_rank(b.kind))
            .then_with(|| a.working_dir.to_lowercase().cmp(&b.working_dir.to_lowercase()))
    });
    detector.configs
}

#[cfg(test)]
mod tests;