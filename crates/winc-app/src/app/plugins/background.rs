//! 处理后台插件命令的输出与完成事件。

use std::ops::Range;

use winc_config::Json;
use winc_config::plugin::{CommandOutput, CommandStdin};
use winc_editor::shell::{BackgroundExit, Cancel, Kept, PLUGIN_TEXT_LIMIT};

use super::logs::LiveOutput;
use super::problems::{PluginProblemRun, PluginProblemsResult};
use super::save_commands::SaveRunKey;
use super::*;

mod open;
pub(super) use open::remote_contained_with;

/// `output` 为 `notify` 或 `popup` 的命令成功时显示的输出长度上限（4 KiB，与失败时相同）。
const NOTIFY_TAIL: usize = 4096;

/// 失败通知中显示的输出末尾的行数。
const FAILURE_LINES: usize = 3;

pub(in crate::app) enum Destination {
    Notify {
        /// 成功的通知中是否带命令标题。
        title: bool,
    },
    /// 在启动命令的编辑区中显示输出。
    Popup(Popup),
    Edit(Edit),
    NewDocument(Option<String>),
    Clipboard,
    Open {
        base: PathBuf,
        relative: String,
    },
    /// 打开输出所指的文件夹，值是命令的工作目录。
    OpenFolder(PathBuf),
}

/// 命令启动时的文档、版本和选区，输出到达时用来确认卡片仍然属于同一处。
pub(in crate::app) struct Popup {
    id: DocumentId,
    revision: u64,
    selection: Selection,
}

pub(in crate::app) struct Edit {
    id: DocumentId,
    revision: u64,
    range: Range<usize>,
    caret: EditCaret,
    trim_break: bool,
}

/// 命令启动时记录替换后的选区方向，或整篇替换时要恢复的行列。
enum EditCaret {
    End,
    Select { backward: bool },
    Restore { line: usize, column: usize },
}

pub(in crate::app) struct BackgroundCommand {
    pub(in crate::app) input: Vec<u8>,
    pub(in crate::app) destination: Destination,
    /// 本次运行用到的机密值，失败通知与诊断中出现时遮盖。
    pub(in crate::app) mask: Vec<String>,
    pub(in crate::app) save_run: Option<SaveRunKey>,
    /// 不经 shell 直接启动的程序，参数、环境与工作目录取自运行配置。为 `None` 时由 shell
    /// 执行命令行。
    pub(in crate::app) program: Option<String>,
    /// 开始运行时登记的运行状态，尚未开始时为默认值。
    pub(in crate::app) started: StartedRun,
}

/// 后台命令开始运行时登记的运行编号、所属插件、取消句柄和运行途中的输出。
#[derive(Debug, Clone, Default)]
pub(in crate::app) struct StartedRun {
    pub(in crate::app) run: u64,
    pub(in crate::app) plugin: String,
    /// 命令的完整标识。
    pub(in crate::app) command: String,
    pub(in crate::app) cancel: Cancel,
    pub(in crate::app) live: LiveOutput,
    /// 有了待写入输出记录的行时用来通知本窗口，测试中为 `None`。
    pub(in crate::app) wake: Option<crate::winc::WindowProxy>,
}

impl StartedRun {
    /// 返回交给后台命令的输出回调：读到的输出存入运行途中的输出，有了待写入的行时通知本窗口
    /// 取走。
    pub(in crate::app) fn on_output(&self) -> impl Fn(usize, &[u8]) + Send + Sync + 'static {
        let (live, wake) = (self.live.clone(), self.wake.clone());
        move |pipe, data| {
            if live.push(pipe, data)
                && let Some(wake) = &wake
            {
                let _ = wake.send_event(UserEvent::PluginCommandOutput);
            }
        }
    }
}

enum Effect {
    None,
    /// 成功时在通知中显示的标准输出末尾，没有输出时为空。
    Notify {
        output: String,
        title: bool,
    },
    /// 在编辑区显示的标准输出，没有输出时为空。
    Popup {
        popup: Popup,
        text: String,
    },
    Edit {
        edit: Box<Edit>,
        text: String,
    },
    NewDocument {
        language: Option<String>,
        text: String,
    },
    Clipboard(String),
    Open(open::OutputFile),
    /// 要打开的文件夹，或不能打开的原因。
    OpenFolder(Result<PathBuf, String>),
}

