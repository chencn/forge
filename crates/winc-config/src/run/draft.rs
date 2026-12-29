//! 为 C、C++ 和 Rust 源文件生成调试配置，并写入项目的 `.winc/run.json`。
//!
//! Rust 项目按 `Cargo.toml` 构建。C 和 C++ 项目有构建文件时不推测构建命令，需要用户填写的字段使用
//! 占位文字。

use std::io;
use std::path::{Component, Path};

use winc_i18n::t;

use super::detect::{package_name, safe_name};
use super::{DEBUG, create, parse_run_configs, run_configs_path, template};
use crate::json::Json;
use crate::plugin::authoring::tree;

/// 表示项目有自己的构建方式的文件。
const BUILD_FILES: &[&str] = &[
    "CMakeLists.txt",
    "compile_commands.json",
    "Makefile",
    "makefile",
    "GNUmakefile",
];

/// 生成的调试配置，尚未写入文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugDraft {
    /// 名字，写入时与已有的配置重名则加上序号。
    pub name: String,
    /// 构建命令，为 `None` 时使用占位文字。
    pub build: Option<String>,
    /// 构建出的程序，相对于项目目录，为 `None` 时使用占位文字。
    pub program: Option<String>,
}

impl DebugDraft {
    /// 返回使用适配器 `adapter` 的配置的 JSON 原文，每行前加 `indent`。
    pub fn text(&self, adapter: &str, indent: &str) -> String {
        let quoted = |text: &str| Json::String(text.to_owned()).compact();
        let build = self.build.as_deref();
        let program = self.program.as_deref();
        let lines = [
            "{".to_owned(),
            format!("  \"name\": {},", quoted(&self.name)),
            format!("  \"type\": {},", quoted(adapter)),
            format!(
                "  \"build\": {},",
                quoted(build.unwrap_or(t!("config-debug-draft-build")))
            ),
            format!(
                "  \"program\": {},",
                quoted(program.unwrap_or(t!("config-debug-draft-program")))
            ),
            "  \"args\": [],".to_owned(),
            "  \"cwd\": \".\"".to_owned(),
            "}".to_owned(),
        ];
        lines.map(|line| format!("{indent}{line}")).join("\n")
    }
}

/// 返回编译单个源文件 `path` 时依次尝试的编译器，不能为它生成配置时为 `None`。
fn compilers(path: &Path) -> Option<&'static [&'static str]> {
    match path.extension()?.to_str()? {
        "c" => Some(&["clang", "gcc", "cc"]),
        "C" | "cc" | "cpp" | "cxx" | "c++" => Some(&["clang++", "g++", "c++"]),
        "rs" => Some(&["rustc"]),
        _ => None,
    }
}

/// 能否为源文件 `path` 生成调试配置。
pub fn drafts_debug(path: &Path) -> bool {
    compilers(path).is_some()
}

/// 返回 `path` 相对于 `root` 的写法，各段以 `/` 分隔。不在 `root` 中时返回 `None`。
fn relative(root: &Path, path: &Path) -> Option<String> {
    let parts = (path.strip_prefix(root).ok()?.components()).map(|part| match part {
        Component::Normal(part) => part.to_str(),
        _ => None,
    });
    Some(parts.collect::<Option<Vec<_>>>()?.join("/"))
}

/// 返回命令行中表示路径 `path` 的写法，各 shell 通用。双引号中仍有特殊含义的字符无法表示，返回
/// `None`。
fn word(path: &str) -> Option<String> {
    let plain = |c: char| c.is_alphanumeric() || "-_./+".contains(c);
    if path.chars().all(plain) {
        return Some(path.to_owned());
    }
    let quotable = |c: char| plain(c) || " ()[]{}&'#~@,=:".contains(c);
    (path.chars().all(quotable)).then(|| format!("\"{path}\""))
}

