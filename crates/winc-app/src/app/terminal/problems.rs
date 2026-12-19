//! 失败命令的报错显示为诊断（`terminal.markErrors`）：命令块结束时（运行配置的程序同样是一个块）
//! 向辅助进程要回它的输出，按 F8 的规则认出其中的文件位置，变成所在文件的诊断。
//!
//! 每个标签保留一条命令得到的诊断。同一目录中的同一条命令再次结束时按新的结果替换（成功即清除），
//! 不论在哪个标签；另一条命令失败且认出位置时换成它的；其他命令（如查看差异）和被中断的运行不影响。
//! 几个标签报出同一处同样的错误时只标一次。
//! 关闭标签、清屏、关闭设置或终端时清除。诊断装入已打开的文档，之后打开的文件读取完成时装入，与
//! 语言服务器无关。
//!
//! 软换行的各行先拼回一行。一处位置的说明依次取：
//!
//! - Python 调用栈的一层：其后第一个异常行。
//! - `panicked at 位置:`：下一行。
//! - Ruby 的 `位置:in '方法':` 之后的文字，调用栈的其余各层沿用它。
//! - 位置所在行中位置之后的文字，开头的 `error:`、`warning:` 等级别词决定级别；带级别词时接上
//!   `clang` 按终端宽度另起、缩进的续行。
//! - 同一段落（其间没有空行）中之前最近的级别行或异常行：`rustc` 的 `-->`、`node` 的调用栈。
//! - 命令运行失败的通用说明。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use winc_backend::fs::Stamp;
use winc_core::Lines;
use winc_i18n::t;
use winc_lsp::{Diagnostic, Position, Range, Severity};
use winc_pty::protocol::{Block, Line};
use winc_pty::width::cells as char_cells;

use super::blocks::path_from_bytes;
use super::helper::reported_path;
use super::locate::locations;
use super::{App, Request};

/// 一条命令最多变成诊断的位置数（处）。
const SPOT_LIMIT: usize = 500;
/// 每条说明保留的字符数（字符）。
const MESSAGE_CHARS: usize = 500;
/// 最多查看的输出行数（行），同 F8。
const OUTPUT_LINES: u64 = 20_000;
/// 找行首第一个非空字符时最多读取的字节数（字节）。
const LINE_PREFIX: usize = 4_096;
/// 用户中断的程序的退出码：`SIGINT`、`SIGTERM`，以及 Windows 上的 `Ctrl+C`
/// （`STATUS_CONTROL_C_EXIT`）。
const INTERRUPTED: [i32; 3] = [130, 143, 0xC000_013A_u32.cast_signed()];
/// 通用说明中命令行保留的字符数（字符）。
const COMMAND_CHARS: usize = 80;
/// 尚未按文本计算范围的位置。
const NOWHERE: Position = Position {
    line: 0,
    character: 0,
};

/// 各终端标签保留的诊断，以及正在取回输出的命令。
#[derive(Default)]
pub(crate) struct RunProblems {
    /// 各标签的诊断，按标签编号。没有位置的标签不在其中。
    sets: HashMap<u16, RunSet>,
    /// 正在取回输出的命令，按标签编号。
    loading: HashMap<u16, Pending>,
}

/// 认出同一条命令的下一次运行：运行时的目录和命令行。
#[derive(Clone, PartialEq, Eq)]
struct Invocation {
    /// 命令运行时的目录。
    cwd: Option<PathBuf>,
    /// 命令行。
    command: String,
}

/// 一条命令的诊断。
struct RunSet {
    /// 得到这些诊断的命令。
    run: Invocation,
    /// 报错位置，非空。
    spots: Vec<RunSpot>,
}

/// 一处报错位置及其诊断。
struct RunSpot {
    /// 文件路径，写法同文档路径。
    path: PathBuf,
    /// 行号，从 0 起。
    line: usize,
    /// 列号（Unicode 标量），从 0 起，输出中没写时为 `None`。
    col: Option<usize>,
    /// 级别、说明和来源。范围在装入文档时按文本计算。
    diagnostic: Diagnostic,
    /// 认出位置时文件的修改时间。之后改过的文件不再装入。远端的文件不查询，为 `None`。
    modified: Option<Stamp>,
}

