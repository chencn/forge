//! 目录的打开、切换和关闭，最近打开的目录，以及每个目录的现场（标签和当前标签）。

use std::sync::PoisonError;

use super::*;

/// 开始页（没有打开目录时）和欢迎页（打开了目录但没有标签时）上可以点击的项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartAction {
    /// 打开应用设置（`⌘,`）。
    Settings,
    /// 新建未命名文件（`⌘N`）。
    NewFile,
    /// macOS 上打开文件或目录（`⌘O`），选择器中都能选；其他平台上只打开文件（`Ctrl+O`）。
    Open,
    /// 打开目录（`Ctrl+K Ctrl+O`）；只在选择器不能同时选文件和目录的平台上显示。
    OpenFolder,
    /// 打开克隆仓库的对话框；只在 Git 模块开着时显示。
    CloneRepository,
    /// 连接到 SSH 主机；只在远程模块开着时显示。
    Remote,
    /// 打开最近列表中的目录，参数为列表下标（从 0 起）。
    Recent(usize),
    /// 打开最近列表中的文件，参数为文件列表下标。
    RecentFile(usize),
    /// 从最近列表中移除文件，参数为文件列表下标。
    ForgetFile(usize),
    /// 询问是否清空最近列表。
    ClearRecent,
    /// 最近列表末尾的「更多…」：在「打开最近的项目」面板中查找未列出的各项。
    MoreRecent,
    /// 从最近列表中移除一项（悬停时右端的 ✕），参数为列表下标（从 0 起）。
    Forget(usize),
    /// 「首次设置」：弹出「语言」菜单。
    Language,
    /// 「首次设置」：改用外观（跟随系统、浅色或深色）。
    Appearance(winc_config::ThemeChoice),
    /// 「首次设置」：弹出当前外观的「主题」菜单。
    Theme,
    /// 「首次设置」：开启或关闭一个可选模块。
    Module(Setting),
    /// 「首次设置」第一页底部的「继续」：进入快捷键一页。
    SetupNext,
    /// 「首次设置」快捷键一页底部的「返回」。
    SetupBack,
    /// 「首次设置」快捷键一页中的一项，参数见 `SetupKeys::choice`。
    SetupKeymap(usize),
    /// 「首次设置」快捷键一页底部的「完成」：结束首次设置。
    FinishSetup,
    /// 欢迎页上的一项常用操作：执行该命令，同按它的快捷键。
    Command(winc_keymap::Action),
}

impl App {
    /// 打开目录 `path`（「打开」面板、最近列表、拖进窗口）。
    ///
    /// 窗口里已经开着另一个目录时，按 `editor.openFolderInNewWindow` 在新窗口打开，或在本窗口
    /// 作为新的项目会话打开（原项目留在后台页签）；没有设置时弹出提示框询问。其余情况同
    /// [`Self::switch_folder`]。
    /// `path` 可以是项目文件（见 [`super::project`]），按其第一个目录判断；该目录位于未连接的
    /// 远端主机时先连接，再打开项目。
    pub(in crate::app) fn open_folder(&mut self, path: &Path) {
        if let Some((target, folder, virtual_root)) = self.wsl_remote_folder(path) {
            if winc_backend::remote::is_connected(&target)
                || self
                    .link
                    .shared
                    .window_with(&virtual_root, self.link.key)
                    .is_some()
            {
                self.open_folder(&virtual_root);
            } else {
                self.remote_open(target, folder, crate::app::remote::After::Open);
            }
            return;
        }
        let Some((root, project)) = self.folder_target(path) else {
            return;
        };
        // 连接成功后远端模块打开的是项目的第一个目录，此处改为打开项目。
        if project.is_none()
            && let Some(file) = self.remote.project.take()
            && self.project_of(&file).is_ok_and(|p| p.root == root)
        {
            self.open_folder(&file);
            return;
        }
        if let Some(project) = &project
            && let Some(at) = winc_backend::locate(&root)
            && !winc_backend::remote::is_connected(&at.target)
        {
            self.remote.project = Some(project.file.clone());
            self.reopen_remote(&root);
            return;
        }
        let target = project.map_or(root.clone(), |project| project.file);
        let other = self.editor.root().is_some_and(|open| open != root);
        // 开在另一个窗口里时由 `switch_folder` 切到该窗口。
        let elsewhere = self.link.shared.window_with(&root, self.link.key).is_some();
        if !other || elsewhere {
            self.switch_folder(&target);
            return;
        }
        match self.config.open_folder_in_new_window {
            Some(true) => self.new_window(Some(target)),
            Some(false) => self.open_folder_as_project(&target, &root),
            None => self.ask_open_folder(target),
        }
    }

    /// 在当前窗口把本机项目/目录 `target` 打开为新的项目会话，当前项目留在后台页签。
    ///
    /// 多项目页签依赖每个项目独立的会话；如果沿用 `switch_folder` 会替换当前项目，
    /// 退出时只保存最近打开的一个。单独构造的测试 App、没有当前项目或远端目录时退回
    /// `switch_folder`。
    fn open_folder_as_project(&mut self, target: &Path, root: &Path) {
        if self.link.shared.open_folders_as_projects.get()
            && self.editor.root().is_some()
            && !winc_backend::is_remote(root)
        {
            self.link
                .shared
                .request(crate::winc::Request::OpenProject(target.to_path_buf()));
        } else {
            self.switch_folder(target);
        }
    }

