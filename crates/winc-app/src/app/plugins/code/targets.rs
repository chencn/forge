//! 页面和主进程动作作为按钮、菜单项、快捷键和命令面板条目的目标。

use super::super::running::installed_id;
use super::place::file_fields;
use super::*;
use crate::app::plugins::interface::{GitMenuTarget, GitObject};
use crate::app::plugins::logs::stamped;
use crate::app::plugins::pages::PluginPage;

/// 命令面板和菜单中针对插件进程的操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum CodeProcessAction {
    /// 停止进程后重新启动。
    Restart,
    /// 打开插件的输出记录。
    ShowLog,
}

/// 触发主进程动作的来源，写入 `winc/action` 的 `context.source`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum CodeSource {
    /// 工具栏或标题栏上的按钮。
    Button,
    /// 右键菜单项。
    Menu,
    /// 快捷键。
    Key,
    /// 命令面板。
    Palette,
}

/// 页面操作保留触发时的标签及文件，不能随焦点移动。
pub(super) struct PendingAction {
    pub(super) doc: DocumentId,
    file: Option<PathBuf>,
    action: String,
    context: Json,
    bytes: usize,
}

impl Process {
    /// 标签关闭或换绑文件时撤销尚未交付的操作，释放启动队列占用的额度。
    pub(super) fn cancel_page_actions(&mut self, doc: DocumentId) {
        self.actions.retain(|a| {
            if a.doc == doc {
                self.queued_bytes -= a.bytes;
                return false;
            }
            true
        });
    }
}

impl CodeSource {
    /// 协议中的名称。
    fn name(self) -> &'static str {
        match self {
            Self::Button => "button",
            Self::Menu => "menu",
            Self::Key => "key",
            Self::Palette => "palette",
        }
    }
}

/// 返回页面标签 `page` 的 `winc/pageOpened` 参数，按 `grants` 和 `roots` 脱敏预览源文档路径，
/// 并附上最近记下的内容尺寸 `width` 与 `height`。
pub(in crate::app::plugins) fn opened_params_for(
    page: &PluginPage,
    grants: &[Permission],
    roots: (Option<&Path>, Option<&Path>),
) -> Json {
    let mut fields = page_fields_for(page, grants, roots);
    fields.extend(page.size.fields());
    Json::object(fields)
}

/// 页面标签 `page` 的标识和标签编号，文件页面另有文件的 `path` 与 `remote`（见 [`file_fields`]）。
fn page_fields_for(
    page: &PluginPage,
    grants: &[Permission],
    roots: (Option<&Path>, Option<&Path>),
) -> Vec<(&'static str, Json)> {
    let mut fields = vec![
        ("page", Json::String(page.page.clone())),
        ("tab", Json::Number(page.doc.0 as f64)),
    ];
    if let Some(source) = &page.preview {
        let visible = scope::path_visible(grants, roots, source.path.as_deref());
        let (path, remote) = file_fields(visible);
        fields.extend([
            ("path", path),
            ("remote", remote),
            (
                "preview",
                Json::object([
                    ("document", Json::Number(source.doc.0 as f64)),
                    ("revision", Json::Number(source.revision as f64)),
                    ("language", Json::String(source.language.into())),
                ]),
            ),
        ]);
    } else if let Some(file) = page.file.as_deref() {
        let (path, remote) = file_fields(Some(file));
        fields.extend([("path", path), ("remote", remote)]);
    }
    fields
}

/// 返回页面标签 `page` 的 `winc/pageOpened` 参数：页面标识、标签编号，文件页面另有文件的
/// `path` 与 `remote`（见 [`file_fields`]）。
pub(in crate::app::plugins) fn opened_params(page: &PluginPage) -> Json {
    opened_params_for(page, &[Permission::AllFiles], (None, None))
}

/// 标签作为动作目标或焦点时共用的页面字段。
pub(super) fn page_target(page: &PluginPage) -> BTreeMap<String, Json> {
    let mut fields: BTreeMap<String, Json> =
        (page_fields_for(page, &[Permission::AllFiles], (None, None)).into_iter())
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
    fields.insert("plugin".into(), Json::String(page.plugin.clone()));
    fields
}