/// 正在取回输出的一条命令。
struct Pending {
    /// 正在取回输出的命令。
    run: Invocation,
    /// 已经取回的各段，按行号顺序。
    got: Vec<Line>,
}

/// 输出中认出的一处报错，尚未确认文件存在。
struct Found {
    /// 路径，相对路径已按命令运行时的目录补全。
    path: PathBuf,
    /// 行号，从 0 起。
    line: usize,
    /// 列号，从 0 起。
    col: Option<usize>,
    /// 级别。
    severity: Severity,
    /// 说明，为 `None` 时使用命令运行失败的通用说明。
    message: Option<String>,
}

impl App {
    /// 是否把失败命令的报错标为诊断（`terminal.markErrors`，默认为否）。
    pub(in crate::app) fn marks_terminal_errors(&self) -> bool {
        self.config.terminal_mark_errors == Some(true)
    }

    /// 标签 `id` 中的一个命令块结束了：失败时要回它的输出认报错位置。没有退出码、被中断时不处理，
    /// 运行配置中用户停止或重新运行而结束的程序同样不处理。
    pub(super) fn run_block_finished(&mut self, id: u16, block: &Block) {
        if !self.marks_terminal_errors() {
            return;
        }
        let Some(code) = block.exit.filter(|code| !INTERRUPTED.contains(code)) else {
            return;
        };
        let root = self.editor.root().map(PathBuf::from);
        let Some(tab) = (self.terminal.by_id(id)).filter(|tab| !tab.stopped && !tab.rerun) else {
            return;
        };
        // 运行配置的块没有 shell 报告的目录和命令行，取自配置。
        let (cwd, command) = match &tab.run {
            Some(entry) => {
                let config = &entry.config;
                let cwd = config.cwd.as_ref().map(|cwd| entry.folder.join(cwd));
                let cwd = cwd.unwrap_or_else(|| entry.folder.clone());
                (Some(cwd), config.command.clone())
            }
            None => {
                let cwd = match block.cwd.is_empty() {
                    true => root,
                    false => reported_path(root.as_deref(), path_from_bytes(&block.cwd)),
                };
                (cwd, block.text.trim().to_owned())
            }
        };
        let run = Invocation { cwd, command };
        let output = (block.output.zip(block.end)).filter(|(output, end)| output < end);
        let Some((start, end)) = output.filter(|_| code != 0) else {
            self.run_command_passed(id, &run);
            return;
        };
        // 同一标签此前还没取完的不再要。
        let t = &mut self.terminal;
        t.requests.retain(|r| (r.1, r.2) != (id, Request::Problems));
        let pending = Pending {
            run,
            got: Vec::new(),
        };
        t.problems.loading.insert(id, pending);
        t.request(
            id,
            (start, end.min(start + OUTPUT_LINES)),
            Request::Problems,
        );
    }

    /// 要的输出回来了一段：各段都回来以后认出报错位置。
    pub(super) fn run_output_arrived(&mut self, id: u16, lines: Vec<Line>) {
        let t = &mut self.terminal;
        let Some(pending) = t.problems.loading.get_mut(&id) else {
            return;
        };
        pending.got.extend(lines);
        if !t.waiting(id, Request::Problems) {
            self.run_output_loaded(id);
        }
    }

    /// 标签 `id` 中的命令 `run` 结束且没有可标的位置：清除同一条命令留下的诊断和本标签中它正在
    /// 取回的输出。
    fn run_command_passed(&mut self, id: u16, run: &Invocation) {
        let loading = &mut self.terminal.problems.loading;
        loading.retain(|&tab, pending| tab != id || pending.run != *run);
        self.forget_command(run);
    }

