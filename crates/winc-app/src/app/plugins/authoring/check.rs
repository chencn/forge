//! `winc plugin check`：按开发插件的加载过程读取插件目录，列出每个问题的文件、位置和严重程度。
//!
//! 清单的问题由清单检查定位到键或值。语言文件、界面语言包、主题、词法定义、代码片段和
//! 图标由加载时使用的函数读取，问题说明中带有文件和行号时拆出作为位置。
//!
//! 仓库根目录和 `plugins/` 目录使用与安装相同的目录发现规则，逐个检查其中的插件。
//! 每个插件的问题写在注明其目录的一行之下，最后写出全部插件的汇总。

use std::collections::BTreeSet;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use winc_backend::fs;
use winc_config::plugin::authoring::{self, MANIFEST_FILE, Problem};
use winc_config::plugin::{MainEntry, Plugin};
use winc_i18n::{Locale, t};

use super::super::contributions::load_plugin_localization;
use super::super::docs::{MAX_OVERVIEW_BYTES, is_overview_name};
use super::super::snippets::CatalogSnippets;
use super::super::sources::plugin_folders;
use super::super::syntax::CatalogSyntax;
use super::super::{interface, locales};
use super::{EXIT_FAILED, EXIT_OK, EXIT_UNREADABLE};
use winc_theme::ThemeEntry;

/// 一个问题。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Finding {
    /// 相对于插件目录的文件，以 `/` 分隔。
    file: String,
    /// 行号与列号，都从 1 开始。不知道位置时为 `None`。
    at: Option<(usize, usize)>,
    /// 是否为错误。否则是警告。
    error: bool,
    /// 问题说明。
    message: String,
}

/// 检查一个插件目录的结果。
#[derive(Debug)]
pub(super) struct Report {
    /// 规范化后的插件目录。
    pub(super) root: PathBuf,
    /// 未经语言文件解析的清单。清单无法读取或整体无效时为 `None`。
    pub(super) plugin: Option<Plugin>,
    findings: Vec<Finding>,
    pub(super) commands: Vec<PathBuf>,
}

impl Report {
    fn push(&mut self, file: &str, at: Option<(usize, usize)>, error: bool, message: String) {
        self.findings.push(Finding {
            file: file.to_owned(),
            at,
            error,
            message,
        });
    }

    /// 错误的数量。
    pub(super) fn errors(&self) -> usize {
        self.findings.iter().filter(|finding| finding.error).count()
    }

    /// 每行写出一个问题，最后写出错误与警告的数量。
    ///
    /// 给出 `folder` 时文件写作 `folder` 之下的路径，否则写作相对于插件目录的路径。
    pub(super) fn print(&self, folder: Option<&Path>, out: &mut dyn Write) -> io::Result<()> {
        self.print_findings(folder, out)?;
        let errors = self.errors();
        print_summary(errors, self.findings.len() - errors, out)
    }

    /// 每行写出一个问题，文件路径的写法同 [`Report::print`]。
    fn print_findings(&self, folder: Option<&Path>, out: &mut dyn Write) -> io::Result<()> {
        for finding in &self.findings {
            let file = match folder {
                Some(folder) => folder.join(&finding.file).display().to_string(),
                None => finding.file.clone(),
            };
            let severity = if finding.error {
                t!("cmd-cli-plugin-error")
            } else {
                t!("cmd-cli-plugin-warning")
            };
            // 多行的说明（如正则表达式的错误）合为一行，每个问题恰好占一行。
            let message = finding
                .message
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            match finding.at {
                Some((line, column)) => {
                    writeln!(out, "{file}:{line}:{column}: {severity}: {message}")?;
                }
                None => writeln!(out, "{file}: {severity}: {message}")?,
            }
        }
        Ok(())
    }
}

fn print_summary(errors: usize, warnings: usize, out: &mut dyn Write) -> io::Result<()> {
    let summary = t!(
        "cmd-cli-plugin-summary",
        errors = errors,
        warnings = warnings
    );
    writeln!(out, "{summary}")
}

/// `folder`（未给出时为当前目录）本身没有 `plugin.json` 而其中有插件时，返回这些插件的
/// 完整目录，否则返回 `None`。
///
/// # Errors
///
/// 子目录中的插件超过数量上限时返回原因。
pub(super) fn plugin_subfolders(folder: Option<&Path>) -> Result<Option<Vec<PathBuf>>, String> {
    let folder = folder.unwrap_or(Path::new("."));
    if !fs::is_dir(folder) || fs::symlink_metadata(folder.join(MANIFEST_FILE)).is_ok() {
        return Ok(None);
    }
    let folders = plugin_folders(folder)?;
    Ok((!folders.is_empty()).then_some(folders))
}

