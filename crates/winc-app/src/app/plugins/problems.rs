//! 收集插件命令中的诊断并按命令更新文档。

use std::collections::{BTreeMap, HashMap, hash_map::Entry};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use winc_config::plugin::{Platform, ProblemMatch, ProblemPattern};
use winc_core::Lines;
use winc_editor::{DocumentId, FolderLinks};
use winc_lsp::{Diagnostic, Position, Range, Severity};

use super::App;
use super::logs::{LINE_LIMIT, complete_end};
use crate::app::terminal::{reported_path, run::RunEntry};

const MAX_PROBLEMS: usize = 1000;

type Files = BTreeMap<PathBuf, Vec<Diagnostic>>;

#[derive(Debug, Default)]
pub(super) struct PluginProblems {
    project: Option<PathBuf>,
    commands: BTreeMap<String, Published>,
    next_source: u64,
}

#[derive(Debug)]
struct Published {
    source: u64,
    instance: Arc<()>,
    started: u64,
    finished: u64,
    files: Files,
}

/// 某个后台命令开始时记录的匹配规则和诊断来源，运行途中逐行匹配读到的输出。两路输出各在
/// 读取它的线程上匹配，不保留输出本身。
pub(in crate::app) struct PluginProblemRun {
    command: String,
    source: Arc<str>,
    instance: Arc<()>,
    started: u64,
    cwd: PathBuf,
    platform: Option<Platform>,
    links: FolderLinks,
    patterns: Vec<ProblemPattern>,
    /// 依次为标准输出和标准错误。
    pipes: [Mutex<Scanned>; 2],
}

/// 后台命令的诊断匹配结果，返回窗口后替换同一命令此前发布的结果。
#[derive(Debug)]
pub struct PluginProblemsResult {
    command: String,
    instance: Arc<()>,
    started: u64,
    files: Files,
    count: usize,
}

impl PluginProblemsResult {
    pub(in crate::app) fn count(&self) -> usize {
        self.count
    }

    /// 把诊断说明和问题代码中的机密值 `secrets` 换成固定的圆点。
    pub(in crate::app) fn mask(&mut self, secrets: &[String]) {
        if secrets.iter().all(String::is_empty) {
            return;
        }
        for diagnostic in self.files.values_mut().flatten() {
            super::secrets::mask(&mut diagnostic.message, secrets, false);
            if let Some(winc_lsp::DiagnosticCode::String(code)) = &mut diagnostic.code {
                super::secrets::mask(code, secrets, false);
            }
        }
    }
}

/// 一路输出中尚未读完的一行和已匹配到的问题。
#[derive(Default)]
struct Scanned {
    /// 尚未读完的一行，不超过 [`LINE_LIMIT`] 字节，超出的部分丢弃。
    line: Vec<u8>,
    /// 程序报告的路径和对应的诊断，按出现的先后排列，最多 [`MAX_PROBLEMS`] 项。
    found: Vec<(String, Diagnostic)>,
}

impl PluginProblemRun {
    /// 匹配从第 `pipe` 路（0 为标准输出，1 为标准错误）读到的 `data` 中读完的各行。
    pub(in crate::app) fn push(&self, pipe: usize, data: &[u8]) {
        let mut scanned = self.pipes[pipe]
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Scanned { line, found } = &mut *scanned;
        if found.len() == MAX_PROBLEMS {
            return;
        }
        let mut rest = data;
        while let Some(newline) = rest.iter().position(|&byte| byte == b'\n') {
            let room = LINE_LIMIT - line.len();
            line.extend_from_slice(&rest[..newline.min(room)]);
            rest = &rest[newline + 1..];
            self.match_line(line, found);
            line.clear();
        }
        let room = LINE_LIMIT - line.len();
        line.extend_from_slice(&rest[..rest.len().min(room)]);
    }

    /// 匹配两路尚未读完的行并返回结果：标准输出的问题在前，共 [`MAX_PROBLEMS`] 项为止。
    pub(in crate::app) fn finish(&self) -> PluginProblemsResult {
        let run = self;
        let found = self.pipes.each_ref().map(|pipe| {
            let mut scanned = pipe.lock().unwrap_or_else(PoisonError::into_inner);
            let Scanned { line, found } = &mut *scanned;
            run.match_line(line, found);
            line.clear();
            std::mem::take(found)
        });
        let mut paths = HashMap::new();
        let mut files = Files::new();
        let mut count = 0;
        for (file, diagnostic) in found.into_iter().flatten() {
            let path = match paths.entry(file) {
                Entry::Occupied(found) => found.into_mut(),
                Entry::Vacant(missing) => {
                    let Some(path) = resolve_path(&run.cwd, run.platform, missing.key()) else {
                        continue;
                    };
                    missing.insert(run.links.document_path(&path))
                }
            };
            files.entry(path.clone()).or_default().push(diagnostic);
            count += 1;
            if count == MAX_PROBLEMS {
                break;
            }
        }
        PluginProblemsResult {
            command: run.command.clone(),
            instance: Arc::clone(&run.instance),
            started: run.started,
            files,
            count,
        }
    }