    /// 询问在新窗口还是此窗口打开目录 `target`，或者把它加入当前项目。
    ///
    /// 按钮从右向左为「此窗口」（↩）、「新窗口」、「添加到此项目」、「取消」（Esc），上方是
    /// 「不再询问」勾选框；「添加到此项目」仅在 `target` 可加入当前项目时出现，选择它不记录
    /// 「不再询问」。
    /// 没有窗口（测试中）时直接在此窗口打开。
    fn ask_open_folder(&mut self, target: PathBuf) {
        if self.window.handle.is_some() {
            use crate::app::AlertButton;
            use winc_i18n::t;

            let name = winc_editor::display_name(&target);
            let current = self.editor.root().map(winc_editor::display_name);
            let message = t!("workspace-open-folder-where", name = name);
            let detail = t!(
                "workspace-open-folder-where-detail",
                current = current.unwrap_or_default()
            );
            let attach =
                (self.editor.workspace.as_ref()).is_some_and(|ws| ws.can_add_folder(&target));
            let mut buttons = vec![
                AlertButton::new(t!("workspace-open-folder-this-window")),
                AlertButton::new(t!("workspace-open-folder-new-window")),
            ];
            if attach {
                buttons.push(AlertButton::new(t!("workspace-open-folder-attach")));
            }
            buttons.push(AlertButton::cancel(t!("common-cancel")));
            let asked = Some((t!("workspace-tree-dont-ask"), false));
            self.show_alert(
                &message,
                &detail,
                buttons,
                asked,
                move |index, never| match index {
                    0 | 1 => Some(UserEvent::OpenFolderIn(target.clone(), index == 1, never)),
                    2 if attach => Some(UserEvent::AttachFolder(target.clone())),
                    _ => None,
                },
            );
            return;
        }

        self.switch_folder(&target);
    }

    /// 处理「要在哪里打开」提示框上的选择：`new_window` 为真时在新窗口打开 `path`，否则在此
    /// 窗口打开。
    ///
    /// `never_ask` 为真（勾选了「不再询问」）时把这次的选择写入配置，之后不再询问。
    pub(in crate::app) fn open_folder_in(
        &mut self,
        path: &Path,
        new_window: bool,
        never_ask: bool,
    ) {
        if never_ask {
            self.config.open_folder_in_new_window = Some(new_window);
            self.save_config();
        }
        if new_window {
            self.new_window(Some(path.to_path_buf()));
        } else {
            self.switch_folder(path);
        }
    }

    /// 打开目录 `path`。
    ///
    /// 已经打开了其他目录时先记录其现场，备份或询问未保存的修改，再关闭原目录的标签和终端。
    /// 终端有程序在运行时先确认。`path` 就是当前目录时只显示文件树；已在
    /// 另一个 winc 窗口里打开时切到该窗口。
    ///
    /// `path` 为项目文件时打开项目；其第一个目录已在当前窗口打开时就地载入项目。
    pub(in crate::app) fn switch_folder(&mut self, path: &Path) {
        let Some((folder, project)) = self.folder_target(path) else {
            return;
        };
        let target = project.as_ref().map_or(folder.clone(), |p| p.file.clone());

        // 开在另一个窗口里：切到该窗口，不在当前窗口再打开。
        if self.focus_window_with(&folder) {
            return;
        }

        match self.editor.root().map(Path::to_path_buf) {
            Some(root) if winc_editor::same_folder(&root, &folder) => {
                if let Some(project) = &project {
                    self.apply_project(project);
                }
                self.show_files();
            }
            // 终端随原目录一起关掉（标签记入原目录的现场），有程序在运行时先确认。
            Some(_) => {
                let request = CloseRequest::Switch(target);
                if !self.confirm_terminal_quit(request.clone()) {
                    self.request_close(request);
                }
            }
            // 没有打开目录时，窗口里带内容的未命名文档要问过才移入该目录。
            None if self.window.handle.is_some() && self.has_unsaved_untitled() => {
                self.ask_move_untitled(target);
            }
            None => self.open_first_folder(&target),
        }
    }

    /// 窗口里是否有带未保存内容的未命名文档。
    fn has_unsaved_untitled(&self) -> bool {
        (self.editor.documents.iter()).any(crate::app::lifecycle::closing::is_unsaved_untitled)
    }

    /// 在没有打开目录的窗口中打开 `target`。
    ///
    /// 启动时开着、尚未输入过内容的终端由该目录的终端替换，用过的保留。窗口里的标签随目录一起
    /// 保留，未命名文档的备份随之改放到该目录名下。
    pub(in crate::app) fn open_first_folder(&mut self, target: &Path) {
        if self.editor.root().is_some() {
            self.switch_folder(target);
            return;
        }
        let target = target.to_path_buf();
        self.after_page_messages(None, None, move |app| {
            if app.editor.root().is_some() || app.keep_editing_pages(None) {
                return;
            }
            if app.terminals_untouched() {
                app.close_all_terminal_tabs();
            }
            app.open_folder_now(&target);
        });
    }