/// 返回调试源文件 `file` 的配置，无法确定构建方式时不填写构建命令和程序。`finds` 判断能否在项目的
/// 主机上找到程序，`windows` 表示该主机是否是 Windows。`root` 在远端主机上时要等待网络。
///
/// 只读取文件，不执行项目中的程序。
///
/// # Errors
///
/// 没有找到编译器时返回它的名字。`file` 不在 `root` 中或不是能生成配置的源文件时返回空字符串。
pub fn debug_draft(
    root: &Path,
    file: &Path,
    windows: bool,
    finds: impl Fn(&str) -> bool,
) -> Result<DebugDraft, &'static str> {
    let compilers = compilers(file).ok_or("")?;
    let source = relative(root, file).ok_or("")?;
    let stem = source.rsplit_once('.').map_or(&*source, |(stem, _)| stem);
    let name = stem.rsplit('/').next().unwrap_or(stem).to_owned();
    let dirs = || (file.ancestors().skip(1)).take_while(|dir| dir.starts_with(root));
    let exists = |dir: &Path, name: &str| winc_backend::fs::exists(dir.join(name));
    let blank = DebugDraft {
        name: name.clone(),
        build: None,
        program: None,
    };
    if compilers == ["rustc"] {
        if let Some(dir) = dirs().find(|dir| exists(dir, "Cargo.toml")) {
            if !finds("cargo") {
                return Err("cargo");
            }
            return Ok(cargo_draft(root, dir, file, windows).unwrap_or(blank));
        }
    } else if [Some(root), file.parent()]
        .into_iter()
        .flatten()
        .any(|dir| BUILD_FILES.iter().any(|name| exists(dir, name)))
    {
        return Ok(blank);
    }
    let compiler = compilers.iter().find(|name| finds(name));
    let compiler = compiler.ok_or(compilers[0])?;
    let program = format!("{stem}.{}", if windows { "exe" } else { "out" });
    // 以 `-` 开头的路径会被编译器当作选项。
    let argument = |path: &str| match path.starts_with('-') {
        true => word(&format!("./{path}")),
        false => word(path),
    };
    let Some((source, output)) = argument(&source).zip(argument(&program)) else {
        return Ok(blank);
    };
    Ok(DebugDraft {
        name,
        build: Some(format!("{compiler} -g {source} -o {output}")),
        program: Some(program),
    })
}

/// 返回 `Cargo.toml` 原文 `text` 中各个 `[[bin]]` 的名字和路径。
fn cargo_bins(text: &str) -> Vec<(String, Option<String>)> {
    let sections = text.split("[[bin]]").skip(1).filter_map(|section| {
        let lines = || (section.lines()).take_while(|line| !line.trim_start().starts_with('['));
        let value = |key: &str| {
            lines().find_map(|line| {
                let rest = line.trim_start().strip_prefix(key)?.trim_start();
                rest.strip_prefix('=')?.split('"').nth(1).map(str::to_owned)
            })
        };
        Some((value("name")?, value("path")))
    });
    sections.collect()
}

/// 返回调试 Cargo 包中源文件 `file` 的配置，`dir` 是包的目录。`file` 属于 `src/bin` 或 `examples`
/// 中的程序时构建该程序，否则构建包的主程序。没有对应的程序时返回 `None`。
fn cargo_draft(root: &Path, dir: &Path, file: &Path, windows: bool) -> Option<DebugDraft> {
    let read = |dir: &Path| winc_backend::fs::read_to_string(dir.join("Cargo.toml")).ok();
    let text = read(dir)?;
    let package = package_name(&text)?;
    let source = relative(dir, file)?;
    let bins = cargo_bins(&text);
    let listed = |path: &str| {
        let bin = bins.iter().find(|(_, at)| at.as_deref() == Some(path))?;
        Some(bin.0.clone())
    };
    let inside = |folder: &str| {
        let first = source.strip_prefix(folder)?.split('/').next()?;
        Some(first.strip_suffix(".rs").unwrap_or(first).to_owned())
    };
    let (kind, name) = if let Some(name) = listed(&source).or_else(|| inside("src/bin/")) {
        ("bin", name)
    } else if let Some(name) = inside("examples/") {
        ("example", name)
    } else if !source.starts_with("src/") {
        return None;
    } else if let Some(name) = listed("src/main.rs") {
        ("bin", name)
    } else if winc_backend::fs::exists(dir.join("src/main.rs")) {
        ("bin", package)
    } else if let [(name, _)] = &bins[..] {
        ("bin", name.clone())
    } else {
        return None;
    };
    if !safe_name(&name) {
        return None;
    }
    let within = |dir: &Path, name: &str| match &*relative(root, dir)? {
        "" => Some(name.to_owned()),
        dir => Some(format!("{dir}/{name}")),
    };
    // 输出目录在工作区的根目录，显式指定后不受 Cargo 配置和环境变量影响。
    let workspace = (dir.ancestors().take_while(|dir| dir.starts_with(root)))
        .find(|dir| read(dir).is_some_and(|text| text.lines().any(|l| l.trim() == "[workspace]")))
        .unwrap_or(dir);
    let target = within(workspace, "target")?;
    let mut build = format!("cargo build --{kind} {name}");
    if dir != root {
        build.push_str(" --manifest-path=");
        build.push_str(&word(&within(dir, "Cargo.toml")?)?);
    }
    build.push_str(" --target-dir=");
    build.push_str(&word(&target)?);
    let folder = if kind == "example" { "examples/" } else { "" };
    let suffix = if windows { ".exe" } else { "" };
    Some(DebugDraft {
        program: Some(format!("{target}/debug/{folder}{name}{suffix}")),
        build: Some(build),
        name,
    })
}