    /// 其他标签中与 `spots` 同一处、同样说明的位置改归标签 `id`，不重复标出。
    fn take_over_spots(&mut self, id: u16, spots: &[RunSpot]) {
        let same = |a: &RunSpot, b: &RunSpot| {
            (&a.path, a.line, &a.diagnostic.message) == (&b.path, b.line, &b.diagnostic.message)
        };
        let mut changed = Vec::new();
        for (&tab, set) in (self.terminal.problems.sets.iter_mut()).filter(|(tab, _)| **tab != id) {
            let before = set.spots.len();
            set.spots
                .retain(|old| !spots.iter().any(|new| same(old, new)));
            if set.spots.len() < before {
                changed.push(tab);
            }
        }
        let sets = &mut self.terminal.problems.sets;
        sets.retain(|_, set| !set.spots.is_empty());
        for tab in changed {
            for index in 0..self.editor.documents.len() {
                self.apply_run_problems(index, tab);
            }
        }
    }

    /// 清除各标签中命令 `run` 留下的诊断。
    fn forget_command(&mut self, run: &Invocation) {
        let sets = self.terminal.problems.sets.iter();
        let ids: Vec<u16> = (sets.filter(|(_, set)| set.run == *run))
            .map(|(&id, _)| id)
            .collect();
        for id in ids {
            self.set_run_problems(id, None);
        }
    }

    /// 标签 `id` 等着的输出都取回来了：认出报错位置。
    fn run_output_loaded(&mut self, id: u16) {
        let root = self.editor.root().map(PathBuf::from);
        let Some(pending) = self.terminal.problems.loading.remove(&id) else {
            return;
        };
        let lines: Vec<&Line> = pending.got.iter().collect();
        let local = |path| reported_path(root.as_deref(), path);
        let found = scan(&lines, pending.run.cwd.as_deref(), local);

        let command = &pending.run.command;
        let source = program(command);
        let short: String = command.chars().take(COMMAND_CHARS).collect();
        let fallback = t!("terminal-run-failed-diagnostic", command = short);
        // 不是文件的位置不算。同一个文件通常报很多处，每个文件只查一次。
        let mut files: HashMap<PathBuf, Option<(PathBuf, Option<Stamp>)>> = HashMap::new();
        let mut spots = Vec::new();
        for found in found {
            let path = files.entry(found.path.clone()).or_insert_with(|| {
                let path = &found.path;
                // 远端的路径不逐个查询主机，避免界面等待：按打开的目录判断，已知是目录的除外。
                let modified = match winc_backend::is_remote(path) {
                    true => (self.terminal_target(path, true)
                        && self.known_folder(path) != Some(true))
                    .then_some(None),
                    false => (winc_backend::fs::metadata(path).ok())
                        .filter(|meta| meta.is_file())
                        .map(|meta| meta.modified),
                };
                modified.map(|modified| (self.editor.document_path(path), modified))
            });
            let Some((path, modified)) = path.clone() else {
                continue;
            };
            let message = found.message.as_deref().unwrap_or(&fallback);
            spots.push(RunSpot {
                path,
                modified,
                line: found.line,
                col: found.col,
                diagnostic: Diagnostic {
                    range: Range {
                        start: NOWHERE,
                        end: NOWHERE,
                    },
                    severity: Some(found.severity),
                    message: message.chars().take(MESSAGE_CHARS).collect(),
                    source: source.clone(),
                    code: None,
                    tags: Default::default(),
                },
            });
            if spots.len() == SPOT_LIMIT {
                break;
            }
        }
        let run = pending.run;
        if spots.is_empty() {
            self.run_command_passed(id, &run);
        } else {
            // 同一条命令此前在其他标签留下的诊断由这次的接替。
            self.forget_command(&run);
            self.take_over_spots(id, &spots);
            self.set_run_problems(id, Some(RunSet { run, spots }));
        }
    }

    /// 以 `set` 替换标签 `id` 的诊断，并装入已打开的文档。
    fn set_run_problems(&mut self, id: u16, set: Option<RunSet>) {
        let sets = &mut self.terminal.problems.sets;
        match set {
            Some(set) => {
                sets.insert(id, set);
            }
            None if sets.remove(&id).is_none() => return,
            None => {}
        }
        for index in 0..self.editor.documents.len() {
            self.apply_run_problems(index, id);
        }
        self.lsp.bump_diagnostics();
        self.request_redraw();
    }

