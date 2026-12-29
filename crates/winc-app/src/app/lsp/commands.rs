//! 语言服务器的状态文案、菜单和按文件分组的问题列表。

use winc_core::Lines;
use winc_lsp::{Position, PositionEncoding, Severity};

use crate::app::input::context_menu::{MenuButton, MenuCommand, MenuEntry, MenuLabel, MenuTarget};
use crate::app::status::breadcrumb::MENU_TITLE_INSET;

use super::*;

/// 问题菜单最多列出的诊断数（条，200）。
///
/// 菜单每帧为各项生成标签。两行的问题项高 40 逻辑像素，1600 逻辑像素高的窗口约可同时显示
/// 40 项；上限取其 5 倍，滚动浏览仍然足够，同时使每帧的开销有界。
const MENU_PROBLEMS: usize = 200;

/// 遍历诊断时对每条调用的函数：参数为级别和生成该条目的函数。
type ProblemVisit<'a> = &'a mut dyn FnMut(Option<Severity>, &dyn Fn() -> Problem);

/// 问题菜单或问题面板中的一条诊断。
#[derive(Clone)]
pub(super) struct Problem {
    /// 提供未打开文件诊断的服务器。
    source: Option<LspSource>,
    /// 文件路径。
    pub(super) path: PathBuf,
    /// 协议位置。
    pub(super) position: Position,
    /// 当前文档中的字符偏移，文档未打开时为空。
    offset: Option<usize>,
    /// 字符偏移所对应的文档版本。
    revision: Option<u64>,
    /// 服务器协商的位置编码。
    encoding: PositionEncoding,
    /// 诊断说明。
    pub(super) message: String,
    /// 诊断级别；条数超过上限时先舍去级别低的。
    pub(super) severity: Option<Severity>,
}

impl App {
    /// 语言服务器模块开启，并且插件或配置提供了该语言的服务器，或官方插件仍在安装。
    fn lsp_language(&self, doc: &Document) -> bool {
        let language = doc.highlighter.language().id;
        self.lsp_enabled()
            && !self.lsp_off(language)
            && (self
                .lsp_commands_at(language, doc.path.as_deref())
                .is_some()
                || self.lsp_servers().for_language(language).next().is_some()
                || self.official_pending_language(language))
    }

