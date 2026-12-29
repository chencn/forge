//! 由已关联的语言服务器格式化、全文修复（`source.fixAll`）文档，或在保存时整理导入
//! （`source.organizeImports`）。
//!
//! 格式化和修复仅在未配置外部命令、无代码插件格式化该语言，项目中也没有使用其他工具的迹象时使用，
//! 整理导入只由语言服务器执行。
//! 请求、超时与结果应用接入统一的 [`Running`] 队列，手动调用与保存时自动执行共用同一套状态机。

use std::ops::Range;
use std::sync::Arc;

use winc_config::plugin::Server;
use winc_core::Indent;
use winc_lsp::{
    Capabilities, CodeAction, Formatting, InteractiveRequest, InteractiveResponse,
    PositionEncoding, Request, RequestError, Response, SyncKind, WorkspaceEdit,
};

use super::*;
use crate::app::lsp::ServerKey;
use crate::app::lsp::actions::actions_request;
use crate::app::lsp::edits::changes;

/// 全文修复的代码操作类别。
pub(super) const FIX_ALL: &str = "source.fixAll";
/// 整理导入的代码操作类别。
const ORGANIZE_IMPORTS: &str = "source.organizeImports";

/// 返回由语言服务器执行 `task` 时的第一步。
pub(super) fn task_step(task: Task) -> LspTaskStep {
    match task {
        Task::Format => LspTaskStep::Format,
        Task::Fix => LspTaskStep::Source(FIX_ALL),
    }
}

/// 语言服务器 `server` 是否就是命令行工具 `tool`，或自己会按该工具的配置处理：`known` 中有同名
/// 或以其名称开头的服务器声明了该工具。
fn runs_tool(known: &[Arc<Server>], server: &str, tool: &str) -> bool {
    let server = server.to_ascii_lowercase();
    let tool = tool.to_ascii_lowercase();
    server.contains(&tool)
        || tool == "swift-format" && server.starts_with("sourcekit-lsp")
        || known.iter().any(|known| {
            server.starts_with(&known.name.to_ascii_lowercase())
                && known
                    .tools
                    .iter()
                    .any(|own| own.eq_ignore_ascii_case(&tool))
        })
}

/// 等待语言服务器应答的格式化或全文修复请求。
pub(super) struct LspCall {
    /// 任务在 `FormatState` 与 `Feature::FormatTask` 之间的唯一标识。
    pub(super) token: u64,
    /// 当前负责该请求的服务器显示名（用于状态栏与超时提示）。
    pub(super) tool: String,
    /// 应答的时限：保存时为 [`SAVE_TIMEOUT`]，手动触发为 [`TIMEOUT`]。
    pub(super) timeout: Duration,
}

impl App {
    /// 是否需要在保存前整理文档 `id` 的导入，`project` 是项目设置。
    ///
    /// 条件是：开启了「整理导入」（项目设置优先），该语言没有被排除，且有已就绪的语言服务器声明了
    /// 整理导入。只由已在运行的服务器修改这一个文档，不运行项目指定的程序，由项目设置开启时不询问。
    pub(super) fn organizes_on_save(&self, project: Option<&Config>, id: DocumentId) -> bool {
        let Some(doc) = self.editor.document(id) else {
            return false;
        };
        let switch = |config: &Config| config.organize_imports_on_save;
        project.and_then(switch).or(switch(&self.config)) == Some(true)
            && !self.excluded_on_save(project, doc.highlighter.language().id)
            && (self.lsp_task_server(LspTaskStep::Source(ORGANIZE_IMPORTS), id, false, |_| true))
                .is_some()
    }

    /// 保存前整理文档 `id` 的导入，返回保存流程是否由此任务（或文档已有的任务）继续。
    /// 不需要或无法整理时返回 `false`。
    pub(super) fn organize_imports(&mut self, id: DocumentId) -> bool {
        let project = self.project_format();
        if !self.organizes_on_save(project.as_ref(), id) {
            return false;
        }
        if self.join_task(id, true) {
            return true;
        }
        let source = (self.editor.document(id)).and_then(|doc| doc.format_source().ok());
        source.is_some_and(|sent| {
            let step = LspTaskStep::Source(ORGANIZE_IMPORTS);
            self.start_lsp_task(step, id, sent, true, None, None)
        })
    }

