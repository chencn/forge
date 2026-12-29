//! 进程的启动、消息的收发、意外退出与空闲回收。

use std::path::Path;

use winc_lsp::{Ended, Incoming, Launch};

use super::messages::{self, Inbound, Parsed, Reason, Request};
use super::place::{self, FileRef};
use super::{targets, *};
use crate::app::plugins::logs::stamped;
use std::collections::HashSet;

/// 核对编辑权限时各自检查的页面数与文档数上限。
pub(super) const MAX_TABS: usize = 1024;

/// 协议版本。
const PROTOCOL: f64 = 1.0;

/// 返回各值都是字符串的参数对象。
pub(super) fn params<const N: usize>(pairs: [(&str, &str); N]) -> Json {
    Json::object(pairs.map(|(key, value)| (key, Json::String(value.to_owned()))))
}

mod broadcast;
mod launch;
pub(super) use broadcast::{Broadcast, Parked};
use broadcast::{Operation, Work};
use launch::Launching;
pub(crate) use launch::{launching_plugins, wait_plugin_launches};

#[cfg(test)]
mod tests;

/// 后台启动进程的结果。
pub(crate) struct CodeStarted {
    plugin: String,
    /// 发起启动时的序号。
    generation: u64,
}

impl std::fmt::Debug for CodeStarted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeStarted")
            .field("plugin", &self.plugin)
            .finish_non_exhaustive()
    }
}

/// 展开 `word` 中的 `${plugin:dir}`。命令先拆成词再代入，插件目录含空格时仍是一个参数。
fn expand(word: &str, folder: &Path) -> String {
    word.replace("${plugin:dir}", &folder.to_string_lossy())
}

/// 返回程序 `program` 的路径：相对路径按 `folder` 解析，其余在用户 shell 的 `PATH` 中查找。
pub(super) fn program_path(
    shell: &winc_editor::shell::Shell,
    folder: Option<&Path>,
    program: &str,
) -> Result<PathBuf, String> {
    #[cfg(windows)]
    let name = winc_config::plugin::windows_program(program);
    #[cfg(windows)]
    let program = name.as_ref();
    if program.contains('/') || (cfg!(windows) && program.contains(['\\', ':'])) {
        let path = PathBuf::from(program);
        let rooted = path.is_absolute()
            || matches!(
                path.components().next(),
                Some(std::path::Component::Prefix(_) | std::path::Component::RootDir)
            );
        if !rooted && let Some(base) = folder {
            return Ok(base.join(path));
        }
        return Ok(path);
    }
    let found = if cfg!(windows) {
        shell.find_exact(program)
    } else {
        shell.find(program)
    };
    found.ok_or_else(|| t!("settings-plugin-code-program-missing", program = program))
}

/// 在后台等待环境并展开程序和参数。
fn launch_command(
    shell: &winc_editor::shell::Shell,
    launch: &CodeLaunch,
) -> Result<std::process::Command, LaunchFailure> {
    let (program, args) = launch.words.split_first().ok_or_else(|| {
        LaunchFailure::Missing(t!("settings-plugin-code-program-missing", program = ""))
    })?;
    let prog = expand(program, &launch.folder);
    let path = program_path(shell, Some(&launch.folder), &prog).map_err(LaunchFailure::Missing)?;
    let mut command = shell.command(&path);
    command
        .args(args.iter().map(|arg| expand(arg, &launch.folder)))
        .current_dir(&launch.folder);
    Ok(command)
}

/// 返回标准错误末尾的最后一行有内容的文字，过长时截短。
fn last_line(tail: &str) -> String {
    let line = (tail.lines().rev())
        .map(str::trim)
        .find(|line| !line.is_empty());
    line.map_or_else(String::new, |line| match line.char_indices().nth(200) {
        Some((end, _)) => format!("{}…", &line[..end]),
        None => line.to_owned(),
    })
}

impl Process {
    /// 按序恢复页面后再投递启动期间的操作。写入队列暂满时保留当前位置。
    fn flush_startup(
        &mut self,
        pages: &super::super::pages::PluginPages,
        grants: &[Permission],
        roots: (Option<&Path>, Option<&Path>),
        now: Instant,
    ) -> Option<Instant> {
        for _ in 0..BATCH {
            let body = if let Some(&id) = self.reopen.front() {
                let Some(page) = pages.get(id).filter(|page| !page.detached()) else {
                    self.reopen.pop_front();
                    continue;
                };
                messages::notification(
                    "winc/pageOpened",
                    targets::opened_params_for(page, grants, roots),
                )
            } else {
                let bytes = self.queue.front()?.bytes;
                if !self.can_write(bytes) {
                    return Some(now + documents::RETRY);
                }
                let message = self.queue.pop_front()?;
                self.queued_bytes -= bytes;
                if !self.write(bytes, message.encode) {
                    self.observe_exit();
                    if self.phase != Phase::Draining {
                        self.phase = Phase::Failed;
                    }
                    return None;
                }
                continue;
            };
            let bytes = body.len();
            if !self.can_write(bytes) {
                return Some(now + documents::RETRY);
            }
            if !self.write(bytes, move || body) {
                self.observe_exit();
                if self.phase != Phase::Draining {
                    self.phase = Phase::Failed;
                }
                return None;
            }
            self.activity = now;
            if let Some(doc) = self.reopen.pop_front() {
                self.opened.insert(doc);
            }
        }
        (!self.reopen.is_empty() || !self.queue.is_empty()).then_some(now)
    }
}