    /// 返回所有终端运行命令产生的诊断 `(文件路径, 诊断)`，供文件列表汇总未打开文件的诊断。
    pub(in crate::app) fn run_problem_items(&self) -> impl Iterator<Item = (&Path, &Diagnostic)> {
        self.terminal
            .problems
            .sets
            .values()
            .flat_map(|set| set.spots.iter())
            .map(|spot| (spot.path.as_path(), &spot.diagnostic))
    }

    /// 把标签 `id` 的诊断装入第 `index` 个文档，其中没有该文档的位置时清除。
    fn apply_run_problems(&mut self, index: usize, id: u16) {
        let doc = &mut self.editor.documents[index];
        let Some(path) = doc.path.as_deref() else {
            return;
        };
        let set = self.terminal.problems.sets.get(&id);
        let spots = set.into_iter().flat_map(|set| &set.spots);
        // 命令结束后文件又被改过时（改完保存后重新打开），输出描述的已不是现在的内容。
        let current = |spot: &&RunSpot| {
            spot.path == path && spot.modified.is_none_or(|at| doc.disk_mtime() == Some(at))
        };
        let items: Vec<Diagnostic> = (spots.filter(current))
            .map(|spot| Diagnostic {
                range: spot_range(doc.text(), spot.line, spot.col),
                ..spot.diagnostic.clone()
            })
            .collect();
        if items.is_empty() {
            doc.clear_run_diagnostics(u64::from(id));
        } else {
            doc.set_run_diagnostics(u64::from(id), items);
        }
    }

    /// 第 `index` 个文档读取或重读完成：装入各标签中属于它的诊断。
    pub(in crate::app) fn run_problems_opened(&mut self, index: usize) {
        let ids: Vec<u16> = self.terminal.problems.sets.keys().copied().collect();
        for id in ids {
            self.apply_run_problems(index, id);
        }
    }

    /// 标签 `id` 关闭或清屏了：清除它的诊断，不再取回它的输出。
    pub(super) fn forget_run_problems(&mut self, id: u16) {
        self.terminal.problems.loading.remove(&id);
        self.set_run_problems(id, None);
    }

    /// 清除各标签的诊断：关闭了「标记命令报错」或终端，或终端的各标签即将换新编号。
    pub(in crate::app) fn clear_run_problems(&mut self) {
        let problems = &mut self.terminal.problems;
        problems.loading.clear();
        let ids: Vec<u16> = problems.sets.keys().copied().collect();
        for id in ids {
            self.set_run_problems(id, None);
        }
    }
}

/// 把软换行的各行拼回一行。
fn joined(rows: &[&Line]) -> Vec<Line> {
    let mut lines: Vec<Line> = Vec::with_capacity(rows.len());
    let mut continued = false;
    for row in rows {
        match lines.last_mut().filter(|_| continued) {
            Some(line) => line.text.push_str(&row.text),
            None => lines.push(Line {
                text: row.text.clone(),
                ..Line::default()
            }),
        }
        continued = row.wrapped;
    }
    lines
}

