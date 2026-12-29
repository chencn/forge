//! `winc plugin pack`：检查插件目录，没有错误时把插件可用的文件写成可安装的 zip 压缩包。
//!
//! 包中只有 `plugin.json`、`locales/` 中的语言文件、清单引用的文件（包括主进程入口、命令、
//! 列出候选值的命令和进程权限以 `${plugin:dir}/` 引用的文件）、顶层的 `OVERVIEW.md` 与
//! `OVERVIEW.<语言>.md`（例如 `OVERVIEW.zh-CN.md`），以及顶层以 `README`、`CHANGELOG`、
//! `LICENSE` 开头的文件，都位于包的根目录。以点号开头的文件、符号链接及其后的文件不打包。
//! 条目按路径排序，修改时间固定，相同的文件总是得到相同的压缩包。

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use winc_backend::fs;
use winc_config::plugin::authoring::MANIFEST_FILE;
use winc_config::plugin::{Plugin, locale_tag_from_file_name, relative_path};
use winc_i18n::t;

use super::super::docs::is_overview_name;
use super::check::{inspect_or_report, plugin_subfolders, referenced};
use super::{EXIT_FAILED, EXIT_OK, EXIT_UNREADABLE};

/// 顶层随插件发布的说明文件的名称前缀，不区分大小写。
const NOTES: [&str; 3] = ["README", "CHANGELOG", "LICENSE"];

/// 检查并打包 `folder`（未给出时为当前目录），写到 `output`（未给出时为当前目录中的
/// `<id>-<version>.zip`），返回退出码。
pub(super) fn run(
    folder: Option<&Path>,
    output: Option<&Path>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    // 一个压缩包只含一个插件，含有多个插件的目录要分别打包每个子目录。
    if !matches!(plugin_subfolders(folder), Ok(None)) {
        let _ = writeln!(err, "{}", t!("cmd-cli-plugin-pack-several"));
        return EXIT_FAILED;
    }
    let Some(report) = inspect_or_report(folder, err) else {
        return EXIT_UNREADABLE;
    };
    let _ = report.print(folder, out);
    let Some(plugin) = report.plugin.as_ref().filter(|_| report.errors() == 0) else {
        let _ = writeln!(err, "{}", t!("cmd-cli-plugin-pack-stopped"));
        return EXIT_FAILED;
    };
    let output = output.map_or_else(
        || PathBuf::from(format!("{}-{}.zip", plugin.id, plugin.version)),
        Path::to_path_buf,
    );
    let packed = files(&report.root, plugin, &report.commands).and_then(|names| {
        let bytes = archive(&report.root, &names)?;
        fs::write(&output, &bytes).map_err(|error| {
            let path = output.display().to_string();
            t!(
                "cmd-cli-plugin-write-failed",
                path = path,
                error = error.to_string()
            )
        })?;
        Ok(names.len())
    });
    match packed {
        Ok(count) => {
            let path = output.display().to_string();
            let _ = writeln!(
                out,
                "{}",
                t!("cmd-cli-plugin-packed", count = count, path = path)
            );
            EXIT_OK
        }
        Err(message) => {
            let _ = writeln!(err, "{message}");
            EXIT_FAILED
        }
    }
}