/// 检查 `folder`（未给出时为当前目录），写出问题与汇总，返回退出码。
pub(super) fn run(folder: Option<&Path>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match plugin_subfolders(folder) {
        Ok(Some(folders)) => return run_several(&folders, out, err),
        Ok(None) => {}
        Err(error) => {
            let path = folder.unwrap_or(Path::new(".")).display().to_string();
            let message = t!("cmd-cli-plugin-unreadable", path = path, error = error);
            let _ = writeln!(err, "{message}");
            return EXIT_UNREADABLE;
        }
    }
    match inspect_or_report(folder, err) {
        Some(report) => {
            let _ = report.print(folder, out);
            if report.errors() == 0 {
                EXIT_OK
            } else {
                EXIT_FAILED
            }
        }
        None => EXIT_UNREADABLE,
    }
}

/// 逐个检查 `folders` 中的插件目录，最后写出全部插件的汇总。
///
/// 有插件目录无法读取时退出码为 [`EXIT_UNREADABLE`]，否则有错误时为 [`EXIT_FAILED`]。
fn run_several(folders: &[PathBuf], out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let (mut errors, mut warnings, mut unreadable) = (0, 0, false);
    for shown in folders {
        let path = shown.display().to_string();
        let _ = writeln!(out, "{}", t!("cmd-cli-plugin-checking", path = path));
        match inspect_or_report(Some(shown), err) {
            Some(report) => {
                let _ = report.print_findings(Some(shown), out);
                errors += report.errors();
                warnings += report.findings.len() - report.errors();
            }
            None => unreadable = true,
        }
    }
    let _ = print_summary(errors, warnings, out);
    if unreadable {
        EXIT_UNREADABLE
    } else if errors > 0 {
        EXIT_FAILED
    } else {
        EXIT_OK
    }
}

/// 检查 `folder`（未给出时为当前目录）。目录无法读取时把原因写到 `err` 并返回 `None`。
pub(super) fn inspect_or_report(folder: Option<&Path>, err: &mut dyn Write) -> Option<Report> {
    let folder = folder.unwrap_or(Path::new("."));
    match inspect(folder) {
        Ok(report) => Some(report),
        Err(error) => {
            let path = folder.display().to_string();
            let _ = writeln!(
                err,
                "{}",
                t!("cmd-cli-plugin-unreadable", path = path, error = error)
            );
            None
        }
    }
}