/// `path` 是否为本机的绝对路径或远端的路径。
fn locatable(path: &Path) -> bool {
    path.is_absolute() || winc_backend::is_remote(path)
}

/// 把 Git 菜单对象 `git` 的字段加入 `winc/action` 的 `context`：仓库根目录的 `path` 与
/// `remote`，以及对象的提交号、说明、分支、标签或储藏。
fn git_fields(git: &GitMenuTarget, fields: &mut Vec<(&'static str, Json)>) {
    let (path, remote) = file_fields(Some(&git.repository));
    fields.push((
        "repository",
        Json::object([("path", path), ("remote", remote)]),
    ));
    let text = |value: &str| Json::String(value.to_owned());
    match &git.object {
        GitObject::Commit { commit, subject } => {
            fields.extend([("commit", text(commit)), ("subject", text(subject))]);
        }
        GitObject::Stash { name, subject } => {
            fields.extend([("stash", text(name)), ("subject", text(subject))]);
        }
        GitObject::Change { commit, staged, .. } => {
            fields.extend(commit.as_deref().map(|commit| ("commit", text(commit))));
            fields.extend(staged.map(|staged| ("staged", Json::Bool(staged))));
        }
        GitObject::Branch { name, remote } => {
            fields.extend([
                ("branch", text(name)),
                ("remoteBranch", Json::Bool(*remote)),
            ]);
        }
        GitObject::Tag(name) => fields.push(("tag", text(name))),
        GitObject::Repository => {}
    }
}

impl App {
    /// 目标 `target` 现在是否可用：插件的主进程已可使用，页面已声明。
    pub(in crate::app) fn code_available(&self, target: &CodeTarget) -> bool {
        self.contributions()
            .is_some_and(|all| all.code_usable(target))
    }

    /// 第 `index` 个键绑定指向的目标现在是否可用。
    pub(in crate::app) fn code_key_available(&self, index: usize) -> bool {
        (self.contributions())
            .and_then(|all| all.code_keys.get(index))
            .is_some_and(|(_, _, target)| self.code_available(target))
    }

    /// 执行目标 `target`，返回目标是否可用。
    ///
    /// 页面目标打开页面标签，动作目标把动作连同触发的来源 `source` 和对象 `at` 交给进程。
    /// 进程尚未运行时先启动它。
    pub(in crate::app) fn run_code_target(
        &mut self,
        target: &CodeTarget,
        source: CodeSource,
        at: PluginTarget<'_>,
    ) -> bool {
        if !self.code_available(target) {
            return false;
        }
        match target {
            CodeTarget::Page { plugin, page } => self.open_code_page(plugin, page),
            CodeTarget::Main { plugin, action } => {
                self.flush_page_inputs();
                let tab = match at {
                    PluginTarget::Active => self.editor.active().map(|doc| doc.id),
                    _ => at.tab(),
                };
                let page = tab
                    .and_then(|id| self.plugin_page(id))
                    .filter(|p| p.plugin == *plugin);
                if page.is_some_and(PluginPage::detached) {
                    return false;
                }
                let omitted = self.action_path_omitted(plugin, at);
                let context = self.code_context_for(plugin, source, at);
                let doc = page.map(|p| p.doc);
                self.run_code_action(plugin, action, context, doc);
                if omitted {
                    let message = t!("plugin-log-code-path-omitted");
                    self.code_log(plugin, &stamped(message));
                }
            }
        }
        true
    }

    fn action_path_omitted(&self, plugin: &str, at: PluginTarget<'_>) -> bool {
        let grants = self
            .contributions()
            .and_then(|all| all.code.get(plugin))
            .map_or(&[][..], |c| &c.grants);
        let roots = self.workspace_roots();
        let (raw, page_id) = match at {
            PluginTarget::Active => {
                let doc = self.editor.active();
                let path = doc
                    .filter(|d| !d.is_new_file() && !d.is_pending())
                    .and_then(|d| d.path.as_deref());
                (path, doc.map(|d| d.id))
            }
            PluginTarget::Tab(id) => {
                let path = self
                    .editor
                    .document(id)
                    .filter(|d| !d.is_new_file())
                    .and_then(|_| self.document_file_target(id));
                (path, Some(id))
            }
            PluginTarget::Picked(item) => return self.action_path_omitted(plugin, item.document()),
            _ => return false,
        };
        if let Some(page) = page_id.and_then(|id| self.plugin_page(id)) {
            return page.plugin != plugin
                && page.preview.is_none()
                && page
                    .file
                    .as_deref()
                    .filter(|path| locatable(path))
                    .is_some_and(|path| scope::path_visible(grants, roots, Some(path)).is_none());
        }
        raw.filter(|path| locatable(path))
            .is_some_and(|path| scope::path_visible(grants, roots, Some(path)).is_none())
    }

    /// 返回面向指定 `plugin` 的 `winc/action` 上下文：对 `Active`/`Tab` 目标按插件文件权限脱敏越界路径。
    pub(in crate::app) fn code_context_for(
        &self,
        plugin: &str,
        source: CodeSource,
        at: PluginTarget<'_>,
    ) -> Json {
        let grants = self
            .contributions()
            .and_then(|all| all.code.get(plugin))
            .map_or(&[][..], |c| &c.grants);
        let roots = self.workspace_roots();
        let target = match at {
            PluginTarget::Active => self.editor.active().map(|doc| ("editor", doc.id)),
            PluginTarget::Tab(id) => Some(("tab", id)),
            PluginTarget::Picked(item) => {
                return self.code_context_for(plugin, source, item.document());
            }
            _ => None,
        };
        if let Some((kind, id)) = target
            && let Some(page) = self.plugin_page(id)
        {
            let Json::Object(mut fields) = opened_params_for(page, grants, roots) else {
                return Json::Object(BTreeMap::new());
            };
            fields.insert("plugin".into(), Json::String(page.plugin.clone()));
            if page.plugin != plugin
                && page.preview.is_none()
                && page.file.is_some()
                && scope::path_visible(grants, roots, page.file.as_deref()).is_none()
            {
                fields.insert("path".into(), Json::Null);
                fields.insert("remote".into(), Json::Null);
            }
            fields.insert("source".into(), Json::String(source.name().into()));
            fields.insert("target".into(), Json::String(kind.into()));
            return Json::Object(fields);
        }
        let (kind, path): (&str, Option<&Path>) = match at {
            PluginTarget::Active => {
                let doc = (self.editor.active()).filter(|d| !d.is_new_file() && !d.is_pending());
                ("editor", doc.and_then(|d| d.path.as_deref()))
            }
            PluginTarget::File(path) => ("file", Some(path)),
            PluginTarget::Folder(path) => ("folder", Some(path)),
            PluginTarget::Tab(id) => {
                let doc = self.editor.document(id).filter(|d| !d.is_new_file());
                ("tab", doc.and_then(|_| self.document_file_target(id)))
            }
            PluginTarget::Multiple(_) | PluginTarget::Picked(_) => ("files", None),
            PluginTarget::Git(git) => (git.location().name(), git.file()),
        };
        let path = match at {
            PluginTarget::Active | PluginTarget::Tab(_) => scope::path_visible(grants, roots, path),
            _ => path,
        };
        let mut fields = vec![
            ("source", Json::String(source.name().to_owned())),
            ("target", Json::String(kind.to_owned())),
        ];
        if let PluginTarget::Multiple(paths) = at {
            let (paths, remote): (Vec<Json>, Vec<Json>) = (paths.iter())
                .filter(|path| locatable(path))
                .map(|path| file_fields(Some(path)))
                .unzip();
            fields.push(("paths", Json::Array(paths)));
            fields.push(("remote", Json::Array(remote)));
        } else if let Some(path) = path.filter(|path| locatable(path)) {
            let (path, remote) = file_fields(Some(path));
            fields.push(("path", path));
            fields.push(("remote", remote));
        }
        if let PluginTarget::Git(git) = at {
            git_fields(git, &mut fields);
        }
        Json::object(fields)
    }

    /// 打开插件 `plugin` 的页面 `page`，记下用户操作了插件。侧栏页面在侧栏中显示，收缩栏
    /// 在文件树下方展开，面板页面在面板中显示，停靠页面在终端停靠栏中显示。
    fn open_code_page(&mut self, plugin: &str, page: &str) {
        if self
            .contributions()
            .and_then(|all| all.code.get(plugin))
            .is_some_and(|code| {
                code.pages
                    .iter()
                    .any(|p| p.id == page && p.preview.is_some())
            })
        {
            return self.choose_plugin_preview(Some((plugin, page)));
        }
        if self.code_page_in_sidebar(plugin, page) {
            return self.show_plugin_page_view(plugin, page);
        }
        if self.code_page_in_section(plugin, page) {
            return self.show_plugin_section(plugin, page);
        }
        if self.code_page_in_panel(plugin, page) {
            return self.toggle_plugin_panel_page(plugin, page);
        }
        if self.code_page_in_dock(plugin, page) {
            return self.show_plugin_dock_page(plugin, page);
        }
        if self.show_code_page(plugin, page, None).is_some() {
            self.code_interacted(plugin);
        }
    }

    /// 打开插件 `plugin` 的页面 `page` 并切换过去，`file` 为文件页面所示的文件（编辑器中的
    /// 文档路径），返回标签的文档标识和是否新开了标签。
    ///
    /// 文件页面的标签标题为文件名，其余为清单中的标题。新开了标签而进程已在运行时通知进程，
    /// 进程没有运行时启动它。插件功能关闭时返回 `None`。
    pub(in crate::app) fn show_code_page(
        &mut self,
        plugin: &str,
        page: &str,
        file: Option<&Path>,
    ) -> Option<(DocumentId, bool)> {
        let title = self.code_page_title(plugin, page, file);
        let (doc, opened) = self.open_page_tab(plugin, page, file, &title)?;
        if !self.plugin_page(doc).is_some_and(PluginPage::detached) {
            self.activate_page(plugin, doc, opened);
        }
        Some((doc, opened))
    }

    /// 启动进程时发送全部已打开的页面，已有进程只接收新开的页面。
    pub(in crate::app::plugins) fn activate_page(
        &mut self,
        plugin: &str,
        doc: DocumentId,
        opened: bool,
    ) {
        match self.code_activate(plugin, false) {
            Ok(false) if opened => {
                if let Some(process) = self
                    .plugins
                    .as_mut()
                    .and_then(|p| p.code.running.get_mut(plugin))
                    && (process.phase == Phase::Starting || !process.reopen.is_empty())
                    && process.queue.is_empty()
                {
                    process.reopen.push_back(doc);
                } else {
                    self.code_page_reopened(doc);
                }
            }
            Ok(_) => {}
            Err(reason)
                if self
                    .plugins
                    .as_ref()
                    .and_then(|p| p.code.running.get(plugin))
                    .is_some_and(|p| p.phase == Phase::Draining) =>
            {
                if opened && let Some(page) = self.plugin_page_mut(doc) {
                    page.state = PageState::Failed(reason.into());
                    self.request_redraw();
                }
            }
            Err(reason) => self.code_fail_pages(plugin, &reason),
        }
    }

    /// 把标签 `doc` 中页面的 `winc/pageOpened` 发给插件进程，进程没有运行时不做什么。
    pub(in crate::app) fn code_page_reopened(&mut self, doc: DocumentId) {
        self.note_page_size(doc);
        let Some(page) = (self.plugins.as_ref()).and_then(|p| p.pages.get(doc)) else {
            return;
        };
        if page.detached() {
            return;
        }
        let (plugin, params) = {
            let grants = self
                .contributions()
                .and_then(|all| all.code.get(&page.plugin))
                .map_or(&[][..], |c| &c.grants);
            let roots = self.workspace_roots();
            (page.plugin.clone(), opened_params_for(page, grants, roots))
        };
        if let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(&plugin))
            && !process.reopen.contains(&doc)
            && process.send(
                messages::notification("winc/pageOpened", params),
                Instant::now(),
            )
        {
            process.opened.insert(doc);
        }
    }

    /// 插件 `plugin` 的页面 `page` 的标签默认的标题：文件页面为文件 `file` 的名字，其余为清单中
    /// 的标题。
    pub(in crate::app) fn code_page_title(
        &self,
        plugin: &str,
        page: &str,
        file: Option<&Path>,
    ) -> String {
        if let Some(file) = file {
            return winc_editor::display_name(file).into_owned();
        }
        let target = CodeTarget::Page {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
        };
        (self.contributions()).map_or_else(String::new, |all| all.code_title(&target).to_owned())
    }

    /// 把动作 `action` 和 `context` 交给插件 `plugin` 的进程。
    fn run_code_action(
        &mut self,
        plugin: &str,
        action: &str,
        context: Json,
        doc: Option<DocumentId>,
    ) {
        if !self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .is_some_and(|p| matches!(p.phase, Phase::Starting | Phase::Running))
            && let Err(reason) = self.code_activate(plugin, false)
        {
            return self.code_failed(plugin, &reason);
        }
        self.code_interacted(plugin);
        let Some(doc) = doc else {
            return self.send_action(plugin, action, context, None);
        };
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return;
        };
        let Some(page) = plugins.pages.get(doc) else {
            return;
        };
        if process.phase == Phase::Running
            && process.reopen.is_empty()
            && process.queue.is_empty()
            && !process.actions.iter().any(|a| a.doc == doc)
            && process.opened.contains(&doc)
            && matches!(page.state, PageState::Ready(_))
            && self.editor.page_index(doc).is_some()
        {
            let edit = page.editing.persists(action, false).then_some(doc);
            return self.send_action(plugin, action, context, edit);
        }
        let bytes = action.len()
            + context.compact().len()
            + page.file.as_ref().map_or(0, |p| p.as_os_str().len())
            + 256;
        if process.queue.len() + process.actions.len() >= MAX_QUEUED
            || bytes > STARTUP_BYTES - process.queued_bytes
        {
            process.phase = Phase::Failed;
            return;
        }
        process.queued_bytes += bytes;
        process.actions.push(PendingAction {
            doc,
            file: page.file.clone(),
            action: action.into(),
            context,
            bytes,
        });
    }

    /// 同一标签的操作按触发顺序处理，尚未渲染的页面不阻塞其他标签。
    pub(super) fn flush_page_actions(&mut self, plugin: &str) -> bool {
        let Some(plugins) = &mut self.plugins else {
            return false;
        };
        let Some(process) = plugins.code.running.get_mut(plugin) else {
            return false;
        };
        if process.phase != Phase::Running
            || !process.reopen.is_empty()
            || !process.queue.is_empty()
        {
            return false;
        }
        let due = process.actions.extract_if(.., |action| {
            plugins
                .pages
                .get(action.doc)
                .is_none_or(|p| !matches!(p.state, PageState::Starting))
        });
        let ready: Vec<_> = due.take(BATCH).collect();
        let more = ready.len() == BATCH;
        for pending in &ready {
            process.queued_bytes -= pending.bytes;
        }
        for pending in ready {
            let doc = pending.doc;
            let Some(plugins) = &self.plugins else { break };
            let Some(process) = plugins
                .code
                .running
                .get(plugin)
                .filter(|p| p.phase == Phase::Running)
            else {
                break;
            };
            let Some(page) = plugins.pages.get(doc).filter(|p| {
                p.plugin == plugin
                    && !p.detached()
                    && p.file == pending.file
                    && matches!(p.state, PageState::Ready(_))
                    && process.opened.contains(&doc)
                    && self.editor.page_index(doc).is_some()
            }) else {
                continue;
            };
            let edit = page.editing.persists(&pending.action, false).then_some(doc);
            self.send_action(plugin, &pending.action, pending.context, edit);
        }
        more
    }

    fn send_action(&mut self, plugin: &str, action: &str, context: Json, edit: Option<DocumentId>) {
        let mut fields = vec![
            ("action", Json::String(action.to_owned())),
            ("context", context),
        ];
        if let Some(id) = edit {
            let Some(version) = self.next_page_version(id) else {
                return;
            };
            fields.push(("version", Json::Number(version as f64)));
        }
        self.code_send(plugin, "winc/action", Json::object(fields));
    }

    /// 返回命令面板中第 `index` 个页面条目：插件标识、插件和页面。
    pub(in crate::app) fn plugin_code_page(
        &self,
        index: usize,
    ) -> Option<(&str, &CodePlugin, &CodePage)> {
        self.contributions()?.code_pages().nth(index)
    }

    /// 命令面板中针对进程的条目数：每个可用的代码插件两条，先重新启动后输出记录。
    pub(in crate::app) fn code_process_count(&self) -> usize {
        self.contributions().map_or(0, |all| all.code.len() * 2)
    }

    /// 返回命令面板中第 `index` 个针对进程的条目：插件标识、插件和操作。
    pub(in crate::app) fn code_process_entry(
        &self,
        index: usize,
    ) -> Option<(&str, &CodePlugin, CodeProcessAction)> {
        let (id, code) = self.contributions()?.code.iter().nth(index / 2)?;
        let action = if index.is_multiple_of(2) {
            CodeProcessAction::Restart
        } else {
            CodeProcessAction::ShowLog
        };
        Some((id.as_str(), code, action))
    }

    /// 返回位于目录 `path` 的插件的标识，插件不是可用的代码插件时为 `None`。
    pub(in crate::app) fn code_plugin_at(&self, path: &Path) -> Option<String> {
        let catalog = self.plugins.as_ref()?.catalog.as_ref()?;
        let id = installed_id(catalog.plugins.iter().find(|each| each.folder == path)?)?;
        self.contributions()?
            .code
            .contains_key(id)
            .then(|| id.to_owned())
    }

    /// 对插件 `plugin` 的进程执行操作 `action`。
    pub(in crate::app) fn run_code_process_action(
        &mut self,
        plugin: &str,
        action: CodeProcessAction,
    ) {
        if self.is_settings_window() {
            match action {
                CodeProcessAction::Restart => self
                    .link
                    .shared
                    .request(crate::winc::Request::RestartCodePlugin(plugin.to_owned())),
                CodeProcessAction::ShowLog => {
                    let fallback = self.plugin_runtime.command_runs.logs.text(plugin);
                    self.hand_to_editor(crate::winc::EditorRequest::ShowPluginLog(
                        plugin.to_owned(),
                        fallback,
                    ));
                }
            }
            return;
        }
        match action {
            CodeProcessAction::Restart => self.code_restart(plugin),
            CodeProcessAction::ShowLog => self.show_plugin_log(plugin),
        }
    }

    /// 停止插件 `plugin` 正在运行的进程并重新启动，不理会近期意外退出的次数。
    ///
    /// 插件的页面回到启动中的状态。无法启动时页面显示原因，没有页面时显示通知。
    pub(crate) fn code_restart(&mut self, plugin: &str) {
        let id = plugin.to_owned();
        let generation = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.running.get(plugin))
            .map(|p| p.generation);
        self.after_page_messages(Some(plugin), None, move |app| {
            if app
                .plugins
                .as_ref()
                .and_then(|p| p.code.running.get(&id))
                .map(|p| p.generation)
                == generation
            {
                app.restart_after_messages(&id);
            }
        });
    }

    fn restart_after_messages(&mut self, plugin: &str) {
        if self.keep_editing_pages(Some(plugin)) {
            return;
        }
        if self
            .plugins
            .as_ref()
            .is_some_and(|p| p.code.running.contains_key(plugin))
        {
            self.code_log(plugin, &stamped(t!("plugin-log-stopped")));
            self.code_remove(plugin, false);
        }
        if let Err(reason) = self.code_activate(plugin, true) {
            self.code_failed(plugin, &reason);
        }
    }
}
