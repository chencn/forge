//! 弹出菜单：按右键位置选择菜单、各项的文字和勾选、交给系统菜单显示。

use winc_editor::git::Ref;
use winc_i18n::t;

use crate::app::preview::images::is_picture_file;

use super::popup::RunRow;
#[cfg(target_os = "macos")]
use super::prepare::Prepared;
use super::*;

impl App {
    /// 处理右键点击（macOS 上也包括 `⌃` 单击）：点在标签上弹出标签菜单，点在文件树里弹出
    /// 文件树菜单，点在编辑区里弹出编辑区菜单。
    ///
    /// 文件树中点中的那一行先被选中，点在空白处表示根目录。其他位置没有菜单。对话框、设置浮层或
    /// 快速打开面板打开时不处理，点在卡片、补全列表等遮挡下方的部件上时也不处理。
    pub(in crate::app) fn context_click(&mut self, x: f32, y: f32) {
        // 审阅三栏：右键在哪一栏，菜单里就只给那一栏的「逐行追溯」；其他位置一律清掉。
        self.git.merge.menu_part = self.merge_review_part_at(x, y);
        if self.overlays.has_dialog() {
            return;
        }
        if self.settings.open
            && let Some(SettingsPart::KeyRow(row)) = self.key_menu_part_at(x, y)
        {
            self.cancel_key_edit();
            self.open_context_menu(MenuTarget::Shortcut(row), (x, y));
            return;
        }
        // 仅用户主题提供文件管理菜单。
        if self.settings.open
            && let Some(SettingsPart::NamedTheme(dark, index)) = self.settings_part_at(x, y)
            && self.theme_file(dark, index).is_some()
        {
            self.open_context_menu(MenuTarget::ThemeFile(dark, index), (x, y));
            return;
        }
        if !self.settings.open
            && let Some(target) = self.recent_context_target(x, y)
        {
            self.open_context_menu(target, (x, y));
            return;
        }
        if self.settings.open || self.overlays.picker.open || self.blocks_context_menu(x, y) {
            return;
        }

        // 正在输入名字时点击了右键：先提交名字，与点击其他位置时相同。
        if self.panels.name_input.is_some()
            && !self.name_input_rect().is_some_and(|r| r.contains(x, y))
        {
            self.submit_name_input();
        }

        // 应用绘制标题栏时，顶栏空白处的右键弹出系统的窗口菜单；窗口系统不支持时没有菜单。
        if self.window.controls && self.over_title_bar(x, y) {
            if let Some(window) = &self.window.handle {
                let zoom = f64::from(self.zoom());
                let at = winit::dpi::LogicalPosition::new(f64::from(x) * zoom, f64::from(y) * zoom);
                window.show_window_menu(at);
            }
            // 系统的窗口菜单可能收走这次按下的松开：它保持的布局到此结束；另一个键的保持不变。
            // 只有应用绘制标题栏时才到这里，macOS 上从不如此，因此这次按下是右键。
            self.end_pane_hold_of(winit::event::MouseButton::Right);
            return;
        }

        // 完整引用弹窗打开时优先响应弹窗内右键（否则先关闭弹窗）。
        if let Some(target) = self.log_ref_context_target(x, y) {
            self.open_context_menu(target, (x, y));
            return;
        }
        self.close_log_refs_popover();

        // Git 面板最大化时盖在侧栏、编辑区和终端上面：面板中只有日志的菜单。
        if self.in_git_panel(x, y) {
            let target = if let Some((i, path)) = self.log_file_context_target(x, y) {
                MenuTarget::LogFile(i, path)
            } else if let Some(index) = self.log_branch_context_target(x, y) {
                MenuTarget::BranchOps(index)
            } else if let Some(oids) = self.log_range_context_target(x, y) {
                MenuTarget::LogCommits(oids)
            } else if let Some(oid) = self.log_context_target(x, y) {
                MenuTarget::LogCommit(oid)
            } else {
                return;
            };
            self.open_context_menu(target, (x, y));
            return;
        }

        let tab = self
            .tab_at(x, y)
            .and_then(|(index, _)| self.editor.tabs().get(index));
        let target = if let Some(doc) = tab {
            MenuTarget::Tab(doc.id)
        } else if self.plugins.is_some()
            && let Some(doc) = self.page_at(x, y).or_else(|| self.docked_page_at(x, y))
            && let Some(target) = self
                .page_image_context_target(doc, x, y)
                .or_else(|| self.page_copy_target(doc))
        {
            target
        } else if self.tabs.new_tab.contains(x, y) {
            MenuTarget::NewTabContext
        } else if self.panels.sidebar.visible
            && self.panels.sidebar.view == SidebarView::Files
            && (self.layout.tree.contains(x, y) || self.in_tree_overflow(x, y))
            && self.editor.workspace.is_some()
        {
            let row = self.tree_row_at(y);
            let segment = row.and_then(|i| self.tree_segment_at(i, x));
            let Some(ws) = &mut self.editor.workspace else {
                return;
            };
            // 点在选区里的一行上时菜单作用于选中的各项，否则只选这一行。
            if !row.is_some_and(|i| ws.is_selected(i)) {
                ws.select(row);
            }
            // 点在合并显示的一行上时，菜单作用于点中的那一级目录。
            if let Some(i) = row.filter(|_| !ws.multi_selected()) {
                ws.select_segment(i, segment.as_deref());
            }
            let path = row.map(|i| segment.unwrap_or_else(|| ws.rows()[i].path.clone()));
            self.set_focus(Focus::Tree);
            MenuTarget::Tree(path)
        } else if let Some((path, m)) = self.search_context_target(x, y) {
            MenuTarget::SearchResult(path, m)
        } else if let Some(index) = self.search_dock_context_target(x, y) {
            MenuTarget::SearchDock(index)
        } else if let Some(value) = self.debug_variable_at(x, y) {
            MenuTarget::DebugVariable(value)
        } else if let Some(i) = self.stash_context_target(x, y) {
            MenuTarget::StashRow(i)
        } else if let Some(oid) = self.history_context_target(x, y) {
            MenuTarget::HistoryCommit(oid)
        } else if let Some(root) = self.commit_repository_target(x, y) {
            MenuTarget::Repository(root)
        } else if let Some((root, group)) = self.commit_group_target(x, y) {
            MenuTarget::CommitGroup(root, group)
        } else if let Some(path) = self.commit_context_target(x, y) {
            let Some(root) = self.commit_selection_root() else {
                return;
            };
            let paths = if self.commit_multi_selected() {
                self.commit_selection()
            } else {
                vec![path]
            };
            MenuTarget::CommitFile(root.to_owned(), paths)
        } else if self.in_commit_overflow(x, y) {
            // 改动行伸出侧栏的一段遮挡下方；其中的按钮没有菜单，右键点击不传给下方。
            return;
        } else if let Some((i, path)) = self.log_file_context_target(x, y) {
            MenuTarget::LogFile(i, path)
        } else if let Some(index) = self.log_branch_context_target(x, y) {
            MenuTarget::BranchOps(index)
        } else if let Some(oids) = self.log_range_context_target(x, y) {
            MenuTarget::LogCommits(oids)
        } else if let Some(oid) = self.log_context_target(x, y) {
            MenuTarget::LogCommit(oid)
        } else if let Some(line) = self.blamed_line_at(x, y) {
            MenuTarget::Blame(Box::new(line))
        } else if let Some(id) = self.diff_gutter_at(x, y) {
            MenuTarget::DiffGutter(id)
        } else if let Some((id, right)) = self.diff_context_target(x, y) {
            MenuTarget::Diff(id, right)
        } else if let Some(tab) = self.aux_tab_context_target(x, y) {
            MenuTarget::AuxTab(tab)
        } else if self.outline_header_context_target(x, y) {
            MenuTarget::OutlineHeader
        } else if self.section_header_at(x, y).is_some() {
            MenuTarget::SectionHeader
        } else if self.layout.open_editors.contains(x, y)
            && let Some(
                crate::app::OpenEditorTarget::Row(id) | crate::app::OpenEditorTarget::Close(id),
            ) = winc_layout::hit(&self.hits.open_editors, x, y)
        {
            MenuTarget::Tab(id)
        } else if self.terminal_new_context_target(x, y) {
            MenuTarget::TerminalShells
        } else if let Some((id, pane)) = self.terminal_tab_context_target(x, y) {
            MenuTarget::TerminalTab(id, pane)
        } else if let Some((id, block)) = self.terminal_context_target(x, y) {
            if self.terminal_right_click_edits() {
                return self.terminal_right_click();
            }
            MenuTarget::Terminal(id, block)
        } else if self.picture_context_target(x, y) {
            MenuTarget::Picture
        } else if self.markdown_context_target(x, y) {
            MenuTarget::Markdown(MarkdownMenuLink::at(self, x, y))
        } else if self.combined_active() && self.layout.editor.contains(x, y) {
            // 「未提交的更改」中段头、工具栏上没有菜单；差异上的菜单由那一段弹出。
            return;
        } else if self.in_merge_pane(x, y) {
            // 三栏合并的两侧不在 `layout.editor` 里（那里只是结果一栏），右键同样弹编辑区的菜单。
            let Some(id) = self.editor.active().map(|d| d.id) else {
                return;
            };
            MenuTarget::Editor(id)
        } else if let Some(id) = self.editor_context_target(x, y) {
            MenuTarget::Editor(id)
        } else {
            return;
        };

        self.open_context_menu(target, (x, y));
    }