    /// 询问是否把窗口里的未命名文档移入要打开的目录 `target`。
    ///
    /// 选择「移入」时在此窗口打开目录，未命名文档成为该目录的文档。选择「新窗口」时在新窗口
    /// 打开目录，未命名文档及其备份留在此窗口，不做任何改动。取消则什么都不做。
    fn ask_move_untitled(&mut self, target: PathBuf) {
        use crate::app::AlertButton;
        use winc_i18n::t;

        let count = (self.editor.documents.iter())
            .filter(|doc| crate::app::lifecycle::closing::is_unsaved_untitled(doc))
            .count();
        let name = winc_editor::display_name(&target).into_owned();
        let message = t!(
            "workspace-move-untitled",
            count = count,
            name = name.as_str()
        );
        let detail = t!("workspace-move-untitled-detail", name = name.as_str());
        let buttons = vec![
            AlertButton::new(t!("workspace-move-untitled-move")),
            AlertButton::new(t!("workspace-open-folder-new-window")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(
            &message,
            &detail,
            buttons,
            None,
            move |index, _| match index {
                0 => Some(UserEvent::OpenFolderWithUntitled(target.clone())),
                1 => Some(UserEvent::OpenFolderIn(target.clone(), true, false)),
                _ => None,
            },
        );
    }

    /// 立即打开目录 `path` 并恢复该目录上次的标签，启动时新建的文件尚未修改时先关掉。
    ///
    /// 不处理当前已打开的目录和其他标签，调用方须先完成这些处理。`path` 为项目文件时打开项目。
    /// 目录所在的远端主机没有连接时先在后台连接。
    pub(crate) fn open_folder_now(&mut self, path: &Path) {
        if let Some((target, folder, virtual_root)) = self.wsl_remote_folder(path) {
            if winc_backend::remote::is_connected(&target) {
                self.open_folder_now(&virtual_root);
            } else {
                self.remote_open(target, folder, crate::app::remote::After::Open);
            }
            return;
        }
        let Some((folder, project)) = self.folder_target(path) else {
            return;
        };
        if let Some(at) = winc_backend::locate(&folder)
            && !winc_backend::remote::is_connected(&at.target)
        {
            if let Some(project) = project {
                self.remote.project = Some(project.file);
            }
            self.reopen_remote(&folder);
            return;
        }
        let path = folder.as_path();
        if let Some(index) = self.startup_file_index() {
            self.discard_tab(self.editor.documents[index].id);
        }
        // 规则先登记好，目录读出的第一层就不列出这些条目。
        self.register_exclude(path);
        // 有事件循环时目录交给后台读：它可能在很慢的磁盘或网络盘上。测试中就地读。
        let opened = match self.link.proxy {
            Some(_) => self.editor.open_folder_later(path),
            None => self.editor.open_folder(path),
        };
        if let Err(e) = opened {
            self.prune_config_problems();
            let name = winc_editor::display_name(path);
            self.notify(
                NoticeKind::Error,
                winc_i18n::t!(
                    "workspace-open-folder-failed",
                    name = name,
                    error = e.to_string()
                ),
            );
            return;
        }

        self.panels.tree.scans = Default::default();
        self.code_watch_host();
        self.apply_compact_folders();
        self.apply_tree_sort_order();
        self.apply_tree_details();
        if let Some(project) = &project {
            self.load_project(project);
        }
        // 同一目录以前按真实路径记下的现场和最近列表中的位置，改到打开时的写法下；须在记下
        // 这次打开（`folder_opened`）之前，否则新写法已有一份空现场。
        let links = self.editor.folder_links();
        if let Some((root, real)) = (self.editor.root())
            .and_then(|root| Some((root.to_path_buf(), links.real_of(root)?.to_path_buf())))
        {
            self.update_state(move |state| state.rename_folder(&real, &root));
        }
        self.folder_opened();
        let focus = match self.panels.sidebar.view {
            SidebarView::Files => Focus::Tree,
            SidebarView::Search => Focus::GlobalQuery,
            SidebarView::Commit => self.commit_view_focus(),
            SidebarView::Plugin(_) => Focus::SidebarPage,
        };
        self.set_focus(focus);

        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        // 项目的现场以项目文件为键；兼容旧版本以第一个目录为键、属于同一项目的现场。
        let session = match &project {
            Some(project) => (self.state.session_for(&project.file).cloned()).or_else(|| {
                let old = self.state.session_for(&root)?;
                (old.project.as_ref() == Some(&project.file)).then(|| old.clone())
            }),
            None => self.state.session_for(&root).cloned(),
        };
        // 单独打开一组中的打开的目录时不恢复附加的目录，这一组仍记在会话里。
        let alone = self.disk.open_alone.take().is_some_and(|path| path == root);
        self.disk.solo = alone && session.as_ref().is_some_and(|s| !s.folders.is_empty());
        match &project {
            Some(_) => {}
            None if !self.disk.solo => {
                self.restore_group(session.as_ref());
                self.add_idea_modules(&root);
            }
            None => {}
        }
        self.watch_extra_folders();
        // 目录打开时已查过仓库（`folder_opened`），那时附加的目录还没有恢复，其中的仓库补查一遍。
        if !self.extra_folders().is_empty() {
            self.git_discover();
            self.git_scan_repositories();
        }
        // 备份和各标签的文件在后台读：要等备份锁，目录可能在很慢的磁盘上。
        self.disk.restoring = Some(root.clone());
        let backups = self.backup.root.clone();
        let slot = Arc::clone(&self.disk.prepared);
        self.spawn_blocking_then(UserEvent::TabsPrepared, move || {
            let prepared = prepare_restore(Some(&root), session.as_ref(), backups.as_deref());
            let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
            slot.push((root, session, prepared));
        });
        self.request_redraw();
    }

    /// 启动时恢复的目录（在事件循环建立之前打开，见 `open_session_folder`）补上现场中附加的目录，
    /// 没有时加入项目文件列出的模块（[`App::add_idea_modules`]），规则同 [`App::open_folder_now`]。
    /// 在读取状态文件之后、建窗口之前调用，这些目录的监视在窗口建好后开始。
    pub(crate) fn restore_launch_group(&mut self) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let session = self.state.session_for(&root).cloned();
        self.restore_group(session.as_ref());
        self.add_idea_modules(&root);
        self.restore_session_extras(session.as_ref());
    }

    /// 恢复会话里的附加状态：LSP 来源映射、工作区最近文件与「已打开的编辑器」面板开关。
    fn restore_session_extras(&mut self, session: Option<&winc_config::Session>) {
        let Some(session) = session else {
            return;
        };
        self.restore_lsp_origins(&session.lsp_origins);
        self.restore_recent_files(&session.recent_files);
        self.panels.open_editors.visible = session.open_editors;
    }

    /// 是否正在后台读取备份、还没有恢复打开的目录的标签；这时编辑区显示正在恢复。
    pub(crate) fn restoring_tabs(&self) -> bool {
        self.disk.restoring.is_some()
    }

    /// 后台读好了恢复标签要用的内容：恢复该目录上次的标签、终端和运行配置。期间换了目录时丢弃。
    ///
    /// 期间打开的文件仍是当前标签，不被现场里当时的当前标签取代。
    pub(in crate::app) fn poll_prepared_tabs(&mut self) {
        // 几个目录的结果可能先后到达：只取正在等的那个目录的，其余的丢弃。
        let prepared = {
            let mut slot = (self.disk.prepared.lock()).unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *slot)
        };
        let wanted = |root: &PathBuf| {
            self.disk.restoring.as_ref() == Some(root) && self.editor.root() == Some(root)
        };
        let prepared = prepared.into_iter().rfind(|(root, ..)| wanted(root));
        let Some((_, session, prepared)) = prepared else {
            return;
        };
        self.disk.restoring = None;
        // 恢复期间打开的文件排在恢复的标签之后，仍是当前标签（见 `restore_prepared`）。
        let plugins = self.plugins_enabled();
        let restored = restore_prepared(&mut self.editor, session.as_ref(), prepared, plugins);
        self.reveal_restored();
        self.adopt_restored(restored);
        self.restore_session_extras(session.as_ref());
        if session
            .as_ref()
            .is_some_and(|session| session.sidebar_hidden)
        {
            self.set_sidebar(false);
            if self.focus_in_sidebar() {
                self.set_focus(Focus::Editor);
            }
        }
        // 当前标签在后台读取：上次的当前标签可能是很大的文件或在很慢的磁盘上。
        self.load_active_in_background();
        if self.editor.active.is_some() {
            self.set_focus(Focus::Editor);
            self.note_recent_file();
        }
        self.switch_terminal(session.as_ref().and_then(|s| s.terminal.as_ref()));
        // 恢复的面板直接到位，没有打开动画。
        self.terminal.primary.motion = None;
        self.terminal.other.motion = None;
        (self.panels.outline).restore(session.as_ref().is_some_and(|s| s.outline_open));
        let sections = session.as_ref().map(|s| s.sections.as_slice());
        self.panels.sections.restore(sections.unwrap_or_default());
        self.restore_aux_session(session.as_ref().and_then(|s| s.aux.as_ref()));
        let run = session
            .as_ref()
            .map(|s| (s.run.clone(), s.run_folder.clone(), s.run_cwd.clone()));
        let (run, folder, cwd) = run.unwrap_or_default();
        self.switch_run_configs(run, folder, cwd);

        self.relayout();
        self.clamp_scroll();
        self.reset_blink();
        self.request_redraw();
    }

