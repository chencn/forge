//! 窗口的附加目录：在打开的目录之外再显示的目录，见 [`winc_editor::Workspace::add_folder`]。
//!
//! 打开的目录决定窗口的环境（终端的起始目录、运行配置、会话）；附加的目录只参与浏览和查找，
//! 随打开的目录的会话保存。

use std::path::{Path, PathBuf};

use winc_i18n::t;

use super::files::Pick;
use crate::app::App;
use crate::app::NoticeKind;
use crate::app::input::context_menu::{MenuCommand, MenuEntry, MenuLabel};

impl App {
    /// 是否可以向项目添加目录：已打开目录。
    pub(in crate::app) fn can_add_folder(&self) -> bool {
        self.editor.root().is_some()
    }

    /// 返回文件树菜单中管理附加目录的项；`folder` 是右键点中的目录行，空白处为 `None`。
    pub(in crate::app) fn folder_items(&self, folder: Option<&Path>) -> Vec<MenuEntry> {
        let mut items = Vec::new();
        if self.can_add_folder() {
            items.push(MenuEntry::Item(MenuCommand::AddFolder, true));
        }
        let extra = self.editor.workspace.as_ref().zip(folder);
        if extra.is_some_and(|(ws, folder)| ws.extra_folders().iter().any(|f| f == folder)) {
            items.push(MenuEntry::Item(MenuCommand::RemoveFolder, true));
        }
        if !items.is_empty() {
            items.insert(0, MenuEntry::Separator);
        }
        items
    }

    /// 选择要添加的目录：本机目录用系统面板，远端目录在同一主机上从打开目录的上级开始浏览。
    pub(in crate::app) fn ask_add_folder(&mut self) {
        if self.editor.root().is_none() {
            self.flash(t!("workspace-add-folder-none"));
            return;
        }
        match self.remote_root_parent() {
            Some((target, dir)) => self.browse_remote_to_add(target, dir),
            None => self.pick(Pick::AddFolder),
        }
    }

    /// 选择要打开的文件或项目：当前文档或打开着的目录在远端时在同一主机上用内置面板浏览，否则用系统面板。
    pub(in crate::app) fn choose_remote_or_pick(&mut self, kind: Pick) {
        match self.remote_file_dir() {
            Some((target, dir)) => self.browse_remote_to_pick(target, dir, kind),
            None => self.pick(kind),
        }
    }

    /// 选择要打开的目录：打开着远端目录时在同一主机上从它的上级开始浏览，选定后按现有的规则
    /// 在本窗口或新窗口打开；否则用系统面板。
    pub(in crate::app) fn choose_folder_to_open(&mut self) {
        match self.remote_root_parent() {
            Some((target, dir)) => self.browse_remote_to_open(target, dir),
            None => self.pick(Pick::OpenFolder),
        }
    }

    /// 当前活动文档或打开着的目录在远端时，返回其主机和起始浏览目录（活动文档的父目录或工作区根目录）。
    fn remote_file_dir(&self) -> Option<(winc_backend::Target, String)> {
        if let Some(path) = self.editor.active().and_then(|doc| doc.path.as_deref())
            && let Some(parent) = remote_parent(path)
        {
            return Some(parent);
        }
        let at = winc_backend::locate(self.editor.root()?)?;
        let dir = String::from_utf8_lossy(&at.path).into_owned();
        let dir = if dir.is_empty() { "/".to_owned() } else { dir };
        Some((at.target, dir))
    }

    /// 打开着的目录在远端时，返回其主机和上级目录（远端的路径）。
    fn remote_root_parent(&self) -> Option<(winc_backend::Target, String)> {
        remote_parent(self.editor.root()?)
    }

    /// 把目录 `path` 加为附加的目录；不能添加时说明原因。
    ///
    /// 单独打开着一组中的打开的目录时，先恢复这一组，再加入新的目录。
    pub(crate) fn add_folder(&mut self, path: &Path) {
        if self.disk.solo {
            self.attach_group();
        }
        let Some(workspace) = &mut self.editor.workspace else {
            return;
        };
        match workspace.add_folder(path) {
            Ok(_) => self.folders_changed(),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidInput => {
                self.notify(NoticeKind::Warning, t!("workspace-add-folder-overlaps"));
            }
            Err(e) => {
                let name = winc_editor::display_name(path);
                self.notify(
                    NoticeKind::Error,
                    t!(
                        "workspace-add-folder-failed",
                        name = name,
                        error = e.to_string()
                    ),
                );
            }
        }
    }