/// 认出一条命令的输出 `rows` 中的报错位置及各自的级别和说明（规则见模块说明）。同一文件的同一行只
/// 取一处，优先带说明的。
///
/// 相对路径相对于 `cwd`，`local` 把输出中的路径换成编辑器使用的写法（见 `reported_path`）。
fn scan(
    rows: &[&Line],
    cwd: Option<&Path>,
    local: impl Fn(PathBuf) -> Option<PathBuf>,
) -> Vec<Found> {
    let lines = joined(rows);
    // 各行起向后第一个异常行，供 Python 调用栈使用。
    let mut next = None;
    let mut raised: Vec<_> = (lines.iter().rev())
        .map(|line| {
            next = exception(&line.text).or(next);
            next
        })
        .collect();
    raised.reverse();

    let mut header: Option<(Severity, &str)> = None;
    let mut ruby: Option<&str> = None;
    let mut seen: HashMap<(PathBuf, usize), usize> = HashMap::new();
    let mut out: Vec<Found> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let text = line.text.as_str();
        if text.trim().is_empty() {
            header = None;
            continue;
        }
        for found in locations(line, false) {
            let Some(number) = found.line else { continue };
            let Some(path) = local(PathBuf::from(&found.path)) else {
                continue;
            };
            let path = match (cwd, path.is_absolute()) {
                (Some(cwd), false) => cwd.join(path),
                _ => path,
            };
            let (before, after) = (
                &text[..byte_at(text, found.start)],
                &text[byte_at(text, found.end)..],
            );
            let (severity, message) = if before.ends_with("File \"") {
                raised[index].map_or((Severity::Error, None), |(s, line)| (s, Some(line)))
            } else if before.contains("panicked at ") && text.trim_end().ends_with(':') {
                let next = lines.get(index + 1).map(|line| line.text.trim());
                (Severity::Error, next.filter(|next| !next.is_empty()))
            } else if let Some(frame) = ruby_frame(after) {
                ruby = frame.or(ruby);
                (Severity::Error, ruby)
            } else {
                describe(before, after, header)
            };
            let mut message = message.map(str::to_owned);
            if severity_prefix(after.trim_start_matches([':', ' '])).is_some() {
                for more in continuation(&lines[index + 1..]) {
                    let message = message.get_or_insert_default();
                    if !message.is_empty() {
                        message.push(' ');
                    }
                    message.push_str(more);
                }
            }
            let item = Found {
                path: path.clone(),
                line: number - 1,
                col: found.col.map(|col| col - 1),
                severity,
                message,
            };
            match seen.get(&(path.clone(), number)) {
                Some(&at) if out[at].message.is_none() => out[at] = item,
                Some(_) => {}
                None => {
                    seen.insert((path, number), out.len());
                    out.push(item);
                }
            }
        }
        let trimmed = text.trim_start();
        header = severity_prefix(trimmed)
            .or_else(|| exception(trimmed))
            .or(header);
    }
    out
}

/// 返回 `clang` 为一条诊断另起的续行：缩进至少 6 格，其后紧跟带行号栏的源代码摘录。
///
/// 直接回显源代码行的工具（其后是 `^`）不满足后一条，源代码不会接进说明。
fn continuation(lines: &[Line]) -> Vec<&str> {
    let more: Vec<_> = (lines.iter())
        .map_while(|line| line.text.strip_prefix("      "))
        .map(str::trim)
        .take_while(|more| !more.is_empty() && !more.contains('|') && !more.starts_with('^'))
        .collect();
    let excerpt = lines.get(more.len()).is_some_and(|line| {
        let text = line.text.trim_start();
        let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
        rest.len() < text.len() && rest.trim_start().starts_with('|')
    });
    if excerpt { more } else { Vec::new() }
}

/// `after` 是 Ruby 位置之后的 `:in '方法'` 时返回其后的说明，调用栈中只有方法名的一层为 `None`。
fn ruby_frame(after: &str) -> Option<Option<&str>> {
    let rest = after.strip_prefix(":in ")?;
    if !rest.starts_with(['`', '\'']) {
        return None;
    }
    Some(rest.split_once("': ").map(|(_, message)| message.trim()))
}

/// 按位置前后的文字 `before`、`after` 和段落中的级别行 `header` 决定级别和说明，说明为 `None` 时
/// 使用通用说明。
fn describe<'a>(
    before: &'a str,
    after: &'a str,
    header: Option<(Severity, &'a str)>,
) -> (Severity, Option<&'a str>) {
    // 紧接位置的括号、引号等是它的收尾，隔开空白之后的引号属于说明（`: "os" imported`）。只剩收尾
    // 符号或指令偏移（`+0x1d`）时不是说明。
    let rest = after
        .trim_start_matches([':', ')', ']', ',', '\'', '"'])
        .trim_start_matches([':', '-', ' ', '\t'])
        .trim_end();
    if !rest.starts_with('+') && rest.contains(char::is_alphabetic) {
        if let Some((severity, message)) = severity_prefix(rest) {
            let header = header.map(|(_, message)| message);
            return (severity, Some(message).filter(|m| !m.is_empty()).or(header));
        }
        let own = severity_prefix(before.trim_start());
        return (own.map_or(Severity::Error, |(s, _)| s), Some(rest));
    }
    match header {
        Some((severity, message)) => (severity, Some(message).filter(|m| !m.is_empty())),
        None => (Severity::Error, None),
    }
}