    /// 应用整理导入的结果 `result`（基于快照 `source`），之后继续保存流程。
    pub(super) fn imports_organized(
        &mut self,
        id: DocumentId,
        source: RunningSource,
        result: Result<FormatOutput, FormatError>,
    ) {
        let note = match (source, result) {
            (RunningSource::Rope(sent), Ok(FormatOutput::Rope(done))) => {
                let (tool, count) = (done.tool.as_str(), done.lines);
                let applied = self.apply_formatted(id, &sent, done.changes);
                (applied && count > 0)
                    .then(|| t!("format-organize-note", tool = tool, count = count))
            }
            (_, Err(FormatError::Failed(error))) => {
                Some(t!("format-organize-failed", error = error))
            }
            _ => None,
        };
        self.format.notes.extend(note.map(|note| (id, note)));
        self.format_or_save(id);
    }

    /// 返回第一个可以对文档 `id` 执行 `step`、且名称符合 `fits` 的已就绪服务器，没有时返回 `None`。
    /// `selection` 为 `true` 时只格式化选中部分。
    fn lsp_task_server(
        &self,
        step: LspTaskStep,
        id: DocumentId,
        selection: bool,
        fits: impl Fn(&str) -> bool,
    ) -> Option<ServerKey> {
        let doc = self.editor.document(id)?;
        if doc.in_provisional() || (step != LspTaskStep::Format && selection) {
            return None;
        }
        let dirty = doc.is_dirty();
        self.lsp_find_in(id, |key, caps| {
            (supports(caps, step, selection, dirty) && fits(&key.name())).then(|| key.clone())
        })
    }

    /// 尝试把文档 `id`（原快照为 `sent`）的 `step`（格式化，或查询全文修复、整理导入的操作）交给
    /// 已就绪且声明了对应能力的语言服务器处理。返回 `true` 表示已入队并发出请求，`false` 表示无可用
    /// 服务器。
    ///
    /// `selected` 是只格式化的部分的字符偏移，给出 `only` 时只交给该服务器。
    pub(super) fn start_lsp_task(
        &mut self,
        step: LspTaskStep,
        id: DocumentId,
        sent: Rope,
        save: bool,
        selected: Option<Range<usize>>,
        only: Option<ServerKey>,
    ) -> bool {
        let selection = selected.is_some();
        let server = (only.clone()).or_else(|| self.lsp_task_server(step, id, selection, |_| true));
        let Some(tool) = server.map(|key| key.name()) else {
            return false;
        };
        let dirty = self.editor.document(id).is_some_and(|doc| doc.is_dirty());
        let supported = move |caps: &Capabilities| supports(caps, step, selection, dirty);

        self.format.next_lsp_token += 1;
        let token = self.format.next_lsp_token;
        let sent_ok = match step {
            LspTaskStep::Format => {
                let tab_size = self.editor.tab_width;
                self.send_lsp_task(only, id, token, step, move |doc, caps| {
                    supported(caps).then_some(())?;
                    let rope = doc.text().rope()?;
                    let range = match &selected {
                        Some(chars) => Some(winc_lsp::Range {
                            start: caps.encoding.position(rope, chars.start)?,
                            end: caps.encoding.position(rope, chars.end)?,
                        }),
                        None => None,
                    };
                    let options = Formatting {
                        range,
                        tab_size: doc.indent_size(tab_size),
                        insert_spaces: matches!(doc.indent(), Indent::Spaces(_)),
                    };
                    Some(Request::Interactive(InteractiveRequest::Format(options)))
                })
            }
            LspTaskStep::Source(kind) | LspTaskStep::ResolveSource(kind) => {
                self.send_lsp_task(only, id, token, step, move |doc, caps| {
                    supported(caps).then_some(())?;
                    let rope = doc.text().rope()?;
                    actions_request(doc, caps, 0..rope.len_chars(), Some(kind), save)
                })
            }
        };
        if !sent_ok {
            return false;
        }

        let timeout = if save { SAVE_TIMEOUT } else { TIMEOUT };
        self.format.running.push(Running {
            id,
            task: match step {
                LspTaskStep::Format => Task::Format,
                _ => Task::Fix,
            },
            organize: step == LspTaskStep::Source(ORGANIZE_IMPORTS),
            source: RunningSource::Rope(sent),
            save,
            partial: selection,
            started: Instant::now(),
            shown: false,
            cancel: Cancel::default(),
            call: None,
            lsp: Some(LspCall {
                token,
                tool,
                timeout,
            }),
        });
        true
    }