    /// 文档 `doc` 的语言没有服务器，要先安装官方插件时返回插件的标识。
    fn lsp_plugin_missing(&self, doc: &Document) -> Option<&'static str> {
        let language = doc.highlighter.language().id;
        let wanted = self.lsp_enabled()
            && self.link.proxy.is_some()
            && doc.supports_lsp()
            && !self.lsp_off(language)
            && (self.lsp_commands_at(language, doc.path.as_deref())).is_none();
        wanted.then(|| self.missing_language_plugin(language))?
    }

    /// 说明当前文档不适合交给服务器的原因。
    fn lsp_unavailable(&self, doc: &Document) -> &'static str {
        if doc.is_large() {
            t!("lsp-large-file")
        } else {
            t!("lsp-unavailable")
        }
    }

    /// 返回当前文档的状态栏文案：「名称 · 状态」，尚未确定服务器时名称为「语言服务器」。
    ///
    /// 服务器就绪时只有服务器名称，错误和警告的条数由 [`Self::lsp_counts`] 给出，以图标显示；
    /// 进度的标题和失败的原因见 [`Self::lsp_status_tip`]。文档使用多个服务器时显示最需要注意的
    /// 一个；都已就绪时为主服务器的名称加其余服务器的个数。
    pub(crate) fn lsp_status(&self) -> Option<String> {
        let (state, others) = self.lsp_state()?;
        Some(match state {
            LspState::Ready(key, _) if others > 0 => {
                t!("lsp-ready-more", server = key.name(), count = others)
            }
            state => state_text(&state),
        })
    }

    /// 服务器就绪时返回当前文档的错误和警告条数，其他状态为 `None`。
    pub(crate) fn lsp_counts(&self) -> Option<(usize, usize)> {
        match self.lsp_state()?.0 {
            LspState::Ready(_, counts) => Some(counts),
            _ => None,
        }
    }

    /// 返回状态项的悬停提示：状态栏省略的原因、进度标题、诊断条数和失败原因。文档使用多个
    /// 服务器时逐一列出。导航目标在状态下方注明所用服务器的项目。
    pub(crate) fn lsp_status_tip(&self) -> Option<String> {
        let doc = self.editor.active()?;
        let (state, _) = self.lsp_state()?;
        let probe = self.lsp.probes.get(&doc.id);
        let origin = self
            .lsp
            .navigation_origin(doc.id)
            .and_then(NavigationOrigin::borrowed_source)
            .map(|key| key.as_ref())
            .filter(|key| self.lsp.uses(doc.id, key));
        let status_for = |key: &ServerKey| {
            let state = self.server_state(doc, key);
            let status = state_tip(self, &state).unwrap_or_else(|| state_text(&state));
            if origin == Some(key) {
                let project = winc_editor::display_path(&key.root, None);
                let source = t!("lsp-origin-project", project = project.as_str());
                format!("{status}\n{source}")
            } else {
                status
            }
        };
        if origin.is_some() {
            return Some(
                self.lsp
                    .keys(doc.id)
                    .map(status_for)
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
        }
        let several = probe.is_some_and(|probe| probe.servers.len() > 1);
        if !several {
            return Some(match state {
                LspState::Unavailable => self.lsp_unavailable(doc).to_owned(),
                LspState::Missing => match probe.and_then(|p| p.servers.first()) {
                    Some(Found {
                        server: Err(error), ..
                    }) => error.clone(),
                    _ => t!("lsp-missing").to_owned(),
                },
                state => state_tip(self, &state).unwrap_or_else(|| state_text(&state)),
            });
        }
        let lines = probe.into_iter().flat_map(|p| &p.servers).map(|found| {
            match (&found.server, found.selected()) {
                (_, Some(key)) => status_for(key),
                (Err(error), _) => error.clone(),
                (Ok(key), None) => state_text(&LspState::Idle(Some(key))),
            }
        });
        Some(lines.collect::<Vec<_>>().join("\n"))
    }

    /// 返回当前文档的语言服务器状态及其余服务器的个数；当前文档的语言没有可用的服务器时为
    /// `None`。
    ///
    /// 文档使用多个服务器时，取最需要注意的一个（见 [`LspState::urgency`]）；都已就绪时取主服务器，
    /// 错误和警告条数为各服务器之和。
    fn lsp_state(&self) -> Option<(LspState<'_>, usize)> {
        let doc = self.editor.active()?;
        if self.lsp_plugin_missing(doc).is_some() {
            return Some((LspState::NotInstalled, 0));
        }
        if !self.lsp_language(doc) {
            return None;
        }
        // 无事件循环时不自动查找服务器，仅在已有查找记录或正在查找时显示状态项。
        if self.link.proxy.is_none()
            && !self.lsp.pending.contains_key(&doc.id)
            && !self.lsp.probes.contains_key(&doc.id)
        {
            return None;
        }
        if !doc.supports_lsp() {
            return Some((LspState::Unavailable, 0));
        }
        let keys = self.lsp.keys(doc.id);
        let mut states = keys.map(|key| self.server_state(doc, key)).peekable();
        if states.peek().is_none() {
            let state = if self.lsp.pending.contains_key(&doc.id) {
                LspState::Searching
            } else if let Some(key) = self.lsp.own_keys(doc.id).next() {
                LspState::Idle(Some(key))
            } else if self.lsp.probes.contains_key(&doc.id) {
                LspState::Missing
            } else {
                LspState::Idle(None)
            };
            return Some((state, 0));
        }
        let mut total = 0;
        let mut counts = (0, 0);
        let mut shown: Option<LspState<'_>> = None;
        for state in states {
            total += 1;
            if let LspState::Ready(_, (errors, warnings)) = state {
                counts = (counts.0 + errors, counts.1 + warnings);
            }
            if shown.as_ref().is_none_or(|s| state.urgency() < s.urgency()) {
                shown = Some(state);
            }
        }
        let shown = match shown? {
            LspState::Ready(key, _) => LspState::Ready(key, counts),
            state => state,
        };
        Some((shown, total - 1))
    }

    /// 返回文档 `doc` 与服务器 `key` 之间的状态。
    fn server_state<'a>(&self, doc: &Document, key: &'a ServerKey) -> LspState<'a> {
        let hub = self.link.shared.lsp.borrow();
        let Some(server) = hub.get(key) else {
            return LspState::Idle(Some(key));
        };
        if server.error.is_some() {
            LspState::Failed(key, server.failed_start.is_none())
        } else if server.client.is_none() {
            LspState::Idle(Some(key))
        } else if server.stopping {
            LspState::Stopping(key)
        } else if self.lsp.elsewhere.contains(&doc.id) {
            LspState::Elsewhere(key)
        } else if let Some((_, title, percent)) = server.progress.last() {
            LspState::Progress(key, title.clone(), *percent)
        } else if server.caps.is_some() {
            let sent = self
                .lsp
                .sessions
                .get(key)
                .and_then(|s| s.documents.get(&doc.id));
            let counts = sent.map_or((0, 0), |sent| {
                let (pushed, pulled) = (sent.counts, sent.pulled);
                (pushed.0 + pulled.0, pushed.1 + pulled.1)
            });
            LspState::Ready(key, counts)
        } else {
            LspState::Starting(key)
        }
    }

    /// 构造语言服务器菜单。借用导航来源时启动本项目的服务器，停止和重启作用于当前进程。
    ///
    /// 状态栏菜单末尾一组是对本项目的选择：服务器在运行或项目已启用时列出「停用此项目的语言
    /// 服务器」，以及「不再为此项目询问」。文档使用多个服务器时，日志按服务器列在子菜单中。
    pub(in crate::app) fn lsp_menu(&self, id: DocumentId, full: bool) -> Vec<MenuEntry> {
        let doc = self.editor.document(id).filter(|_| full);
        if doc.is_some_and(|doc| self.lsp_plugin_missing(doc).is_some()) {
            return vec![MenuEntry::Item(MenuCommand::LspInstallPlugin, true)];
        }
        let Some(doc) = self
            .editor
            .document(id)
            .filter(|doc| self.lsp_language(doc))
        else {
            return Vec::new();
        };
        let keys: Vec<&ServerKey> = self.lsp.keys(id).collect();
        let hub = self.link.shared.lsp.borrow();
        let servers: Vec<_> = keys.iter().map(|key| hub.get(key)).collect();
        let running = servers
            .iter()
            .any(|s| s.is_some_and(|s| s.client.is_some() && !s.stopping));
        let guarded = self.lsp.navigation_origin(id).is_some();
        let can_adopt = guarded && self.lsp.own_keys(id).any(|key| !keys.contains(&key));
        let stopped = self.lsp.project_servers(id).any(|key| {
            hub.get(key)
                .is_none_or(|s| s.client.is_none() && (guarded || s.error.is_none()))
        });
        let failed = servers.iter().any(|s| s.is_some_and(|s| s.error.is_some()));
        let logged: Vec<bool> = servers.iter().map(Option::is_some).collect();
        drop(hub);
        let eligible = doc.supports_lsp();
        let mut entries = Vec::new();
        if full && !keys.is_empty() {
            for i in 0..keys.len() {
                entries.push(MenuEntry::Item(MenuCommand::LspInfo(i), false));
            }
            entries.push(MenuEntry::Separator);
        }
        entries.extend([
            MenuEntry::Item(
                MenuCommand::LspStart,
                eligible && (keys.is_empty() || stopped || can_adopt),
            ),
            MenuEntry::Item(MenuCommand::LspStop, running),
            MenuEntry::Item(MenuCommand::LspRestart, eligible && (running || failed)),
        ]);
        if full {
            entries.push(MenuEntry::Separator);
            match logged.as_slice() {
                [_, _, ..] => {
                    let items = (logged.iter().enumerate())
                        .map(|(i, &logged)| MenuEntry::Item(MenuCommand::LspLogOf(i), logged))
                        .collect();
                    entries.push(MenuEntry::Submenu(t!("lsp-log").into(), items));
                }
                _ => entries.push(MenuEntry::Item(
                    MenuCommand::LspLog,
                    logged.first() == Some(&true),
                )),
            }
            entries.extend([
                MenuEntry::Item(MenuCommand::LspProblems, self.lsp_running()),
                MenuEntry::Separator,
            ]);
            // 已启用的项目不会再询问：此时提供停用，未启用时提供不再询问。
            if running || self.lsp_approved(id) {
                entries.push(MenuEntry::Item(MenuCommand::LspRevoke, true));
            } else {
                entries.push(MenuEntry::Item(MenuCommand::LspSilence, !keys.is_empty()));
            }
            entries
        } else if eligible {
            vec![MenuEntry::Submenu(t!("lsp-menu").into(), entries)]
        } else {
            Vec::new()
        }
    }

    /// 返回状态栏语言服务器菜单中第 `index` 个服务器的名称与运行版本号。
    pub(in crate::app) fn lsp_info_label(&self, id: DocumentId, index: usize) -> MenuLabel {
        let Some(key) = self.lsp.keys(id).nth(index) else {
            return MenuLabel::plain("");
        };
        let name = key.name();
        let hub = self.link.shared.lsp.borrow();
        let version = hub
            .get(key)
            .and_then(|server| server.caps.as_ref())
            .and_then(|caps| caps.server_version.as_deref());
        match version {
            Some(version)
                if version
                    .strip_prefix(&name)
                    .is_some_and(|rest| rest.starts_with(char::is_whitespace)) =>
            {
                MenuLabel::plain(version)
            }
            Some(version) => MenuLabel::plain(&format!("{name} {version}")),
            None => MenuLabel::plain(&name),
        }
    }

    /// 返回日志子菜单中第 `index` 个服务器（按文档使用的顺序）的名称。
    pub(in crate::app) fn lsp_log_label(&self, id: DocumentId, index: usize) -> MenuLabel {
        let name = self.lsp.keys(id).nth(index).map(ServerKey::name);
        MenuLabel::plain(name.as_deref().unwrap_or(""))
    }

    /// 执行语言服务器菜单命令。其余命令仍由原调用方处理。
    pub(in crate::app) fn run_lsp_command(&mut self, command: MenuCommand, id: DocumentId) -> bool {
        let keys: Vec<ServerKey> = self.lsp.keys(id).cloned().collect();
        match command {
            MenuCommand::LspStart => self.probe_lsp(id, true),
            MenuCommand::LspInstallPlugin => {
                let doc = self.editor.document(id);
                if let Some(plugin) = doc.and_then(|doc| self.lsp_plugin_missing(doc)) {
                    self.install_language_plugin(plugin, true);
                    self.probe_lsp(id, false);
                }
            }
            MenuCommand::LspStop | MenuCommand::LspRestart => {
                for key in &keys {
                    self.stop_lsp(key, command == MenuCommand::LspRestart);
                }
            }
            MenuCommand::LspLog => {
                if let Some(key) = keys.first() {
                    self.show_lsp_log(key);
                }
            }
            MenuCommand::LspLogOf(index) => {
                if let Some(key) = keys.get(index) {
                    self.show_lsp_log(key);
                }
            }
            MenuCommand::LspProblems => self.open_lsp_problems(),
            MenuCommand::LspRevoke => self.revoke_lsp(id),
            MenuCommand::LspSilence => {
                let own = self.lsp.own_keys(id).next().cloned();
                if let Some(key) = own {
                    self.silence_lsp(key);
                    self.sync_lsp_documents();
                }
            }
            _ => return false,
        }
        true
    }

    /// 启动查找到的服务器。导航目标手动启动时只使用本项目的命令。
    pub(super) fn lsp_start_found(&mut self, id: DocumentId) {
        let Some(probe) = self.lsp.probes.get(&id) else {
            return;
        };
        let epoch = probe.epoch;
        let mut keys: Vec<ServerKey> = self.lsp.project_servers(id).cloned().collect();
        {
            let hub = self.link.shared.lsp.borrow();
            keys.retain(|key| hub.project_revocation(&key.root) <= epoch);
        }
        let errors: Vec<_> = (probe.servers.iter())
            .filter_map(|found| Some((found.server.as_ref().err()?.clone(), found.install.clone())))
            .collect();
        let (offered, keys): (Vec<_>, Vec<_>) = {
            let policy = self.link.shared.lsp_policy(&self.state).borrow();
            keys.into_iter()
                .partition(|key| key.project.is_some() && !key.approved(&policy))
        };
        for key in offered {
            self.post_lsp_offer(key, true);
        }
        self.start_project_servers(&keys, Some(id));
        for (error, install) in errors {
            if let Some(install) = install {
                self.notify_lsp_install(error, install);
            } else {
                self.notify(crate::app::NoticeKind::Error, error);
            }
        }
    }

    /// 将协议日志、标准错误和退出说明放入只读标签。
    pub(super) fn show_lsp_log(&mut self, key: &ServerKey) {
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        let Some(server) = hub.get(key) else {
            return;
        };
        let mut text = server.log.join("\n");
        if let Some(client) = &server.client {
            text.push('\n');
            text.push_str(&client.stderr());
        }
        if let Some(error) = &server.error {
            text.push('\n');
            text.push_str(error);
        }
        drop(hub);
        self.editor
            .show_output(&t!("lsp-log-name", server = key.name()), text.trim());
        self.relayout();
        self.request_redraw();
    }

    /// 返回本窗口使用的服务器和插件报告的、级别不低于 `worst` 的诊断，最多 `limit` 条，先舍去
    /// 级别低的，按文件排列，另返回超出上限而未列出的条数。
    ///
    /// 先只按级别计数，再只为留下的诊断复制路径和说明：诊断很多时开销主要是两次遍历。
    pub(super) fn lsp_problems(
        &self,
        limit: usize,
        worst: Option<Severity>,
    ) -> (Vec<Problem>, usize) {
        let worst = usize::from(rank(worst));
        let mut counts = [0usize; 4];
        self.visit_problems(&mut |severity, _| {
            let at = usize::from(rank(severity));
            if at <= worst {
                counts[at] += 1;
            }
        });
        let mut room = limit;
        let keep = counts.map(|count| {
            let take = count.min(room);
            room -= take;
            take
        });
        let mut taken = [0usize; 4];
        let mut problems = Vec::with_capacity(keep.iter().sum());
        self.visit_problems(&mut |severity, make| {
            let at = usize::from(rank(severity));
            if taken[at] < keep[at] {
                taken[at] += 1;
                problems.push(make());
            }
        });
        problems
            .sort_by(|a, b| (&a.path, a.offset, a.position).cmp(&(&b.path, b.offset, b.position)));
        let hidden = counts.iter().sum::<usize>() - problems.len();
        (problems, hidden)
    }

    /// 依次以级别和生成条目的函数调用 `visit`，遍历本窗口使用的服务器和插件报告的诊断。
    ///
    /// 本窗口关联的文档按当前文本定位，未在任何窗口中打开的文件按缓存的诊断列出；其他窗口关联的
    /// 文件不列出。
    fn visit_problems(&self, visit: ProblemVisit<'_>) {
        let mut listed = std::collections::HashSet::new();
        let hub = self.lsp_hub();
        let hub = hub.borrow();
        let owner = self.lsp_owner();
        for (key, server) in hub.servers() {
            let Some(caps) = &server.caps else { continue };
            if server.stopping || !hub.uses(key, owner) {
                continue;
            }
            let documents = self.lsp.sessions.get(key).map(|s| &s.documents);
            let source = hub.running_key(key).map(LspSource);
            for diagnostics in server.diagnostics.values() {
                // 其他窗口打开的文件按该窗口中的文本定位，由该窗口列出。
                if hub
                    .owner(key, &diagnostics.uri)
                    .is_some_and(|(o, _)| o != owner)
                {
                    continue;
                }
                // 已打开的文档按发送时的 URI 对应，不比较还原出的路径：路径的写法（符号链接、
                // Windows 的 `\\?\` 前缀）可能与文档记录的不同。
                let open = (documents.into_iter().flatten())
                    .find(|(_, sent)| sent.uri == diagnostics.uri)
                    .and_then(|(&id, _)| self.editor.document(id))
                    .filter(|doc| doc.lsp_attached());
                if let Some((doc, path)) = open.and_then(|doc| Some((doc, doc.path.clone()?))) {
                    // 文档的诊断已合并各服务器的结果，使用多个服务器的文档只列一次。
                    if !listed.insert(doc.id) {
                        continue;
                    }
                    for (range, item) in doc.lsp_diagnostics(0..usize::MAX) {
                        visit(item.severity, &|| Problem {
                            source: None,
                            path: path.clone(),
                            position: doc
                                .text()
                                .rope()
                                .and_then(|text| caps.encoding.position(text, range.start))
                                .unwrap_or(item.range.start),
                            offset: Some(range.start),
                            revision: Some(doc.revision),
                            encoding: caps.encoding,
                            message: item.message.clone(),
                            severity: item.severity,
                        });
                    }
                } else {
                    let Some(path) = winc_editor::shell::lsp_path(&key.root, &diagnostics.uri)
                    else {
                        continue;
                    };
                    for item in &diagnostics.items {
                        visit(item.severity, &|| Problem {
                            source: source.clone(),
                            path: path.clone(),
                            position: item.range.start,
                            offset: None,
                            revision: None,
                            encoding: caps.encoding,
                            message: item.message.clone(),
                            severity: item.severity,
                        });
                    }
                }
            }
        }
        drop(hub);
        let mut open_paths = std::collections::HashSet::new();
        for doc in self.editor.documents.iter().filter(|doc| !doc.is_pending()) {
            let Some(path) = &doc.path else { continue };
            open_paths.insert(path.as_path());
            for (range, item) in doc.plugin_diagnostics(0..usize::MAX) {
                let encoding = PositionEncoding::Utf32;
                visit(item.severity, &|| Problem {
                    source: None,
                    path: path.clone(),
                    position: doc
                        .text()
                        .rope()
                        .and_then(|text| encoding.position(text, range.start))
                        .unwrap_or(item.range.start),
                    offset: Some(range.start),
                    revision: Some(doc.revision),
                    encoding,
                    message: item.message.clone(),
                    severity: item.severity,
                });
            }
        }
        let commands = (self.plugin_problem_items()).map(|found| (found, PositionEncoding::Utf8));
        let processes = (self.code_problem_items()).map(|found| (found, PositionEncoding::Utf32));
        for ((path, item), encoding) in commands.chain(processes) {
            if !open_paths.contains(path) {
                visit(item.severity, &|| Problem {
                    source: None,
                    path: path.to_path_buf(),
                    position: item.range.start,
                    offset: None,
                    revision: None,
                    encoding,
                    message: item.message.clone(),
                    severity: item.severity,
                });
            }
        }
    }

    /// 固定诊断条目并打开问题菜单，菜单结构和行样式与编译问题一致。
    fn open_lsp_problems(&mut self) {
        let (problems, hidden) = self.lsp_problems(MENU_PROBLEMS, Some(Severity::Hint));
        self.lsp.problems_hidden = hidden;
        self.lsp.problems = problems;
        if self.lsp.problems.is_empty() {
            self.flash(t!("lsp-no-problems"));
            return;
        }
        // 与状态栏的其他菜单相同：从状态项弹出，菜单项文字与状态项文字左对齐。
        let item = crate::app::StatusItem::Lsp;
        match self.hits.status.iter().find(|&&(_, i)| i == item) {
            Some(&(rect, _)) => {
                self.open_button_menu(
                    MenuButton::Status(item),
                    MenuTarget::LspProblems,
                    (rect.x - MENU_TITLE_INSET, rect.y),
                );
                self.align_popup(rect.x, None);
            }
            None => {
                let at = (self.layout.editor.right(), self.layout.editor.bottom());
                self.open_context_menu(MenuTarget::LspProblems, at);
            }
        }
    }

    /// 关闭依据服务器诊断打开的问题菜单和诊断说明；服务器停止或退出后诊断不再有效。
    pub(super) fn close_lsp_problems(&mut self) {
        let problems = (self.overlays.context_menu.as_ref())
            .is_some_and(|menu| matches!(menu.target, MenuTarget::LspProblems));
        if problems {
            self.dismiss_popup();
        }
        self.dismiss_hover_card();
        self.forget_diagnostic_hint();
    }

    /// 在同一菜单中按文件列出诊断。每组第一行是文件名，各诊断可直接点击。
    pub(in crate::app) fn lsp_problem_menu(&self) -> Vec<MenuEntry> {
        let mut menu = Vec::new();
        let mut index = 0;
        for group in self.lsp.problems.chunk_by(|a, b| a.path == b.path) {
            if index != 0 {
                menu.push(MenuEntry::Separator);
            }
            menu.push(MenuEntry::Item(MenuCommand::LspProblemFile(index), false));
            menu.extend(
                (index..index + group.len())
                    .map(|i| MenuEntry::Item(MenuCommand::LspProblem(i), true)),
            );
            index += group.len();
        }
        if self.lsp.problems_hidden > 0 {
            menu.push(MenuEntry::Separator);
            menu.push(MenuEntry::Item(MenuCommand::LspProblemsHidden, false));
        }
        menu
    }

    /// 返回问题菜单末尾说明未列出条数的文字。
    pub(in crate::app) fn lsp_problems_hidden_label(&self) -> MenuLabel {
        MenuLabel::plain(&t!("lsp-problems-hidden", count = self.lsp.problems_hidden))
    }

    /// 返回一组诊断所属的文件名和路径。
    pub(in crate::app) fn lsp_problem_file(&self, i: usize) -> MenuLabel {
        self.lsp.problems.get(i).map_or_else(
            || MenuLabel::plain(""),
            |problem| {
                MenuLabel::plain(&winc_editor::display_path(
                    &problem.path,
                    self.editor.root(),
                ))
            },
        )
    }

    /// 返回问题的说明和行号，沿用编译问题的两行标签。
    pub(in crate::app) fn lsp_problem_label(&self, i: usize) -> MenuLabel {
        let Some(problem) = self.lsp.problems.get(i) else {
            return MenuLabel::plain("");
        };
        MenuLabel {
            title: problem.message.clone(),
            subtitle: Some(t!("lsp-problem-line", line = problem.position.line + 1)),
            tooltip: None,
        }
    }

    /// 打开问题菜单中第 `i` 条诊断所在的位置。
    pub(in crate::app) fn show_lsp_problem(&mut self, i: usize) {
        if let Some(problem) = self.lsp.problems.get(i) {
            self.show_problem(problem.clone());
        }
    }

    /// 打开问题所在的源码并定位到对应的字符。
    pub(super) fn show_problem(&mut self, problem: Problem) {
        let Problem {
            source,
            path,
            position,
            offset,
            revision,
            encoding,
            ..
        } = problem;
        self.open_lsp_path_then(&path, source, move |app| {
            let Some(doc) = app.editor.active() else {
                return;
            };
            let Some(rope) = doc.text().rope() else {
                return;
            };
            let offset = offset
                .filter(|_| revision == Some(doc.revision))
                .or_else(|| encoding.offset(rope, position));
            if let Some(offset) = offset {
                let line = rope.line_of(offset);
                app.jump_to(line, offset - rope.line_start(line), 0);
            }
        });
    }
}