    /// 在工作区换成新打开的目录之后，完成界面切换。
    ///
    /// 清除与上一个目录相关的状态，展开侧栏，把窗口标题改为目录名，并记入最近列表。不恢复标签。
    ///
    /// 侧栏停在原来的视图上（在「搜索」里换目录还在「搜索」，查的内容不变、在新目录里重新搜），
    /// 不跳回文件树；新目录不是 Git 仓库时「提交」视图没有了，由 `git_folder_changed` 回到文件树。
    pub(super) fn folder_opened(&mut self) {
        self.prune_config_problems();
        self.reset_folder_views();
        self.watch_folder();
        self.set_sidebar(true);
        if self.panels.sidebar.view == SidebarView::Search
            && !self.panels.global.query.text().is_empty()
        {
            self.run_global_search();
        }
        self.update_window_title();
        self.remember_workspace();
    }

    /// 关闭目录并回到开始页。调用方须先关闭所有标签，选择保留的未命名文档除外。
    ///
    /// 打开目录时为应对进程异常中止而记下的 `last` 一并清除：之后再中止，下次启动是开始页。
    pub(in crate::app) fn close_folder_now(&mut self) {
        // `last` 是别的 winc 进程写的（指向别的目录）时不动，该进程异常中止后仍需用它恢复。
        if let Some(root) = self.session_key() {
            let files = self.take_recent_files();
            self.update_state(move |state| {
                state.remember_files(&files);
                if state.last.as_deref() == Some(root.as_path()) {
                    state.last = None;
                }
            });
        }
        self.editor.workspace = None;
        self.panels.tree.scans = Default::default();
        self.prune_config_problems();
        self.code_watch_host();
        self.disk.restoring = None;
        // 放开这个目录的备份锁（见 `release_folder_lock`）。留下的未命名文档之后备份到没有目录的
        // 窗口名下。
        self.release_folder_lock();
        self.reset_folder_views();
        self.watch_folder();
        self.set_sidebar(false);
        self.set_focus(Focus::Editor);
        self.set_window_title(winc_layout::PRODUCT_NAME);
        self.relayout();
        self.request_redraw();
    }

    /// 清除与上一个目录相关的状态。
    ///
    /// 包括输入框和浮层、全局搜索和查找对话框的结果、`⌘P` 面板的文件表、文件树的滚动位置和动画、
    /// 已关闭标签的记录（`⇧⌘T`）以及后退前进历史。
    fn reset_folder_views(&mut self) {
        self.sync_terminal_labels();
        self.discard_debugging();
        // 输入框和浮层中保存的行号、路径属于旧目录，在新目录中无效。
        self.panels.name_input = None;
        self.bars.goto_input = None;
        self.panels.tree.drag = None;
        self.panels.global.engine.clear();
        self.panels.global.collapsed.clear();
        self.panels.global.selected = None;
        self.panels.global.due = None;
        self.panels.global.rebuild_rows();
        self.search_dialog.engine.clear();
        self.search_dialog.due = None;
        // Git 面板中的日志属于旧目录，与编辑区的标签一同关闭。
        self.close_panel_logs();
        // 提交视图的滚动位置、选中的文件、收起的目录是旧仓库的。
        self.git.commit.scroll = 0.0;
        self.git.commit.clear_selection();
        self.git.commit.forget_dirs();
        self.overlays.picker.index.cancel();
        self.overlays.picker.index = FileIndex::default();
        self.jumps.definitions = None;
        if self.overlays.picker.open {
            self.close_picker();
        }
        self.panels.tree.motion = None;
        self.panels.tree.scroll = 0.0;
        self.panels.tree.scroll_x = 0.0;
        self.history.files.clear();
        self.history.closed.clear();
        self.jumps.navigation.clear();
        // 旧目录的标签都已关闭时立即解除本窗口对旧目录语言服务器的占用，不再等到空闲超时。
        if self.editor.documents.is_empty() {
            self.leave_lsp();
        }
        self.refresh_project_icon();
    }

    /// 把当前项目（见 [`App::session_key`]）记为上次的目录，移到最近列表的最前面，并立即写入
    /// 状态文件，避免进程异常中止后丢失。
    ///
    /// 设置中停用了记录最近打开的目录（`editor.recordRecentFolders`）时不动最近列表，上次的
    /// 目录和现场仍然记下，启动时仍能恢复。
    pub(crate) fn remember_workspace(&mut self) {
        let Some(root) = self.session_key() else {
            return;
        };

        // 退出时会再记录一次；此处先设置 `last`，使进程异常中止后下次启动仍能回到该目录，
        // 并找回未保存的内容。还没有现场的目录先记一个空现场：`last` 只认有现场的目录。
        let time = super::recent::recent_time();
        let recent = self.config.record_recent_folders != Some(false);
        self.update_state(move |state| {
            if recent {
                state.remember_recent_folder(&root, time);
            }
            if state.session_for(&root).is_none() {
                state.set_session(Session {
                    folder: root.clone(),
                    ..Session::default()
                });
            }
            state.last = Some(root);
        });
    }