/// 返回要打包的文件（相对于插件目录，以 `/` 分隔），按路径排序。
///
/// # Errors
///
/// 清单引用的文件无法打包、两个路径仅大小写不同或目录无法读取时返回说明。
fn files(root: &Path, plugin: &Plugin, commands: &[PathBuf]) -> Result<Vec<String>, String> {
    let mut names = BTreeSet::from([MANIFEST_FILE.to_owned()]);
    for name in plain_files(root)? {
        let upper = name.to_ascii_uppercase();
        if NOTES.iter().any(|prefix| upper.starts_with(prefix)) || is_overview_name(&name) {
            names.insert(name);
        }
    }
    let locales = root.join("locales");
    if fs::symlink_metadata(&locales).is_ok_and(|metadata| metadata.is_dir()) {
        for name in plain_files(&locales)? {
            if locale_tag_from_file_name(&name).is_some() {
                names.insert(format!("locales/{name}"));
            }
        }
    }
    // 清单直接引用的须是可打包的普通文件；命令引用的真实目录跳过不打包，其余须是可打包的普通文件。
    for path in referenced(plugin) {
        let name = path.to_string_lossy().replace('\\', "/");
        if !regular_file(root, path) {
            return Err(t!("cmd-cli-plugin-pack-unpackable", file = name));
        }
        names.insert(name);
    }
    for path in commands {
        match classify(root, path) {
            PackEntry::File => {
                names.insert(path.to_string_lossy().replace('\\', "/"));
            }
            PackEntry::Dir => {}
            PackEntry::Unpackable => {
                let name = path.to_string_lossy().replace('\\', "/");
                return Err(t!("cmd-cli-plugin-pack-unpackable", file = name));
            }
        }
    }
    let mut lower = BTreeMap::new();
    for name in &names {
        if let Some(other) = lower.insert(name.to_lowercase(), name) {
            let (file, other) = (other.as_str(), name.as_str());
            return Err(t!("cmd-cli-plugin-pack-case", file = file, other = other));
        }
    }
    Ok(names.into_iter().collect())
}

/// 返回目录 `dir` 中直接包含的普通文件的名称，不含以点号开头和不符合插件路径规则的文件。
///
/// # Errors
///
/// 目录无法读取时返回原因。
fn plain_files(dir: &Path) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        if !entry.kind.is_file() {
            continue;
        }
        if let Some(name) = entry.name.to_str()
            && !name.starts_with('.')
            && relative_path(name).is_some()
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

/// `root` 之下的一个引用路径在打包时的分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackEntry {
    /// 途经均为真实非隐藏目录，末端是普通文件。
    File,
    /// 途经与末端均为真实非隐藏目录。
    Dir,
    /// 不存在、含隐藏段、途经或末端为符号链接或非常规条目。
    Unpackable,
}

pub(super) fn directory(root: &Path, path: &Path) -> bool {
    classify(root, path) == PackEntry::Dir
}

pub(super) fn regular_file(root: &Path, path: &Path) -> bool {
    classify(root, path) == PackEntry::File
}

/// 路径的每一段都不能以点号开头，途经的都是真实目录而非符号链接。
fn classify(root: &Path, path: &Path) -> PackEntry {
    let mut current = root.to_path_buf();
    let mut parts = path.components().peekable();
    if parts.peek().is_none() {
        return PackEntry::Unpackable;
    }
    while let Some(part) = parts.next() {
        let Component::Normal(name) = part else {
            return PackEntry::Unpackable;
        };
        if name.to_string_lossy().starts_with('.') {
            return PackEntry::Unpackable;
        }
        current.push(name);
        let Ok(metadata) = fs::symlink_metadata(&current) else {
            return PackEntry::Unpackable;
        };
        if parts.peek().is_none() {
            return if metadata.is_file() {
                PackEntry::File
            } else if metadata.is_dir() {
                PackEntry::Dir
            } else {
                PackEntry::Unpackable
            };
        }
        if !metadata.is_dir() {
            return PackEntry::Unpackable;
        }
    }
    PackEntry::Unpackable
}

/// 读取 `names` 中的文件并写成 zip。
///
/// # Errors
///
/// 文件无法读取或插件超出 zip 的大小上限时返回说明。
fn archive(root: &Path, names: &[String]) -> Result<Vec<u8>, String> {
    let mut contents = Vec::with_capacity(names.len());
    for name in names {
        let bytes = fs::read(root.join(name)).map_err(|error| {
            let path = name.as_str();
            t!(
                "cmd-cli-open-failed",
                path = path,
                error = error.to_string()
            )
        })?;
        let executable = fs::symlink_metadata(root.join(name))
            .is_ok_and(|metadata| metadata.unix.is_some_and(|unix| unix.mode & 0o111 != 0));
        contents.push((bytes, executable));
    }
    let entries: Vec<(&str, &[u8], bool)> = (names.iter().zip(&contents))
        .map(|(name, (bytes, executable))| (name.as_str(), bytes.as_slice(), *executable))
        .collect();
    winc_preview::zip::write(&entries).ok_or_else(|| t!("cmd-cli-plugin-pack-too-large").to_owned())
}