    /// 从窗口中移除附加的目录 `path`。
    pub(in crate::app) fn remove_folder(&mut self, path: &Path) {
        if self.detach_folder(path) {
            self.folders_changed();
        }
    }

    /// 从工作区中移除附加的目录 `path` 和其中的仓库，返回是否移除了。其余状态由调用方更新
    /// （[`Self::folders_changed`]）。
    fn detach_folder(&mut self, path: &Path) -> bool {
        let removed = (self.editor.workspace.as_mut()).is_some_and(|ws| ws.remove_folder(path));
        if !removed {
            return false;
        }
        // 其中的仓库不再属于这个窗口；正在看的是其中之一时换到剩下的第一个。
        self.git.repositories.retain(|repo| !repo.starts_with(path));
        if (self.git.root.as_deref()).is_some_and(|root| root.starts_with(path)) {
            let next = self.git.repositories.first().cloned();
            self.git_set_root(next);
        }
        true
    }

    /// 调整附加目录的显示顺序，写回项目文件并保存工作区与会话状态，不触发磁盘移动或全量重建索引。
    pub(in crate::app) fn reorder_extra_folder(&mut self, from: usize, to: usize) {
        let moved =
            (self.editor.workspace.as_mut()).is_some_and(|ws| ws.reorder_extra_folder(from, to));
        if !moved {
            return;
        }
        self.write_back_project();
        self.remember_workspace();
        self.remember_session();
        self.relayout();
        self.request_redraw();
    }

    /// 返回 `path` 所在的目录（打开的目录或附加的目录）；不在其中时返回打开的目录。
    ///
    /// 新建、改名、移动以它为界，不越出所在的目录。
    pub(in crate::app) fn folder_root(&self, path: &Path) -> Option<PathBuf> {
        let workspace = self.editor.workspace.as_ref()?;
        let folder = workspace.folder_of(path).unwrap_or(&workspace.root);
        Some(folder.to_path_buf())
    }

    /// 打开当前项目的重命名对话框。
    pub(in crate::app) fn ask_rename_group(&mut self) {
        if let Some(folder) = self.session_key() {
            self.ask_rename_recent(folder);
        }
    }

    /// 打开指定目录的重命名对话框。
    pub(in crate::app) fn ask_rename_recent(&mut self, folder: PathBuf) {
        let mut name = crate::app::TextField::default();
        name.set_text(self.state.recent_alias(&folder).unwrap_or_default());
        let kind = crate::app::git::form::FormKind::RenameGroup(folder);
        self.show_form_dialog(kind, name, winc_layout::DialogPart::Branch);
    }

    /// 更新指定目录的显示名称。
    pub(in crate::app) fn rename_recent(&mut self, folder: PathBuf, name: String) {
        self.change_recent(super::recent::RecentChange::Alias(folder, name));
    }

    /// 使已打开目录组的显示名称与状态中的名称一致。
    pub(super) fn sync_recent_group_name(&mut self) {
        let Some(workspace) = &mut self.editor.workspace else {
            return;
        };
        if workspace.project().is_none() && !workspace.extra_folders().is_empty() {
            workspace.set_alias(self.state.recent_alias(&workspace.root));
        }
    }

    /// 返回项目的附加目录数。普通目录返回 `None`。
    pub(crate) fn recent_group(&self, folder: &Path) -> Option<usize> {
        let count = self
            .state
            .session_for(folder)
            .map_or(0, |session| session.folders.len());
        (count != 0 || super::project::is_project(folder)).then_some(count)
    }