/// 一次后台插件命令的输出、诊断和后续操作。
pub(crate) struct PluginCommandFinished {
    title: String,
    /// 本窗口内的运行编号。
    run: u64,
    /// 所属插件的标识。
    plugin: String,
    /// 命令的完整标识。
    command: String,
    /// 运行是否被停止。
    stopped: bool,
    /// 写入插件输出记录的结束一行：结束时间和结束方式。
    end: String,
    /// 失败时的结束方式，与输出记录中的写法相同。
    status: String,
    /// 失败时输出末尾的几行，没有输出时为空。成功时为 `None`。
    failure: Option<String>,
    problems: Option<PluginProblemsResult>,
    effect: Effect,
    save_run: Option<SaveRunKey>,
}

impl PluginCommandFinished {
    pub(crate) fn take_save_run(&mut self) -> Option<SaveRunKey> {
        self.save_run.take()
    }
}

impl std::fmt::Debug for PluginCommandFinished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginCommandFinished")
            .field("title", &self.title)
            .finish_non_exhaustive()
    }
}

impl Destination {
    pub(in crate::app) fn from_command(
        output: &CommandOutput,
        (doc, active): (Option<&winc_editor::Document>, Option<DocumentId>),
        (base, dir): (&Path, &Path),
        expand: impl FnOnce(&str) -> Option<String>,
    ) -> Result<Self, &'static str> {
        let edit = |doc: Option<&winc_editor::Document>| {
            let doc = doc.ok_or(t!("settings-plugin-command-document-required"))?;
            if let Some(reason) = doc.readonly_reason() {
                return Err(reason);
            }
            let (range, caret, trim_break) = match output {
                CommandOutput::ReplaceSelection | CommandOutput::ReplaceSelectionAndKeep => {
                    let range = doc.selection.range();
                    if range.is_empty() {
                        return Err(t!("settings-plugin-command-selection-required"));
                    }
                    let last = doc.text().substring(range.end - 1, range.end);
                    let caret = if matches!(output, CommandOutput::ReplaceSelectionAndKeep) {
                        EditCaret::Select {
                            backward: doc.selection.head == range.start,
                        }
                    } else {
                        EditCaret::End
                    };
                    (range, caret, trailing_break(&last).is_none())
                }
                CommandOutput::Insert => {
                    let at = doc.selection.head;
                    (at..at, EditCaret::End, true)
                }
                _ => {
                    let head = doc.selection.head;
                    let line = doc.text().line_of(head);
                    let column = head - doc.text().line_start(line);
                    (
                        0..doc.text().end_pos(),
                        EditCaret::Restore { line, column },
                        false,
                    )
                }
            };
            Ok(Self::Edit(Edit {
                id: doc.id,
                revision: doc.revision,
                range,
                caret,
                trim_break,
            }))
        };
        Ok(match output {
            CommandOutput::Notify => Self::Notify { title: true },
            CommandOutput::NotifyPlain => Self::Notify { title: false },
            // 命令不是从当前的文本编辑区启动时，输出改用通知显示。
            CommandOutput::Popup => match doc.filter(|doc| active == Some(doc.id)) {
                Some(doc) => Self::Popup(Popup {
                    id: doc.id,
                    revision: doc.revision,
                    selection: doc.selection,
                }),
                None => Self::Notify { title: true },
            },
            CommandOutput::NewDocument { language } => Self::NewDocument(language.clone()),
            CommandOutput::Clipboard => Self::Clipboard,
            CommandOutput::OpenFolder => Self::OpenFolder(dir.to_path_buf()),
            CommandOutput::Open { path } => {
                let relative = expand(path)
                    .filter(|path| winc_config::plugin::relative_path(path).is_some())
                    .ok_or(t!("settings-plugin-command-output-path"))?;
                Self::Open {
                    base: base.to_path_buf(),
                    relative,
                }
            }
            CommandOutput::ReplaceSelection
            | CommandOutput::ReplaceSelectionAndKeep
            | CommandOutput::Insert
            | CommandOutput::ReplaceDocument => {
                return edit(doc);
            }
        })
    }

    /// 返回命令结束后要用到的标准输出：通知和卡片只显示末尾，打开文件不用输出，其余用全部内容。
    pub(in crate::app) fn kept(&self) -> Kept {
        match self {
            Self::Notify { .. } | Self::Popup(_) => Kept::Tail(NOTIFY_TAIL),
            Self::Open { .. } => Kept::Nothing,
            Self::Edit(_) | Self::NewDocument(_) | Self::Clipboard | Self::OpenFolder(_) => {
                Kept::Whole
            }
        }
    }

    /// 返回成功时对按 [`Self::kept`] 保留的输出 `text` 的处理，`cut` 为之前是否还有输出，
    /// `mask` 是要遮盖的机密值。
    fn finish(self, text: String, cut: bool, mask: &[String]) -> Effect {
        match self {
            Self::Notify { title } => {
                let mut output = text.trim().to_owned();
                super::secrets::mask(&mut output, mask, cut);
                Effect::Notify { output, title }
            }
            Self::Popup(popup) => {
                let mut text = text.trim_end().to_owned();
                super::secrets::mask(&mut text, mask, cut);
                Effect::Popup { popup, text }
            }
            Self::Edit(edit) => Effect::Edit {
                edit: Box::new(edit),
                text,
            },
            Self::NewDocument(language) => Effect::NewDocument { language, text },
            Self::Clipboard => Effect::Clipboard(text),
            Self::Open { base, relative } => Effect::Open(open::OutputFile::read(&base, &relative)),
            Self::OpenFolder(dir) => Effect::OpenFolder(open::output_folder(&dir, &text, mask)),
        }
    }
}