    /// 用各条规则匹配一行输出 `line`，匹配到的问题接在 `found` 末尾。
    fn match_line(&self, line: &[u8], found: &mut Vec<(String, Diagnostic)>) {
        // 截断可能落在字符中间，留下的半个字符会使整行不再按 UTF-8 解码。
        let end = match line.len() {
            LINE_LIMIT => complete_end(line),
            len => len,
        };
        let line = winc_backend::local::decode_console_output(&line[..end]);
        let line = winc_pty::strip_ansi(&line);
        let line = line.strip_suffix('\r').unwrap_or(&line);
        let items = (self.patterns.iter()).filter_map(|pattern| pattern.captures(line));
        let room = MAX_PROBLEMS - found.len();
        found.extend(
            items
                .take(room)
                .map(|item| (item.file.to_owned(), diagnostic(item, &self.source))),
        );
    }
}

impl App {
    pub(in crate::app) fn begin_plugin_problems(
        &mut self,
        entry: &RunEntry,
    ) -> Option<PluginProblemRun> {
        let command = entry.plugin.as_ref()?;
        // 只在后台运行时调用：写明在终端运行的命令在终端模块关闭时也改为后台运行，同样发布诊断。
        if command.command.problem_patterns.is_empty() {
            return None;
        }
        self.clear_plugin_problems_if_project_changed();
        let state = &mut self.plugins.as_mut()?.problems;
        let published = state.commands.entry(command.id.clone()).or_insert_with(|| {
            state.next_source += 1;
            Published {
                source: state.next_source,
                instance: Arc::new(()),
                started: 0,
                finished: 0,
                files: Files::new(),
            }
        });
        published.started += 1;
        let cwd = entry.working_directory();
        Some(PluginProblemRun {
            command: command.id.clone(),
            source: Arc::clone(&command.source),
            instance: Arc::clone(&published.instance),
            started: published.started,
            platform: super::program_platform(Some(&cwd)),
            cwd,
            links: self.editor.folder_links(),
            patterns: command.command.problem_patterns.clone(),
            pipes: Default::default(),
        })
    }

    pub(in crate::app) fn finish_plugin_problems(&mut self, result: PluginProblemsResult) {
        self.clear_plugin_problems_if_project_changed();
        let Some(state) = self.plugins.as_mut().map(|plugins| &mut plugins.problems) else {
            return;
        };
        let Some(published) = state.commands.get_mut(&result.command).filter(|published| {
            Arc::ptr_eq(&published.instance, &result.instance)
                && result.started > published.finished
        }) else {
            return;
        };
        published.finished = result.started;
        let changed = !(published.files.is_empty() && result.files.is_empty());
        published.files = result.files;
        if changed {
            for doc in &mut self.editor.documents {
                let items = doc.path.as_ref().and_then(|path| published.files.get(path));
                let items = char_columns(doc.text(), items.map_or(&[], Vec::as_slice));
                doc.set_plugin_diagnostics(published.source, &items);
            }
            self.plugin_diagnostics_changed();
        }
    }

    pub(in crate::app) fn apply_plugin_problems_to_document(&mut self, id: DocumentId) {
        self.code_problems_loaded(id);
        let Some(state) = self.plugins.as_ref().map(|plugins| &plugins.problems) else {
            return;
        };
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        for published in state.commands.values() {
            if let Some(items) = doc.path.as_ref().and_then(|path| published.files.get(path)) {
                let items = char_columns(doc.text(), items);
                doc.set_plugin_diagnostics(published.source, &items);
            }
        }
    }

    pub(in crate::app) fn plugin_problem_items(
        &self,
    ) -> impl Iterator<Item = (&Path, &Diagnostic)> {
        self.plugins
            .iter()
            .flat_map(|plugins| plugins.problems.commands.values())
            .flat_map(|published| {
                published
                    .files
                    .iter()
                    .flat_map(|(path, items)| items.iter().map(|item| (path.as_path(), item)))
            })
    }

    pub(super) fn clear_plugin_problems_if_project_changed(&mut self) {
        let Some(state) = self.plugins.as_mut().map(|plugins| &mut plugins.problems) else {
            return;
        };
        if state.project.as_deref() != self.editor.root() {
            let removed = std::mem::take(state);
            state.project = self.editor.root().map(Path::to_path_buf);
            self.remove_plugin_problems(removed);
        }
    }

    pub(super) fn prune_plugin_problems(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let mut sources = Vec::new();
        plugins.problems.commands.retain(|id, published| {
            let keep = plugins.active.command_ids.get(id).is_some_and(|indices| {
                indices.iter().any(|&index| {
                    !plugins.active.commands[index]
                        .command
                        .problem_patterns
                        .is_empty()
                })
            });
            if !keep && !published.files.is_empty() {
                sources.push(published.source);
            }
            keep
        });
        self.clear_plugin_problem_sources(&sources);
    }