impl App {
    /// 确保插件 `plugin` 的进程在运行：没有时在后台启动，返回是否新启动了进程。
    ///
    /// 新启动时插件已打开的页面回到启动中的状态，并依次排入 `winc/pageOpened`。`force` 为真时
    /// 不理会近期意外退出的次数，用于用户明确要求重新启动。
    ///
    /// # Errors
    ///
    /// 插件不可用，或近期意外退出过多而不再自动启动时返回说明。
    pub(in crate::app) fn code_activate(
        &mut self,
        plugin: &str,
        force: bool,
    ) -> Result<bool, String> {
        let name = self.plugin_display_name(plugin);
        let unavailable = || t!("settings-plugin-code-unavailable", name = name.as_str());
        if self.link.shared.is_plugin_fs_locked(plugin) {
            return Err(unavailable());
        }
        let launch = (self.contributions())
            .and_then(|all| all.code.get(plugin))
            .map(|code| code.launch.clone())
            .ok_or_else(unavailable)?;
        let proxy = self.link.proxy.clone().ok_or_else(unavailable)?;
        let shell = self.format.formatter.shell().clone();
        let now = Instant::now();
        let plugins = self.plugins.as_mut().ok_or_else(unavailable)?;
        if let Some(process) = plugins.code.running.get_mut(plugin) {
            process.observe_exit();
            if process.phase == Phase::Draining {
                return Err(unavailable());
            }
            if matches!(process.phase, Phase::Starting | Phase::Running) {
                process.activity = now;
                return Ok(false);
            }
            self.code_log(plugin, &stamped(t!("plugin-log-stopped")));
            self.code_remove(plugin, false);
        }
        let plugins = self.plugins.as_mut().ok_or_else(unavailable)?;
        let crashes = &mut plugins.code.crashes;
        if force {
            crashes.retain(|(id, _)| id != plugin);
            plugins.code.missing_programs.remove(plugin);
        } else if crashes
            .iter()
            .filter(|(id, at)| id == plugin && now.saturating_duration_since(*at) < EXIT_WINDOW)
            .count()
            >= EXIT_LIMIT
        {
            return Err(t!("settings-plugin-code-loop", name = name));
        }
        let generation = self.plugin_runtime.command_runs.running.next_run();
        let command = launch.words.join(" ");
        let pending = Arc::new(std::sync::OnceLock::new());
        let weak = Arc::downgrade(&pending);
        let mut process = Process::new(now);
        process.generation = generation;
        process.launch = Some(pending);
        process.command.clone_from(&command);
        let mut reopen = Vec::new();
        let mut titles = Vec::new();
        let active = self.plugins.as_ref().map(|p| &p.active);
        for page in self.plugins.as_ref().into_iter().flat_map(|p| {
            p.pages
                .iter()
                .filter(|p| !p.detached() && p.plugin == plugin)
        }) {
            let title = page.file.as_deref().map_or_else(
                || {
                    let target = CodeTarget::Page {
                        plugin: plugin.into(),
                        page: page.page.clone(),
                    };
                    active
                        .map(|a| a.code_title(&target))
                        .unwrap_or("")
                        .to_owned()
                },
                |file| winc_editor::display_name(file).into_owned(),
            );
            titles.push((page.doc, title));
            reopen.push(page.doc);
        }
        self.reset_plugin_pages(plugin, |page| {
            page.view.near_end = None;
            page.view.reveal = None;
            page.size = SentSize::default();
            PageState::Starting
        });
        for (doc, title) in titles {
            if let Some(at) = self.editor.page_index(doc) {
                self.editor.documents[at].title = Some(title);
            }
        }
        process.reopen.extend(reopen);
        let folders = (self.editor.workspace.as_ref())
            .map_or_else(Vec::new, |ws| ws.extra_folders().to_vec());
        let Some(plugins) = self.plugins.as_mut() else {
            return Err(unavailable());
        };
        plugins
            .code
            .begin((self.editor.root(), folders), plugin, process);
        plugins.watch_keys();
        let source = plugins.code.source.clone();
        let started = t!("plugin-log-code-started", command = command);
        self.start_plugin_log(plugin, generation, &started);
        let id = plugin.to_owned();
        let window = self.link.key;
        self.ask_on_quit
            .store(true, std::sync::atomic::Ordering::Relaxed);
        winc_editor::background::spawn_blocking(move || {
            let wake = {
                let (proxy, id) = (proxy.clone(), id.clone());
                move || {
                    let _ = proxy.send_event(UserEvent::CodePlugin(id.clone()));
                }
            };
            if weak.strong_count() == 0 {
                return;
            }
            let command = launch_command(&shell, &launch);
            let guard = Launching {
                window,
                plugin: id.clone(),
                generation,
            }
            .enter();
            if weak.strong_count() != 0 {
                let result = command.and_then(|command| {
                    let icons = nodes::PageIcons::new(launch.folder);
                    Peer::start_with(
                        Launch::Command(command),
                        messages::MAX_MESSAGE,
                        move |body| messages::decode_with_icons(body, &source, &icons),
                        wake,
                    )
                    .map_err(|error| match error.kind() {
                        std::io::ErrorKind::NotFound => LaunchFailure::Missing(error.to_string()),
                        _ => LaunchFailure::Other(error.to_string()),
                    })
                });
                if let Some(slot) = weak.upgrade() {
                    let _ = slot.set(result);
                } else if let Ok(peer) = result {
                    let handle = peer.exit_handle();
                    drop(peer);
                    handle.wait(Duration::from_secs(2));
                }
            }
            drop(guard);
            let started = CodeStarted {
                plugin: id,
                generation,
            };
            let _ = proxy.send_event(UserEvent::CodePluginStarted(Box::new(started)));
        });

        self.request_redraw();
        Ok(true)
    }