/// 结构化输入和普通输入共用文本大小限制。路径与 `${file:path}` 一致，在命令所属主机上使用。
pub(in crate::app) fn command_input(
    stdin: CommandStdin,
    doc: Option<&winc_editor::Document>,
    file: impl FnOnce() -> Option<String>,
) -> Result<Vec<u8>, &'static str> {
    if stdin == CommandStdin::None {
        return Ok(Vec::new());
    }
    let doc = doc.ok_or(t!("settings-plugin-command-document-required"))?;
    let limit = t!("settings-plugin-command-input-too-large");
    let (kind, range, language, text) = if stdin == CommandStdin::CodeBlockJson {
        let rope = doc
            .text()
            .rope()
            .filter(|r| r.len_bytes() <= PLUGIN_TEXT_LIMIT)
            .ok_or(limit)?;
        let source = std::borrow::Cow::<str>::from(rope.slice(..));
        let at = rope.char_to_byte(doc.selection.head.min(rope.len_chars()));
        let block = winc_preview::markdown::syntax::fenced_code_at(&source, at)
            .ok_or(t!("settings-plugin-command-code-block-required"))?;
        let range = rope.byte_to_char(block.range.start)..rope.byte_to_char(block.range.end);
        let language = block
            .language
            .map(|name| winc_syntax::fence(&name).map_or(name, |lang| lang.id.to_owned()));
        ("codeBlock", range, language, block.text)
    } else {
        let range = if stdin.needs_selection() {
            let range = doc.selection.range();
            if range.is_empty() || range.end > doc.text().end_pos() {
                return Err(t!("settings-plugin-command-selection-required"));
            }
            range
        } else {
            0..doc.text().end_pos()
        };
        let text = doc
            .text()
            .text_range(range.start, range.end, PLUGIN_TEXT_LIMIT as u64)
            .ok_or(limit)?;
        if stdin != CommandStdin::SelectionJson {
            return Ok(text.into_bytes());
        }
        (
            "selection",
            range,
            Some(doc.highlighter.language().id.to_owned()),
            text,
        )
    };
    let range = Json::object([
        ("start", code::point(doc.text(), range.start)),
        ("end", code::point(doc.text(), range.end)),
    ]);
    let input = Json::object([
        ("kind", Json::String(kind.to_owned())),
        ("file", file().map_or(Json::Null, Json::String)),
        ("language", language.map_or(Json::Null, Json::String)),
        ("range", range),
        ("text", Json::String(text)),
    ])
    .compact();
    (input.len() <= PLUGIN_TEXT_LIMIT)
        .then(|| input.into_bytes())
        .ok_or(limit)
}