/// `text` 以级别词（`error`、`fatal error`、`warning`、`note`、`help`、`info`，不分大小写）开头
/// 时返回级别和其后的说明：去掉级别词之后的 `[编号]`、` 编号` 和冒号。
fn severity_prefix(text: &str) -> Option<(Severity, &str)> {
    const WORDS: [(&str, Severity); 6] = [
        ("fatal error", Severity::Error),
        ("error", Severity::Error),
        ("warning", Severity::Warning),
        ("note", Severity::Information),
        ("help", Severity::Information),
        ("info", Severity::Information),
    ];
    let starts = |word: &str| {
        text.get(..word.len())
            .is_some_and(|h| h.eq_ignore_ascii_case(word))
    };
    let &(word, severity) = WORDS.iter().find(|(word, _)| starts(word))?;
    let mut rest = &text[word.len()..];
    if let Some(code) = rest.strip_prefix('[') {
        rest = code.split_once(']')?.1;
    }
    let message = match rest.strip_prefix(':') {
        Some(message) => message,
        None => {
            let (code, message) = rest.strip_prefix(' ')?.split_once(':')?;
            if code.is_empty() || code.contains(char::is_whitespace) {
                return None;
            }
            message
        }
    };
    Some((severity, message.trim()))
}

/// `text` 是 Python 的异常行（`ValueError: x`、`KeyboardInterrupt`）时返回级别和去掉行尾空白的
/// 整行：异常名以 `Warning` 结尾时为警告，以 `Error`、`Exception`、`Interrupt`、`Exit` 结尾时为
/// 错误。
fn exception(text: &str) -> Option<(Severity, &str)> {
    let text = text.trim_end();
    let name = text.split(':').next()?;
    let valid = !name.starts_with(|c: char| c.is_ascii_digit())
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.'));
    let short = name
        .rsplit('.')
        .next()
        .filter(|short| valid && !short.is_empty())?;
    if short.ends_with("Warning") {
        Some((Severity::Warning, text))
    } else {
        let errors = ["Error", "Exception", "Interrupt", "Exit"];
        errors
            .iter()
            .any(|end| short.ends_with(end))
            .then_some((Severity::Error, text))
    }
}

/// 返回 `text` 中第一个起始格不小于 `cell` 的字符的字节偏移，没有时为文字末尾。
fn byte_at(text: &str, cell: usize) -> usize {
    let mut col = 0;
    for ((at, _), (_, width)) in text.char_indices().zip(char_cells(text)) {
        if col >= cell {
            return at;
        }
        col += width;
    }
    text.len()
}

/// 命令行中程序的名字（不含目录），用作诊断的来源，跳过开头的环境变量赋值。
fn program(command: &str) -> Option<String> {
    let word = command
        .split_whitespace()
        .find(|word| !word.contains('='))?;
    let name = word.rsplit(['/', '\\']).next()?.trim_matches(['"', '\'']);
    (!name.is_empty()).then(|| name.to_owned())
}

/// 返回第 `line` 行上报错位置的范围（列按 Unicode 标量计）：写了列时从该列到所在词的末尾（至少
/// 一个字符），没写列时从第一个非空字符到行尾。
fn spot_range(text: &impl Lines, line: usize, col: Option<usize>) -> Range {
    let at = |character| Position { line, character };
    if line >= text.line_count() {
        return Range {
            start: at(0),
            end: at(0),
        };
    }
    let len = text.line_len(line);
    let prefix = text.line_prefix(line, LINE_PREFIX);
    let chars = prefix.slice().chars();
    let (start, end) = match col {
        None => (
            chars.take_while(|c| c.is_whitespace()).count().min(len),
            len,
        ),
        Some(col) => {
            let col = col.min(len);
            let word = (chars.skip(col))
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .count();
            (col, (col + word.max(1)).min(len))
        }
    };
    Range {
        start: at(start),
        end: at(end),
    }
}