/// 读取并检查插件目录。
///
/// # Errors
///
/// 目录不存在、不是目录或无法访问时返回原因。
fn inspect(folder: &Path) -> Result<Report, String> {
    let root = winc_config::files::canonicalize(folder).map_err(|error| error.to_string())?;
    if !fs::is_dir(&root) {
        return Err(t!("cmd-cli-plugin-not-folder").to_owned());
    }
    let mut report = Report {
        root,
        plugin: None,
        findings: Vec::new(),
        commands: Vec::new(),
    };
    check_overview(&mut report);
    let text = match crate::app::plugins::manifest_text(&report.root.join(MANIFEST_FILE)) {
        Ok(text) => text,
        Err(message) => {
            report.push(MANIFEST_FILE, None, true, message);
            return Ok(report);
        }
    };
    for problem in super::check_manifest(&text) {
        let at = (problem.start.line + 1, problem.start.column + 1);
        report.push(MANIFEST_FILE, Some(at), problem.error, problem.message);
    }
    // 整体无效的清单已由清单检查报告。
    let Ok(mut plugin) = Plugin::parse(&text, winc_version::VERSION) else {
        return Ok(report);
    };
    report.plugin = Some(plugin.clone());
    let references = authoring::locale_references(&text);
    // Python 可以直接执行目录。只添加约定的入口文件，不递归发布目录中的其他内容。
    let mut entries = BTreeSet::new();
    let mut uncertain = BTreeSet::new();
    let commands = plugin.command_files_with(|path, kind| {
        if kind == MainEntry::Uncertain {
            uncertain.insert(path.to_owned());
        } else if path == "." || super::pack::directory(&report.root, Path::new(path)) {
            if kind == MainEntry::Python {
                entries.insert(if path == "." {
                    "__main__.py".to_owned()
                } else {
                    format!("{path}/__main__.py")
                });
            } else {
                report.push(
                    MANIFEST_FILE,
                    None,
                    true,
                    t!("cmd-cli-plugin-entry-file", file = path),
                );
            }
        }
    });
    for entry in entries {
        if !super::pack::regular_file(&report.root, Path::new(&entry)) {
            report.push(
                MANIFEST_FILE,
                None,
                true,
                t!(
                    "config-plugin-missing-file",
                    key = "main.command",
                    value = entry.as_str()
                ),
            );
        }
        report.commands.push(PathBuf::from(entry));
    }
    report.commands.extend(commands);
    // 不存在的文件报告在清单中引用它的字段，读取这些文件时的问题不再报告。
    let files: BTreeSet<String> = (referenced(&plugin).into_iter())
        .chain(report.commands.iter().map(PathBuf::as_path))
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    let root = report.root.clone();
    for candidate in uncertain.difference(&files) {
        if super::pack::regular_file(&root, Path::new(candidate)) {
            report.push(
                MANIFEST_FILE,
                None,
                false,
                t!("cmd-cli-plugin-entry-uncertain", file = candidate.as_str()),
            );
        }
    }
    let missing = authoring::missing_files(&text, &|path| {
        files.contains(path) && fs::symlink_metadata(root.join(path)).is_err()
    });
    for (_, problem) in &missing {
        let at = (problem.start.line + 1, problem.start.column + 1);
        report.push(MANIFEST_FILE, Some(at), true, problem.message.clone());
    }
    let missing: BTreeSet<String> = missing.into_iter().map(|(path, _)| path).collect();
    for path in plugin.main.iter().flat_map(|main| &main.files) {
        let name = path.to_string_lossy();
        if !missing.contains(name.as_ref()) && !super::pack::regular_file(&root, path) {
            report.push(
                MANIFEST_FILE,
                None,
                true,
                t!("cmd-cli-plugin-entry-file", file = name.as_ref()),
            );
        }
    }
    if !plugin.compatible {
        let message = t!(
            "settings-plugin-requires-winc",
            version = plugin.winc.as_str()
        );
        report.push(MANIFEST_FILE, None, false, message);
    }
    // 清单本身的问题已带位置报告。版本不满足时窗口不读取其余文件，这里照常检查。
    plugin.problems.clear();
    plugin.compatible = true;
    load_files(&mut report, &mut plugin, &references, &missing);
    // 同一文件的问题排在一起，清单在前并按位置排列，其余文件按读取顺序。
    report.findings.sort_by_key(|finding| {
        let manifest = finding.file == MANIFEST_FILE;
        (!manifest, if manifest { finding.at } else { None })
    });
    Ok(report)
}

/// 检查插件目录顶层的 `OVERVIEW.md` 与 `OVERVIEW.<语言>.md`（例如 `OVERVIEW.zh-CN.md`，文件名
/// 不区分大小写）：须是普通文件，不超过 [`MAX_OVERVIEW_BYTES`]，且是有效的 UTF-8 文本。没有
/// 这类文件时不报告。
fn check_overview(report: &mut Report) {
    let Ok(entries) = fs::read_dir(&report.root) else {
        return;
    };
    let mut found = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        if let Some(name) = entry.name.to_str().filter(|name| is_overview_name(name)) {
            found.push((name.to_owned(), entry.path()));
        }
    }
    found.sort();
    for (name, path) in found {
        let problem = match fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() => Some(t!("cmd-cli-plugin-overview-not-file")),
            Ok(meta) if meta.len > MAX_OVERVIEW_BYTES => {
                Some(t!("cmd-cli-plugin-overview-too-large"))
            }
            Ok(_) => match fs::read(&path) {
                Ok(bytes) if std::str::from_utf8(&bytes).is_err() => {
                    Some(t!("cmd-cli-plugin-overview-not-utf8"))
                }
                Ok(_) => None,
                Err(error) => {
                    report.push(&name, None, true, error.to_string());
                    None
                }
            },
            Err(error) => {
                report.push(&name, None, true, error.to_string());
                None
            }
        };
        if let Some(message) = problem {
            report.push(&name, None, true, message.to_owned());
        }
    }
}