    /// 为 `target` 生成菜单项，并在窗口坐标 `at`（逻辑像素）处弹出菜单。
    ///
    /// 目标文档已不存在时不弹出。
    pub(in crate::app) fn open_context_menu(&mut self, target: MenuTarget, at: (f32, f32)) {
        self.dismiss_tooltip();
        let above = self.overlays.menu_above.take();
        // 提交菜单里的操作都在日志所在的仓库里做：先换到这个仓库，菜单按它的分支列出。
        if matches!(target, MenuTarget::LogCommit(_) | MenuTarget::LogCommits(_)) {
            self.follow_log_root();
        }
        if let MenuTarget::Terminal(id, _) | MenuTarget::TerminalTab(id, _) = &target
            && self.activate_terminal_menu_target(*id).is_none()
        {
            return;
        }
        let entries = match &target {
            MenuTarget::PageCopy(..) => vec![MenuEntry::Item(MenuCommand::Copy, true)],
            MenuTarget::PageImage(..) => vec![MenuEntry::Item(MenuCommand::CopyImage, true)],
            MenuTarget::PreviewProviders(_, options, _) => targets::page_options(options.len()),
            MenuTarget::PageSelect(_, _, options, groups, _) => {
                targets::page_grouped_options(options.len(), groups.as_deref())
            }
            MenuTarget::PluginNotes(menu) => menu.entries(),
            &MenuTarget::AddLanguage(task) => {
                let listed = match task {
                    Task::Format => &self.settings.listed.format,
                    Task::Fix => &self.settings.listed.fix,
                };
                language_menu(self.editor.languages(), task, listed)
            }
            MenuTarget::InstallPlugin => install_plugin_menu_entries(),
            MenuTarget::Plugin(path) => self.plugin_menu_entries(path),
            MenuTarget::CommunityPlugin(index) => self.community_plugin_menu_entries(*index),
            MenuTarget::PluginChoice(_)
            | MenuTarget::PluginInputChoice(_)
            | MenuTarget::PluginOverflow
            | MenuTarget::PluginCategory
            | MenuTarget::Snippet(_) => self.plugin_choice_menu_entries(&target),
            MenuTarget::ImportTheme => import_theme_menu(&self.settings.theme_sources),
            MenuTarget::SkipOnSave => {
                skip_menu(self.editor.languages(), &self.settings.listed.format)
            }
            MenuTarget::Locale => locale_menu(self.locale_choices().len()),
            MenuTarget::NamedTheme(dark) => (0..self.appearance.themes.list(*dark).len())
                .map(|i| MenuEntry::Item(MenuCommand::NamedTheme(*dark, i), true))
                .collect(),
            MenuTarget::Whitespace => whitespace_menu(),
            MenuTarget::BracketGuides(setting) => bracket_guides_menu(*setting),
            MenuTarget::VimClipboard => vim_clipboard_menu(),
            MenuTarget::VimKey(_) => [true, false]
                .map(|vim| MenuEntry::Item(MenuCommand::VimKeyOwner(vim), true))
                .to_vec(),
            MenuTarget::OpenWorktree => open_worktree_menu(),
            // 终端模块关闭时没有「新建终端」。
            MenuTarget::StartupView => (winc_config::StartupView::ALL.iter().enumerate())
                .filter(|(_, view)| {
                    **view != winc_config::StartupView::Terminal || self.terminal_enabled()
                })
                .map(|(i, _)| MenuEntry::Item(MenuCommand::StartupView(i), true))
                .collect(),
            MenuTarget::PullMode => (0..winc_config::PullMode::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::PullMode(i), true))
                .collect(),
            MenuTarget::AiProtocol => (0..winc_config::AiProtocol::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::AiProtocol(i), true))
                .collect(),
            MenuTarget::LogPlacement => (0..winc_config::LogPlacement::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::LogPlacement(i), true))
                .collect(),
            MenuTarget::SearchStyle => (0..winc_config::SearchStyle::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::SearchStyle(i), true))
                .collect(),
            MenuTarget::OpenFolderIn => (0..winc_layout::OPEN_FOLDER_CHOICES.len())
                .map(|i| MenuEntry::Item(MenuCommand::OpenFolderIn(i), true))
                .collect(),
            MenuTarget::DropFolder => (0..winc_config::FolderDrop::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::DropFolder(i), true))
                .collect(),
            MenuTarget::TreeSortOrder => (0..winc_config::TreeSortOrder::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::TreeSortOrder(i), true))
                .collect(),
            MenuTarget::AutoSave => (0..winc_config::AutoSave::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::AutoSave(i), true))
                .collect(),
            MenuTarget::PathSeparator(_) => (0..winc_config::PathSeparator::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::PathSeparator(i), true))
                .collect(),
            MenuTarget::CursorStyle(_) => (0..winc_config::CursorStyle::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::CursorStyle(i), true))
                .collect(),
            MenuTarget::SmoothCaret => (0..winc_config::SmoothCaret::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::SmoothCaret(i), true))
                .collect(),
            MenuTarget::DefaultShell => default_shell_menu(self.local_shells().len()),
            MenuTarget::HostShell => default_shell_menu(self.host_shells().len()),
            MenuTarget::Proxy => ProxyMode::LISTED
                .iter()
                .map(|&mode| MenuEntry::Item(MenuCommand::ProxyMode(mode), true))
                .collect(),
            MenuTarget::Zoom => zoom_menu(),
            MenuTarget::BackgroundImage => background_menu(),
            MenuTarget::CommitPrompt => commit_prompt_menu(self.settings.custom_commit_prompt),
            MenuTarget::BackgroundFit => background_fit_menu(),
            MenuTarget::TextWidth => text_width_menu(),
            MenuTarget::SplitPreviewPosition => (winc_config::SplitPosition::ALL.into_iter())
                .map(|position| MenuEntry::Item(MenuCommand::SplitPreviewPosition(position), true))
                .collect(),
            MenuTarget::OutlinePosition => (winc_config::OutlinePosition::ALL.into_iter())
                .map(|position| MenuEntry::Item(MenuCommand::OutlinePosition(position), true))
                .collect(),
            MenuTarget::DefaultLanguage => {
                document_language_menu(self.editor.languages(), false, &[], false)
            }
            MenuTarget::TerminalPosition => terminal_position_menu(),
            MenuTarget::TerminalTabPosition => terminal_tab_position_menu(),
            MenuTarget::OptionAsMeta => option_as_meta_menu(),
            MenuTarget::RightClick => (0..winc_config::TerminalRightClick::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::RightClick(i), true))
                .collect(),
            MenuTarget::TerminalTheme => (0..winc_config::ThemeChoice::ALL.len())
                .map(|i| MenuEntry::Item(MenuCommand::TerminalTheme(i), true))
                .collect(),
            MenuTarget::FileOutline => {
                const MAX_OUTLINE_ITEMS: usize = 300;
                let count = self.panels.outline.items.len().min(MAX_OUTLINE_ITEMS);
                if count == 0 {
                    vec![MenuEntry::Item(MenuCommand::OutlineEmpty, false)]
                } else {
                    (0..count)
                        .map(|i| MenuEntry::Item(MenuCommand::OutlineItem(i), true))
                        .collect()
                }
            }
            &MenuTarget::Font(setting) => font_menu(setting, self.font_value(setting).as_deref()),
            &MenuTarget::LspServer(id, slot) => self.lsp_server_menu(id, slot),
            &MenuTarget::Tool(task, id) => {
                let row = self.settings.tool_row(tool_setting(task, id));
                let install = row.is_some_and(|r| !r.install.is_empty());
                let removal = row.and_then(|r| r.removal);
                // 主机上去掉这一项即改用全局的命令，全局写了命令时选不到自动选择，不列出「自动」。
                let host = self.settings.listed.remote_host.is_some() && task == Task::Format;
                let auto = !host || !self.config.format_commands.contains_key(id);
                let global = host && self.host_overrides(false, id);
                tool_menu(task, id, auto, global, install, removal)
            }
            MenuTarget::Project => {
                let root = self.session_path();
                let current = root.and_then(|r| self.state.recent.iter().position(|p| p == r));
                let mut menu: Vec<MenuEntry> = Vec::new();
                menu.extend(project_menu(
                    self.state.recent.len(),
                    current,
                    root.is_some(),
                    crate::system::wsl_distributions().len(),
                    // 每次打开菜单重新读取：用户可能刚修改了 `ssh` 配置。
                    (self.remote_enabled()).then(crate::app::remote::refresh_hosts),
                    self.editor.root().is_some_and(winc_backend::is_remote),
                ));
                self.add_folder_entries(&mut menu);
                menu
            }
            MenuTarget::Recent(path, folder) => {
                use MenuCommand::*;
                let mut entries = vec![
                    MenuEntry::Item(OpenRecentEntry(false), true),
                    MenuEntry::Item(OpenRecentEntry(true), true),
                    MenuEntry::Separator,
                ];
                if *folder {
                    let pinned = self.state.recent_pinned(path);
                    entries.push(MenuEntry::Item(PinRecent(!pinned), true));
                    entries.push(MenuEntry::Item(RenameRecent, true));
                }
                if crate::app::recent_host(path).is_none() {
                    entries.push(MenuEntry::Item(Reveal, true));
                }
                entries.push(MenuEntry::Item(CopyPath, true));
                entries.push(MenuEntry::Separator);
                entries.push(MenuEntry::Item(RemoveRecentEntry, true));
                entries
            }
            MenuTarget::Tree(Some(_))
                if self
                    .editor
                    .workspace
                    .as_ref()
                    .is_some_and(|w| w.multi_selected()) =>
            {
                let targets = self.tree_targets();
                let remote =
                    !targets.is_empty() && targets.iter().all(|p| winc_backend::is_remote(p));
                tree_selection_menu(self.tree_selected_files().len(), remote)
            }
            MenuTarget::Tree(path) => {
                // 目录自己的一行和空白处一样：不能改名、剪切、删除。
                let folder = path.as_deref().filter(|p| {
                    (self.editor.workspace.as_ref()).is_some_and(|ws| ws.is_folder_row(p))
                });
                let kind = path.as_ref().filter(|_| folder.is_none()).and_then(|p| {
                    let ws = self.editor.workspace.as_ref()?;
                    ws.row_of(p).map(|i| ws.rows()[i].kind)
                });
                let can_paste = self.can_paste_into_tree();
                let remote = path.as_deref().is_some_and(winc_backend::is_remote);
                let image = path.as_deref().is_some_and(is_picture_file);
                let mut menu = tree_menu(kind, can_paste, remote, image);
                if kind.is_none() {
                    menu.extend(self.folder_items(folder));
                }
                // 脚本文件：「在终端中打开」之后加「在终端中运行」。
                let opens = |entry: &MenuEntry| {
                    matches!(entry, MenuEntry::Item(MenuCommand::OpenInTerminal, _))
                };
                if let Some(path) = path.as_deref()
                    && kind == Some(EntryKind::File)
                    && self.can_run_script(path)
                    && let Some(at) = menu.iter().position(opens)
                {
                    menu.insert(at + 1, MenuEntry::Item(MenuCommand::RunScript, true));
                }
                // Git 模块开着、项位于某个仓库（主仓或子仓）内：收进「Git」子菜单，提供拉取、
                // 获取、推送、显示 Git 日志与分支比较，文件另含历史、暂存/回滚与忽略规则。
                let file_in_repo = (path.as_deref())
                    .filter(|path| kind == Some(EntryKind::File) && self.in_repo(path));
                let containing_repo = self.tree_repository(path.as_deref()).is_some();
                let ignore = (path.as_deref()).map_or_else(Vec::new, |p| self.ignore_kinds(p));
                if containing_repo || file_in_repo.is_some() || !ignore.is_empty() {
                    let mut git_items = Vec::new();
                    if containing_repo {
                        git_items.extend([
                            MenuEntry::Item(MenuCommand::GitPull, true),
                            MenuEntry::Item(MenuCommand::GitFetch, true),
                            MenuEntry::Item(MenuCommand::GitPush, true),
                            MenuEntry::Separator,
                            MenuEntry::Item(MenuCommand::GitAction(Action::GitShowLog), true),
                        ]);
                        if file_in_repo.is_none() {
                            git_items.push(MenuEntry::Item(MenuCommand::CompareWithBranch, true));
                        }
                    }
                    if let Some(path) = file_in_repo {
                        if !git_items.is_empty() {
                            git_items.push(MenuEntry::Separator);
                        }
                        git_items.extend([
                            MenuEntry::Item(MenuCommand::FileHistory, true),
                            MenuEntry::Item(MenuCommand::CompareWithPrevious, true),
                            MenuEntry::Item(MenuCommand::CompareWithBranch, true),
                        ]);
                        git_items.extend(self.git_change_items(path));
                    }
                    if !ignore.is_empty() {
                        if !git_items.is_empty() {
                            git_items.push(MenuEntry::Separator);
                        }
                        git_items.extend(ignore_menus(&ignore));
                    }
                    menu.push(MenuEntry::Separator);
                    menu.push(MenuEntry::Submenu(t!("menu-git").into(), git_items));
                }
                menu
            }
            MenuTarget::Picture => vec![MenuEntry::Item(MenuCommand::CopyImage, true)],
            MenuTarget::Editor(id) => 'editor: {
                let Some(doc) = self.editor.document(*id) else {
                    return;
                };
                if let Some(view) = doc.hex.as_deref() {
                    break 'editor hex_menu(view.size() > 0);
                }
                // 三栏合并/审阅的左右只读栏：只给「复制」和该栏的「逐行追溯」，不混入编辑区命令。
                if let Some(part) = self
                    .git
                    .merge
                    .menu_part
                    .filter(|&p| p != 1 && self.merge_panes_for(*id).is_some())
                {
                    break 'editor self.merge_side_menu(*id, part);
                }
                let bookmarked = doc
                    .bookmarks()
                    .lines()
                    .contains(&doc.text().line_of(doc.selection.head));
                let markdown = doc.preview_kind() == Some(winc_editor::PreviewKind::Markdown);
                let in_repo = doc.path.as_deref().is_some_and(|p| self.in_repo(p));
                let editable = doc.readonly_reason().is_none();
                let active = self.editor.active().is_some_and(|doc| doc.id == *id);
                let navigation = [
                    NavigationKind::Implementation,
                    NavigationKind::Supertypes,
                    NavigationKind::Declaration,
                    NavigationKind::TypeDefinition,
                ]
                .into_iter()
                .filter(|&kind| active && self.lsp_navigation_available(kind));
                let mut menu = editor_menu(
                    (editable, editable || doc.can_format_large()),
                    !doc.selection.is_empty(),
                    bookmarked,
                    markdown,
                    doc.path.is_some(),
                    in_repo,
                    navigation,
                );
                let list = MenuEntry::Item(MenuCommand::ListBookmarks, true);
                if active
                    && self.takes_breakpoints()
                    && let Some(at) = menu.iter().position(|entry| *entry == list)
                {
                    let toggle = MenuEntry::Item(MenuCommand::ToggleBreakpoint, true);
                    menu.insert(at + 1, toggle);
                }
                // 光标在链接上时第一项是「打开链接」；指向本地文件时附带路径复制、默认应用打开和定位项。
                if let Some(link) = self.link_at_caret() {
                    let mut top = vec![MenuEntry::Item(MenuCommand::OpenLink, true)];
                    if let Some(path) = link
                        .url
                        .as_deref()
                        .and_then(|url| self.resolve_link_path(url))
                    {
                        top.extend(self.local_file_link_menu(&path));
                    }
                    top.push(MenuEntry::Separator);
                    menu.splice(0..0, top);
                }
                let lsp = self.lsp_menu(*id, false);
                if !lsp.is_empty() {
                    menu.push(MenuEntry::Separator);
                    menu.extend(lsp);
                    menu.extend(self.lsp_editor_commands(*id));
                }
                // 三栏合并/审阅：右键落在支持独立追溯的栏时，给出该栏的「逐行追溯」开关。
                let merge_blame = self
                    .git
                    .merge
                    .menu_part
                    .filter(|_| self.merge_panes_for(*id).is_some());
                if let Some(part) = merge_blame {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::MergeBlame(part), true),
                    ]);
                }
                // Git 模块开着、文件在仓库里：最后是所选代码的历史和「逐行追溯」开关；
                // 单文件窗口中的本地仓库文件同样提供文件历史和所选代码历史。
                let standalone_history =
                    !in_repo && self.has_standalone_file_history(doc.path.as_deref());
                if in_repo || standalone_history {
                    let history = Action::GitSelectionHistory;
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::GitAction(Action::GitFileHistory), true),
                        MenuEntry::Item(MenuCommand::GitAction(history), true),
                    ]);
                    if in_repo && merge_blame.is_none() {
                        menu.push(MenuEntry::Item(MenuCommand::ToggleBlame, true));
                    }
                }
                menu
            }
            // 可编辑的预览：选区即文档的选区，剪切、复制、粘贴按编辑区的方式处理。
            MenuTarget::Markdown(link) if self.markdown_live() => {
                let selected = self
                    .editor
                    .active()
                    .is_some_and(|d| !d.selection.is_empty());
                let mut menu = self.markdown_link_menu_for(link.as_ref());
                menu.extend([
                    MenuEntry::Item(MenuCommand::Cut, selected),
                    MenuEntry::Item(MenuCommand::Copy, selected),
                    MenuEntry::Item(MenuCommand::Paste, true),
                    MenuEntry::Item(MenuCommand::PastePlain, true),
                    MenuEntry::Separator,
                    MenuEntry::Item(MenuCommand::SelectAll, true),
                ]);
                if selected {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::FindInFiles, true),
                    ]);
                }
                // 右键点击图片时提供「在新标签中打开图片」和「图片大小」，两项同在一组。
                let (picture, image) = (
                    self.preview.markdown.menu_picture.is_some(),
                    self.preview.markdown.menu_image.is_some(),
                );
                if picture || image {
                    menu.push(MenuEntry::Separator);
                }
                if picture {
                    menu.push(MenuEntry::Item(MenuCommand::OpenImage, true));
                    menu.push(MenuEntry::Item(MenuCommand::CopyImage, true));
                }
                if image {
                    use crate::app::preview::markdown::resize::PRESETS;
                    let sizes = PRESETS.map(|p| MenuEntry::Item(MenuCommand::ImageWidth(p), true));
                    menu.push(MenuEntry::Submenu(
                        t!("menu-image-size").into(),
                        sizes.into(),
                    ));
                }
                // 光标位于表格中时提供「表格」子菜单，集中列出行、列的编辑操作。
                if let Some(table) = self.live_table_menu() {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Submenu(t!("menu-table").into(), table),
                    ]);
                }
                menu.extend([
                    MenuEntry::Separator,
                    MenuEntry::Submenu(t!("menu-text-width").into(), text_width_menu()),
                    MenuEntry::Item(MenuCommand::MarkdownLineNumbers, true),
                    MenuEntry::Separator,
                    MenuEntry::Item(
                        MenuCommand::RevealSource,
                        self.preview.markdown.menu_source.is_some(),
                    ),
                ]);
                menu
            }
            MenuTarget::Markdown(link) => {
                let mut menu = self.markdown_link_menu_for(link.as_ref());
                let has_selection = self.markdown_selected_text().is_some();
                menu.push(MenuEntry::Item(MenuCommand::Copy, has_selection));
                if self.markdown_selected_source().is_some() {
                    menu.push(MenuEntry::Item(MenuCommand::CopyMarkdown, true));
                }
                menu.push(MenuEntry::Item(MenuCommand::SelectAll, true));
                if has_selection {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::FindInFiles, true),
                    ]);
                }
                if self.preview.markdown.menu_picture.is_some() {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::OpenImage, true),
                        MenuEntry::Item(MenuCommand::CopyImage, true),
                    ]);
                }
                // docx、EPUB 的阅读视图由转换得到，阅读标签只有排版后的内容：都没有可以显示的
                // 源代码。
                let has_source = self
                    .editor
                    .active()
                    .is_some_and(|d| d.unsupported.is_none() && d.reading.is_none());
                menu.extend([
                    MenuEntry::Separator,
                    MenuEntry::Submenu(t!("menu-text-width").into(), text_width_menu()),
                    MenuEntry::Item(MenuCommand::MarkdownLineNumbers, true),
                ]);
                if has_source {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(
                            MenuCommand::RevealSource,
                            self.preview.markdown.menu_source.is_some(),
                        ),
                    ]);
                }
                menu
            }
            MenuTarget::AuxTab(tab) => {
                let mut menu = vec![MenuEntry::Item(
                    MenuCommand::MoveAuxTabs(!self.aux_tab_right(*tab)),
                    true,
                )];
                if *tab == crate::app::AuxTab::Outline {
                    let sidebar = winc_config::OutlinePosition::Sidebar;
                    menu.push(MenuEntry::Item(MenuCommand::MoveOutline(sidebar), true));
                }
                menu
            }
            MenuTarget::OutlineHeader => [
                winc_config::OutlinePosition::Bottom,
                winc_config::OutlinePosition::Right,
            ]
            .into_iter()
            .map(|position| MenuEntry::Item(MenuCommand::MoveOutline(position), true))
            .chain([
                MenuEntry::Separator,
                MenuEntry::Item(MenuCommand::ToggleOutline, true),
            ])
            .collect(),
            MenuTarget::SectionHeader => vec![MenuEntry::Item(MenuCommand::ToggleOutline, true)],
            // 块把手菜单：作用在被点击把手的那个单元上。
            MenuTarget::MarkdownBlock(element, _) => block_menu(self, *element),
            MenuTarget::TerminalTab(id, _) => vec![
                MenuEntry::Item(MenuCommand::RenameTerminal, true),
                MenuEntry::Item(
                    MenuCommand::SplitTerminal(None),
                    self.terminal_splittable(*id),
                ),
                MenuEntry::Item(
                    MenuCommand::SplitTerminal(Some(Axis::Row)),
                    self.terminal_splittable(*id),
                ),
                MenuEntry::Item(
                    MenuCommand::SplitTerminal(Some(Axis::Column)),
                    self.terminal_splittable(*id),
                ),
                MenuEntry::Item(
                    move_group_command(self.terminal_group_right()),
                    self.terminal_movable_to_group(),
                ),
                MenuEntry::Item(
                    MenuCommand::MoveTerminalToDock(!self.terminal_group_right()),
                    true,
                ),
                MenuEntry::Item(MenuCommand::MoveTerminalToEditor, true),
                MenuEntry::Separator,
                MenuEntry::Item(MenuCommand::CloseTerminal, true),
                MenuEntry::Item(
                    MenuCommand::CloseOtherTerminals,
                    self.terminal.tabs.len() > 1,
                ),
            ],
            &MenuTarget::Terminal(_, block) => {
                let Some(tab) = self.terminal.tab() else {
                    return;
                };
                let running = tab.ended.is_none() && !self.terminal.crashed;
                let block = block.and_then(|id| {
                    let b = tab.blocks.iter().find(|b| b.id == id)?;
                    Some((!b.text.is_empty(), self.terminal_can_rerun(id)))
                });
                let group = (
                    self.terminal_group_right(),
                    self.terminal_movable_to_group(),
                );
                let mut menu =
                    terminal_menu(tab.selection_range().is_some(), running, block, group);
                if self.terminal.editor_at(self.terminal.group_at).is_some() {
                    menu.retain(|entry| {
                        !matches!(
                            entry,
                            MenuEntry::Item(
                                MenuCommand::TerminalMaximize | MenuCommand::TerminalDock,
                                _
                            )
                        )
                    });
                    menu.dedup_by(|a, b| {
                        matches!((a, b), (MenuEntry::Separator, MenuEntry::Separator))
                    });
                    for entry in &mut menu {
                        if let MenuEntry::Item(MenuCommand::MoveTerminalToEditor, _) = entry {
                            *entry = MenuEntry::Item(MenuCommand::MoveTerminalToPanel, true);
                        }
                    }
                } else {
                    // 两侧面板都在用时只移动单个终端，不再提供整个面板换位置。
                    if self.terminal.other_dock_in_use() {
                        menu.retain(|entry| {
                            !matches!(entry, MenuEntry::Item(MenuCommand::TerminalDock, _))
                        });
                    }
                    if let Some(at) = menu.iter().position(|entry| {
                        matches!(entry, MenuEntry::Item(MenuCommand::MoveTerminalToEditor, _))
                    }) {
                        menu.insert(
                            at,
                            MenuEntry::Item(MenuCommand::MoveTerminalToDock(!group.0), true),
                        );
                    }
                }
                menu
            }
            &MenuTarget::Diff(id, right) => {
                if self.editor.active().map(|d| d.id) != Some(id) {
                    return;
                }
                let blame = self.diff_blamable();
                if self.file_pair_active() {
                    let on_hunk = self.file_pair_hunk().is_some();
                    vec![
                        MenuEntry::Item(MenuCommand::Copy, true),
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::DiffCopyToLeft, on_hunk),
                        MenuEntry::Item(MenuCommand::DiffCopyToRight, on_hunk),
                    ]
                } else {
                    diff_menu(right, self.diff_caret_hunk().is_some(), blame)
                }
            }
            MenuTarget::Blame(_) => self.blamed_line_menu(),
            &MenuTarget::DiffGutter(id) => {
                if self.editor.active().map(|d| d.id) != Some(id) || !self.diff_blamable() {
                    return;
                }
                vec![MenuEntry::Item(MenuCommand::ToggleBlame, true)]
            }
            MenuTarget::Tab(id) => {
                let Some(index) = self.tab_index(*id) else {
                    return;
                };
                let docs = self.editor.tabs();
                let doc = &docs[index];
                let path = doc.path.as_deref();
                let targets: Vec<_> = self.tab_targets(index).collect();
                let selected = || targets.iter().map(|&i| &docs[i]);
                let movable = selected().all(crate::app::workspace::tab_windows::movable);
                let savable = |doc: &winc_editor::Document| {
                    !doc.terminal
                        && (self.editable_page(doc.id)
                            || self.reading_stdin(doc.id)
                            || (doc.title.is_none() && doc.unwritable_reason().is_none()))
                };
                // 差异标签没有自己的路径，复制和定位的是它所比较的文件。
                let file = self.document_file_target(*id);
                let mut menu = tab_menu(
                    docs,
                    &targets,
                    TabFileActions {
                        save: selected().any(savable),
                        save_as: savable(doc),
                        opened: path.is_some(),
                        copy: file.is_some(),
                        relative: file.is_some_and(|p| self.relative_path(p).is_some()),
                        rename: targets.len() == 1 && App::can_rename_tab(doc),
                        reveal: self.document_reveal_path(*id).is_some(),
                    },
                    movable,
                    self.link.shared.others(),
                    doc.is_pinned(),
                );
                // 与当前标签、其他标签比较：这个标签不能比较时都没有；右键的就是当前标签时前一项
                // 不可用，其他标签列在子菜单中。
                if crate::app::editor::compare::comparable(doc) {
                    menu.extend(self.compare_tab_entries(*id, &targets));
                }
                if path.is_some_and(|path| self.can_run_script(path)) {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::RunScript, true),
                    ]);
                }
                if doc.run_pane {
                    // 运行工具窗口页签没有终端改名；「移至面板」把整个运行窗口放回底部。
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::MoveTerminalToPanel, true),
                    ]);
                } else if doc.terminal {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::RenameTerminal, true),
                        MenuEntry::Item(MenuCommand::MoveTerminalToPanel, true),
                    ]);
                }
                if doc.can_lock() && doc.shows_text() {
                    let command = MenuCommand::ReadOnly(!doc.is_locked());
                    menu.extend([MenuEntry::Separator, MenuEntry::Item(command, true)]);
                }
                if let Some(path) = path.filter(|p| self.in_repo(p)) {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::CompareWithPrevious, true),
                        MenuEntry::Item(MenuCommand::CompareWithBranch, true),
                        MenuEntry::Item(MenuCommand::FileHistory, true),
                    ]);
                    menu.extend(self.git_change_items(path));
                    menu.extend(ignore_menus(&self.ignore_kinds(path)));
                } else if self.has_standalone_file_history(path) {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::FileHistory, true),
                    ]);
                }
                menu
            }
            MenuTarget::Indent(id) => {
                let Some(doc) = self.editor.document(*id) else {
                    return;
                };
                let editable = doc.readonly_reason().is_none();
                indent_menu(indent_size_title(doc.indent()), editable)
            }
            MenuTarget::LineEnding(id) => {
                let Some(doc) = self.editor.document(*id) else {
                    return;
                };
                let editable = doc.readonly_reason().is_none();
                line_ending_menu(doc.line_ending, editable)
            }
            MenuTarget::Encoding(id) => {
                let Some(doc) = self.editor.document(*id) else {
                    return;
                };
                // 十六进制视图没有文本，按文件的大小判断是不是大文件。
                let large = doc.is_large()
                    || (doc.hex.as_deref()).is_some_and(|v| v.size() > winc_editor::LARGE_FILE);
                // 「Unicode 转义」只用于 `.properties` 文件。
                let properties = (doc.path.as_deref())
                    .and_then(std::path::Path::extension)
                    .is_some_and(|e| e.eq_ignore_ascii_case("properties"));
                let reopen = |encoding| {
                    doc.path.is_some()
                        && (!large || winc_editor::encoding::large_reopen_encoding(encoding))
                };
                let hex = doc.path.is_some() && doc.hex.is_none();
                encoding_menu(properties, reopen, hex, |encoding| {
                    doc.hex.is_none() && doc.encoding.writable() && doc.can_save_with(encoding)
                })
            }
            MenuTarget::Language(id) => {
                let Some(doc) = self.editor.document(*id) else {
                    return;
                };
                document_language_menu(
                    self.editor.languages(),
                    doc.path.is_some(),
                    &self.state.recent_languages,
                    true,
                )
            }
            // 代码块没有文件名，不列「按文件名识别」。
            MenuTarget::CodeLanguage(_) => document_language_menu(
                self.editor.languages(),
                false,
                &self.state.recent_languages,
                false,
            ),
            MenuTarget::ReadOnly(id) => {
                let own = self.editor.document(*id).is_some_and(|doc| {
                    if doc.preview_lockable() {
                        doc.is_preview_locked()
                    } else {
                        doc.is_locked()
                    }
                });
                read_only_menu(own, self.editor.all_locked())
            }
            MenuTarget::Keymap => {
                let customized = self.customized_shortcut_count() > 0;
                keymap_menu(self.settings.import_sources.len(), customized)
            }
            MenuTarget::ThemeFile(..) => vec![
                MenuEntry::Item(MenuCommand::EditTheme, true),
                MenuEntry::Item(MenuCommand::Reveal, true),
                MenuEntry::Item(MenuCommand::DeleteTheme, true),
            ],
            &MenuTarget::Shortcut(row) => {
                let has_keys = !self.row_keys(row).is_empty();
                shortcut_menu(has_keys, self.row_customized(row))
            }
            MenuTarget::CommitGroup(root, group) => {
                use MenuCommand::*;
                use MenuEntry::{Item, Separator};
                let mut menu = vec![Item(CommitChangelistNew, true)];
                if self.git.commit.has_custom_changelists(root) {
                    let is_active = self.git.commit.is_active_group(root, *group);
                    menu.push(Item(CommitChangelistSetActive, !is_active));
                }
                if matches!(group, crate::app::CommitGroup::Custom(_)) {
                    menu.push(Item(CommitChangelistRename, true));
                    menu.push(Item(CommitChangelistDelete, true));
                }
                let has_files = if self.git.root.as_deref() == Some(root.as_path()) {
                    self.git.status.as_ref().is_some_and(|s| {
                        s.entries
                            .iter()
                            .any(|e| self.git.commit.group_holds(Some(root), *group, e))
                    })
                } else {
                    false
                };
                if has_files {
                    menu.extend([
                        Separator,
                        Item(CommitCheck(true), true),
                        Item(CommitCheck(false), true),
                    ]);
                }
                menu
            }
            MenuTarget::CommitFile(root, paths) => {
                let Some(path) = paths.first() else { return };
                let multi = paths.len() > 1;
                let all_conflicted = self.all_commit_paths_conflicted(root, paths);
                let mut menu = if multi {
                    commit_selection_menu(paths.iter().any(|p| self.may_exist(p)), all_conflicted)
                } else {
                    commit_file_menu(
                        self.may_exist(path),
                        self.relative_path(path).is_some(),
                        self.local_entry_type(path).is_some(),
                        &self.ignore_kinds(path),
                    )
                };
                if let Some(at) = menu
                    .iter()
                    .position(|e| matches!(e, MenuEntry::Item(MenuCommand::GitRollbackFile, _)))
                {
                    if all_conflicted {
                        let mut items = self.conflict_menu_items(root, paths);
                        items.push(MenuEntry::Separator);
                        items.push(MenuEntry::Item(MenuCommand::GitRollbackFile, true));
                        menu.splice(at..=at, items);
                    } else if !self.git.commit.staging() {
                        menu.insert(at, self.changelist_move_submenu(root));
                    } else if !multi {
                        let stage = self
                            .status_in(root, |s| {
                                s.entries
                                    .iter()
                                    .find(|e| e.path == *path)
                                    .map(|e| self.change_items(e))
                            })
                            .flatten()
                            .unwrap_or_default();
                        menu.splice(at..=at, stage);
                    }
                }
                menu
            }
            MenuTarget::Repository(root) => repository_menu(self.relative_path(root).is_some()),
            MenuTarget::SearchResult(path, m) => {
                let g = &self.panels.global;
                let dir = m.is_none() && !g.engine.results.iter().any(|f| &f.path == path);
                let named = winc_editor::untitled_id(path).is_none();
                let inside = self.relative_path(path).is_some();
                search_result_menu((m.is_none(), dir, named, inside), g.replace_open)
            }
            MenuTarget::SearchDock(index) => {
                let place = self
                    .search_dialog
                    .places
                    .as_ref()
                    .and_then(|p| p.items.get(*index));
                let path = place.map(|p| p.path.as_path());
                let named = path.is_some_and(|p| {
                    !p.as_os_str().is_empty() && winc_editor::untitled_id(p).is_none()
                });
                let inside = path.is_some_and(|p| self.relative_path(p).is_some());
                docked_search_menu(named, inside)
            }
            MenuTarget::CommitMore => self.commit_more_menu(),
            MenuTarget::StashRow(i) => {
                crate::app::git::branch::stash_ops(*i, self.git.branch.running.is_some())
            }
            MenuTarget::StashList => {
                let busy = self.git.branch.running.is_some();
                crate::app::git::branch::stash_menu(&self.git.stashes, busy)
            }
            MenuTarget::CommitButton => self.commit_button_menu(),
            MenuTarget::LastCommit => self.last_commit_menu(),
            MenuTarget::TreeTools => self.tree_tools_menu(),
            MenuTarget::TabList => (0..self.editor.tab_count())
                .map(|i| MenuEntry::Item(MenuCommand::ShowTab(i), true))
                .collect(),
            MenuTarget::TableSheets => {
                self.active_table()
                    .and_then(|v| v.table())
                    .map_or_else(Vec::new, |t| {
                        (0..t.sheets.len())
                            .map(|i| MenuEntry::Item(MenuCommand::ShowTableSheet(i), true))
                            .collect()
                    })
            }
            MenuTarget::Lsp(id) => self.lsp_menu(*id, true),
            MenuTarget::LspProblems => self.lsp_problem_menu(),
            MenuTarget::LspActions => self.lsp_action_menu(),
            MenuTarget::LatexProblems => {
                let rc = [
                    MenuEntry::Separator,
                    MenuEntry::Item(MenuCommand::LatexRunRc, true),
                ];
                (0..self.latex_problem_count())
                    .map(|i| MenuEntry::Item(MenuCommand::LatexProblem(i), true))
                    .chain(rc.into_iter().filter(|_| self.latex_rc_skipped()))
                    .collect()
            }
            MenuTarget::DebugConfigs => {
                let choices = self.debug_choices();
                let folder = self.debug_config_folder().is_some();
                let mut entries: Vec<_> = (0..choices.len())
                    .map(|i| MenuEntry::Item(MenuCommand::DebugSelect(i), true))
                    .collect();
                if !entries.is_empty() {
                    entries.push(MenuEntry::Separator);
                }
                entries.push(MenuEntry::Item(MenuCommand::RunEdit, folder));
                entries
            }
            MenuTarget::DebugVariable(value) => {
                vec![MenuEntry::Item(MenuCommand::Copy, !value.is_empty())]
            }
            MenuTarget::RunConfigs => {
                // 下拉先按类型分段（见 `run_configs_rows`），底部是编辑与重新识别两条，
                // 这里只按命令号的次序列出，编号与各行的 tag 一一对应。
                let mut entries: Vec<MenuEntry> = (0..self.run.list.len())
                    .map(|i| MenuEntry::Item(MenuCommand::RunSelect(i), true))
                    .collect();
                entries.push(MenuEntry::Item(MenuCommand::RunEdit, true));
                entries.push(MenuEntry::Item(MenuCommand::RunRescan, true));
                entries
            }
            MenuTarget::RunMore => {
                let active_run = self.terminal.tab().is_some_and(|tab| tab.run.is_some());
                let running = self.run_config_running();
                let has_run_tabs = self.terminal.tabs.iter().any(|tab| tab.run.is_some());
                vec![
                    MenuEntry::Item(MenuCommand::RunRerun, active_run),
                    MenuEntry::Item(MenuCommand::RunStop, running),
                    MenuEntry::Separator,
                    MenuEntry::Item(MenuCommand::RunClearAll, has_run_tabs),
                    MenuEntry::Item(MenuCommand::RunCloseSession, active_run),
                ]
            }
            MenuTarget::MavenTools => {
                // 工具窗菜单：最大化/还原 + 分隔 + 关闭面板。
                let toggle = if self.maven.maximized {
                    MenuCommand::MavenRestore
                } else {
                    MenuCommand::MavenMaximize
                };
                vec![
                    MenuEntry::Item(toggle, true),
                    MenuEntry::Separator,
                    MenuEntry::Item(MenuCommand::MavenClose, true),
                ]
            }
            MenuTarget::SearchHistory(_) => {
                let count = self.state.search_history.len().min(20);
                if count == 0 {
                    vec![MenuEntry::Item(MenuCommand::EmptySearchHistory, false)]
                } else {
                    let mut entries: Vec<MenuEntry> = (0..count)
                        .map(|i| MenuEntry::Item(MenuCommand::PickSearchHistory(i), true))
                        .collect();
                    entries.push(MenuEntry::Separator);
                    entries.push(MenuEntry::Item(MenuCommand::ClearSearchHistory, true));
                    entries
                }
            }
            MenuTarget::NewTabContext => {
                let mut entries = vec![
                    MenuEntry::Item(MenuCommand::NewUntitled, true),
                    MenuEntry::Item(MenuCommand::OpenFile, true),
                    MenuEntry::Item(MenuCommand::OpenFolder, true),
                ];
                if self.terminal_enabled() {
                    entries.push(MenuEntry::Separator);
                    entries.push(MenuEntry::Item(MenuCommand::NewEditorTerminal, true));
                }
                let recent = self
                    .state
                    .recent_files
                    .len()
                    .min(winc_config::RECENT_IN_MENU);
                if recent > 0 {
                    entries.push(MenuEntry::Separator);
                    let items = (0..recent)
                        .map(|i| MenuEntry::Item(MenuCommand::OpenRecentFile(i), true))
                        .collect();
                    entries.push(MenuEntry::Submenu(
                        t!("workspace-jump-list-recent-files").into(),
                        items,
                    ));
                }
                entries
            }
            MenuTarget::NewTab => {
                let mut entries = vec![
                    MenuEntry::Item(MenuCommand::NewUntitled, true),
                    MenuEntry::Item(MenuCommand::NewEditorTerminal, true),
                ];
                // 能选的 shell 不止一个时在下面列出，选一个用它新建终端。
                let shells = self.terminal_shell_list().len();
                if shells > 1 {
                    entries.push(MenuEntry::Separator);
                    let each = (0..shells).map(MenuCommand::NewEditorTerminalShell);
                    entries.extend(each.map(|command| MenuEntry::Item(command, true)));
                }
                entries
            }
            MenuTarget::TerminalShells => self.terminal_shell_menu_entries(),
            MenuTarget::TerminalMore(dock, shown_aux) => {
                if let Some(tab) = *shown_aux {
                    let mut entries = vec![MenuEntry::Item(
                        MenuCommand::MoveAuxTabs(!self.aux_tab_right(tab)),
                        true,
                    )];
                    if tab == crate::app::AuxTab::Outline {
                        entries.push(MenuEntry::Item(
                            MenuCommand::MoveOutline(winc_config::OutlinePosition::Sidebar),
                            true,
                        ));
                    }
                    entries.push(MenuEntry::Separator);
                    entries.push(MenuEntry::Item(MenuCommand::TerminalMaximize, true));
                    entries
                } else {
                    let mut entries = Vec::new();
                    if self.terminal_menu_shown() {
                        let shells = self.terminal_shell_menu_entries();
                        if !shells.is_empty() {
                            entries.push(MenuEntry::Submenu(
                                t!("terminal-shell-select").into(),
                                shells,
                            ));
                            entries.push(MenuEntry::Separator);
                        }
                    }
                    if !self.terminal.other_dock_in_use() {
                        entries.push(MenuEntry::Item(MenuCommand::TerminalPosition(false), true));
                        entries.push(MenuEntry::Item(MenuCommand::TerminalPosition(true), true));
                        entries.push(MenuEntry::Separator);
                    }
                    entries.push(MenuEntry::Item(
                        MenuCommand::TerminalTabPosition(false),
                        true,
                    ));
                    entries.push(MenuEntry::Item(
                        MenuCommand::TerminalTabPosition(true),
                        true,
                    ));
                    entries.push(MenuEntry::Separator);
                    entries.push(MenuEntry::Item(MenuCommand::TerminalMaximize, true));
                    if self.terminal.tab().is_some() {
                        if !self
                            .hits
                            .terminal
                            .iter()
                            .any(|(_, hit)| *hit == crate::app::terminal::HeaderHit::Split)
                        {
                            entries.push(MenuEntry::Item(MenuCommand::SplitTerminal(None), true));
                        }
                        if self.terminal.other_dock_in_use() {
                            entries.push(MenuEntry::Item(
                                MenuCommand::MoveTerminalToDock(!self.dock_right(*dock)),
                                true,
                            ));
                        }
                        entries.push(MenuEntry::Item(MenuCommand::MoveTerminalToEditor, true));
                        entries.push(MenuEntry::Item(MenuCommand::RenameTerminal, true));
                        entries.push(MenuEntry::Item(MenuCommand::TerminalClear, true));
                        entries.push(MenuEntry::Item(MenuCommand::TerminalFind, true));
                    }
                    entries
                }
            }
            MenuTarget::TerminalPicker => {
                let mut entries = Vec::new();
                for (i, tab) in self.terminal.tabs.iter().enumerate() {
                    if i > 0 && (tab.pane_count() > 1 || self.terminal.tabs[i - 1].pane_count() > 1)
                    {
                        entries.push(MenuEntry::Separator);
                    }
                    let count = tab.pane_count();
                    if count <= 1 {
                        entries.push(MenuEntry::Item(MenuCommand::PickTerminal(i, None), true));
                    } else {
                        for at in 0..count {
                            entries.push(MenuEntry::Item(
                                MenuCommand::PickTerminal(i, Some(at)),
                                true,
                            ));
                        }
                    }
                }
                entries
            }
            MenuTarget::StatusPlaces(_) => self.location_menu(),
            MenuTarget::Ports(_, forwards, pending) => App::ports_menu(forwards, pending),
            MenuTarget::RebaseAction(_) => (crate::app::git::rebase::REBASE_ACTIONS.iter())
                .map(|&action| MenuEntry::Item(MenuCommand::RebaseAction(action), true))
                .collect(),
            // 以 `-` 开头的远程名不能推送，不列出。
            MenuTarget::FormRemote => (self.git.remotes.iter().enumerate())
                .filter(|(_, remote)| !remote.starts_with('-'))
                .map(|(i, _)| MenuEntry::Item(MenuCommand::FormRemote(i), true))
                .collect(),
            MenuTarget::LogFile(i, path) => {
                let in_worktree = self
                    .log_view()
                    .and_then(|v| v.compare.as_ref())
                    .is_some_and(|c| c.worktree);
                let restorable = self.log_file(*i).is_some_and(|f| {
                    if in_worktree {
                        f.change != winc_editor::git::Change::Added
                    } else {
                        f.change != winc_editor::git::Change::Deleted
                    }
                }) && self.log_file_revision(path).is_some();
                log_file_menu(
                    self.may_exist(path),
                    self.relative_path(path).is_some(),
                    self.can_reveal_file(path),
                    !in_worktree,
                    restorable,
                )
            }
            MenuTarget::LogCommits(oids) => {
                let enabled = self.log_commits_rewritable(oids);
                let pickable = self.log_commits_pickable(oids);
                let mut menu = vec![
                    MenuEntry::Item(MenuCommand::LogCherryPick, pickable),
                    MenuEntry::Item(MenuCommand::LogSquashCommits, enabled),
                    MenuEntry::Item(MenuCommand::LogDropCommit, enabled),
                ];
                if oids.len() == 2 {
                    menu.extend([
                        MenuEntry::Separator,
                        MenuEntry::Item(MenuCommand::LogCompareCommits, true),
                    ]);
                }
                menu
            }
            MenuTarget::LogCommit(oid) | MenuTarget::HistoryCommit(oid) => {
                let in_log = matches!(target, MenuTarget::LogCommit(_));
                let commit = self.log_commit(oid, in_log);
                let tags: Vec<&str> = (commit.iter().flat_map(|c| &c.refs))
                    .filter_map(crate::app::git::log::menus::tag_name)
                    .collect();
                // 指向这个提交的分支，各自的操作与分支面板中相同；分支列表属于提交视图所在的
                // 仓库，还没换过去（日志没有仓库）时不列出；提交历史就在该仓库中。
                let (held, stale) = (self.git.held_branches(), self.git.stale_branches());
                let all = &self.git.branches;
                let same = !in_log || self.active_log_root() == self.git.root.as_deref();
                let web = self.web_repo(None).is_some();
                let branches = (commit.iter().filter(|_| same).flat_map(|c| &c.refs))
                    .filter_map(|r| match r {
                        Ref::Head(name) | Ref::Branch(name) => {
                            all.iter().position(|b| !b.remote && b.name == *name)
                        }
                        Ref::Remote(name) => all.iter().position(|b| b.remote && b.name == *name),
                        _ => None,
                    })
                    .map(|i| {
                        let running = self.git.branch.running.is_some();
                        let ops = crate::app::git::branch::branch_ops(
                            i,
                            all,
                            &held,
                            &stale,
                            running,
                            !self.git.remotes.is_empty(),
                            web,
                        );
                        (all[i].name.clone(), ops)
                    })
                    .collect();
                let actions = self.log_commit_actions(oid, in_log);
                let branch = if same {
                    self.current_branch_label()
                } else {
                    "HEAD".to_owned()
                };
                log_commit_menu(actions, &branch, branches, &tags)
            }
            MenuTarget::LogColumns => self.log_columns_menu(),
            MenuTarget::LogDate => Self::log_date_menu(),
            // 目录菜单不经过这里（`App::open_crumb_menu`）。
            MenuTarget::Folder => return,
            MenuTarget::Location(path, worktree) => self.location_row_menu(path, *worktree),
            MenuTarget::BranchOps(index) => crate::app::git::branch::branch_ops(
                *index,
                &self.git.branches,
                &self.git.held_branches(),
                &self.git.stale_branches(),
                self.git.branch.running.is_some(),
                !self.git.remotes.is_empty(),
                self.web_repo(None).is_some(),
            ),
            MenuTarget::TagOps(index) => {
                crate::app::git::branch::tag_ops(*index, self.git.branch.running.is_some())
            }
        };

        // 菜单所指的文件在远端主机上：不列出只能在本机执行的项。
        let place = match &target {
            MenuTarget::Tree(path) => path.as_deref().or(self.editor.root()),
            MenuTarget::Tab(id) => self.document_file_target(*id),
            MenuTarget::CommitFile(_, paths) => paths.first().map(PathBuf::as_path),
            MenuTarget::LogFile(_, path) | MenuTarget::Repository(path) => Some(path.as_path()),
            _ => None,
        };
        let mut entries = match place {
            Some(path) if winc_backend::is_remote(path) => {
                let mounted = self.local_folder(path).is_some();
                without_local_only(entries, self.terminal_enabled(), mounted)
            }
            _ => entries,
        };

        let providers = self.add_open_with_menu(&target, &mut entries);
        self.add_plugin_menu(&target, &mut entries);

        // 菜单上显示的快捷键按菜单弹出的位置取：文件树中取文件树的键位，编辑区中取编辑区的键位，
        // 编辑 Markdown 时取 Markdown 的键位（「粘贴为纯文本」只在这里有键）。
        let context = match &target {
            MenuTarget::Tree(_) => Context::Tree,
            // 块把手菜单在可编辑的预览里弹出，键位按 Markdown 的算，写作命令的快捷键被关掉时
            // （分栏模式下 `markdown.shortcuts = false`）这些键不生效，菜单右侧也就不显示它们。
            MenuTarget::MarkdownBlock(..) if self.markdown_keys() => Context::Markdown,
            MenuTarget::Editor(_) | MenuTarget::Markdown(_) if self.markdown_keys() => {
                Context::Markdown
            }
            MenuTarget::Editor(_)
            | MenuTarget::PageCopy(..)
            | MenuTarget::Diff(..)
            | MenuTarget::DiffGutter(..)
            | MenuTarget::Markdown(_)
            | MenuTarget::MarkdownBlock(..)
            | MenuTarget::LogCommit(_)
            | MenuTarget::LogCommits(_) => Context::Editor,
            MenuTarget::Terminal(..)
            | MenuTarget::TerminalTab(..)
            | MenuTarget::TerminalMore(_, None) => Context::Terminal,
            MenuTarget::SearchResult(..) | MenuTarget::SearchDock(_) => Context::Panel,
            MenuTarget::CommitFile(..)
            | MenuTarget::CommitGroup(..)
            | MenuTarget::Repository(_) => Context::Changes,
            _ => Context::Other,
        };
        // 状态栏的菜单行为类似弹出式按钮：系统菜单把当前选中的项显示在被点击的位置上（可以超出
        // 窗口）；窗口内的菜单附在状态栏上方（见 `App::open_status_menu`）。
        #[cfg(target_os = "macos")]
        let at_checked = matches!(target, MenuTarget::Indent(_) | MenuTarget::LineEnding(_));
        // 拆分按钮的菜单：`at` 是菜单的右上角，菜单往左展开。
        let right_aligned = matches!(
            target,
            MenuTarget::CommitButton
                | MenuTarget::TabList
                | MenuTarget::TerminalMore(..)
                | MenuTarget::LatexProblems
                | MenuTarget::Locale
                | MenuTarget::NamedTheme(_)
                | MenuTarget::Whitespace
                | MenuTarget::BracketGuides(_)
                | MenuTarget::VimClipboard
                | MenuTarget::VimKey(_)
                | MenuTarget::OpenWorktree
                | MenuTarget::PullMode
                | MenuTarget::StartupView
                | MenuTarget::AiProtocol
                | MenuTarget::Proxy
                | MenuTarget::LogPlacement
                | MenuTarget::OpenFolderIn
                | MenuTarget::DropFolder
                | MenuTarget::TreeSortOrder
                | MenuTarget::SearchStyle
                | MenuTarget::AutoSave
                | MenuTarget::CursorStyle(_)
                | MenuTarget::PathSeparator(_)
                | MenuTarget::SmoothCaret
                | MenuTarget::Zoom
                | MenuTarget::BackgroundImage
                | MenuTarget::CommitPrompt
                | MenuTarget::BackgroundFit
                | MenuTarget::TextWidth
                | MenuTarget::SplitPreviewPosition
                | MenuTarget::OutlinePosition
                | MenuTarget::DefaultLanguage
                | MenuTarget::TerminalPosition
                | MenuTarget::TerminalTabPosition
                | MenuTarget::OptionAsMeta
                | MenuTarget::RightClick
                | MenuTarget::TerminalTheme
                | MenuTarget::Font(_)
                | MenuTarget::LspServer(..)
                | MenuTarget::Tool(..)
        );
        // 设置中语言、字体等选项的菜单不窄于弹出它的控件。
        let control = match target {
            MenuTarget::Locale => Some(Setting::Language),
            MenuTarget::Whitespace => Some(Setting::RenderWhitespace),
            MenuTarget::BracketGuides(setting) => Some(setting),
            MenuTarget::VimClipboard => Some(Setting::VimClipboard),
            MenuTarget::VimKey(c) => Some(Setting::VimKey(c)),
            MenuTarget::OpenWorktree => Some(Setting::GitOpenWorktree),
            MenuTarget::PullMode => Some(Setting::GitPullMode),
            MenuTarget::StartupView => Some(Setting::StartupView),
            MenuTarget::AiProtocol => Some(Setting::AiProtocol),
            MenuTarget::Proxy => Some(Setting::Proxy),
            MenuTarget::LogPlacement => Some(Setting::GitLogPlacement),
            MenuTarget::OpenFolderIn => Some(Setting::OpenFolderInNewWindow),
            MenuTarget::DropFolder => Some(Setting::DropFolder),
            MenuTarget::TreeSortOrder => Some(Setting::TreeSortOrder),
            MenuTarget::SearchStyle => Some(Setting::FindInFiles),
            MenuTarget::AutoSave => Some(Setting::AutoSave),
            MenuTarget::CursorStyle(setting) => Some(setting),
            MenuTarget::PathSeparator(setting) => Some(setting),
            MenuTarget::SmoothCaret => Some(Setting::SmoothCaret),
            MenuTarget::Zoom => Some(Setting::Zoom),
            MenuTarget::BackgroundImage => Some(Setting::BackgroundImage),
            MenuTarget::BackgroundFit => Some(Setting::BackgroundFit),
            MenuTarget::TextWidth => Some(Setting::TextWidth),
            MenuTarget::SplitPreviewPosition => Some(Setting::SplitPreviewPosition),
            MenuTarget::OutlinePosition => Some(Setting::OutlinePosition),
            MenuTarget::DefaultLanguage => Some(Setting::DefaultLanguage),
            MenuTarget::TerminalPosition => Some(Setting::TerminalPosition),
            MenuTarget::TerminalTabPosition => Some(Setting::TerminalTabPosition),
            MenuTarget::OptionAsMeta => Some(Setting::TerminalOptionAsMeta),
            MenuTarget::RightClick => Some(Setting::TerminalRightClick),
            MenuTarget::TerminalTheme => Some(Setting::TerminalTheme),
            MenuTarget::Font(setting) => Some(setting),
            _ => None,
        };
        let min_width = if matches!(target, MenuTarget::RunConfigs) {
            // 运行配置下拉的最小宽度为 280。
            280.0
        } else {
            control
                .and_then(|setting| self.settings_layout().row(setting).map(|row| row.control.w))
                .unwrap_or(0.0)
        };

        // 菜单项是否打勾、显示什么取决于目标，因此先记录目标，再准备菜单项。
        let (branches, stashes) = match target {
            MenuTarget::BranchOps(_) | MenuTarget::CommitMore => {
                (self.git.branches.to_vec(), self.git.stashes.clone())
            }
            MenuTarget::LogCommit(_) | MenuTarget::HistoryCommit(_) => {
                (self.git.branches.to_vec(), Vec::new())
            }
            MenuTarget::StashRow(_) | MenuTarget::StashList => {
                (Vec::new(), self.git.stashes.clone())
            }
            _ => Default::default(),
        };
        let tags = if matches!(target, MenuTarget::TagOps(_)) {
            self.git.tags.clone()
        } else {
            Vec::new()
        };
        let recent = if target == MenuTarget::Project {
            self.state
                .recent
                .iter()
                .take(winc_config::RECENT_IN_MENU)
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let log_root = match target {
            MenuTarget::LogCommit(_) | MenuTarget::LogCommits(_) | MenuTarget::LogFile(..) => {
                self.active_log_root().map(Path::to_owned)
            }
            _ => None,
        };
        // 日期菜单和其余日志筛选面板一样在窗口内绘制。
        let in_window = matches!(target, MenuTarget::MarkdownBlock(..) | MenuTarget::LogDate);
        self.overlays.context_menu = Some(ContextMenu {
            providers,
            log_root,
            target,
            entries: entries.clone(),
            branches,
            stashes,
            tags,
            recent,
            popup: None,
        });
        self.set_hover(Hover::None);

        if in_window
            || !cfg!(target_os = "macos")
            || self.window.handle.is_none()
            || self.discovering()
        {
            // 运行配置下拉不走通用行构造：按类型分段、顶部常驻筛选框、底部常驻动作条。
            let run_configs = matches!(
                self.overlays.context_menu.as_ref().map(|m| &m.target),
                Some(MenuTarget::RunConfigs)
            );
            let rows = if run_configs {
                self.run_configs_rows(&entries)
            } else {
                self.popup_rows(&entries, context, &mut 0)
            };
            let search_box = run_configs;
            // 底部两条文字按钮常驻，不随列表滚动。
            let footer = if run_configs {
                self.run_configs_footer()
            } else {
                Vec::new()
            };
            if let Some(menu) = &mut self.overlays.context_menu {
                let mut popup = PopupMenu::new(rows, at, right_aligned);
                popup.min_width = min_width;
                popup.search_box = search_box;
                if run_configs {
                    popup.run_footer = footer;
                    // `.run-list` 自身限在 `min(320px, 45vh)`：内边距 7 + 筛选框 36 + 列表 320 +
                    // 底部动作条 47（含卡片自己的下内边距）。
                    popup.max_height = Some(410.0);
                }
                popup.above = above;
                menu.popup = Some(popup);
            }
            self.update_cursor_icon();
            self.request_redraw();
            return;
        }

        #[cfg(target_os = "macos")]
        let prepared = self.prepare_menu(&entries, context, &mut 0);

        // 菜单打开期间系统在跟踪菜单事件，窗口不会重绘，因此先把选中的行同步绘制一次，
        // 再弹出菜单。
        self.paint_now();

        #[cfg(target_os = "macos")]
        if let Some(window) = self.window.handle.clone() {
            let items: Vec<_> = prepared
                .iter()
                .map(|p| p.as_ref().map(Prepared::item))
                .collect();
            // 界面的逻辑像素乘以界面缩放倍数得到 `AppKit` 的点。
            let zoom = f64::from(self.zoom());
            let at = (f64::from(at.0) * zoom, f64::from(at.1) * zoom);
            let place = crate::macos::MenuPlace {
                at,
                at_checked,
                right_aligned,
                min_width: f64::from(min_width) * zoom,
                above: above.map(|edge| f64::from(edge + MENU_TOP_PADDING) * zoom),
            };
            let id = self.overlays.begin_native_menu();
            let proxy = self.link.proxy.clone();
            let shown = crate::macos::popup_menu(&window, &items, place, move || {
                if let Some(proxy) = &proxy {
                    let _ = proxy.send_event(UserEvent::NativeMenuClosed(id));
                }
            });
            if !shown && self.overlays.end_native_menu(id) {
                self.end_pane_hold_after_press();
            }
        }
    }

    /// 运行配置下拉的各行：按类型分段。
    ///
    /// 「钉选」段加每种运行类型一段，空的分组不出现；当前没有固定配置，钉选段为空。每行是
    /// 类型图标加名字，行尾是运行时的停止、其余时候的运行；最后是「编辑运行配置」与
    /// 「重新识别」两条命令（带图标）。
    fn run_configs_rows(&mut self, _entries: &[MenuEntry]) -> Vec<PopupRow> {
        use crate::app::terminal::run::RunIconKind;
        let mut rows = Vec::new();
        for kind in RunIconKind::ORDER {
            let indices: Vec<usize> = (0..self.run.list.len())
                .filter(|&i| self.run.list[i].icon_kind() == kind)
                .collect();
            if indices.is_empty() {
                continue;
            }
            // 分组标题直接转为大写显示。
            rows.push(PopupRow::Section(kind.label().to_uppercase()));
            for i in indices {
                let label = self.run.label(&self.run.list[i]);
                rows.push(PopupRow::Run(RunRow {
                    label,
                    command: self.run.list[i].config.command.clone(),
                    kind,
                    java_file: self.run.list[i].java_source_file(),
                    running: self.run_entry_running(i),
                    selected: self.run_entry_selected(i),
                    enabled: true,
                    tag: (i + 1) as isize,
                    index: i,
                }));
            }
        }
        // 底部两条不列进滚动区：横排一行、常驻可见（见 `PopupMenu::run_footer`）。
        rows
    }

    /// 运行配置下拉底部动作条上的两条：`(动作号, 文字)`。
    ///
    /// 文字使用菜单里的「编辑程序配置」「重新识别」两条。
    fn run_configs_footer(&self) -> Vec<(u8, String)> {
        vec![
            (0, winc_i18n::t!("terminal-run-foot-edit").to_string()),
            (1, winc_i18n::t!("terminal-run-foot-rescan").to_string()),
        ]
    }

    /// 运行配置列表里第 `index` 条现在是否在跑（下拉里那条的绿点与停止按钮）。
    ///
    /// 各栏标签里有未结束、且运行的配置与这一条是同一个（所属目录、名字和工作目录都相同；
    /// 调试启动的只认目录和名字）时为真。辅助进程已崩溃时一律为假。
    fn run_entry_running(&self, index: usize) -> bool {
        let Some(entry) = self.run.list.get(index) else {
            return false;
        };
        if self.terminal.crashed {
            return false;
        }
        self.terminal.all_tabs().any(|tab| {
            tab.ended.is_none()
                && tab.run.as_ref().is_some_and(|run| {
                    if run.debug && entry.debug {
                        run.folder == entry.folder && run.config.name == entry.config.name
                    } else {
                        !entry.debug
                            && run.install.is_none()
                            && run.plugin.is_none()
                            && !run.debug
                            && run.folder == entry.folder
                            && run.config.name == entry.config.name
                            && run.config.cwd.as_deref() == entry.config.cwd.as_deref()
                    }
                })
        })
    }

    /// 运行配置列表里第 `index` 条是否为当前选中的配置（Forge 给它铺选中底色）。
    ///
    /// 按列表里的位置认人：同名的配置不止一条时（不同子目录的同名脚本），只有被选中的
    /// 那一条算数。没显式选过时当前配置就是第一条，和顶栏选择器显示的一致。
    fn run_entry_selected(&self, index: usize) -> bool {
        let (Some(entry), Some(current)) = (self.run.list.get(index), self.run.current()) else {
            return false;
        };
        std::ptr::eq(entry, current)
    }

    /// 弹出项目菜单（附加目录、项目文件、重命名组、最近目录等）：顶栏项目切换器底部
    /// 「更多项目操作…」走这里，包含全部项目操作。
    pub(in crate::app) fn open_winc_project_menu_from_toolbar(&mut self) {
        self.git_discover();
        self.git_scan_repositories();
        let hit = self
            .hits
            .toolbar
            .iter()
            .find(|(_, button)| *button == crate::app::ToolbarButton::Project)
            .map_or(self.hits.project, |(rect, _)| *rect);
        self.open_button_menu(MenuButton::Project, MenuTarget::Project, menu_below(hit));
    }

    /// 生成终端可选 Shell 与 SSH 终端菜单项，供右键「+」与「⋯ → 选择 Shell」复用。
    fn terminal_shell_menu_entries(&self) -> Vec<MenuEntry> {
        let shells = self.terminal_menu_shells().len();
        let mut entries: Vec<_> = (0..shells)
            .filter(|_| shells > 1)
            .map(|i| MenuEntry::Item(MenuCommand::NewTerminalShell(i), true))
            .collect();
        if self.remote_enabled() {
            if !entries.is_empty() {
                entries.push(MenuEntry::Separator);
            }
            entries.push(MenuEntry::Item(MenuCommand::NewSshTerminal, true));
        }
        entries
    }
}