    /// 最近列表项 `path` 为项目文件时，名称后的淡色标注；否则为 `None`。仅按扩展名判断，不访问
    /// 磁盘。
    pub(crate) fn recent_tag(&self, path: &Path) -> Option<&'static str> {
        winc_config::project_kind(path).map(|_| t!("workspace-recent-project-tag"))
    }

    /// 返回最近列表项 `folder` 的显示名：项目文件取文件名（不含扩展名），已命名的取名称，有附加
    /// 目录的在目录名后注明个数。
    pub(crate) fn recent_title(&self, folder: &Path) -> String {
        if let Some(alias) = self.state.recent_alias(folder) {
            return alias.to_owned();
        }
        if super::project::is_project(folder)
            && let Some(stem) = folder.file_stem()
        {
            return stem.to_string_lossy().into_owned();
        }
        let name = winc_editor::display_name(folder);
        match self.recent_group(folder) {
            Some(count) => t!("workspace-group-count", name = name, count = count),
            None => name.into_owned(),
        }
    }

    /// 返回附加的目录。
    pub(in crate::app) fn extra_folders(&self) -> Vec<PathBuf> {
        (self.editor.workspace.as_ref()).map_or_else(Vec::new, |ws| ws.extra_folders().to_vec())
    }

    /// 返回文件树中展开了的、指向本机目录的符号链接。
    pub(in crate::app) fn expanded_links(&self) -> Vec<PathBuf> {
        let rows = self.editor.workspace.as_ref().map(|ws| ws.rows());
        let links = rows
            .into_iter()
            .flatten()
            .filter(|row| row.expanded && row.symlink && !winc_backend::is_remote(&row.path));
        links.map(|row| row.path.clone()).collect()
    }

    /// 附加目录或项目名称变化后：重新监视，写回项目文件，记录现场和最近列表，重新读取运行配置，
    /// 更新窗口标题并重新布局。
    pub(in crate::app) fn folders_changed(&mut self) {
        self.prune_config_problems();
        self.refresh_exclude();
        self.watch_extra_folders();
        self.reload_run_configs();
        self.reload_maven();
        self.write_back_project();
        self.remember_workspace();
        self.git_discover();
        self.git_scan_repositories();
        self.index_folder();
        self.remember_session();
        self.refresh_project_icon();
        self.update_window_title();
        self.relayout();
        self.request_redraw();
    }

    /// 恢复会话 `session` 中记下的附加目录和这一组的名字；已不可用的目录不恢复，并说明是哪些。
    /// 它们仍记在会话中，再次打开时重新尝试。
    ///
    /// 会话属于某个项目文件、且该文件的第一个目录仍是这个目录时，按项目文件恢复。
    pub(in crate::app) fn restore_group(&mut self, session: Option<&winc_config::Session>) {
        let Some(session) = session else {
            return;
        };
        let project = (session.project.as_deref())
            .and_then(|file| super::project::project_folders(file).ok())
            .filter(|project| project.root == session.folder);
        if let Some(project) = project {
            self.load_project(&project);
            return;
        }
        let mut skipped = Vec::new();
        if let Some(workspace) = &mut self.editor.workspace {
            let mut unavailable = Vec::new();
            for (index, folder) in session.folders.iter().enumerate() {
                if workspace.add_folder(folder).is_err() {
                    skipped.push(winc_editor::display_name(folder).into_owned());
                    unavailable.push((index + 1, folder.clone()));
                }
            }
            workspace.set_unavailable(unavailable);
        }
        if !skipped.is_empty() {
            let names = skipped.join(t!("common-list-separator"));
            self.notify(
                NoticeKind::Warning,
                t!("workspace-add-folder-skipped", names = names),
            );
        }
        if let Some(workspace) = &mut self.editor.workspace
            && !workspace.extra_folders().is_empty()
        {
            workspace.set_alias(session.name.as_deref());
        }
    }

    /// 单独打开着一组中的打开的目录时，恢复这一组的其他目录。
    pub(in crate::app) fn attach_group(&mut self) {
        if !std::mem::take(&mut self.disk.solo) {
            return;
        }
        let session = (self.editor.root()).and_then(|root| self.state.session_for(root).cloned());
        self.restore_group(session.as_ref());
        self.folders_changed();
    }

    /// 打开最近列表第 `i` 项这一组：正单独打开着其中打开的目录时就地恢复其他目录。
    pub(in crate::app) fn open_group(&mut self, i: usize) {
        let here =
            (self.state.recent.get(i)).is_some_and(|f| Some(f.as_path()) == self.editor.root());
        if here {
            self.attach_group();
        } else {
            self.run_start_action(crate::app::StartAction::Recent(i));
        }
    }

    /// 单独打开最近列表第 `i` 项这一组中的第 `j` 个目录，不带这一组的其他目录。
    pub(in crate::app) fn open_group_folder(&mut self, i: usize, j: usize) {
        let folders = self.group_folders(i);
        let Some(folder) = folders.get(j).cloned() else {
            return;
        };
        if j > 0 {
            self.open_path(&folder);
            return;
        }
        // 这个窗口中打开的正是该目录：记下现场并离开所属的项目文件，再一次移除其他目录，项目文件
        // 和会话中的这一组都保持原样。
        if Some(folder.as_path()) == self.editor.root() {
            self.remember_session();
            if let Some(workspace) = &mut self.editor.workspace {
                workspace.set_project(None);
            }
            self.disk.solo = true;
            for extra in self.extra_folders() {
                self.detach_folder(&extra);
            }
            self.folders_changed();
            return;
        }
        self.disk.open_alone = Some(folder);
        self.run_start_action(crate::app::StartAction::Recent(i));
    }

    /// 整理项目菜单 `menu` 中与项目有关的项。
    ///
    /// 没有项目文件的目录组展开为子菜单，最近目录后提供移除和清空。当前项目可重命名，
    /// 并按类型提供添加目录、保存和关闭操作。
    pub(in crate::app) fn add_folder_entries(&self, menu: &mut Vec<MenuEntry>) {
        let mut remove: Vec<_> = menu
            .iter()
            .filter_map(|item| match item {
                MenuEntry::Item(MenuCommand::OpenRecent(i), _) => {
                    Some(MenuEntry::Item(MenuCommand::RemoveRecentFolder(*i), true))
                }
                _ => None,
            })
            .collect();
        if !self.state.recent.is_empty() || !self.state.recent_files.is_empty() {
            let end = menu
                .iter()
                .position(|item| *item == MenuEntry::Separator)
                .unwrap_or(0);
            if !remove.is_empty() {
                remove.push(MenuEntry::Separator);
            }
            remove.push(MenuEntry::Item(MenuCommand::ClearRecent, true));
            menu.insert(
                end,
                MenuEntry::Submenu(t!("menu-remove-from-recent").to_owned(), remove),
            );
            if end == 0 {
                menu.insert(1, MenuEntry::Separator);
            }
        }
        let mut at = 0;
        while at < menu.len() {
            let MenuEntry::Item(MenuCommand::OpenRecent(i), _) = menu[at] else {
                at += 1;
                continue;
            };
            let folders = self.group_folders(i);
            // 项目文件不展开子菜单。
            if folders.len() > 1 && !super::project::is_project(&folders[0]) {
                let mut items = vec![
                    MenuEntry::Item(MenuCommand::OpenGroup(i), true),
                    MenuEntry::Separator,
                ];
                items.extend(
                    (0..folders.len())
                        .map(|j| MenuEntry::Item(MenuCommand::GroupFolder(i, j), true)),
                );
                let title = self.recent_label(i).title;
                // 子菜单取代这一项和紧随其后的「在新窗口打开」。
                let alternate = matches!(menu.get(at + 1), Some(MenuEntry::Alternate(..)));
                menu.splice(
                    at..at + 1 + usize::from(alternate),
                    [MenuEntry::Submenu(title, items)],
                );
            }
            at += 1;
        }
        // 窗口中是项目（有项目文件或附加目录）时改为「关闭项目」。
        let workspace = self.editor.workspace.as_ref();
        if workspace.is_some_and(|ws| ws.project().is_some() || !ws.extra_folders().is_empty()) {
            for entry in menu.iter_mut() {
                if let MenuEntry::Item(command @ MenuCommand::CloseFolder, _) = entry {
                    *command = MenuCommand::CloseProject;
                }
            }
        }
        let open = MenuEntry::Item(MenuCommand::OpenFolder, true);
        let Some(at) = menu.iter().position(|entry| *entry == open) else {
            return;
        };
        menu.insert(at + 1, MenuEntry::Item(MenuCommand::OpenProject, true));
        // 「关闭」前插入管理当前项目的一组。
        let closes = |entry: &MenuEntry| {
            matches!(
                entry,
                MenuEntry::Item(MenuCommand::CloseFolder | MenuCommand::CloseProject, _)
            )
        };
        let Some(close) = menu.iter().position(closes) else {
            return;
        };
        let mut group = Vec::new();
        if self.can_add_folder() {
            group.push(MenuEntry::Item(MenuCommand::AddFolder, true));
            // 单独打开着一组中的打开的目录：可以就地恢复这一组。
            let current = (self.editor.root())
                .and_then(|root| self.state.recent.iter().position(|folder| folder == root));
            if let Some(i) = current.filter(|_| self.disk.solo) {
                group.push(MenuEntry::Item(MenuCommand::OpenGroup(i), true));
            }
            // 已有项目文件时提供「另存为」。
            let project = (self.editor.workspace.as_ref()).is_some_and(|ws| ws.project().is_some());
            let save = if project {
                MenuCommand::SaveProjectAs
            } else {
                MenuCommand::SaveProject
            };
            group.push(MenuEntry::Item(save, true));
        }
        if workspace.is_some() {
            group.push(MenuEntry::Item(MenuCommand::ChangeProjectIcon, true));
            if self.project_icon().is_some() {
                group.push(MenuEntry::Item(MenuCommand::ResetProjectIcon, true));
            }
            group.push(MenuEntry::Item(MenuCommand::RenameGroup, true));
            group.push(MenuEntry::Separator);
        }
        group.insert(0, MenuEntry::Separator);
        menu.splice(close..close, group);
    }

    /// 返回最近列表第 `i` 项这一组的各个目录：打开的目录在前，其后是上次附加的目录；该项不存在
    /// 时为空。
    pub(in crate::app) fn group_folders(&self, i: usize) -> Vec<PathBuf> {
        let Some(folder) = self.state.recent.get(i) else {
            return Vec::new();
        };
        let extra = (self.state.session_for(folder).into_iter()).flat_map(|s| s.folders.iter());
        std::iter::once(folder).chain(extra).cloned().collect()
    }

    /// 返回最近列表第 `i` 项这一组中第 `j` 个目录的菜单文字：目录名，完整路径在悬停提示中。
    pub(in crate::app) fn group_folder_label(&self, i: usize, j: usize) -> MenuLabel {
        match self.group_folders(i).get(j) {
            Some(folder) => MenuLabel {
                title: winc_editor::display_name(folder).into_owned(),
                subtitle: None,
                tooltip: Some(winc_editor::display_path(folder, None)),
            },
            None => MenuLabel::plain(""),
        }
    }

    /// 返回最近目录第 `i` 项的菜单文字：标题只写目录名，完整路径放在悬停提示中（主目录显示为
    /// `~`）。
    ///
    /// 只有最近列表中另有同名目录时，才在标题下方用一行小字写明所在的上级目录；否则每一项
    /// 都会多出一行相同的上级目录，既占空间又没有信息量。
    pub(in crate::app) fn recent_label(&self, i: usize) -> MenuLabel {
        let Some(folder) = self.state.recent.get(i) else {
            return MenuLabel::plain("");
        };
        let name = self.recent_title(folder);
        let host = super::recent::recent_host(folder);
        let project = super::project::is_project(folder);
        let path = winc_editor::display_path(folder, None);
        let mut duplicates = self
            .state
            .recent
            .iter()
            .filter(|other| {
                *other != folder
                    && self.recent_title(other) == name
                    && super::recent::recent_host(other) == host
                    && super::project::is_project(other) == project
            })
            .peekable();
        let subtitle = duplicates.peek().is_some().then(|| {
            let parent = super::recent::folder_label(folder).1;
            if parent.is_empty()
                || duplicates.any(|other| super::recent::folder_label(other).1 == parent)
            {
                path.clone()
            } else {
                parent
            }
        });
        let subtitle = subtitle.map(|text| {
            match host
                .as_deref()
                .and_then(|host| text.strip_prefix(host))
                .and_then(|rest| rest.strip_prefix(':'))
            {
                Some(path) => path.to_owned(),
                None => text,
            }
        });
        let title = if let Some(host) = host {
            t!("workspace-recent-remote", name = name, host = host)
        } else if project {
            t!("workspace-recent-project", name = name)
        } else {
            name
        };
        MenuLabel {
            subtitle,
            tooltip: Some(path),
            title,
        }
    }

    /// 返回第 `index` 个仓库在菜单中显示的名字：相对打开的目录的路径，目录本身使用目录名；
    /// 附加的目录里的仓库是目录名加其中的相对路径。
    pub(crate) fn git_repository_name(&self, index: usize) -> String {
        let Some(repo) = self.git.repositories.get(index) else {
            return String::new();
        };
        let relative = self
            .editor
            .root()
            .and_then(|root| repo.strip_prefix(root).ok());
        let own = || {
            repo.file_name().map_or_else(
                || repo.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            )
        };
        match relative {
            Some(path) if !path.as_os_str().is_empty() => path.display().to_string(),
            Some(_) => own(),
            // 附加的目录里的仓库：目录名加其中的相对路径。
            None => {
                let folder = (self.editor.workspace.as_ref())
                    .and_then(|ws| ws.folder_of(repo))
                    .filter(|folder| *folder != repo.as_path());
                match folder.and_then(|folder| Some((folder, repo.strip_prefix(folder).ok()?))) {
                    Some((folder, inner)) => {
                        format!("{}/{}", winc_editor::display_name(folder), inner.display())
                    }
                    None => own(),
                }
            }
        }
    }

    /// 处理拖进窗口的 `path`：可以加为附加目录的目录按设置询问、添加或按落点处理，其余的按落点
    /// 处理（见 [`App::drop_plain`]）。`into` 是文件树上的目标目录，落在编辑区时为 `None`。
    ///
    /// 询问推迟到拖放结束之后（[`UserEvent::FolderDropAsk`]）：系统的拖放回调中不弹出对话框。
    pub(in crate::app) fn drop_folder(&mut self, path: &Path, into: Option<PathBuf>) {
        use winc_config::FolderDrop;

        let addable = self.can_add_folder()
            && (self.editor.workspace.as_ref()).is_some_and(|ws| ws.can_add_folder(path));
        let choice = self.config.drop_folder.unwrap_or_default();
        match (addable, choice, self.link.proxy.clone()) {
            (true, FolderDrop::Add, _) => self.add_folder(path),
            // 没有窗口（测试中）时不询问，按落点处理。
            (true, FolderDrop::Ask, Some(proxy)) if self.window.handle.is_some() => {
                let ask = crate::app::UserEvent::FolderDropAsk(path.to_path_buf(), into);
                let _ = proxy.send_event(ask);
            }
            _ => self.drop_plain(path, into),
        }
    }

    /// 询问拖入的目录 `path` 是添加到窗口，还是按落点处理（打开，或复制进 `into`）。
    pub(in crate::app) fn ask_folder_drop(&mut self, path: &Path, into: Option<PathBuf>) {
        let name = winc_editor::display_name(path);
        let (message, detail, other) = match &into {
            Some(dir) => {
                let dir = winc_editor::display_name(dir);
                (
                    t!("workspace-drop-folder-ask-copy", name = name, folder = dir),
                    t!("workspace-drop-folder-copy-detail"),
                    t!("workspace-drop-folder-copy"),
                )
            }
            None => (
                t!("workspace-drop-folder-ask", name = name),
                t!("workspace-drop-folder-ask-detail"),
                t!("workspace-drop-folder-open"),
            ),
        };
        let buttons = vec![
            crate::app::AlertButton::new(t!("workspace-drop-folder-add")),
            crate::app::AlertButton::new(other),
            crate::app::AlertButton::cancel(t!("common-cancel")),
        ];
        let remember = Some((t!("common-dont-ask"), false));
        let target = path.to_path_buf();
        self.present_alert(&message, detail, buttons, remember, move |i, kept| {
            let (path, into) = (target.clone(), into.clone());
            (i < 2).then(|| crate::app::UserEvent::FolderDropped(path, into, i == 0, kept))
        });
    }

    /// 按询问中的选择处理拖入的目录 `path`；`remember` 时把该方式写入设置。
    pub(in crate::app) fn folder_drop_chosen(
        &mut self,
        path: &Path,
        into: Option<PathBuf>,
        add: bool,
        remember: bool,
    ) {
        use winc_config::FolderDrop;

        if remember {
            self.set_drop_folder(if add {
                FolderDrop::Add
            } else {
                FolderDrop::Open
            });
        }
        if add {
            self.add_folder(path);
        } else {
            self.drop_plain(path, into);
        }
    }

    /// 设置把目录拖进已打开目录的窗口时怎样处理。
    pub(in crate::app) fn set_drop_folder(&mut self, choice: winc_config::FolderDrop) {
        self.config.drop_folder = Some(choice);
        self.save_config();
        self.request_redraw();
    }
}

/// 路径 `path` 在远端时，返回其主机和上级目录（远端路径）。
fn remote_parent(path: &Path) -> Option<(winc_backend::Target, String)> {
    let at = winc_backend::locate(path)?;
    let full = String::from_utf8_lossy(&at.path);
    let parent = full.rsplit_once('/').map_or("/", |(up, _)| up);
    let dir = if parent.is_empty() { "/" } else { parent };
    Some((at.target, dir.to_owned()))
}