    /// 发出任务 `token` 的请求：给出 `only` 时只交给该服务器，否则交给第一个能处理的。
    fn send_lsp_task(
        &mut self,
        only: Option<ServerKey>,
        id: DocumentId,
        token: u64,
        step: LspTaskStep,
        make: impl Fn(&winc_editor::Document, &Capabilities) -> Option<Request> + 'static,
    ) -> bool {
        match only {
            Some(key) => self.request_lsp_format_task_to(id, key, token, step, make),
            None => self.request_lsp_format_task(id, token, step, make),
        }
    }

    /// 后台选择工具之后，尝试由已就绪的语言服务器执行任务 `launch`，返回任务是否已处理。
    ///
    /// 项目中有使用预设工具的迹象（`launch.sign`，如 `.prettierrc`）时，只交给以它为自己工具的
    /// 服务器，没有这样的服务器时返回 `false`。
    pub(super) fn launch_lsp(&mut self, launch: &Launch) -> bool {
        let (id, step) = (launch.id, task_step(launch.task));
        let selected = launch.range.as_ref().map(FormatRange::chars);
        // Windows 上程序的文件名带扩展名，如 `eslint.cmd`。
        let sign = launch
            .sign
            .as_deref()
            .map(|tool| Path::new(tool).with_extension(""));
        let sign = sign.as_deref().and_then(Path::to_str);
        let known = self.lsp_choices();
        let server = self.lsp_task_server(step, id, selected.is_some(), |server| {
            sign.is_none_or(|tool| runs_tool(&known, server, tool))
        });
        let Some(server) = server else {
            return false;
        };
        // 选择工具期间文档可能已修改，请求针对当前内容。
        let Some(doc) = self.editor.document(id) else {
            return false;
        };
        let Ok(sent) = doc.format_source() else {
            return false;
        };
        // 选中的部分按修改前的内容记录，修改后不再对应。
        if selected.is_some()
            && !matches!(&launch.source, LaunchSource::Rope(before) if *before == sent)
        {
            if launch.save {
                self.save_step_done(launch.task, id, None);
            } else {
                self.flash(t!("format-modified-during", task = launch.task.key()));
            }
            return true;
        }
        let only = sign.is_some().then_some(server);
        self.start_lsp_task(step, id, sent, launch.save, selected, only)
    }