    /// 目录 `folder` 开在另一个窗口里时请应用层切到该窗口，返回是否存在已打开 `folder` 的窗口。
    ///
    /// Wayland 上应用不能自行切换窗口：凭本窗口（用户正在操作的窗口）申请的激活令牌切换，令牌
    /// 发来后再请求（见 `App::request_focus`）。合成器不一定照办，可能只把该窗口标记为
    /// 需要注意，因此同时在本窗口说明目录已开在另一个窗口中。
    pub(in crate::app) fn focus_window_with(&mut self, folder: &Path) -> bool {
        let Some(key) = self.link.shared.window_with(folder, self.link.key) else {
            return false;
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        if self
            .window
            .handle
            .as_ref()
            .is_some_and(|w| crate::wayland::is_wayland(w))
        {
            let name = winc_editor::display_name(folder);
            self.flash(winc_i18n::t!(
                "workspace-folder-open-elsewhere",
                name = name
            ));
        }
        self.request_focus(key);
        true
    }

    /// 请求切到编号为 `key` 的窗口；当前窗口已持有焦点时不重复激活。
    pub(crate) fn request_focus(&mut self, key: crate::winc::WindowKey) {
        if self.link.key == Some(key)
            && !self.window.hidden
            && self.window.handle.as_ref().is_some_and(|w| w.has_focus())
        {
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                self.opening.handoff = None;
            }
            return;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(window) = self
            .window
            .handle
            .as_ref()
            .filter(|w| crate::wayland::is_wayland(w))
        {
            use winit::platform::startup_notify::WindowExtStartupNotify;
            if let Ok(serial) = window.request_activation_token() {
                self.opening.handoff = Some((serial, key));
                return;
            }
        }
        self.link
            .shared
            .request(crate::winc::Request::Focus(key, None));
    }

    /// 合成器发来了编号为 `serial` 的激活令牌 `token`：是为切换窗口申请的，就凭它切过去。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(in crate::app) fn activation_token_done(
        &mut self,
        serial: winit::event_loop::AsyncRequestSerial,
        token: winit::window::ActivationToken,
    ) {
        if let Some((_, key)) = self.opening.handoff.take_if(|(asked, _)| *asked == serial) {
            let token = Some(token.into_raw());
            self.link
                .shared
                .request(crate::winc::Request::Focus(key, token));
        }
    }

    /// 退出前调用：记录当前目录的现场，以及下次启动时要打开的目录。
    ///
    /// 没有打开目录（例如 macOS 上先关闭了窗口），或设置中关掉了「恢复上次的会话」时，
    /// 下次启动显示开始页；只是 `last` 指向的目录正开在另一个窗口里时不清，那是它记下的。
    /// 目录的现场仍然记下，以后打开它时恢复标签和未保存的内容。
    pub(in crate::app) fn save_session(&mut self) {
        let reopen = self.config.restore_folder != Some(false);
        let root = self.session_key();
        let open = self.link.shared.open_roots();
        self.update_state(move |state| match root {
            Some(root) if reopen => state.last = Some(root),
            _ if !reopen => state.last = None,
            _ => {
                if (state.last.as_ref()).is_some_and(|last| !open.contains(last)) {
                    state.last = None;
                }
            }
        });
        self.remember_session();
    }

    /// 退出时记下没有打开目录的窗口中的标签，下次启动时恢复（见 `State::standalone`）；打开了
    /// 目录或没有可记的标签时返回 `None`。
    ///
    /// 远端主机上的文件不记：启动时恢复它们要先连上主机。`check` 的含义见
    /// [`Self::record_session`]。
    pub(crate) fn standalone_session(&self, check: bool) -> Option<Session> {
        if self.session_key().is_some() {
            return None;
        }
        let tabs = self.session_tabs(false, check);
        (!tabs.tabs.is_empty()).then(|| Session {
            tabs: tabs.tabs,
            active: tabs.active,
            languages: tabs.languages,
            encodings: tabs.encodings,
            page_tabs: tabs.pages,
            ..Session::default()
        })
    }

    /// 返回记入现场的标签（见 [`Self::session_tab`]）、当前标签在其中的位置、各文档对应的
    /// 位置、标签上手动选过的语言和编码，以及其中的文件页面标签。`remote` 为假时不含远端主机上
    /// 的文件，`check` 为假时不核对文件是否还在磁盘上。
    fn session_tabs(&self, remote: bool, check: bool) -> SessionTabs {
        let mut out = SessionTabs::default();
        for (i, doc) in self.editor.documents.iter().enumerate() {
            let exists = |path: &Path| !check || winc_backend::fs::is_file(path);
            let Some(tab) = self.session_tab_with(doc, exists) else {
                continue;
            };
            if let winc_config::Tab::File(path) = &tab {
                if !remote && winc_backend::is_remote(path) {
                    continue;
                }
                if let Some((plugin, page)) = self.session_page(doc.id) {
                    let tab = out.tabs.len();
                    out.pages.push(winc_config::PageTab { tab, plugin, page });
                }
                // 未命名文档的语言记在备份中。
                if let Some(language) = doc.chosen_language() {
                    out.languages.push((path.clone(), language.id.to_owned()));
                }
                if let Some(key) = doc.chosen_encoding().and_then(winc_editor::Encoding::key) {
                    out.encodings.push((path.clone(), key.to_owned()));
                }
            }
            if self.editor.active == Some(i) {
                out.active = Some(out.tabs.len());
            }
            out.slots.push((doc.id, out.tabs.len()));
            out.tabs.push(tab);
        }
        out
    }