impl BackgroundCommand {
    pub(in crate::app) fn finish(
        self,
        title: String,
        problems: Option<&PluginProblemRun>,
        output: winc_editor::shell::BackgroundOutput,
    ) -> PluginCommandFinished {
        let stopped = output.exit == BackgroundExit::Cancelled;
        let end = super::logs::end_line(&output.exit);
        let status = super::logs::exit_text(&output.exit);
        // 停止的运行只有部分输出，不据此更新诊断。
        let problems = problems.filter(|_| !stopped).map(|run| {
            let mut found = run.finish();
            found.mask(&self.mask);
            found
        });
        // 失败说明的第一行是未翻译的结束方式，其后是输出的最后 4 KiB；先遮盖截断末尾再取最后几行。
        let failure = (output.failure.as_deref()).map(|text| {
            let mut tail = text
                .split_once('\n')
                .map_or("", |(_, tail)| tail)
                .to_owned();
            super::secrets::mask(&mut tail, &self.mask, true);
            let lines: Vec<&str> = (tail.lines().rev())
                .filter(|line| !line.trim().is_empty())
                .take(FAILURE_LINES)
                .collect();
            let lines: Vec<&str> = lines.into_iter().rev().collect();
            lines.join("\n")
        });
        let effect = if failure.is_none() {
            (self.destination).finish(output.stdout, output.cut, &self.mask)
        } else {
            Effect::None
        };
        PluginCommandFinished {
            title,
            run: self.started.run,
            plugin: self.started.plugin,
            command: self.started.command,
            stopped,
            end,
            status,
            failure,
            problems,
            effect,
            save_run: self.save_run,
        }
    }
}

fn trailing_break(text: &str) -> Option<&str> {
    text.strip_suffix("\r\n")
        .or_else(|| text.strip_suffix(['\r', '\n']))
}

fn trim_single_break(text: &mut String) {
    if let Some(trimmed) = trailing_break(text)
        && trailing_break(trimmed).is_none()
    {
        text.truncate(trimmed.len());
    }
}

fn replace_text(
    doc: &mut winc_editor::Document,
    range: Range<usize>,
    text: String,
    caret: EditCaret,
) -> bool {
    let end = || range.start + text.chars().count();
    let after = match caret {
        EditCaret::End => Selection::point(end()),
        EditCaret::Select { backward: false } => Selection::new(range.start, end()),
        EditCaret::Select { backward: true } => Selection::new(end(), range.start),
        EditCaret::Restore { line, column } => {
            let next = ropey::Rope::from_str(&text);
            Selection::point(next.line_col_to_pos(line.min(next.line_count() - 1), column))
        }
    };
    doc.replace_text_range(range, text, after)
}

impl App {
    pub(in crate::app) fn finish_background_plugin_command(&mut self, done: PluginCommandFinished) {
        let running = self.plugin_runtime.command_runs.running.finish(done.run);
        let (text, dropped) = match running.and_then(|running| running.live.take(true)) {
            Some((rest, dropped)) => (format!("{rest}\n{}", done.end), dropped),
            None => (done.end, false),
        };
        self.write_plugin_log(&done.plugin, done.run, &done.title, (&text, dropped));
        self.refresh_plugin_runs();
        self.request_redraw();
        let installed = (!done.stopped && done.failure.is_none()).then(|| done.command.clone());
        let count = done.problems.as_ref().map(PluginProblemsResult::count);
        if let Some(problems) = done.problems {
            self.finish_plugin_problems(problems);
        }
        if done.stopped {
            self.flash(t!("plugin-command-stopped", title = done.title));
        } else if let Some(tail) = done.failure {
            let mut status = done.status;
            if let Some(count) = count.filter(|count| *count > 0) {
                let found = t!("plugin-command-problems-found", count = count);
                status = t!(
                    "settings-plugin-command-failed-problems",
                    status = status,
                    problems = found
                );
            }
            let message = t!(
                "settings-plugin-command-failed",
                title = done.title,
                detail = status
            );
            let tail = (!tail.is_empty()).then_some(tail);
            let action = Some(NoticeAction::PluginLog(done.plugin));
            self.notify_optional(NoticeKind::Error, message, tail, action);
        } else if let Effect::Notify { output, title } = done.effect {
            // 问题匹配器已收集输出时不再重复显示。
            if !output.is_empty() && count.is_none() {
                let message = if title {
                    t!(
                        "settings-plugin-command-output",
                        title = done.title.as_str(),
                        output = output
                    )
                } else {
                    output
                };
                self.notify(NoticeKind::Info, message);
            } else if done.save_run.is_none() {
                self.flash(t!("settings-plugin-command-done", title = done.title));
            }
        } else {
            self.apply_plugin_command_effect(done.effect);
        }
        if let Some(command) = installed {
            self.plugin_command_installed(&command, None);
        }
        #[cfg(test)]
        if let Some(key) = done.save_run {
            self.finish_plugin_save_run(key);
        }
    }