/// 把使用适配器 `adapter` 的 `draft` 加到项目 `root` 的配置文件的 `debug` 列表末尾，其他内容和注释
/// 保持原样。文件不存在时新建。返回写入的名字。`root` 在远端主机上时要等待网络。
///
/// # Errors
///
/// 无法读写文件，或现有内容不是有效的配置时返回错误，此时文件不变。
pub fn add_debug_config(root: &Path, adapter: &str, draft: &DebugDraft) -> io::Result<String> {
    let path = run_configs_path(root);
    let source = match winc_backend::fs::read_to_string(&path) {
        Ok(source) => source,
        Err(e) if winc_backend::fs::is_absent(&e) => {
            let text = template(root, adapter, Some(&draft.text(adapter, "    ")));
            return match create(root, &text)? {
                true => Ok(draft.name.clone()),
                false => Err(io::ErrorKind::AlreadyExists.into()),
            };
        }
        Err(e) => return Err(e),
    };
    let (_, existing, _) = parse_run_configs(&path, &source);
    let taken = |name: &str| existing.iter().any(|config| config.name == name);
    let mut draft = draft.clone();
    let base = draft.name.clone();
    let mut number = 2;
    while taken(&draft.name) {
        draft.name = format!("{base} {number}");
        number += 1;
    }
    let text = insert(&source, &draft.text(adapter, "    "))
        .ok_or_else(|| io::Error::other(t!("config-debug-draft-invalid")))?;
    if winc_backend::is_remote(root) {
        let options = winc_backend::fs::SaveOptions {
            in_memory: true,
            ..Default::default()
        };
        winc_backend::fs::save(&path, &options, |out| out.write_all(text.as_bytes()))
            .map_err(io::Error::other)?;
    } else {
        crate::files::write_atomic(&path, &text)?;
    }
    Ok(draft.name)
}

/// 返回在配置文件原文 `source` 的 `debug` 列表末尾加上 `entry` 后的原文。原文无效或 `debug` 不是
/// 数组时返回 `None`。
fn insert(source: &str, entry: &str) -> Option<String> {
    Json::parse_jsonc(source)?;
    let root = tree::parse(source)?;
    let members = root.members()?;
    let (at, text) = match root.member(DEBUG) {
        Some(member) => {
            let list = member.value.as_ref()?;
            match list.items()?.last() {
                Some(last) => (last.end, format!(",\n{entry}")),
                None => (list.start + 1, format!("\n{entry}\n  ")),
            }
        }
        None => {
            let comma = if members.is_empty() { "\n" } else { "," };
            let text = format!("\n  \"{DEBUG}\": [\n{entry}\n  ]{comma}");
            (root.start + 1, text)
        }
    };
    let mut out = source.to_owned();
    out.insert_str(at, &text);
    Json::parse_jsonc(&out)?;
    Some(out)
}