    /// 记录当前目录的现场，以及各文件此刻的位置（见 `places`）；没有打开目录时只记后者。
    ///
    /// 现场的内容包括：有路径且仍在磁盘上的标签、有备份的未保存内容、书签、折叠的块、大纲里
    /// 收起的符号，以及当前标签。
    pub(in crate::app) fn remember_session(&mut self) {
        self.record_session(true);
    }

    /// 同 [`Self::remember_session`]。`check` 为假时用于运行期间的反复记录：不访问磁盘，标签的文件
    /// 是否还在由恢复时判断，最近打开的文件留到以后写入，已有的现场留在列表中原来的位置，因此
    /// 内容不变时状态文件也不变。
    pub(crate) fn record_session(&mut self, check: bool) {
        // 上次的标签还没有恢复：这时记下的现场是空的，会盖掉要恢复的那一份。
        if self.restoring_tabs() {
            return;
        }
        let places = self.places_now();
        let edited_previews: Vec<_> = self
            .preview_tabs()
            .filter_map(|id| self.editor.index_of(id))
            .filter(|&index| self.editor.documents[index].history.has_changes())
            .collect();
        for index in edited_previews {
            self.forget_preview_tab(self.editor.documents[index].id);
            self.queue_recent_file(index);
        }
        let files = match check {
            true => self.take_recent_files(),
            false => Vec::new(),
        };
        let Some(folder) = self.session_key() else {
            if !places.is_empty() || !files.is_empty() {
                self.update_state(move |state| {
                    places::record(state, &places);
                    state.remember_files(&files);
                });
            }
            return;
        };

        let SessionTabs {
            tabs,
            active,
            slots,
            languages,
            encodings,
            pages: page_tabs,
        } = self.session_tabs(true, check);
        let panes = self.session_panes(&slots);

        let terminal = self.terminal_session_with_tabs(&slots);
        let aux = self.aux_session();
        let (run, run_folder, run_cwd) = self.session_run();
        let workspace = self.editor.workspace.as_ref();
        // 第 0 项是打开的目录。
        let mut folders = workspace.map_or_else(Vec::new, |ws| ws.listed_folders().split_off(1));
        let mut project = workspace.and_then(|ws| ws.project().map(Path::to_path_buf));
        // 单独打开着一组中的打开的目录：这一组保持原样。
        if self.disk.solo
            && folders.is_empty()
            && let Some(session) = self.state.session_for(&folder)
        {
            folders = session.folders.clone();
            project = session.project.clone();
        }
        let sidebar_hidden = !self.panels.sidebar.visible;
        let outline_open = self.panels.outline.open;
        let open_editors = self.panels.open_editors.visible;
        let sections = self.panels.sections.session();
        let locked = (self.editor.documents.iter()).filter(|doc| doc.is_locked());
        let readonly = locked.filter_map(|doc| doc.path.clone()).collect();
        let readonly_all = self.editor.all_locked();
        let pinned = (self.editor.documents.iter())
            .filter(|doc| doc.is_pinned())
            .filter_map(|doc| {
                doc.path
                    .as_deref()
                    .or_else(|| self.plugin_page_file(doc.id))
            })
            .map(Path::to_path_buf)
            .collect();
        let marks = self.editor.all_bookmarks();
        let marked = |lines: fn(&winc_editor::Bookmarks) -> &[usize]| {
            (marks.iter())
                .filter(|(_, marks)| !lines(marks).is_empty())
                .map(|(path, marks)| (path.clone(), lines(marks).to_vec()))
                .collect()
        };
        let bookmarks = marked(winc_editor::Bookmarks::lines);
        let breakpoints = marked(winc_editor::Bookmarks::breakpoints);
        let outline = self.outline_session(&folder);
        let folds = self.editor.all_folds().into_iter().collect();
        let earlier = self.state.session_for(&folder).and_then(|s| s.window);
        let window = self.window_frame_now().or(earlier);
        let lsp_origins = self.lsp.session_origins(&self.editor);
        let recent_files = if self.records_recent_files() {
            self.history
                .files
                .iter()
                .filter(|path| self.folder_root(path).is_some())
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        self.update_state(move |state| {
            places::record(state, &places);
            state.remember_files(&files);
            // 仓库列表的调整在做出时已写入（`App::change_repository_edits`），可能来自其他窗口：
            // 沿用状态文件中的记录。
            let repositories = (state.session_for(&folder)).map(|s| s.repositories.clone());
            let repositories = repositories.unwrap_or_default();
            // 选择的 Python 解释器在选择时已写入（`App::choose_python`），同样沿用。
            let previous = state.session_for(&folder);
            let python = previous.and_then(|s| s.python.clone());
            // 组名在起名时已写入（`State::set_recent_alias`），同样沿用；只剩一个目录或有项目
            // 文件时不再是组名。
            let grouped = project.is_none() && !folders.is_empty();
            let name = previous.and_then(|s| s.name.clone()).filter(|_| grouped);
            let session = Session {
                folder,
                tabs,
                active,
                bookmarks,
                breakpoints,
                outline,
                folds,
                terminal,
                run,
                run_folder,
                run_cwd,
                python,
                folders,
                name,
                project,
                readonly,
                pinned,
                languages,
                encodings,
                readonly_all,
                sidebar_hidden,
                outline_open,
                open_editors,
                sections,
                window,
                panes,
                repositories,
                aux,
                page_tabs,
                lsp_origins,
                recent_files,
            };
            let mut saved = state.sessions.iter_mut();
            match saved.find(|saved| !check && saved.folder == session.folder) {
                Some(saved) => *saved = session,
                None => state.set_session(session),
            }
        });
    }

    /// 最近列表中的目录已不存在（删除、移动，或者外接磁盘未挂载）：从列表中移除并提示。
    pub(in crate::app) fn forget_missing_recent(&mut self, folder: &Path) {
        let gone = folder.to_path_buf();
        self.update_state(move |state| state.forget(&gone));
        self.notify(
            NoticeKind::Warning,
            winc_i18n::t!(
                "workspace-recent-missing",
                path = winc_editor::display_path(folder, None)
            ),
        );
    }

    /// 修改状态（最近目录、各目录的现场）并写入状态文件；失败时在标准错误输出原因。
    ///
    /// 内存中的状态立即修改；文件由后台重新读出、在其上做同一个修改再写回（见
    /// [`State::update`]），不会盖掉别的 winc 进程刚写入的内容，写完后内存中的状态换成文件里
    /// 的（[`App::state_stored`]）。测试和测量时没有状态文件，只改内存；没有事件循环时当场写。
    pub(crate) fn update_state(
        &mut self,
        change: impl FnOnce(&mut State) + Clone + Send + 'static,
    ) {
        self.store_state(change, Vec::new());
    }

    pub(in crate::app) fn update_lsp_state(
        &mut self,
        roots: Vec<PathBuf>,
        change: impl FnOnce(&mut State) + Clone + Send + 'static,
    ) {
        self.store_state(change, roots);
    }

    fn store_state(
        &mut self,
        change: impl FnOnce(&mut State) + Clone + Send + 'static,
        roots: Vec<PathBuf>,
    ) {
        let Some(path) = self.store.state_path.clone() else {
            change(&mut self.state);
            return;
        };
        // 恢复损坏的状态文件时，不写回当前窗口持有的旧许可。
        let policy = &self.link.shared.lsp_policy;
        policy.recover_into(&mut self.state.lsp);
        let ticket = policy.ticket();
        let failed = (!roots.is_empty()).then(|| policy.failed_writes.clone());
        let persisted = move |result: &std::io::Result<()>| {
            if result.is_err()
                && let Some(failed) = &failed
            {
                failed
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .extend(roots);
            }
            result.is_ok().then_some(ticket)
        };
        let Some(proxy) = self.link.proxy.clone() else {
            // 没有事件循环时统一回调类型，避免为每种修改生成一份同步读写逻辑。
            let change: Box<dyn FnOnce(&mut State)> = Box::new(change);
            let (state, result) = State::update(&path, &self.state, change);
            if let Some(ticket) = persisted(&result) {
                self.observe_lsp_state(ticket, &state.lsp);
            }
            let changed = system_recents_changed(&self.state, &state);
            self.state = state;
            report_state_error(&result);
            if changed {
                self.sync_system_recents();
            }
            return;
        };
        let current = self.state.clone();
        change.clone()(&mut self.state);
        if system_recents_changed(&current, &self.state) {
            self.sync_system_recents();
        }
        self.store.state_requests += 1;
        let request = self.store.state_requests;
        winc_config::state_writer::update(path, current, change, move |state, result| {
            report_state_error(result);
            let stored =
                UserEvent::StateStored(request, Box::new(state.clone()), persisted(result));
            let _ = proxy.send_event(stored);
        });
    }

    /// 在后台重新读出状态文件：其他 winc 进程可能修改了最近列表。读不出来时保留内存中的状态。
    pub(crate) fn reload_state(&mut self) {
        let Some(path) = self.store.state_path.clone() else {
            return;
        };
        let ticket = self.link.shared.lsp_policy.ticket();
        let Some(proxy) = self.link.proxy.clone() else {
            if let Ok(Some(state)) = State::read(&path) {
                self.state_stored(self.store.state_requests, state, Some(ticket));
            }
            return;
        };
        self.store.state_requests += 1;
        let request = self.store.state_requests;
        winc_config::state_writer::reload(path, move |state| {
            let _ = proxy.send_event(UserEvent::StateStored(
                request,
                Box::new(state),
                Some(ticket),
            ));
        });
    }

    /// 同步另一窗口的插件授权与视图开关，并作废先于本次同步发出的旧回读请求。
    pub(crate) fn adopt_plugin_approvals(&mut self, source: &State) {
        self.store.state_requests += 1;
        self.state.adopt_plugin_approvals(source);
    }

    /// 后台读写完了状态文件：内存中的状态换成文件里的，其中有其他 winc 进程写入的内容。
    ///
    /// 之后又提交过读写时不换：文件里还没有那些修改，等最后一次的结果。
    pub(in crate::app) fn state_stored(
        &mut self,
        request: u64,
        state: State,
        lsp_ticket: Option<u64>,
    ) {
        // 共享许可用自己的顺序；窗口之后的普通状态写入失败时也须采用这次成功回读。
        if let Some(ticket) = lsp_ticket {
            self.observe_lsp_state(ticket, &state.lsp);
        }
        if request != self.store.state_requests {
            return;
        }
        let alias_changed = self
            .session_path()
            .is_some_and(|path| state.recent_alias(path) != self.state.recent_alias(path));
        let recent_changed = alias_changed || state.recent_display_changed(&self.state);
        let system_changed = system_recents_changed(&self.state, &state);
        let plugins_changed = self.plugins_wanted() && self.state.plugin_approvals_changed(&state);
        let changelists_changed = self.state.changelists != state.changelists;
        self.adopt_state(state);
        if changelists_changed {
            self.sync_changelists();
        }
        if plugins_changed {
            self.refresh_plugins();
        }
        if system_changed {
            self.sync_system_recents();
        }
        if recent_changed {
            self.refresh_recent_view();
        }
        self.request_redraw();
    }

    /// 把最近打开的目录和文件交给系统：macOS 的最近文档列表（程序坞菜单）、Windows 的任务栏
    /// 跳转列表。没有状态文件（测试、测量）时不做任何事，其他平台没有对应的入口。
    pub(in crate::app) fn sync_system_recents(&self) {
        // 远端主机上的目录和文件不交给系统：系统的最近列表只能打开本机路径。
        #[cfg(any(target_os = "macos", windows))]
        let local = |paths: &[PathBuf]| -> Vec<PathBuf> {
            let local = paths.iter().filter(|path| !winc_backend::is_remote(path));
            local.cloned().collect()
        };
        #[cfg(any(target_os = "macos", windows))]
        let (folders, files) = (local(&self.state.recent), local(&self.state.recent_files));
        #[cfg(target_os = "macos")]
        if self.store.state_path.is_some() {
            let exists = |path: &Path| winc_backend::fs::exists(path);
            let (folders, files) = crate::recents::dock_entries(&folders, &files, exists);
            crate::macos::sync_recent_documents(&folders, &files);
        }
        #[cfg(windows)]
        if let Some(path) = &self.store.state_path {
            crate::windows::sync_jump_list(&folders, &files, path);
        }
    }

    /// 新建窗口（`⇧⌘N`）；带 `folder` 时在新窗口中打开它（已经开在某个窗口里就切到该窗口）。
    pub(in crate::app) fn new_window(&mut self, folder: Option<PathBuf>) {
        self.link
            .shared
            .request(crate::winc::Request::NewWindow(folder));
    }

    /// 在新窗口中打开文件树中的目录或文件，目录与项目文件按工作区打开，普通文件在新窗口打开该文件。
    pub(in crate::app) fn open_tree_entry_in_new_window(&mut self, path: &Path) {
        let is_dir = self
            .editor
            .workspace
            .as_ref()
            .and_then(|ws| ws.row_of(path).map(|i| ws.rows()[i].kind == EntryKind::Dir))
            .unwrap_or_else(|| winc_backend::fs::is_dir(path));
        if is_dir || super::project::is_project(path) {
            self.new_window(Some(path.to_path_buf()));
        } else {
            self.link
                .shared
                .request(crate::winc::Request::NewWindowFile(path.to_path_buf()));
        }
    }

    /// 在新窗口中打开最近列表中的第 `index` 个目录（项目菜单里按住 `⌥`、开始页上按住 `⌥` 单击）。
    pub(in crate::app) fn open_recent_in_new_window(&mut self, index: usize) {
        let Some(folder) = self.state.recent.get(index).cloned() else {
            return;
        };
        self.open_recent_folder(&folder, true);
    }

    /// 打开指定的最近目录或项目，缺失时更新最近列表。
    pub(in crate::app) fn open_recent_folder(&mut self, folder: &Path, new_window: bool) {
        if self.reopen_remote(folder) {
            return;
        }
        let project = super::project::is_project(folder);
        let directory = winc_backend::fs::is_dir(folder);
        if new_window && (directory || project) {
            self.new_window(Some(folder.to_path_buf()));
        } else if directory {
            self.open_path(folder);
        } else if project {
            self.open_folder(folder);
        } else {
            self.forget_missing_recent(folder);
        }
    }

    /// 执行开始页上被点击的项 `action`。
    pub(in crate::app) fn run_start_action(&mut self, action: StartAction) {
        match action {
            StartAction::Settings => self.open_settings(),
            StartAction::NewFile => self.new_file(),
            StartAction::Open => self.choose_remote_or_pick(Pick::Open),
            StartAction::OpenFolder => self.choose_folder_to_open(),
            StartAction::CloneRepository => self.open_clone_dialog(),
            StartAction::Remote => self.open_remote_picker(),
            StartAction::Language | StartAction::Theme => {
                use crate::app::input::context_menu::{MenuTarget, menu_below};
                // 菜单从被点击的控件下方弹出，右端与控件对齐。
                let Some(&(control, _)) = self.hits.start.iter().find(|(_, a)| *a == action) else {
                    return;
                };
                let target = match action {
                    StartAction::Language => MenuTarget::Locale,
                    _ => MenuTarget::NamedTheme(self.palette.dark),
                };
                let (_, y) = menu_below(control);
                self.open_context_menu(target, (control.right(), y));
            }
            StartAction::Appearance(choice) => self.set_theme_choice(choice),
            StartAction::SetupNext => self.setup_next(),
            StartAction::SetupBack => self.setup_back(),
            StartAction::SetupKeymap(choice) => self.setup_choose(choice),
            StartAction::FinishSetup => self.finish_setup(),
            StartAction::Command(action) => {
                self.run_action(action);
            }
            StartAction::Module(setting) => self.settings_toggle(setting),
            StartAction::Recent(index) => {
                let Some(folder) = self.state.recent.get(index).cloned() else {
                    return;
                };
                self.open_recent_folder(&folder, false);
            }
            StartAction::RecentFile(index) => {
                if let Some(file) = self.state.recent_files.get(index).cloned() {
                    self.open_recent_file(&file, self.pointer.modifiers.alt_key());
                }
            }
            StartAction::ForgetFile(index) => {
                if let Some(file) = self.state.recent_files.get(index).cloned() {
                    self.remove_recent(file, false);
                }
            }
            StartAction::ClearRecent => self.ask_clear_recent(),
            StartAction::MoreRecent => self.open_recent_folders(),
            StartAction::Forget(index) => {
                if let Some(folder) = self.state.recent.get(index).cloned() {
                    self.remove_recent(folder, true);
                }
            }
        }

        self.set_hover(Hover::None);
        self.request_redraw();
    }
}

/// 交给系统的最近目录或最近文件（见 [`App::sync_system_recents`]）是否变化。
fn system_recents_changed(previous: &State, next: &State) -> bool {
    previous.recent != next.recent || previous.recent_files != next.recent_files
}

/// 状态文件没能写入时在标准错误输出原因。
fn report_state_error(result: &std::io::Result<()>) {
    if let Err(e) = result {
        eprintln!("winc: 无法记下最近打开的目录：{e}");
    }
}

/// 后台读好的、恢复标签要用的内容：目录、它的现场和读到的备份。
pub(in crate::app) type PreparedTabs = Arc<Mutex<Vec<(PathBuf, Option<Session>, Prepared)>>>;

/// 记入现场的标签，见 [`App::session_tabs`]。
#[derive(Default)]
struct SessionTabs {
    tabs: Vec<winc_config::Tab>,
    active: Option<usize>,
    /// 各个文档对应 `tabs` 中的位置。
    slots: Vec<(DocumentId, usize)>,
    languages: Vec<(PathBuf, String)>,
    encodings: Vec<(PathBuf, String)>,
    pages: Vec<winc_config::PageTab>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adopt_plugin_approvals_copies_file_pages_off_and_ignores_stale_reload() {
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        let stale = app.state.clone();
        let stale_req = app.store.state_requests;

        let mut source = app.state.clone();
        source.set_file_page_on("acme.csv", "grid", false);
        app.adopt_plugin_approvals(&source);
        assert!(!app.state.file_page_on("acme.csv", "grid"));

        app.state_stored(stale_req, stale, None);
        assert!(!app.state.file_page_on("acme.csv", "grid"));
    }
}