    pub(super) fn remove_plugin_problems(&mut self, state: PluginProblems) {
        let sources: Vec<_> = state
            .commands
            .into_values()
            .filter_map(|published| (!published.files.is_empty()).then_some(published.source))
            .collect();
        self.clear_plugin_problem_sources(&sources);
    }

    pub(super) fn clear_plugin_problem_sources(&mut self, sources: &[u64]) {
        if sources.is_empty() {
            return;
        }
        for doc in &mut self.editor.documents {
            for &source in sources {
                doc.set_plugin_diagnostics(source, &[]);
            }
        }
        self.plugin_diagnostics_changed();
    }
}

/// 解析程序报告的路径。远端路径始终在运行命令的连接上解释。
pub(in crate::app) fn resolve_path(
    cwd: &Path,
    platform: Option<Platform>,
    file: &str,
) -> Option<PathBuf> {
    let path = Path::new(file);
    if file.contains('\0') || winc_backend::is_remote(path) {
        return None;
    }
    if winc_backend::is_remote(cwd) {
        if platform == Some(Platform::Windows) {
            let wire = winc_backend::host_path::from_windows_text(file);
            let file = match wire {
                Some(wire) => String::from_utf8(wire).ok()?,
                None => file.replace('\\', "/"),
            };
            return winc_backend::resolve(cwd, &file);
        }
        return winc_backend::resolve(cwd, file);
    }
    if cfg!(windows) && winc_backend::names_host(file) {
        return None;
    }
    let native = (cfg!(windows) && platform == Some(Platform::Windows))
        .then(|| msys_drive(file))
        .flatten();
    let path = native.as_deref().map_or(path, Path::new);
    let path = reported_path(Some(cwd), path.to_path_buf())?;
    Some(cwd.join(path))
}

/// 把 MSYS2 与 Git Bash 中的程序报告的 `/c/Users/me` 换成 `C:/Users/me`。不是以 `/` 加单个
/// 盘符字母开头的路径时返回 `None`。
fn msys_drive(file: &str) -> Option<String> {
    let mut chars = file.strip_prefix('/')?.chars();
    let drive = chars.next().filter(char::is_ascii_alphabetic)?;
    let rest = chars.as_str();
    let rest = if rest.is_empty() { "/" } else { rest };
    rest.starts_with('/')
        .then(|| format!("{}:{rest}", drive.to_ascii_uppercase()))
}

/// 返回 `items` 的副本，列换成 `text` 中的字符偏移（见 [`char_column`]）。
fn char_columns(text: &impl Lines, items: &[Diagnostic]) -> Vec<Diagnostic> {
    let column = |position: Position| Position {
        character: char_column(text, position.line, position.character),
        ..position
    };
    (items.iter())
        .map(|item| Diagnostic {
            range: Range {
                start: column(item.range.start),
                end: column(item.range.end),
            },
            ..item.clone()
        })
        .collect()
}

/// 第 `line` 行（从 0 起）第 `byte` 个字节所在字符的偏移。问题匹配器报告的列按行内的 UTF-8
/// 字节计，落在字符中间时取该字符，超出行尾时取行尾，行号超出文本时原样返回。
pub(in crate::app) fn char_column(text: &impl Lines, line: usize, byte: usize) -> usize {
    if line >= text.line_count() {
        return byte;
    }
    let prefix = text.line_prefix(line, byte);
    let prefix = prefix.slice();
    prefix.byte_to_char(byte.min(prefix.len_bytes()))
}

fn diagnostic(item: ProblemMatch<'_>, source: &str) -> Diagnostic {
    let start = Position {
        line: item.line - 1,
        character: item.column.unwrap_or(1) - 1,
    };
    let end = Position {
        line: item.end_line.map_or(start.line, |line| line - 1),
        character: item.end_column.map_or(start.character, |column| column - 1),
    };
    let severity = item.severity.map(str::to_ascii_lowercase);
    let severity = match severity.as_deref() {
        Some("warning" | "warn") => Severity::Warning,
        Some("info" | "information" | "note") => Severity::Information,
        Some("hint") => Severity::Hint,
        _ => Severity::Error,
    };
    Diagnostic {
        range: Range {
            start,
            end: end.max(start),
        },
        severity: Some(severity),
        message: item.message.to_owned(),
        source: Some(source.to_owned()),
        code: item
            .code
            .map(|code| winc_lsp::DiagnosticCode::String(code.to_owned())),
        tags: Default::default(),
        data: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msys_paths_name_a_drive() {
        assert_eq!(
            msys_drive("/c/Users/me/a.c").as_deref(),
            Some("C:/Users/me/a.c")
        );
        assert_eq!(msys_drive("/d").as_deref(), Some("D:/"));
        for other in ["/cc/a.c", "/1/a.c", "c/a.c", "C:/a.c", "/"] {
            assert_eq!(msys_drive(other), None, "{other}");
        }
    }
}