    /// 处理语言服务器对格式化或全文修复任务 `token` 的应答。
    pub(in crate::app) fn lsp_format_task_answered(
        &mut self,
        key: ServerKey,
        token: u64,
        step: LspTaskStep,
        encoding: PositionEncoding,
        result: Result<Response, RequestError>,
    ) {
        let Some(at) = (self.format.running.iter())
            .position(|r| r.lsp.as_ref().is_some_and(|c| c.token == token))
        else {
            return;
        };
        let tool = key.name();
        if let Some(call) = self.format.running[at].lsp.as_mut() {
            call.tool.clone_from(&tool);
        }
        let id = self.format.running[at].id;
        let task = self.format.running[at].task;
        let save = self.format.running[at].save;
        let timeout_secs = self.format.running[at]
            .lsp
            .as_ref()
            .map_or(SAVE_TIMEOUT.as_secs(), |c| c.timeout.as_secs());
        let RunningSource::Rope(sent) = &self.format.running[at].source else {
            return;
        };
        let sent = sent.clone();

        match (step, result) {
            (
                LspTaskStep::Format,
                Ok(Response::Interactive(InteractiveResponse::Format(edits))),
            ) => {
                self.format.running[at].lsp = None;
                let line_ending = self
                    .editor
                    .document(id)
                    .map_or(LineEnding::Lf, |d| d.line_ending);
                let outcome = match changes(&sent, encoding, line_ending, edits) {
                    Some(changes) => Ok(FormatOutput::Rope(formatted_from_changes(changes, tool))),
                    None => Err(lsp_task_failed(Task::Format)),
                };
                self.formatting_done(id, outcome);
            }
            (
                LspTaskStep::Source(kind),
                Ok(Response::Interactive(InteractiveResponse::Actions(actions))),
            ) => {
                let can_resolve = self
                    .lsp_server_caps(&key)
                    .is_some_and(|caps| caps.interactive.resolve_action);
                let Some(action) = pick_action(actions, kind, can_resolve) else {
                    self.format.running[at].lsp = None;
                    let clean = Formatted {
                        changes: Vec::new(),
                        lines: 0,
                        tool,
                    };
                    self.formatting_done(id, Ok(FormatOutput::Rope(clean)));
                    return;
                };
                if action.needs_resolve() {
                    let unchanged = self
                        .editor
                        .document(id)
                        .and_then(|d| d.text().rope())
                        .is_some_and(|r| *r == sent);
                    if unchanged
                        && self.request_lsp_format_task_to(
                            id,
                            key.clone(),
                            token,
                            LspTaskStep::ResolveSource(kind),
                            move |_, caps| {
                                caps.interactive.resolve_action.then(|| {
                                    Request::Interactive(InteractiveRequest::ResolveAction(
                                        Box::new(action.clone()),
                                    ))
                                })
                            },
                        )
                    {
                        return;
                    }
                    self.format.running[at].lsp = None;
                    let outcome = if !unchanged {
                        // 查询期间文档已被编辑：交由 `formatting_done` 统一判定版本变化。
                        Ok(FormatOutput::Rope(Formatted {
                            changes: Vec::new(),
                            lines: 0,
                            tool,
                        }))
                    } else {
                        Err(lsp_task_failed(Task::Fix))
                    };
                    self.formatting_done(id, outcome);
                    return;
                }
                self.apply_lsp_fix_edit(at, &key, encoding, &sent, action.edit);
            }
            (
                LspTaskStep::ResolveSource(kind),
                Ok(Response::Interactive(InteractiveResponse::ResolvedAction(action))),
            ) => {
                let eligible = action.disabled.is_none()
                    && action
                        .kind
                        .as_deref()
                        .is_none_or(|k| winc_lsp::code_action_kind_within(k, kind));
                let edit = eligible.then_some(action.edit).flatten();
                self.apply_lsp_fix_edit(at, &key, encoding, &sent, edit);
            }
            (_, Err(RequestError::Closed)) if save => {
                self.format.running[at].lsp = None;
                self.formatting_done(id, Err(FormatError::Cancelled));
            }
            (_, Err(error)) => {
                self.format.running[at].lsp = None;
                let err = match error {
                    RequestError::Timeout => FormatError::Failed(t!(
                        "format-timeout",
                        tool = tool.as_str(),
                        count = timeout_secs
                    )),
                    RequestError::Server(err) if !err.message.trim().is_empty() => {
                        FormatError::Failed(err.message)
                    }
                    _ => lsp_task_failed(task),
                };
                self.formatting_done(id, Err(err));
            }
            _ => {
                self.format.running[at].lsp = None;
                self.formatting_done(id, Err(lsp_task_failed(task)));
            }
        }
    }

    /// 提取并应用代码操作（直接返回或延迟解析后）的编辑结果。
    fn apply_lsp_fix_edit(
        &mut self,
        at: usize,
        key: &ServerKey,
        encoding: PositionEncoding,
        sent: &Rope,
        edit: Option<WorkspaceEdit>,
    ) {
        let id = self.format.running[at].id;
        let tool = key.name();
        self.format.running[at].lsp = None;
        let outcome = match self.extract_fix_changes(id, key, encoding, sent, edit) {
            Some(changes) => Ok(FormatOutput::Rope(formatted_from_changes(changes, tool))),
            None => Err(lsp_task_failed(Task::Fix)),
        };
        self.formatting_done(id, outcome);
    }

    /// 从代码操作的 `WorkspaceEdit` 中提取作用于文档 `id` 原快照 `sent` 的修改。
    /// 涉及文件重命名/删除、其他文件或落后于已同步版本的编辑时拒绝。
    fn extract_fix_changes(
        &self,
        id: DocumentId,
        key: &ServerKey,
        encoding: PositionEncoding,
        sent: &Rope,
        edit: Option<WorkspaceEdit>,
    ) -> Option<Vec<Change>> {
        let Some(edit) = edit else {
            return Some(Vec::new());
        };
        let doc = self.editor.document(id)?;
        // 请求在途期间用户已修改或重载了文档：交回空修改，由 `apply_formatted` 统一按并发修改收尾，
        // 避免误报「无法应用语言服务器的修改」。
        if doc.text().rope() != Some(sent) {
            return Some(Vec::new());
        }
        if edit.resource_operations {
            return None;
        }
        if edit.documents.is_empty() {
            return Some(Vec::new());
        }
        if !edit
            .documents
            .iter()
            .all(|item| self.lsp_edit_targets_doc(key, id, &item.uri, item.version))
        {
            return None;
        }
        let line_ending = doc.line_ending;
        if edit.documents.len() == 1 {
            let only = edit.documents.into_iter().next()?;
            return changes(sent, encoding, line_ending, only.edits);
        }
        let mut scratch = sent.clone();
        for item in edit.documents {
            let step = changes(&scratch, encoding, line_ending, item.edits)?;
            for change in step {
                let end = change.start + change.removed.chars().count();
                scratch.remove(change.start..end);
                if !change.inserted.is_empty() {
                    scratch.insert(change.start, &change.inserted);
                }
            }
        }
        let (old, new) = (sent.to_string(), scratch.to_string());
        Some(if old == new {
            Vec::new()
        } else {
            winc_core::diff::line_changes(&old, &new)
        })
    }