/// 读取语言文件和清单引用的文件，把问题记入 `report`。`references` 是清单中的本地化引用，见
/// [`authoring::locale_references`]。`missing` 中的文件不存在且已报告，读取它们时的问题不再报告。
fn load_files(
    report: &mut Report,
    plugin: &mut Plugin,
    references: &[(String, Problem)],
    missing: &BTreeSet<String>,
) {
    let root = report.root.clone();
    let loaded = locales::load_locales(&root);
    for (file, message) in loaded.problems() {
        report.push(file, None, true, message);
    }
    // 引用的键在任一界面语言下都找不到时，界面上显示的是引用原文。缺少的键报告在清单中引用它的
    // 每一处，其余问题报告一次。
    let mut reported = BTreeSet::new();
    for locale in Locale::ALL {
        let mut localized = plugin.clone();
        localized.apply_locales(loaded.tables(), locale);
        for message in localized.problems {
            if !reported.insert(message.clone()) {
                continue;
            }
            let located: Vec<&Problem> = (references.iter())
                .filter(|(key, _)| message == t!("config-plugin-locale-missing-key", key = key))
                .map(|(_, problem)| problem)
                .collect();
            if located.is_empty() {
                report.push(MANIFEST_FILE, None, false, message);
            }
            for problem in located {
                let at = (problem.start.line + 1, problem.start.column + 1);
                report.push(MANIFEST_FILE, Some(at), false, problem.message.clone());
            }
        }
    }

    for relative in &plugin.themes {
        let file = relative.to_string_lossy();
        if missing.contains(file.as_ref()) {
            continue;
        }
        match ThemeEntry::load_plugin(&root, relative, &plugin.id) {
            Ok((_, warnings)) => {
                for warning in warnings {
                    report.push(&file, None, false, warning);
                }
            }
            Err(error) => report.push(&file, None, true, error),
        }
    }

    for loc in &plugin.localizations {
        if missing.contains(loc.path.to_string_lossy().as_ref()) {
            continue;
        }
        if let Err(error) = load_plugin_localization(&root, loc) {
            report.push(MANIFEST_FILE, None, true, error);
        }
    }

    let syntax = CatalogSyntax::load(&root, plugin);
    let compiled = syntax.check();
    plugin.problems.extend(compiled);
    CatalogSnippets::load(&root, plugin);
    interface::load_icons(&root, plugin);
    interface::load_file_icons(&root, plugin);
    let mut files: Vec<String> = referenced(plugin)
        .iter()
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.len()));
    for message in std::mem::take(&mut plugin.problems) {
        let (file, line, message) = locate(&files, message);
        if !missing.contains(&file) {
            report.push(&file, line.map(|line| (line, 1)), true, message);
        }
    }
}

/// 清单引用的插件内文件，按路径排序且不重复。
pub(super) fn referenced(plugin: &Plugin) -> Vec<&Path> {
    let grammars = plugin
        .definitions
        .iter()
        .filter_map(|spec| spec.grammar.as_ref()?.as_deref().ok());
    let mut files: Vec<&Path> = (plugin.themes.iter().map(PathBuf::as_path))
        .chain(
            plugin
                .main
                .iter()
                .flat_map(|main| main.files.iter().map(PathBuf::as_path)),
        )
        .chain(plugin.localizations.iter().map(|spec| spec.path.as_path()))
        .chain(grammars)
        .chain(plugin.grammar_fragments.iter().map(PathBuf::as_path))
        .chain(plugin.snippets.iter().map(|spec| spec.path.as_path()))
        .chain(plugin.file_icons.iter().map(|entry| entry.icon.as_path()))
        .chain(
            (plugin.buttons.iter().map(|button| &button.icon))
                .chain(plugin.pages.iter().map(|page| &page.icon))
                .filter_map(|icon| match icon {
                    Some(winc_config::plugin::ButtonIcon::File(path)) => Some(path.as_path()),
                    _ => None,
                }),
        )
        .collect();
    files.sort_unstable();
    files.dedup();
    files
}

/// 在问题说明中找出所指的文件，返回文件、行号和去掉位置后的说明。
///
/// `files` 按长度从长到短排列，较长的路径先匹配。说明中写作 `文件:行:` 时拆出行号并从说明中
/// 去掉这一段，说明以 `文件: ` 开头时去掉开头。找不到文件时归于清单。
fn locate(files: &[String], message: String) -> (String, Option<usize>, String) {
    for file in files {
        let Some(at) = message.find(file.as_str()) else {
            continue;
        };
        let after = at + file.len();
        let line = message[after..].strip_prefix(':').and_then(|rest| {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            let line = rest[..digits].parse::<usize>().ok()?;
            rest[digits..].starts_with(':').then_some((line, digits))
        });
        if let Some((line, digits)) = line {
            let mut end = after + 1 + digits + 1;
            if message[end..].starts_with(' ') {
                end += 1;
            }
            let text = format!("{}{}", &message[..at], &message[end..]);
            return (file.clone(), Some(line), text);
        }
        let text = message
            .strip_prefix(file.as_str())
            .and_then(|rest| rest.strip_prefix(": "))
            .map_or_else(|| message.clone(), str::to_owned);
        return (file.clone(), None, text);
    }
    (MANIFEST_FILE.to_owned(), None, message)
}