    /// 排入或发出给插件 `plugin` 的通知 `method`。插件没有进程时不做什么。
    pub(in crate::app) fn code_send(&mut self, plugin: &str, method: &str, params: Json) {
        let process = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin));
        if let Some(process) = process {
            process.send(messages::notification(method, params), Instant::now());
        }
    }

    /// 把插件 `plugin` 的全部页面显示为已停止，说明为 `message`。
    pub(in crate::app) fn code_fail_pages(&mut self, plugin: &str, message: &str) {
        if self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| p.phase == Phase::Draining)
        {
            return;
        }
        let message = Arc::<str>::from(message);
        if !self
            .reset_plugin_pages(plugin, |_| PageState::Failed(message.clone()))
            .is_empty()
        {
            self.request_redraw();
        }
    }

    /// 报告插件 `plugin` 的进程出了问题：有页面时显示在页面上，没有页面时显示错误通知，
    /// 通知可以打开插件的输出记录。
    pub(super) fn code_failed(&mut self, plugin: &str, message: &str) {
        let shown = (self.plugins.as_ref()).is_some_and(|p| p.pages.any_of(plugin));
        if shown {
            self.code_fail_pages(plugin, message);
            return;
        }
        let action = Some(NoticeAction::PluginLog(plugin.to_owned()));
        self.notify_optional(NoticeKind::Error, message, None, action);
    }

    /// 在插件 `plugin` 的输出记录中写入最近一次启动的各行 `text`。从未启动过时不做什么。
    pub(super) fn code_log(&mut self, plugin: &str, text: &str) {
        let process = (self.plugins.as_ref()).and_then(|p| p.code.running.get(plugin));
        let Some((run, command)) = process
            .filter(|process| process.generation != 0)
            .map(|process| (process.generation, process.command.clone()))
        else {
            return;
        };
        self.write_plugin_log(plugin, run, &command, (text, false));
    }

    /// 后台启动完成：连接进程，发出 `winc/initialize` 和启动前排入的消息。
    pub(in crate::app) fn code_started(&mut self, started: CodeStarted) {
        let CodeStarted { plugin, generation } = started;
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(&plugin))
        else {
            return;
        };
        if process.generation != generation || process.phase != Phase::Starting {
            return;
        }
        let Some(result) = process
            .launch
            .take()
            .and_then(Arc::into_inner)
            .and_then(std::sync::OnceLock::into_inner)
        else {
            return;
        };
        let now = Instant::now();
        let settings = (self.contributions())
            .and_then(|all| all.code.get(&plugin))
            .map(|code| code.settings.clone());
        let name = self.plugin_display_name(&plugin);
        let root = self.editor.root();
        let workspace = place::place(root);
        let folders = workspace::folder_list(&self.extra_folders());
        let window = projects::window_number(self.link.key);
        // 工作区所在主机的连接不正常时，紧接着 `winc/initialize` 告知进程。
        let link = (root.and_then(winc_backend::locate))
            .map(|at| (workspace::Link::of(&at.target), at.target))
            .filter(|(link, _)| !matches!(link, workspace::Link::Connected(_)));
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(&plugin) else {
            return;
        };
        let failed = matches!(result, Err(LaunchFailure::Other(_)));
        if matches!(result, Err(LaunchFailure::Missing(_))) {
            plugins.code.missing_programs.insert(plugin.clone());
        }
        let message = match (result, settings) {
            (Ok(peer), Some(settings)) => {
                let hello = Json::object([
                    ("protocol", Json::Number(PROTOCOL)),
                    ("version", Json::String(winc_version::VERSION.to_owned())),
                    ("capabilities", messages::capabilities()),
                    ("plugin", Json::String(plugin.clone())),
                    (
                        "locale",
                        Json::String(crate::current_locale().tag().to_owned()),
                    ),
                    ("settings", settings.clone()),
                    ("workspace", workspace),
                    ("folders", folders),
                    ("window", window),
                ]);
                let hello = messages::notification("winc/initialize", hello);
                let ready = peer.send(hello)
                    && link.is_none_or(|(link, target)| {
                        peer.send(workspace::connection_changed(&target, link))
                    });
                if !ready {
                    self.code_transport_failed(&plugin);
                    return;
                }
                process.peer = Some(peer);
                process.phase = Phase::Running;
                process.settings = settings;
                process.activity = now;
                plugins.code.missing_programs.remove(&plugin);
                let grants = plugins
                    .active
                    .code
                    .get(&plugin)
                    .map_or(&[][..], |c| &c.grants);
                let roots = super::super::file_pages::editor_roots(&self.editor);
                process.flush_startup(&plugins.pages, grants, roots, now);
                process.flush_outgoing();

                if self.plugins.as_ref().is_some_and(|p| {
                    p.active.code.get(&plugin).is_some_and(|c| {
                        c.follows_any()
                            || p.pages
                                .of_plugin(&plugin)
                                .any(|page| page.preview.is_some())
                    })
                }) {
                    self.editor.watch_plugin_documents(true);
                }
                self.code_wake(&plugin);
                return;
            }
            (Ok(_), None) => {
                t!("settings-plugin-code-unavailable", name = name)
            }
            (Err(LaunchFailure::Missing(reason) | LaunchFailure::Other(reason)), _) => {
                t!(
                    "settings-plugin-code-start-failed",
                    name = name,
                    reason = reason
                )
            }
        };
        self.code_log(&plugin, &stamped(&message));
        self.code_remove(&plugin, failed);
        self.code_failed(&plugin, &message);
    }

    /// 应答插件 `plugin` 在工作线程上执行完的请求，再取出并处理它已发来的消息，一次至多
    /// [`BATCH`] 条，还有剩余时再唤醒一次。有消息在等待读取全文时不取新消息，等待结束后由
    /// [`App::code_tick`] 接着处理。
    pub(in crate::app) fn code_wake(&mut self, plugin: &str) {
        self.take_page_files(plugin);
        self.drain_code(plugin, &mut Work::default());
    }

    fn drain_code(&mut self, plugin: &str, work: &mut Work) {
        if self
            .plugins
            .as_mut()
            .is_some_and(|p| !p.pages.advance_assets(plugin, &mut work.nodes))
        {
            if let Some(proxy) = &self.link.proxy {
                let _ = proxy.send_event(UserEvent::CodePlugin(plugin.to_owned()));
            }
            return;
        }
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        process.observe_exit();
        let generation = process.generation;
        if process.running() {
            self.publish_marks(plugin);
            self.code_take_replies(plugin);
            self.code_take_diffs(plugin);
            self.code_take_openings(plugin);
            self.code_take_writes(plugin);
        }
        let mut more = true;
        // 连续的标准错误行合成一次写入记录。
        let mut stderr = String::new();
        for _ in 0..BATCH {
            if !more {
                break;
            }
            let Some(process) = self
                .plugins
                .as_ref()
                .and_then(|p| p.code.running.get(plugin))
                .filter(|p| p.generation == generation)
            else {
                return;
            };
            if process.building.is_some()
                || process.broadcast.is_some()
                || !process.backlog.is_empty()
            {
                more = false;
                break;
            }
            let Some(peer) = &process.peer else { break };
            let item;
            (item, more) = peer.try_recv();
            let Some(item) = item else { break };
            if !matches!(&item, Incoming::Message(parsed) if matches!(parsed.inbound, Inbound::Update { .. }))
            {
                self.finish_updates(&mut work.changed);
            }
            let current = self
                .plugins
                .as_mut()
                .and_then(|p| p.code.running.get_mut(plugin));
            let Some(process) = current.filter(|p| p.generation == generation) else {
                return;
            };
            if !process.receiving() {
                if matches!(process.phase, Phase::Exiting(_))
                    && let Incoming::Exited(code) = item
                {
                    self.code_exited(plugin, code);
                    return;
                }
                if matches!(process.phase, Phase::Exiting(_)) {
                    continue;
                }
                return;
            }
            if matches!(item, Incoming::Message(_)) {
                process.read += 1;
            }
            if let Incoming::Stderr(line) = &item {
                if !stderr.is_empty() {
                    stderr.push('\n');
                }
                stderr.push_str(line);
                continue;
            }
            if !stderr.is_empty() {
                self.code_log(plugin, &std::mem::take(&mut stderr));
            }
            match item {
                Incoming::Message(parsed) => self.dispatch_inbound(plugin, parsed, work),
                Incoming::Skipped(length) => {
                    self.code_invalid(plugin, &Reason::Skipped(length));
                }
                Incoming::Exited(code) => {
                    if let Some(process) = self
                        .plugins
                        .as_mut()
                        .and_then(|p| p.code.running.get_mut(plugin))
                        && !process.parked.is_empty()
                    {
                        process.parked.exit = Some(code);
                        break;
                    }
                    return self.code_exited(plugin, code);
                }
                Incoming::Stderr(_) => {}
            }
        }
        self.finish_updates(&mut work.changed);
        if !stderr.is_empty() {
            self.code_log(plugin, &stderr);
        }
        if more && let Some(proxy) = &self.link.proxy {
            let _ = proxy.send_event(UserEvent::CodePlugin(plugin.to_owned()));
        }
    }

    /// 处理插件 `plugin` 发来的一条已解析的消息。无效的消息只计数。`winc/getEditor`
    /// 要等到 [`READ_RATE`] 允许时才处理，在它之后收到的消息依次排在它后面。
    #[cfg(test)]
    pub(super) fn code_inbound(&mut self, plugin: &str, inbound: Parsed) {
        let mut work = Work::default();
        self.dispatch_inbound(plugin, inbound, &mut work);
        self.finish_updates(&mut work.changed);
    }

    fn dispatch_inbound(&mut self, plugin: &str, mut parsed: Parsed, work: &mut Work) {
        let now = Instant::now();
        if let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        {
            process.observe_exit();
            if process.phase == Phase::Draining
                && !matches!(
                    parsed.inbound,
                    Inbound::Render { .. }
                        | Inbound::Update { .. }
                        | Inbound::SetInput { .. }
                        | Inbound::SetTitle { .. }
                        | Inbound::PutImage { .. }
                        | Inbound::Dirty { .. }
                        | Inbound::PageReply { .. }
                )
            {
                return;
            }
            process.activity = now;
            let reads = matches!(
                &parsed.inbound,
                Inbound::Call {
                    request: Ok(Request::GetEditor { .. }),
                    ..
                }
            ) || matches!(
                &parsed.inbound,
                Inbound::Call {
                    request: Ok(Request::Buffers(request)),
                    ..
                } if request.reads()
            ) || matches!(
                &parsed.inbound,
                Inbound::Call {
                    request: Ok(Request::Language(request)),
                    ..
                } if request.reads()
            );
            if process.building.is_some()
                || process.broadcast.is_some()
                || !process.backlog.is_empty()
                || (reads && now < process.read_ready)
            {
                process.backlog.push_back(parsed);
                return;
            }
        }
        if let Inbound::Call {
            id,
            method,
            request: Ok(request),
        } = &parsed.inbound
        {
            if !matches!(request, Request::Ask(_))
                && !self
                    .plugins
                    .as_ref()
                    .is_some_and(|p| parsed.receipt.current(&p.code, self.editor.root()))
            {
                return self.code_answer(plugin, id.clone(), method, Err(host::lost()));
            }
            let waiting_outbox = match request {
                Request::GetEditor { text } => !self.editor_ready(plugin, *text, id),
                Request::Buffers(req) => !self.buffer_reply_ready(plugin, id, req),
                _ => false,
            };
            if waiting_outbox
                && let Some(process) = self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin))
            {
                process.read_ready = now + documents::RETRY;
                process.backlog.push_back(parsed);
                return;
            }
            let target = match request {
                Request::GetEditor { .. } => self.code_document().map(|doc| doc.id),
                Request::ApplyEdit(edit) => Some(DocumentId(edit.document)),
                Request::SetSelection(request) => Some(DocumentId(request.document)),
                Request::Language(request) => Some(DocumentId(request.document())),
                Request::Buffers(request) => self.buffer_target(request),
                _ => None,
            };
            if let Some(document) = target {
                let user_read = matches!(
                    request,
                    Request::Buffers(buffers::BufferRequest::ReadUnsaved(_))
                ) && self
                    .editor
                    .document(document)
                    .and_then(|doc| doc.path.as_deref())
                    .is_some_and(|path| self.code_user_file(plugin, path));
                let Some(plugins) = self.plugins.as_mut() else {
                    return;
                };
                let Some(process) = plugins.code.running.get_mut(plugin) else {
                    return;
                };
                let grants = plugins
                    .active
                    .code
                    .get(plugin)
                    .map_or(&[][..], |c| &c.grants);
                if let Some(doc) = self.editor.document(document) {
                    let Ok(bound) = parsed.receipt.bind(doc.path.as_deref()) else {
                        return self.code_answer(plugin, id.clone(), method, Err(host::lost()));
                    };
                    if user_read {
                        parsed.receipt = bound;
                    } else {
                        let roots = super::super::file_pages::editor_roots(&self.editor);
                        match scope::Check::permitted(&mut parsed.check, grants, roots, doc, &bound)
                        {
                            None => {
                                process.read_ready = process.read_ready.max(now + documents::RETRY);
                                process.backlog.push_back(parsed);
                                return;
                            }
                            Some(false) => {
                                return self.code_answer(
                                    plugin,
                                    id.clone(),
                                    method,
                                    Err(host::denied()),
                                );
                            }
                            Some(true) => parsed.receipt = bound,
                        }
                    }
                }
            }
        }
        let bytes = winc_lsp::Body::bytes(&parsed);
        let Parsed {
            inbound,
            received,
            receipt,
            ..
        } = parsed;
        if matches!(
            inbound,
            Inbound::Render { .. }
                | Inbound::Update { .. }
                | Inbound::SetInput { .. }
                | Inbound::Dirty { .. }
        ) {
            if matches!(inbound, Inbound::Update { node: None, .. }) {
                self.flush_page_fields();
            } else {
                self.flush_page_inputs();
            }
            if self
                .plugins
                .as_ref()
                .and_then(|p| p.code.running.get(plugin))
                .is_some_and(|process| process.phase == Phase::Failed)
            {
                return;
            }
        }
        match inbound {
            Inbound::Cancel(id) => self.code_cancel(plugin, id, now),
            Inbound::Render {
                page,
                tab,
                tree,
                dropped,
            } => {
                self.code_log_dropped(plugin, &page, dropped);
                self.broadcast(plugin, page, tab, Operation::Render(tree), bytes, work);
            }
            Inbound::Update {
                page,
                tab,
                id,
                node,
                wide,
            } => {
                let removal = node.is_none();
                self.broadcast(
                    plugin,
                    page,
                    tab,
                    Operation::Update(id, node.map(Arc::from), wide),
                    bytes,
                    work,
                );
                if removal {
                    self.flush_page_inputs();
                }
            }
            Inbound::PutImage { key, blob } => self.code_put_image(plugin, &key, blob),
            Inbound::Notify { message, error } => self.code_notify(plugin, &message, error),
            Inbound::SetTitle { page, tab, title } => {
                self.broadcast(plugin, page, tab, Operation::Title(title), bytes, work);
            }
            Inbound::SetInput {
                page,
                tab,
                id,
                value,
            } => self.broadcast(plugin, page, tab, Operation::input(id, value), bytes, work),
            Inbound::Dirty {
                page,
                tab,
                dirty,
                checkpoint,
                version,
                edits,
            } => self.page_dirty(
                plugin,
                &page,
                DocumentId(tab),
                dirty,
                (version, checkpoint),
                edits,
            ),
            Inbound::PageReply { id, success, body } => {
                if !self.code_completion_reply(plugin, id, Some(&body))
                    && !self.code_format_reply(plugin, id, Some(&body))
                    && !self.view_reply(plugin, id, Some(body.clone()))
                    && !self.staged_reply(plugin, id, body, received)
                {
                    self.page_reply(plugin, id, success, received)
                }
            }
            Inbound::SetStatus(update) => self.code_set_status(plugin, update),
            Inbound::SetBadge(update) => self.code_set_badge(plugin, update),
            Inbound::RedrawCanvas { page, tab, id } => self.redraw_canvas(plugin, &page, tab, &id),
            Inbound::PostMessage(post) => self.code_post_message(plugin, post),
            Inbound::WatchSelection(enabled) => self.code_watch_selection(plugin, enabled),
            Inbound::SetFileMarks(update) => self.code_set_file_marks(plugin, update),
            Inbound::SetLineMarks(update) => self.code_set_line_marks(plugin, update),
            Inbound::SetDecorations(update) => self.code_set_decorations(plugin, update),
            Inbound::SetDiagnostics(update) => {
                if (self.plugins.as_ref())
                    .is_some_and(|p| receipt.current(&p.code, self.editor.root()))
                {
                    self.code_set_diagnostics(plugin, update);
                }
            }
            Inbound::SetGhostText(update) => {
                if (self.plugins.as_ref())
                    .is_some_and(|p| receipt.current(&p.code, self.editor.root()))
                {
                    self.code_set_ghost_text(plugin, update);
                }
            }
            Inbound::SetColors {
                document,
                revision,
                lines,
                tokens,
                dropped,
            } => self.code_set_colors(plugin, (document, revision), lines, tokens, dropped),
            Inbound::OpenUrl { url } => self.code_open_url(plugin, &url, received),
            Inbound::OpenFile {
                file,
                line,
                column,
                text,
            } => {
                if self
                    .plugins
                    .as_ref()
                    .is_some_and(|p| receipt.current(&p.code, self.editor.root()))
                {
                    self.code_open_file(plugin, &file, (line, column), text, (received, &receipt));
                }
            }
            Inbound::Request { id, method } => {
                let text = t!("plugin-log-code-request", method = method);
                self.code_log(plugin, &text);
                let process = self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin));
                if let Some(process) = process {
                    let bytes = id.as_str().map_or(0, str::len) + 256;
                    process.send_with(bytes, now, move || messages::method_not_found(id));
                }
            }
            Inbound::Call {
                id,
                method,
                request,
            } => self.code_request(plugin, id, method, request, received, &receipt),
            Inbound::OversizedReply(id, reason) => {
                let text = t!("plugin-log-code-invalid", reason = reason.text());
                self.code_log(plugin, &text);
                if self.code_completion_reply(plugin, id, None)
                    || self.code_format_reply(plugin, id, None)
                    || self.view_reply(plugin, id, None)
                {
                    return;
                }
                let body = messages::error_response(
                    Json::Number(id as f64),
                    host::TOO_LARGE,
                    &reason.text(),
                )
                .into();
                if !self.staged_reply(plugin, id, body, received) {
                    self.page_reply(plugin, id, false, received)
                }
            }
            Inbound::Oversized(id, reason) => {
                if let Some(process) = self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin))
                {
                    let size = id.as_str().map_or(0, str::len) + 256;
                    process.send_with(size, now, move || {
                        messages::error_response(id, host::TOO_LARGE, "Message too large")
                    });
                }
                self.code_invalid(plugin, &reason);
            }
            Inbound::Invalid(reason) => self.code_invalid(plugin, &reason),
        }
    }

    /// 把无效消息的原因 `reason` 写入插件 `plugin` 的输出记录并计数。
    pub(super) fn code_invalid(&mut self, plugin: &str, reason: &Reason) {
        let text = t!("plugin-log-code-invalid", reason = reason.text());
        self.code_log(plugin, &text);
        self.code_ignored(plugin);
    }

    /// 记下用户刚操作了插件 `plugin`：此后 [`INTERACTION_WINDOW`] 内允许它打开一次地址或文件，
    /// [`EDIT_WINDOW`] 内允许它修改一次文档。
    pub(in crate::app) fn code_interacted(&mut self, plugin: &str) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        if process.phase != Phase::Starting && !process.running() {
            return;
        }
        let now = Instant::now();
        // 当前文档始终计入，其他文档和文件页面只核对有限数量。
        let files: std::collections::HashSet<_> = plugins
            .pages
            .iter()
            .take(MAX_TABS)
            .filter(|page| page.plugin == plugin && !page.detached())
            .filter_map(|page| page.file.as_deref())
            .collect();
        let mut documents: Vec<_> = self.editor.active().map(|doc| doc.id).into_iter().collect();
        if !files.is_empty() {
            documents.extend(
                self.editor
                    .documents
                    .iter()
                    .take(MAX_TABS)
                    .filter_map(|doc| files.contains(doc.path.as_deref()?).then_some(doc.id)),
            );
        }
        process.activity = now;
        process.interaction = Some(now);
        process.edit_grant = Some((now, documents));
    }

    /// 取用插件 `plugin` 的用户操作，方法 `method` 因此被允许时返回真。
    ///
    /// 不被允许时把原因写入输出记录并计数。
    pub(super) fn code_allowed(
        &mut self,
        plugin: &str,
        method: &'static str,
        received: Instant,
    ) -> bool {
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin));
        if process.is_some_and(|process| process.take_interaction(received)) {
            return true;
        }
        self.code_invalid(plugin, &Reason::NoInteraction(method));
        false
    }

    /// 用系统默认应用打开插件 `plugin` 请求的地址 `url`。
    fn code_open_url(&mut self, plugin: &str, url: &str, received: Instant) {
        if !self.code_allowed(plugin, "winc/openUrl", received) {
            return;
        }
        if let Err(error) = crate::system::open_url(url) {
            let text = t!(
                "plugin-log-code-open-failed",
                target = url,
                error = error.to_string()
            );
            self.code_log(plugin, &text);
        }
    }

    /// 在编辑器中打开插件 `plugin` 请求的文件 `file`，读好之后跳到 `line` 和 `column`（从 1 起）。
    ///
    /// 本机的相对路径相对于本机的工作区根目录。远端的位置须在本窗口工作区所在、连接可用的主机上。
    /// `text` 为真时总在文本编辑器中打开，否则按文件树中打开的方式打开：由插件页面打开的文件
    /// 在页面中打开，不跳到指定的位置。
    pub(super) fn code_open_file(
        &mut self,
        plugin: &str,
        file: &FileRef,
        (line, column): (Option<usize>, Option<usize>),
        text: bool,
        (received, receipt): (Instant, &workspace::Receipt),
    ) {
        let reached = match file {
            FileRef::Local(path) => {
                let joined = match self.editor.root() {
                    Some(root) if !winc_backend::is_remote(root) => root.join(path),
                    _ => PathBuf::from(path),
                };
                Some(joined)
                    .filter(|local| local.is_absolute() && !winc_backend::is_remote(local))
                    .ok_or_else(|| place::Unreachable::NotLocal(path.clone()))
            }
            FileRef::Remote { .. } => self.code_reach(file),
        };
        let path = match reached {
            Ok(path) => path,
            Err(error) => {
                let text = t!("plugin-log-code-open-unreachable", reason = error.text());
                self.code_log(plugin, &text);
                return;
            }
        };
        let Ok(bound) = receipt.bind(Some(&path)) else {
            return self.code_log(plugin, t!("plugin-log-code-session-lost"));
        };
        if !self.code_allowed(plugin, "winc/openFile", received) {
            return;
        }
        match self.code_file_root(plugin) {
            Err((_, reason)) => return self.code_log(plugin, &reason),
            Ok(Some(root)) => {
                return self.code_open_scoped(plugin, root, path, (line, column), text, bound);
            }
            Ok(None) => {}
        }
        if !self.may_be_file(&path) {
            let shown = place::shown(&path);
            let text = t!("plugin-log-code-not-file", target = shown);
            self.code_log(plugin, &text);
            return;
        }
        let page = !text
            && self.open_in_file_page(&path, false, super::super::file_pages::OpenOrigin::Plugin);
        if !page {
            if let Some(line) = line {
                let column = column.unwrap_or(1);
                self.open_path_then(&path, move |app| app.jump_to(line - 1, column - 1, 0));
            } else {
                self.open_text_path(&path);
            }
        }
        self.request_redraw();
    }

    /// 在插件 `plugin` 的输出记录中写下页面 `page` 有 `dropped` 个节点被丢弃，没有时不写。
    fn code_log_dropped(&mut self, plugin: &str, page: &str, dropped: usize) {
        if dropped > 0 {
            let text = t!("plugin-log-code-dropped", count = dropped, page = page);
            self.code_log(plugin, &text);
        }
    }

    /// 连续替换按到达顺序修改索引，在下一条其他消息之前统一核对输入和显示状态。
    fn finish_updates(&mut self, changed: &mut HashSet<DocumentId>) {
        for &doc in changed.iter() {
            self.sync_page_inputs(doc);
        }
        self.code_pages_changed(changed);
        changed.clear();
    }

    /// 内容变化的页面 `changed` 中有显示在窗格或侧栏中的时重绘。
    fn code_pages_changed(&mut self, changed: &HashSet<DocumentId>) {
        if changed.is_empty() {
            return;
        }
        let visible = (self.shown_docked_pages().into_iter()).any(|doc| changed.contains(&doc))
            || self.plugins.as_ref().is_some_and(|p| {
                p.previews
                    .visible(&self.editor)
                    .any(|doc| changed.contains(&doc))
            });
        if visible {
            self.request_redraw();
        }
    }

    /// 显示插件 `plugin` 发来的通知，超过频率上限的通知被丢弃。
    fn code_notify(&mut self, plugin: &str, message: &str, error: bool) {
        let now = Instant::now();
        let process = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin));
        if !process.is_some_and(|process| process.allow_notice(now)) {
            return;
        }
        let name = self.plugin_display_name(plugin);
        let kind = if error {
            NoticeKind::Error
        } else {
            NoticeKind::Info
        };
        self.notify(
            kind,
            t!(
                "settings-plugin-code-notice",
                name = name,
                message = message
            ),
        );
    }

    /// 记下插件 `plugin` 发来的一条无效消息，累计过多时停止进程。
    fn code_ignored(&mut self, plugin: &str) {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        process.ignored = process.ignored.saturating_add(1);
        if process.ignored <= IGNORED_LIMIT {
            return;
        }
        let message = t!(
            "settings-plugin-code-flood",
            name = self.plugin_display_name(plugin)
        );
        self.code_log(plugin, &stamped(t!("plugin-log-code-flood")));
        self.code_remove(plugin, true);
        self.code_failed(plugin, &message);
    }

    /// 插件 `plugin` 的进程已退出，`ended` 为结束的方式。
    ///
    /// 不是应要求退出的话，记下这次退出并把插件的页面显示为已停止。
    fn code_exited(&mut self, plugin: &str, ended: Ended) {
        let Some(process) = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        let tail = process
            .peer
            .as_ref()
            .map(Peer::stderr_tail)
            .unwrap_or_default();
        let requested = matches!(process.phase, Phase::Exiting(_));
        if !requested && ended == Ended::Transport {
            return self.code_transport_failed(plugin);
        }
        let status = match ended {
            Ended::Code(code) => t!("plugin-log-exit-code", code = code),
            Ended::Signal(signal) => t!("plugin-log-signal", signal = signal),
            Ended::Unknown | Ended::Transport => t!("plugin-log-code-no-code").to_owned(),
        };
        let how = if requested {
            t!("plugin-log-code-exit-asked", status = status)
        } else {
            t!("plugin-log-code-exit-crashed", status = status)
        };
        self.code_log(plugin, &stamped(&how));
        self.code_remove(plugin, !requested);
        if requested {
            return;
        }
        let name = self.plugin_display_name(plugin);
        let mut message = match ended {
            Ended::Code(code) => t!("settings-plugin-code-exited", name = name, code = code),
            Ended::Signal(_) | Ended::Unknown | Ended::Transport => {
                t!("settings-plugin-code-killed", name = name)
            }
        };
        let detail = last_line(&tail);
        if !detail.is_empty() {
            message = format!("{message} {detail}");
        }
        self.code_failed(plugin, &message);
    }

    /// 发出页面输入框尚未发出的改动和当前文档的变化，回收没有页面、跟踪的文档和状态栏文字项
    /// 且久未往来的进程，返回下一次需要处理的时刻。没有进程时不做什么。
    pub(in crate::app) fn code_tick(&mut self, now: Instant) -> Option<Instant> {
        let cleanup = self.editor.retire_plugin_links().then_some(now);
        let cleanup = cleanup
            .into_iter()
            .chain(self.code_language_tick(now))
            .min();
        if self.plugins.is_none() {
            if !self.window.hidden && self.has_queued_page_closes() {
                self.resume_page_close();
                if self.has_queued_page_closes() {
                    let retry = now + Duration::from_millis(50);
                    return Some(cleanup.map_or(retry, |at| at.min(retry)));
                }
            }
            return cleanup;
        }
        if self.window.hidden {
            return cleanup;
        }
        self.code_asks_tick();
        self.report_page_focus();
        self.finish_frozen_assets();
        let playing = self.page_tick(now);
        self.flush_page_inputs();
        let documents = self.code_documents_tick(now);
        let views = self.document_tick(now);
        let saving = self.page_save_tick(now);
        self.code_watch_host();
        self.code_worktrees_tick(now);
        self.sections_tick();
        self.code_active_tick();
        self.code_mode_tick();
        self.code_status_tick();
        self.code_note_icons_tick();
        let selected = self.code_selection_tick(now);
        let listed = self.code_projects_tick(now);
        let resized = self.page_size_tick(now);
        let composing = self.composing_page();
        let plugins: &mut Plugins = self.plugins.as_mut()?;
        let mut wake = playing
            .into_iter()
            .chain(documents)
            .chain(views)
            .chain(saving)
            .chain(cleanup)
            .chain(resized)
            .chain(selected)
            .chain(listed)
            .min();
        let mut failed = Vec::new();
        let mut actions = Vec::new();
        let mut replies = Vec::new();
        let (mut terminated, mut resume) = (Vec::new(), Vec::new());
        let mut due = |at: Instant| wake = Some(wake.map_or(at, |soon| soon.min(at)));
        let mut assets = 0;
        for (id, process) in &mut plugins.code.running {
            process.observe_exit();
            if process.broadcast.is_none() && !plugins.pages.advance_assets(id, &mut assets) {
                due(now);
                continue;
            }
            let parked = process.parked.ready(composing);
            if process.phase == Phase::Draining {
                if parked || process.broadcast.is_some() || !process.backlog.is_empty() {
                    resume.push(id.clone());
                }
                continue;
            }
            if process.phase == Phase::Running {
                let grants = plugins.active.code.get(id).map_or(&[][..], |c| &c.grants);
                let roots = super::super::file_pages::editor_roots(&self.editor);
                if let Some(at) = process.flush_startup(&plugins.pages, grants, roots, now) {
                    due(at);
                }
            }
            if process.phase == Phase::Running
                && process.reopen.is_empty()
                && process.queue.is_empty()
                && !process.outgoing.is_empty()
            {
                process.flush_outgoing();
            }
            if process.phase == Phase::Running && !process.outgoing.is_empty() {
                due(now + documents::RETRY);
            }
            if process.phase == Phase::Failed {
                failed.push(id.clone());
                continue;
            }
            if process.phase == Phase::Running
                && process.queue.is_empty()
                && process.reopen.is_empty()
                && process.actions.iter().any(|a| {
                    plugins
                        .pages
                        .get(a.doc)
                        .is_none_or(|p| !matches!(p.state, PageState::Starting))
                })
            {
                actions.push(id.clone());
            }
            if process.reply_wait {
                replies.push(id.clone());
                due(now + documents::RETRY);
            }
            if process.building.is_some() {
                if self.link.proxy.is_none() {
                    replies.push(id.clone());
                    due(now + documents::RETRY);
                }
            } else if parked || process.broadcast.is_some() {
                resume.push(id.clone());
            } else if !process.backlog.is_empty() {
                if now < process.read_ready {
                    due(process.read_ready);
                } else {
                    resume.push(id.clone());
                }
            }
            let runs = &self.plugin_runtime.command_runs;
            match process.phase {
                Phase::Running
                    if process.idle()
                        && !plugins.pages.any_of(id)
                        && !runs.has_pending_terminal(id) =>
                {
                    let idle = process.activity + IDLE_EXIT;
                    if now < idle {
                        due(idle);
                        continue;
                    }
                    if let Some(peer) = &process.peer {
                        if !peer.send(messages::notification(
                            "winc/exit",
                            Json::Object(BTreeMap::new()),
                        )) {
                            failed.push(id.clone());
                            continue;
                        }
                        peer.close();
                    }
                    process.phase = Phase::Exiting(now + EXIT_GRACE);
                    due(now + EXIT_GRACE);
                }
                Phase::Exiting(until) if now >= until => {
                    terminated.push(id.clone());
                }
                Phase::Exiting(until) => due(until),
                _ => {}
            }
        }
        for id in replies {
            self.publish_marks(&id);
            self.code_take_replies(&id);
        }
        for id in terminated {
            self.code_log(&id, &stamped(t!("plugin-log-code-terminated")));
            self.code_remove(&id, false);
        }
        for id in resume {
            if let Some(at) = self.code_resume(&id) {
                wake = Some(wake.map_or(at, |soon| soon.min(at)));
            }
            if self
                .plugins
                .as_ref()
                .and_then(|p| p.code.running.get(&id))
                .is_some_and(|p| p.phase == Phase::Failed)
            {
                failed.push(id);
            }
        }
        for id in actions {
            if self.flush_page_actions(&id) {
                wake = Some(now);
            }
        }
        for id in failed {
            self.code_transport_failed(&id);
        }
        self.resume_page_close();
        let code = &mut self.plugins.as_mut()?.code;
        let crashes = &mut code.crashes;
        while crashes
            .front()
            .is_some_and(|(_, at)| now.saturating_duration_since(*at) >= EXIT_WINDOW)
        {
            crashes.pop_front();
        }
        wake.into_iter()
            .chain(crashes.front().map(|(_, at)| *at + EXIT_WINDOW))
            .min()
    }

    fn code_receiving(&self, plugin: &str, generation: u64) -> bool {
        self.plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| p.generation == generation && p.receiving())
    }

    /// 依次处理插件 `plugin` 排队等待的消息，又遇到需要等待的读取时停下并返回可以继续的时刻。
    /// 排队的消息都处理完后接着取进程发来的新消息。
    fn code_resume(&mut self, plugin: &str) -> Option<Instant> {
        let process = (self.plugins.as_mut()).and_then(|p| p.code.running.get_mut(plugin))?;
        let generation = process.generation;
        let mut work = Work::default();
        if let Some(delivery) = process.broadcast.take() {
            if !self.code_receiving(plugin, generation) {
                return None;
            }
            self.publish_pages(plugin, *delivery, &mut work);
            self.finish_updates(&mut work.changed);
            self.take_page_files(plugin);
            self.flush_page_inputs();
            if !self.code_receiving(plugin, generation) {
                return None;
            }
            let process = self.plugins.as_ref()?.code.running.get(plugin)?;
            if process.broadcast.is_some() || process.parked.ready(self.composing_page()) {
                return Some(Instant::now());
            }
        } else if !process.parked.is_empty() {
            self.resume_parked(plugin, &mut work);
            self.finish_updates(&mut work.changed);
        }
        let process = self.plugins.as_mut()?.code.running.get_mut(plugin)?;
        if process.broadcast.is_some() {
            return Some(Instant::now());
        }
        if process.parked.is_empty()
            && let Some(exit) = process.parked.exit.take()
        {
            self.code_exited(plugin, exit);
            return None;
        }
        let waiting = std::mem::take(&mut process.backlog);
        for inbound in waiting {
            if !matches!(inbound.inbound, Inbound::Update { .. }) {
                self.finish_updates(&mut work.changed);
            }
            if !self.code_receiving(plugin, generation) {
                return None;
            }
            self.dispatch_inbound(plugin, inbound, &mut work);
        }
        self.finish_updates(&mut work.changed);
        if !self.code_receiving(plugin, generation) {
            return None;
        }
        self.drain_code(plugin, &mut work);
        let plugins = self.plugins.as_ref()?;
        let process = plugins.code.running.get(plugin)?;
        if process.generation != generation || !process.receiving() {
            return None;
        }
        if process.broadcast.is_some() || process.parked.ready(self.composing_page()) {
            return Some(Instant::now());
        }
        if process.building.is_some() {
            return Some(Instant::now() + documents::RETRY);
        }
        if !process.backlog.is_empty() {
            return Some(process.read_ready);
        }
        let runs = &self.plugin_runtime.command_runs;
        (process.idle() && !plugins.pages.any_of(plugin) && !runs.has_pending_terminal(plugin))
            .then_some(process.activity + IDLE_EXIT)
    }
}