    /// 取消仍在等待语言服务器应答的格式化/修复请求。
    pub(super) fn cancel_lsp_call(&mut self, call: Option<LspCall>) {
        if let Some(call) = call {
            let _ = self.lsp_format_task_cancel(call.token);
        }
    }

    /// 检查等待语言服务器的格式化/修复请求是否超时或已脱离会话，返回下一个时限。
    pub(super) fn lsp_calls_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        let mut expired = Vec::new();
        let mut orphaned = Vec::new();
        let waiting_tokens: Vec<u64> = self
            .format
            .running
            .iter()
            .filter_map(|r| r.lsp.as_ref().map(|c| c.token))
            .filter(|&token| self.lsp_format_task_waiting(token))
            .collect();

        for running in &mut self.format.running {
            let Some(call) = running.lsp.as_ref() else {
                continue;
            };
            if !waiting_tokens.contains(&call.token) {
                orphaned.extend(
                    running
                        .lsp
                        .take()
                        .map(|_| (running.id, running.task, running.save)),
                );
                continue;
            }
            let at = running.started + call.timeout;
            if now >= at {
                expired.extend(running.lsp.take().map(|c| (running.id, c)));
            } else {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }

        for (id, task, save) in orphaned {
            let err = if save {
                FormatError::Cancelled
            } else {
                lsp_task_failed(task)
            };
            self.formatting_done(id, Err(err));
        }
        for (id, mut call) in expired {
            if let Some(key) = self.lsp_format_task_cancel(call.token) {
                call.tool = key.name();
            }
            let count = call.timeout.as_secs();
            let error = t!("format-timeout", tool = call.tool.as_str(), count = count);
            self.formatting_done(id, Err(FormatError::Failed(error)));
        }
        next
    }
}

/// 返回语言服务器执行 `task` 失败时的统一错误。
fn lsp_task_failed(task: Task) -> FormatError {
    let message = match task {
        Task::Format => t!("lsp-format-failed"),
        Task::Fix => t!("lsp-edit-failed"),
    };
    FormatError::Failed(message.to_owned())
}

/// 能力为 `caps` 的服务器能否执行 `step`。`selection` 为 `true` 时只格式化选中部分，`dirty` 表示
/// 文档有未保存的修改。
///
/// 不接收增量同步（`SyncKind::None`）的服务器仅知晓磁盘内容，存在未保存修改时不得接管，
/// 避免用旧磁盘内容的编辑覆盖用户尚未落盘的修改。
fn supports(caps: &Capabilities, step: LspTaskStep, selection: bool, dirty: bool) -> bool {
    (caps.sync.change != SyncKind::None || !dirty)
        && match step {
            LspTaskStep::Format if selection => caps.interactive.range_formatting,
            LspTaskStep::Format => caps.interactive.formatting,
            LspTaskStep::Source(kind) | LspTaskStep::ResolveSource(kind) => {
                caps.interactive.offers_action(kind)
            }
        }
}

/// 从服务器返回的候选列表中挑选一条类别 `kind` 的操作：优先取类别恰为 `kind` 的操作，
/// 其次取第一条带编辑或支持延迟解析的子类别操作。只带命令的操作不适用，命令的修改范围无法预先检查。
fn pick_action(mut actions: Vec<CodeAction>, kind: &str, can_resolve: bool) -> Option<CodeAction> {
    let idx = actions
        .iter()
        .position(|a| a.edits_within(kind, can_resolve) && a.kind.as_deref() == Some(kind))
        .or_else(|| (actions.iter()).position(|a| a.edits_within(kind, can_resolve)))?;
    Some(actions.swap_remove(idx))
}