/// 当前文档的语言服务器状态，供状态栏文案和悬停提示使用。
enum LspState<'a> {
    /// 文档不符合语言服务器的使用条件。
    Unavailable,
    /// 正在查找服务器。
    Searching,
    /// 未找到服务器。
    Missing,
    /// 提供服务器的官方插件没有安装。
    NotInstalled,
    /// 服务器未启动；尚未确定服务器时为 `None`。
    Idle(Option<&'a ServerKey>),
    /// 服务器启动失败或异常退出，附带原因。
    Failed(&'a ServerKey, bool),
    /// 正在关闭。
    Stopping(&'a ServerKey),
    /// 同一文件已在另一个窗口中由该服务器提供功能，本窗口中的文档未关联。
    Elsewhere(&'a ServerKey),
    /// 服务器报告的进度：标题和百分比（0 到 100，未报告时为 `None`）。
    Progress(&'a ServerKey, String, Option<u32>),
    /// 已就绪，附带当前文档的错误和警告条数。
    Ready(&'a ServerKey, (usize, usize)),
    /// 正在启动。
    Starting(&'a ServerKey),
}

impl LspState<'_> {
    /// 返回文档使用多个服务器时状态的先后：数值小的更需要注意，状态栏显示最小的一个。
    fn urgency(&self) -> u8 {
        match self {
            Self::Failed(..) => 0,
            Self::Starting(_) => 1,
            Self::Progress(..) => 2,
            Self::Stopping(_) => 3,
            Self::Elsewhere(_) => 4,
            Self::Idle(_) => 5,
            Self::Ready(..) => 6,
            Self::Unavailable | Self::Searching | Self::Missing | Self::NotInstalled => 7,
        }
    }
}

/// 返回状态 `state` 在状态栏中的文案。
fn state_text(state: &LspState<'_>) -> String {
    match state {
        LspState::Unavailable => t!("lsp-unavailable-short").to_owned(),
        LspState::Searching => t!("lsp-status-searching").to_owned(),
        LspState::Missing => t!("lsp-status-missing").to_owned(),
        LspState::NotInstalled => t!("lsp-status-not-installed").to_owned(),
        LspState::Idle(None) => t!("lsp-idle").to_owned(),
        LspState::Idle(Some(key)) => t!("lsp-idle-name", server = key.name()),
        LspState::Failed(key, true) => t!("lsp-status-crashed", server = key.name()),
        LspState::Failed(key, false) => t!("lsp-failed", server = key.name()),
        LspState::Elsewhere(key) => t!("lsp-elsewhere-short", server = key.name()),
        LspState::Stopping(key) => t!("lsp-stopping", server = key.name()),
        LspState::Progress(key, _, Some(percent)) => t!(
            "lsp-progress-percent",
            server = key.name(),
            percent = *percent
        ),
        LspState::Progress(key, _, None) => t!("lsp-progress", server = key.name()),
        LspState::Ready(key, _) => key.name(),
        LspState::Starting(key) => t!("lsp-starting", server = key.name()),
    }
}

/// 返回状态 `state` 在悬停提示中的文案；与状态栏相同的返回 `None`。
fn state_tip(app: &App, state: &LspState<'_>) -> Option<String> {
    Some(match state {
        LspState::Failed(key, crashed) => {
            let hub = app.link.shared.lsp.borrow();
            let error = hub.get(key)?.error.as_deref()?;
            format!("{}\n{error}", failure::title(key, *crashed))
        }
        LspState::Elsewhere(_) => t!("lsp-elsewhere").to_owned(),
        LspState::Progress(key, title, Some(percent)) => t!(
            "lsp-progress-title-percent",
            server = key.name(),
            title = title.as_str(),
            percent = *percent
        ),
        LspState::Progress(key, title, None) => {
            t!(
                "lsp-progress-title",
                server = key.name(),
                title = title.as_str()
            )
        }
        LspState::Ready(key, (errors, warnings)) => t!(
            "lsp-ready",
            server = key.name(),
            errors = *errors,
            warnings = *warnings
        ),
        _ => return None,
    })
}

/// 返回诊断级别的先后：错误在前，提示在后。未标明级别的按错误处理，与协议对客户端的建议一致。
fn rank(severity: Option<Severity>) -> u8 {
    match severity {
        None | Some(Severity::Error) => 0,
        Some(Severity::Warning) => 1,
        Some(Severity::Information) => 2,
        Some(Severity::Hint) => 3,
    }
}