    fn apply_plugin_command_effect(&mut self, effect: Effect) {
        match effect {
            Effect::None | Effect::Notify { .. } => {}
            Effect::Popup { popup, text } => {
                self.show_command_popup((popup.id, popup.revision, popup.selection), text);
            }
            Effect::Edit { edit, mut text } => {
                let Some(doc) = self
                    .editor
                    .document_mut(edit.id)
                    .filter(|doc| doc.revision == edit.revision && !doc.in_provisional())
                else {
                    self.notify(
                        NoticeKind::Warning,
                        t!("settings-plugin-command-document-changed"),
                    );
                    return;
                };
                if let Some(reason) = doc.readonly_reason() {
                    self.notify(NoticeKind::Warning, reason);
                    return;
                }
                if edit.trim_break {
                    trim_single_break(&mut text);
                }
                let text = winc_editor::normalize_newlines(&text, doc.line_ending.as_str());
                if !replace_text(doc, edit.range, text.into_owned(), edit.caret) {
                    self.notify(
                        NoticeKind::Error,
                        t!("settings-plugin-command-output-edit-failed"),
                    );
                    return;
                }
                if self.editor.active().is_some_and(|doc| doc.id == edit.id) {
                    self.relayout();
                    self.ensure_caret_visible();
                    self.reset_blink();
                }
                self.request_redraw();
            }
            Effect::NewDocument { language, text } => {
                let language = match language {
                    Some(id) => {
                        let Some(language) =
                            self.editor.languages().iter().copied().find(|l| l.id == id)
                        else {
                            self.notify(
                                NoticeKind::Error,
                                t!("settings-plugin-command-output-language", language = id),
                            );
                            return;
                        };
                        Some(language)
                    }
                    None => None,
                };
                self.new_file_with_text(text, language);
            }
            Effect::Clipboard(text) => {
                if self.clipboard.set_text(text, false) {
                    self.flash(t!("settings-plugin-command-output-clipboard"));
                } else {
                    self.notify(NoticeKind::Error, t!("editor-paste-clipboard-unavailable"));
                }
            }
            Effect::Open(result) => match result {
                open::OutputFile::Editor(path, opened) => self.open_preloaded_path(&path, *opened),
                open::OutputFile::External(path) => self.open_with_default_app(&path),
                open::OutputFile::Error(message) => self.notify(NoticeKind::Error, message),
            },
            // 窗口中没有打开文件夹时就在本窗口打开，否则在新窗口中打开，不替换当前的文件夹。
            Effect::OpenFolder(Ok(path)) if self.editor.root().is_some() => {
                self.new_window(Some(path));
            }
            Effect::OpenFolder(Ok(path)) => self.switch_folder(&path),
            Effect::OpenFolder(Err(message)) => self.notify(NoticeKind::Error, message),
        }
    }
}

#[cfg(test)]
pub(in crate::app) struct TestBackgroundCommand {
    pub(in crate::app) entry: crate::app::terminal::run::RunEntry,
    pub(in crate::app) command: BackgroundCommand,
    pub(in crate::app) problems: Option<PluginProblemRun>,
}
