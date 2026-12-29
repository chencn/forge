//! 执行菜单里选中的命令。

use winc_editor::panes::Axis;

use super::*;

mod plugins;

impl App {
    /// 处理菜单中选中的命令 `command`：作用于弹出菜单时记录的目标。
    pub(in crate::app) fn run_menu_command(&mut self, command: MenuCommand) {
        // 「未提交的更改」中的逐行追溯作用于所有文件，同命令「Git：逐行追溯」。
        if command == MenuCommand::ToggleBlame && self.combined_active() {
            self.overlays.context_menu = None;
            self.overlays.menu_button = None;
            self.toggle_combined_blame();
            return;
        }
        // 「未提交的更改」中差异的菜单是在当前段里弹出的：命令同样交给它。
        let in_diff = (self.overlays.context_menu.as_ref())
            .is_some_and(|m| matches!(m.target, MenuTarget::Diff(..) | MenuTarget::DiffGutter(_)));
        if in_diff
            && self
                .in_combined_current(|app| app.run_menu_command(command))
                .is_some()
        {
            return;
        }
        let Some(menu) = self.overlays.context_menu.take() else {
            return;
        };
        // 弹出菜单的按钮在菜单关掉以后放开。
        self.overlays.menu_button = None;

        // 菜单中灰显的项本来点不到，这里再校验一次（例如菜单打开期间按了它的快捷键）。
        if !MenuEntry::offers(&menu.entries, command)
            || menu
                .log_root
                .as_deref()
                .is_some_and(|root| self.active_log_root() != Some(root))
        {
            return;
        }

        if command.runs_in_plugins() {
            return self.run_plugin_menu_item(menu, command);
        }
        // 选择器里的菜单选了一项：操作开始，选择器不再需要；取消时选择器留着。
        if matches!(
            menu.target,
            MenuTarget::BranchOps(_) | MenuTarget::TagOps(_) | MenuTarget::Location(..)
        ) {
            self.close_picker();
        }

        match menu.target {
            MenuTarget::PageCopy(doc, field) => {
                if command == MenuCommand::Copy
                    && self.page_visible(doc)
                    && self.page_copy_target(doc) == Some(MenuTarget::PageCopy(doc, field))
                {
                    if field.is_some() {
                        self.copy_field(false);
                    } else {
                        self.page_text_action(doc, false);
                    }
                }
            }
            MenuTarget::PageImage(doc, source) => {
                if command == MenuCommand::CopyImage && self.page_visible(doc) {
                    self.copy_page_image(doc, &source);
                }
            }
            MenuTarget::PreviewProviders(doc, choices, _) => {
                if self.editor.active().is_some_and(|d| d.id == doc)
                    && let MenuCommand::PageOption(i) = command
                    && let Some((choice, _)) = choices.get(i)
                {
                    self.choose_plugin_preview(
                        choice.as_ref().map(|(p, id)| (p.as_str(), id.as_str())),
                    );
                }
            }
            MenuTarget::PluginNotes(notes) => {
                if let MenuCommand::PageOption(index) = command {
                    self.plugin_note_chosen(&notes, index);
                }
            }
            MenuTarget::PageSelect(doc, id, options, ..) => {
                if let MenuCommand::PageOption(index) = command {
                    self.choose_page_option(doc, &id, &options, index);
                }
            }
            MenuTarget::Tree(path) => self.run_tree_command(command, path),
            MenuTarget::Tab(id) => self.run_tab_command(command, id),
            MenuTarget::CommitFile(root, paths) => {
                self.run_commit_file_command(command, root, paths)
            }
            MenuTarget::CommitGroup(root, group) => {
                self.run_commit_group_command(command, root, group);
            }
            MenuTarget::Repository(root) => self.run_repository_command(command, &root),
            // 提交上的分支子菜单：分支按弹出菜单时的列表解释。
            MenuTarget::LogCommit(_) | MenuTarget::HistoryCommit(_)
                if let MenuCommand::GitBranch(op, i) = command =>
            {
                if (menu.log_root.is_none() || menu.log_root == self.git.root)
                    && let Some(branch) = menu.branches.get(i).cloned()
                {
                    self.run_branch_op(op, branch);
                }
            }
            MenuTarget::LogCommit(oid) => self.run_log_commit_command(command, &oid, true),
            MenuTarget::LogCommits(oids) => match command {
                MenuCommand::LogCherryPick if self.log_commits_pickable(&oids) => {
                    self.cherry_pick_commits(oids)
                }
                MenuCommand::LogSquashCommits if self.log_commits_rewritable(&oids) => {
                    self.start_squash_commits(oids)
                }
                MenuCommand::LogDropCommit if self.log_commits_rewritable(&oids) => {
                    self.start_drop_commits(oids)
                }
                MenuCommand::LogCompareCommits => self.compare_log_commits(&oids),
                _ => {}
            },
            MenuTarget::HistoryCommit(oid) => self.run_log_commit_command(command, &oid, false),
            MenuTarget::LogFile(i, path) => {
                if self.log_file(i).is_some_and(|f| f.path == path) {
                    self.run_log_file_command(command, i, path);
                }
            }
            MenuTarget::SearchResult(path, m) => self.run_search_result_command(command, path, m),
            MenuTarget::SearchDock(_) => self.run_docked_search_command(command),
            // 分支、储藏的下标按弹出菜单时的列表解释：菜单打开期间状态刷新后，
            // 最新列表中相同下标的项可能是另一个分支。
            MenuTarget::RebaseAction(row) => self.run_rebase_action_command(row, command),
            MenuTarget::FormRemote => {
                if let MenuCommand::FormRemote(i) = command {
                    let remote = self.git.remotes.get(i).cloned();
                    if remote.is_some() {
                        self.choose_form_base(remote);
                    }
                }
            }
            MenuTarget::StatusPlaces(places) => match command {
                MenuCommand::StatusPlace(i) => {
                    if let Some(place) = places.get(i) {
                        self.go_to_place(place);
                    }
                }
                MenuCommand::NewWorktree => self.open_worktree_dialog(),
                _ => {}
            },
            MenuTarget::Ports(target, forwards, pending) => {
                self.run_ports_command(command, &target, (&forwards, &pending));
            }
            MenuTarget::LogColumns => match command {
                MenuCommand::LogColumn(column) => self.toggle_log_column(column),
                MenuCommand::LogFirstParent => {
                    self.change_log_query(|q| q.first_parent = !q.first_parent);
                }
                _ => {}
            },
            MenuTarget::LogDate => {
                if let MenuCommand::LogSince(days) = command {
                    self.change_log_query(|q| q.since_days = (days > 0).then_some(days));
                }
            }
            MenuTarget::Editor(id) => self.run_editor_command(command, id),
            MenuTarget::Picture => {
                if command == MenuCommand::CopyImage {
                    self.copy_shown_picture();
                }
            }
            MenuTarget::Markdown(link) => match command {
                MenuCommand::CopyLinkText => {
                    if let Some(link) = link {
                        self.set_clipboard(link.text.to_string(), false);
                    }
                }
                MenuCommand::CopyLinkUrl => {
                    if let Some(url) = link.and_then(|link| link.url) {
                        self.set_clipboard(url, false);
                    }
                }
                MenuCommand::CopyPath
                | MenuCommand::CopyRelativePath
                | MenuCommand::OpenWithDefaultApp
                | MenuCommand::Reveal
                | MenuCommand::RevealInTree => {
                    if let Some(path) = link.and_then(|link| link.path) {
                        self.run_link_file_command(command, &path);
                    }
                }
                MenuCommand::Cut => self.copy(true),
                MenuCommand::Copy => self.copy(false),
                MenuCommand::CopyMarkdown => {
                    if let Some(source) = self.markdown_selected_source() {
                        self.set_clipboard(source, false);
                        self.flash(winc_i18n::t!("editor-selection-copied"));
                    }
                }
                MenuCommand::Paste => self.paste(),
                MenuCommand::SelectAll if self.markdown_live() => {
                    self.run(winc_editor::Command::SelectAll);
                }
                MenuCommand::SelectAll => self.markdown_select_all(),
                MenuCommand::FindInFiles => {
                    self.run_action(Action::FindInFiles);
                }
                MenuCommand::RevealSource => self.reveal_markdown_source(),
                MenuCommand::TextWidth(i) => {
                    if let Some(&width) = winc_config::TextWidth::ALL.get(i) {
                        self.set_text_width(width);
                    }
                }
                MenuCommand::MarkdownLineNumbers => {
                    self.settings_toggle(winc_layout::Setting::MarkdownLineNumbers);
                }
                MenuCommand::Table(op) => {
                    self.live_table_tool(op);
                }
                MenuCommand::ImageWidth(percent) => self.resize_image_to(percent),
                MenuCommand::PastePlain => self.paste_plain(),
                MenuCommand::OpenImage => {
                    if let Some(path) = self.preview.markdown.menu_picture.take() {
                        self.open_path(&path);
                    }
                }
                MenuCommand::CopyImage => {
                    if let Some(path) = self.preview.markdown.menu_picture.take() {
                        self.copy_image_file(path);
                    }
                }
                _ => {}
            },
            // 块把手菜单里的各项：作用于被点击把手的那个单元。
            MenuTarget::MarkdownBlock(element, stamp) => {
                super::block::run(self, command, element, stamp)
            }
            MenuTarget::Terminal(id, block) => {
                if self.activate_terminal_menu_target(id).is_some() {
                    self.run_terminal_command(command, block);
                }
            }
            MenuTarget::AuxTab(tab) => match command {
                MenuCommand::MoveAuxTabs(right) => self.move_aux_tab(tab, right),
                MenuCommand::MoveOutline(position) => self.set_outline_position(position),
                _ => {}
            },
            MenuTarget::OutlineHeader | MenuTarget::SectionHeader => match command {
                MenuCommand::MoveOutline(position) => self.set_outline_position(position),
                MenuCommand::ToggleOutline => self.toggle_outline_setting(),
                _ => {}
            },
            MenuTarget::TerminalTab(id, pane) => {
                let Some(index) = self.activate_terminal_menu_target(id) else {
                    return;
                };
                match command {
                    MenuCommand::RenameTerminal => self.open_terminal_rename(index),
                    MenuCommand::SplitTerminal(axis) => {
                        self.activate_terminal_tab(index);
                        self.split_terminal(axis);
                    }
                    MenuCommand::MoveTerminalRight | MenuCommand::MoveTerminalDown => {
                        self.activate_terminal_tab(index);
                        self.move_terminal_to_new_group();
                    }
                    MenuCommand::MoveTerminalToDock(_) => {
                        self.activate_terminal_tab(index);
                        self.move_terminal_to_other_dock();
                    }
                    MenuCommand::MoveTerminalToEditor => self.move_terminal_to_editor(),
                    MenuCommand::CloseTerminal if pane => self.close_terminal_pane(),
                    MenuCommand::CloseTerminal => self.close_terminal_tab_shown(index),
                    MenuCommand::CloseOtherTerminals => self.close_other_terminal_tabs(id),
                    _ => {}
                }
            }
            MenuTarget::Blame(line) => self.run_blamed_line_command(command, *line),
            // 「逐行追溯」同时开关两侧。
            MenuTarget::DiffGutter(id) => {
                if self.editor.active().map(|d| d.id) == Some(id) {
                    self.toggle_diff_blame();
                }
            }
            // 和快捷键走同一条路：光标在右侧时由右侧的文档执行，只读的一侧有选区时复制这一侧。
            MenuTarget::Diff(id, _) => {
                if self.editor.active().map(|d| d.id) == Some(id)
                    && let Some(action) = command.action()
                {
                    self.run_action(action);
                }
            }
            MenuTarget::Recent(path, folder) => match command {
                MenuCommand::OpenRecentEntry(new_window) => {
                    self.close_picker();
                    if folder {
                        self.open_recent_folder(&path, new_window);
                    } else {
                        self.open_recent_file(&path, new_window);
                    }
                }
                MenuCommand::RenameRecent => {
                    self.close_picker();
                    self.ask_rename_recent(path);
                }
                MenuCommand::PinRecent(pinned) => self.pin_recent(path, pinned),
                MenuCommand::RemoveRecentEntry => self.remove_recent(path, folder),
                MenuCommand::Reveal => self.reveal_in_file_manager(&path),
                MenuCommand::CopyPath => self.copy_path(&path, false),
                _ => {}
            },
            MenuTarget::Project => match command {
                MenuCommand::RemoveRecentFolder(i) => {
                    if let Some(path) = menu.recent.get(i) {
                        self.remove_recent(path.clone(), true);
                    }
                }
                MenuCommand::ClearRecent => self.ask_clear_recent(),
                MenuCommand::OpenRecent(i) | MenuCommand::OpenRecentInNewWindow(i) => {
                    if let Some(path) = menu.recent.get(i) {
                        self.open_recent_folder(
                            path,
                            matches!(command, MenuCommand::OpenRecentInNewWindow(_)),
                        );
                    }
                }
                MenuCommand::NewWindow => self.new_window(None),
                MenuCommand::MoreRecent => self.open_recent_folders(),
                MenuCommand::OpenFolder => self.choose_folder_to_open(),
                MenuCommand::AddFolder => self.ask_add_folder(),
                MenuCommand::RenameGroup => self.ask_rename_group(),
                MenuCommand::SaveProjectAs | MenuCommand::SaveProject => self.ask_save_project(),
                MenuCommand::ChangeProjectIcon => self.open_project_icon_picker(),
                MenuCommand::ResetProjectIcon => self.reset_project_icon(),
                MenuCommand::OpenProject => self.choose_remote_or_pick(Pick::OpenProject),
                MenuCommand::OpenGroup(i) => self.open_group(i),
                MenuCommand::GroupFolder(i, j) => self.open_group_folder(i, j),
                MenuCommand::OpenWslFolder(i) => {
                    if let Some(distro) = crate::system::wsl_distributions().get(i) {
                        self.browse_wsl_distro(distro.clone());
                    }
                }
                MenuCommand::RemoteConnect | MenuCommand::RemoteOther => self.open_remote_picker(),
                MenuCommand::RemoteDisconnect => self.remote_disconnect(),
                MenuCommand::RemoteHost(i) => {
                    if let Some(host) = crate::app::remote::hosts().get(i) {
                        self.browse_remote_host(host);
                    }
                }
                MenuCommand::CloseFolder | MenuCommand::CloseProject => self.close_folder(),
                _ => {}
            },
            MenuTarget::AddLanguage(task) => {
                if let MenuCommand::Language(i) = command
                    && let Some(&language) = self.editor.languages().get(i)
                {
                    self.settings_add_language(task, language);
                }
            }
            MenuTarget::ImportTheme => match command {
                MenuCommand::ImportThemeFile => self.pick(Pick::ImportTheme),
                MenuCommand::ImportTheme(i) => {
                    if let Some(source) = self.settings.theme_sources.get(i).cloned() {
                        self.preview_theme_import(&source.path, Some(&source));
                    }
                }
                _ => {}
            },
            MenuTarget::SkipOnSave => {
                if let MenuCommand::SkipOnSave(i) = command
                    && let Some(&language) = self.editor.languages().get(i)
                {
                    self.settings_toggle_skip(language.id);
                }
            }
            MenuTarget::NamedTheme(_) => {
                if let MenuCommand::NamedTheme(dark, i) = command
                    && i < self.appearance.themes.list(dark).len()
                {
                    self.set_named_theme(dark, i);
                }
            }
            MenuTarget::Locale => {
                if let MenuCommand::Locale(i) = command
                    && let Some((choice, _)) = self.locale_choices().into_iter().nth(i)
                {
                    self.set_locale_choice(choice);
                }
            }
            MenuTarget::BracketGuides(setting) => {
                if let MenuCommand::BracketGuides(target, i) = command
                    && target == setting
                    && let Some(&choice) = winc_config::BracketGuides::ALL.get(i)
                {
                    self.set_bracket_guides(setting, choice);
                }
            }
            MenuTarget::Whitespace => {
                if let MenuCommand::Whitespace(i) = command
                    && let Some(&choice) = winc_config::RenderWhitespace::ALL.get(i)
                {
                    self.set_render_whitespace(choice);
                }
            }
            MenuTarget::SearchStyle => {
                if let MenuCommand::SearchStyle(i) = command
                    && let Some(&choice) = winc_config::SearchStyle::ALL.get(i)
                {
                    self.config.find_in_files = Some(choice);
                    self.save_config();
                    self.request_redraw();
                }
            }
            MenuTarget::OpenFolderIn => {
                if let MenuCommand::OpenFolderIn(i) = command
                    && let Some(&choice) = winc_layout::OPEN_FOLDER_CHOICES.get(i)
                {
                    self.config.open_folder_in_new_window = choice;
                    self.save_config();
                    self.request_redraw();
                }
            }
            MenuTarget::DropFolder => {
                if let MenuCommand::DropFolder(i) = command
                    && let Some(&choice) = winc_config::FolderDrop::ALL.get(i)
                {
                    self.set_drop_folder(choice);
                }
            }
            MenuTarget::TreeSortOrder => {
                if let MenuCommand::TreeSortOrder(i) = command
                    && let Some(&choice) = winc_config::TreeSortOrder::ALL.get(i)
                {
                    self.set_tree_sort_order(choice);
                }
            }
            MenuTarget::AutoSave => {
                if let MenuCommand::AutoSave(i) = command
                    && let Some(&choice) = winc_config::AutoSave::ALL.get(i)
                {
                    self.set_auto_save(choice);
                }
            }
            MenuTarget::PathSeparator(setting) => {
                if let MenuCommand::PathSeparator(i) = command
                    && let Some(&choice) = winc_config::PathSeparator::ALL.get(i)
                {
                    if setting == Setting::CopyRelativePathSeparator {
                        self.config.copy_relative_path_separator = Some(choice);
                    } else {
                        self.config.copy_path_separator = Some(choice);
                    }
                    self.save_config();
                    self.request_redraw();
                }
            }
            MenuTarget::CursorStyle(setting) => {
                if let MenuCommand::CursorStyle(i) = command
                    && let Some(&choice) = winc_config::CursorStyle::ALL.get(i)
                {
                    if setting == Setting::TerminalCursorStyle {
                        self.config.terminal_cursor_style = Some(choice);
                    } else {
                        self.config.cursor_style = Some(choice);
                    }
                    self.save_config();
                    self.request_redraw();
                }
            }
            MenuTarget::SmoothCaret => {
                if let MenuCommand::SmoothCaret(i) = command
                    && let Some(&choice) = winc_config::SmoothCaret::ALL.get(i)
                {
                    self.set_smooth_caret(choice);
                }
            }
            MenuTarget::OpenWorktree => {
                if let MenuCommand::OpenWorktree(i) = command
                    && let Some(&choice) = winc_config::WorktreeOpen::ALL.get(i)
                {
                    self.set_open_worktree(choice);
                }
            }
            MenuTarget::LogPlacement => {
                if let MenuCommand::LogPlacement(i) = command
                    && let Some(&choice) = winc_config::LogPlacement::ALL.get(i)
                {
                    self.set_log_placement(choice);
                }
            }
            MenuTarget::StartupView => {
                if let MenuCommand::StartupView(i) = command
                    && let Some(&choice) = winc_config::StartupView::ALL.get(i)
                {
                    self.set_startup_view(choice);
                }
            }
            MenuTarget::PullMode => {
                if let MenuCommand::PullMode(i) = command
                    && let Some(&choice) = winc_config::PullMode::ALL.get(i)
                {
                    self.set_pull_mode(choice);
                }
            }
            MenuTarget::AiProtocol => {
                if let MenuCommand::AiProtocol(i) = command
                    && let Some(&choice) = winc_config::AiProtocol::ALL.get(i)
                {
                    self.set_ai_protocol(choice);
                }
            }
            MenuTarget::VimKey(c) => {
                if let MenuCommand::VimKeyOwner(vim) = command {
                    self.set_vim_key_owner(c, vim);
                }
            }
            MenuTarget::VimClipboard => {
                if let MenuCommand::VimClipboard(i) = command
                    && let Some(&choice) = winc_config::VimClipboard::ALL.get(i)
                {
                    self.set_vim_clipboard(choice);
                }
            }
            MenuTarget::Proxy => match command {
                MenuCommand::ProxyMode(ProxyMode::Custom) => {
                    self.settings_start_editing(Setting::Proxy);
                }
                // 默认的方式不写入配置。
                MenuCommand::ProxyMode(mode) => {
                    let system = (mode != ProxyMode::DEFAULT).then_some(mode == ProxyMode::System);
                    self.set_proxy(None, system);
                }
                _ => {}
            },
            MenuTarget::DefaultShell => match command {
                MenuCommand::DefaultShell(None) => self.set_terminal_shell(None),
                MenuCommand::DefaultShell(Some(i)) => {
                    if let Some(shell) = self.local_shells().into_iter().nth(i) {
                        self.set_terminal_shell(Some(shell.command));
                    }
                }
                MenuCommand::DefaultShellCustom => {
                    self.settings_start_editing(Setting::TerminalShell)
                }
                _ => {}
            },
            MenuTarget::HostShell => match command {
                MenuCommand::DefaultShell(None) => self.set_host_shell(None),
                MenuCommand::DefaultShell(Some(i)) => {
                    if let Some(shell) = self.host_shells().into_iter().nth(i) {
                        self.set_host_shell(Some(shell.command));
                    }
                }
                MenuCommand::DefaultShellCustom => self.settings_start_editing(Setting::HostShell),
                _ => {}
            },
            MenuTarget::DefaultLanguage => {
                let language = match command {
                    MenuCommand::UseLanguage(i) => self.editor.languages().get(i).copied(),
                    _ => None,
                };
                self.config.default_language = language.map(|language| language.id.to_owned());
                self.save_config();
                self.request_redraw();
            }
            MenuTarget::SplitPreviewPosition => {
                if let MenuCommand::SplitPreviewPosition(position) = command {
                    self.set_split_preview_position(position);
                }
            }
            MenuTarget::OutlinePosition => {
                if let MenuCommand::OutlinePosition(position) = command {
                    self.set_outline_position(position);
                }
            }
            MenuTarget::TextWidth => {
                if let MenuCommand::TextWidth(i) = command
                    && let Some(&width) = winc_config::TextWidth::ALL.get(i)
                {
                    self.set_text_width(width);
                }
            }
            MenuTarget::BackgroundFit => {
                if let MenuCommand::BackgroundFit(i) = command
                    && let Some(&fit) = winc_config::BackgroundFit::ALL.get(i)
                {
                    self.set_background_fit(fit);
                }
            }
            MenuTarget::BackgroundImage => match command {
                MenuCommand::BackgroundChoose => self.pick(Pick::BackgroundImage),
                MenuCommand::BackgroundNone => self.set_background_image(None),
                _ => {}
            },
            MenuTarget::CommitPrompt => match command {
                MenuCommand::CommitPromptEdit => self.edit_commit_prompt(),
                MenuCommand::CommitPromptReset => self.reset_commit_prompt(),
                _ => {}
            },
            MenuTarget::Zoom => {
                if let MenuCommand::Zoom(i) = command
                    && let Some(&zoom) = crate::app::settings::ZOOM_STEPS.get(i)
                {
                    self.set_zoom(zoom);
                }
            }
            MenuTarget::TerminalPosition => {
                if let MenuCommand::TerminalPosition(right) = command {
                    self.set_terminal_position(right);
                }
            }
            MenuTarget::TerminalTabPosition => {
                if let MenuCommand::TerminalTabPosition(right) = command {
                    self.set_terminal_tab_position(right);
                }
            }
            MenuTarget::RightClick => {
                if let MenuCommand::RightClick(i) = command
                    && let Some(&choice) = winc_config::TerminalRightClick::ALL.get(i)
                {
                    self.config.terminal_right_click = Some(choice);
                    self.save_config();
                    self.request_redraw();
                }
            }
            MenuTarget::TerminalTheme => {
                if let MenuCommand::TerminalTheme(i) = command
                    && let Some(&choice) = winc_config::ThemeChoice::ALL.get(i)
                {
                    self.config.terminal_theme = Some(choice);
                    self.terminal_theme_changed();
                    self.save_config();
                    self.request_redraw();
                }
            }
            MenuTarget::FileOutline => {
                if let MenuCommand::OutlineItem(i) = command {
                    self.jump_to_outline(i);
                }
            }
            MenuTarget::OptionAsMeta => {
                if let MenuCommand::OptionAsMeta(i) = command
                    && let Some(&choice) = winc_config::OptionAsMeta::ALL.get(i)
                {
                    self.set_option_as_meta(choice);
                }
            }
            MenuTarget::Font(setting) => match command {
                MenuCommand::FontDefault => self.settings_choose_font(setting, None),
                MenuCommand::Font(i) => {
                    if let Some(family) = cpui_render::installed_fonts().get(i) {
                        self.settings_choose_primary_font(setting, &family.name);
                    }
                }
                MenuCommand::FallbackFont(i) => {
                    if let Some(family) = cpui_render::installed_fonts().get(i) {
                        self.settings_toggle_fallback_font(setting, &family.name);
                    }
                }
                _ => {}
            },
            MenuTarget::Tool(task, id) => {
                self.settings_choose_tool(tool_setting(task, id), command)
            }
            MenuTarget::LspServer(id, slot) => self.settings_choose_lsp(id, slot, command),
            MenuTarget::Keymap => match command {
                MenuCommand::KeymapPreset(preset) => self.set_keymap_preset(preset),
                MenuCommand::ImportKeymap(i) => self.import_keymap(i),
                MenuCommand::ImportKeymapFile => self.pick(Pick::ImportKeymapFile),
                MenuCommand::ResetAllShortcuts => self.reset_all_shortcuts(),
                _ => {}
            },
            MenuTarget::ThemeFile(dark, index) => match command {
                MenuCommand::EditTheme => self.edit_theme(dark, index),
                MenuCommand::DeleteTheme => self.ask_delete_theme(dark, index),
                MenuCommand::Reveal => {
                    if let Some(path) = self.theme_file(dark, index) {
                        self.reveal_in_file_manager(&path);
                    }
                }
                _ => {}
            },
            MenuTarget::Shortcut(row) => match command {
                MenuCommand::ShortcutChange => self.start_key_edit(row, false),
                MenuCommand::ShortcutAdd => self.start_key_edit(row, true),
                MenuCommand::ShortcutRemove => self.remove_shortcuts(row),
                MenuCommand::ShortcutReset => self.reset_shortcuts(row),
                _ => {}
            },
            MenuTarget::CodeLanguage(at) => match command {
                MenuCommand::UseLanguage(i) => {
                    if let Some(&language) = winc_syntax::languages().get(i)
                        && self.set_code_language(at, Some(language.id))
                    {
                        self.update_state(move |state| state.remember_language(language.id));
                    }
                }
                MenuCommand::UsePlainText => {
                    self.set_code_language(at, None);
                }
                _ => {}
            },
            MenuTarget::Indent(id)
            | MenuTarget::LineEnding(id)
            | MenuTarget::Encoding(id)
            | MenuTarget::ReadOnly(id)
            | MenuTarget::Language(id) => self.run_status_command(command, id),
            MenuTarget::BranchOps(_) => {
                if let MenuCommand::GitBranch(op, i) = command
                    && let Some(branch) = menu.branches.get(i).cloned()
                {
                    self.run_branch_op(op, branch);
                }
            }
            MenuTarget::TagOps(_) => {
                if let MenuCommand::PickerTag(op, i) = command
                    && let Some(name) = menu.tags.get(i).cloned()
                {
                    self.run_picker_tag_named(op, name);
                }
            }
            MenuTarget::Location(path, worktree) => match command {
                MenuCommand::LocationThisWindow => {
                    self.close_picker();
                    self.switch_folder(&path);
                }
                MenuCommand::LocationNewWindow => self.open_in_new_window(&path),
                MenuCommand::LocationReveal => self.reveal_in_file_manager(&path),
                MenuCommand::LocationPrune => {
                    self.close_picker();
                    self.prune_worktrees();
                }
                MenuCommand::LocationForget => self.remove_repository(&path),
                MenuCommand::LocationMerge => {
                    let tree = worktree.and_then(|i| self.git.worktrees.get(i));
                    if let Some(name) = tree.and_then(|w| w.branch()).map(str::to_owned) {
                        self.close_picker();
                        self.git_merge_branch(name);
                    }
                }
                MenuCommand::LocationRemove => {
                    if let Some(i) = worktree {
                        self.remove_worktree(i);
                    }
                }
                _ => {}
            },
            MenuTarget::CommitMore => self.run_commit_more_command(command),
            // 按弹出菜单时记下的那份储藏找：菜单开着的时候储藏的编号可能已经变了。
            MenuTarget::StashRow(_) | MenuTarget::StashList => {
                if command == MenuCommand::GitDropAllStashes {
                    self.confirm_drop_all_stashes();
                } else if let MenuCommand::GitStashOp(op, i) = command
                    && let Some(stash) = menu.stashes.get(i).cloned()
                {
                    self.run_stash_op(op, stash);
                }
            }
            MenuTarget::CommitButton => self.run_commit_button_command(command),
            MenuTarget::LastCommit => self.run_last_commit_command(command),
            MenuTarget::TabList => {
                if let MenuCommand::ShowTab(i) = command {
                    self.activate_tab(i);
                }
            }
            MenuTarget::TableSheets => {
                if let MenuCommand::ShowTableSheet(i) = command {
                    self.select_table_sheet(i);
                }
            }
            MenuTarget::Lsp(id) => {
                self.run_lsp_command(command, id);
            }
            MenuTarget::LspActions => {
                if let MenuCommand::LspApplyAction(index) = command {
                    self.accept_lsp_action(index);
                }
            }
            MenuTarget::LspProblems => {
                if let MenuCommand::LspProblem(i) = command {
                    self.show_lsp_problem(i);
                }
            }
            MenuTarget::LatexProblems => match command {
                MenuCommand::LatexProblem(i) => self.show_latex_problem(i),
                MenuCommand::LatexRunRc => self.ask_skipped_latex_rc(),
                _ => {}
            },
            MenuTarget::InstallPlugin
            | MenuTarget::PluginCategory
            | MenuTarget::Plugin(_)
            | MenuTarget::CommunityPlugin(_)
            | MenuTarget::PluginChoice(_)
            | MenuTarget::PluginInputChoice(_) => self.run_plugin_target(menu.target, command),
            MenuTarget::DebugConfigs => match command {
                MenuCommand::DebugSelect(i) => self.select_debug_entry(i),
                MenuCommand::RunEdit => {
                    if let Some(folder) = self.debug_config_folder() {
                        self.edit_run_configs_in(folder);
                    }
                }
                _ => {}
            },
            MenuTarget::DebugVariable(value) => {
                if matches!(command, MenuCommand::Copy) {
                    self.set_clipboard(value, false);
                }
            }
            MenuTarget::RunConfigs => match command {
                MenuCommand::RunSelect(i) => self.select_run_config(i),
                MenuCommand::RunEdit => self.edit_run_configs(),
                MenuCommand::RunRescan => self.reload_run_configs(),
                _ => {}
            },
            MenuTarget::RunMore => match command {
                MenuCommand::RunRerun => self.run_current_config(),
                MenuCommand::RunStop => self.stop_current_config(),
                MenuCommand::RunClearAll => self.close_all_run_sessions(),
                MenuCommand::RunCloseSession => {
                    let active = self.terminal.active;
                    if self
                        .terminal
                        .tabs
                        .get(active)
                        .is_some_and(|tab| tab.run.is_some())
                    {
                        self.close_terminal_tab_shown(active);
                    }
                }
                _ => {}
            },
            MenuTarget::MavenTools => match command {
                MenuCommand::MavenMaximize | MenuCommand::MavenRestore => {
                    self.toggle_maven_maximized();
                }
                MenuCommand::MavenClose => self.close_maven_panel(),
                _ => {}
            },
            MenuTarget::SearchHistory(global) => match command {
                MenuCommand::PickSearchHistory(i) => self.pick_search_history(global, i),
                MenuCommand::ClearSearchHistory => self.clear_search_history(),
                _ => {}
            },
            MenuTarget::NewTabContext => match command {
                MenuCommand::NewUntitled => self.new_file(),
                MenuCommand::OpenFile => self.choose_remote_or_pick(crate::app::Pick::Open),
                MenuCommand::OpenFolder => self.choose_folder_to_open(),
                MenuCommand::NewEditorTerminal => self.new_editor_terminal(None),
                MenuCommand::OpenRecentFile(i) => {
                    if let Some(path) = self.state.recent_files.get(i).cloned() {
                        self.open_path(&path);
                    }
                }
                _ => {}
            },
            MenuTarget::NewTab => match command {
                MenuCommand::NewUntitled => self.new_file(),
                MenuCommand::NewEditorTerminal => self.new_editor_terminal(None),
                MenuCommand::NewEditorTerminalShell(i) => {
                    let shell = self.terminal_shell_list().into_iter().nth(i);
                    if let Some(shell) = shell {
                        self.new_editor_terminal(Some(shell.command));
                    }
                }
                _ => {}
            },
            MenuTarget::TerminalShells => match command {
                MenuCommand::NewTerminalShell(i) => self.new_terminal_with_shell(i),
                MenuCommand::NewSshTerminal => self.open_terminal_host_picker(),
                _ => {}
            },
            MenuTarget::TerminalMore(dock, shown_aux) => match command {
                MenuCommand::NewTerminalShell(i) => self.new_terminal_with_shell(i),
                MenuCommand::NewSshTerminal => self.open_terminal_host_picker(),
                MenuCommand::TerminalPosition(right) => self.set_terminal_position(right),
                MenuCommand::TerminalTabPosition(right) => self.set_terminal_tab_position(right),
                MenuCommand::MoveAuxTabs(right) => {
                    if let Some(tab) = shown_aux {
                        self.move_aux_tab(tab, right);
                    }
                }
                MenuCommand::MoveOutline(position) => self.set_outline_position(position),
                MenuCommand::SplitTerminal(axis) => self.split_terminal(axis),
                MenuCommand::TerminalMaximize => self.toggle_terminal_maximized_dock(dock),
                MenuCommand::MoveTerminalToDock(_) => self.move_terminal_to_other_dock(),
                MenuCommand::MoveTerminalToEditor => self.move_terminal_to_editor(),
                MenuCommand::RenameTerminal => self.open_terminal_rename(self.terminal.active),
                MenuCommand::TerminalClear => self.clear_terminal(),
                MenuCommand::TerminalFind => self.open_terminal_find(),
                _ => {}
            },
            MenuTarget::TerminalPicker => {
                if let MenuCommand::PickTerminal(index, pane) = command {
                    if self.aux_tab_group(self.terminal.group_at) {
                        self.hide_aux_tab(self.terminal.group_dock(self.terminal.group_at));
                    }
                    match pane {
                        Some(at) => self.select_terminal_pane(index, at),
                        None => {
                            self.activate_terminal_tab(index);
                            self.set_focus(Focus::Terminal);
                        }
                    }
                }
            }
            MenuTarget::TreeTools => match command {
                MenuCommand::ToggleOpenEditors => self.toggle_open_editors_visible(),
                MenuCommand::ToggleOutlineSection => {
                    self.settings_toggle(winc_layout::Setting::Outline);
                }
                _ => {
                    if let Some(tool) = tree_tool_of(command) {
                        self.run_tree_tool(tool);
                    }
                }
            },
            // 目录菜单的文件直接打开（`PopupRow::Entry`），片段与插件按钮菜单的命令在开头处理。
            MenuTarget::Folder | MenuTarget::Snippet(_) | MenuTarget::PluginOverflow => {}
        }

        self.request_redraw();
    }

    /// 返回文件树的菜单中代表整个仓库的目标：`path` 是仓库根目录的行时是它；`None`（空白处，
    /// 代表打开的目录）时是打开的目录所在的仓库。
    pub(super) fn tree_repository(&self, path: Option<&Path>) -> Option<PathBuf> {
        let target = path.or_else(|| self.editor.root())?;
        self.repo_of(target).map(|(root, _)| root)
    }

    /// 执行文件树菜单中的命令 `command`；`path` 为右键点中的项，`None` 表示根目录。
    pub(in crate::app) fn run_tree_command(&mut self, command: MenuCommand, path: Option<PathBuf>) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        let target = path.clone().unwrap_or_else(|| root.clone());

        // 选中了多项时（菜单只有这几项）作用于选中的各项。
        if path.is_some()
            && self
                .editor
                .workspace
                .as_ref()
                .is_some_and(|w| w.multi_selected())
        {
            let selection = self.editor.workspace.as_ref().map(|w| w.selection());
            let selection = selection.unwrap_or_default();
            match command {
                MenuCommand::OpenFiles => self.open_tree_selection(),
                MenuCommand::CompareFiles => {
                    if let [left, right] = &self.tree_selected_files()[..] {
                        self.compare_files(left, right);
                    }
                }
                MenuCommand::Cut => self.cut_entries(&self.tree_targets()),
                MenuCommand::Copy => {
                    self.copy_entries(&self.tree_targets());
                }
                MenuCommand::Delete => self.ask_delete_all(self.tree_targets(), false),
                MenuCommand::Download => self.pick(Pick::Download(self.tree_targets())),
                MenuCommand::CopyPath => self.copy_paths(&selection, false),
                MenuCommand::CopyRelativePath => self.copy_paths(&selection, true),
                MenuCommand::CopyFileName => self.copy_file_names(&selection),
                MenuCommand::CopyAsPrompt => self.copy_as_prompt(selection),
                _ => {}
            }
            return;
        }

        match command {
            MenuCommand::GitFetch
            | MenuCommand::GitPull
            | MenuCommand::GitPullRebase
            | MenuCommand::GitPullMerge
            | MenuCommand::GitPush => {
                if let Some(root) = self.tree_repository(path.as_deref()) {
                    self.run_repo_sync_command(root, command);
                }
            }
            MenuCommand::GitAction(Action::GitShowLog) => {
                if let Some(root) = self.tree_repository(path.as_deref()) {
                    self.git_show_log_for(root);
                }
            }
            MenuCommand::FileHistory => {
                if let Some(path) = &path {
                    self.git_file_history(path);
                }
            }
            MenuCommand::GitIgnore(file, kind) => self.git_ignore(&target, file, kind),
            MenuCommand::CompareWithPrevious => {
                if let Some(path) = path {
                    self.git_compare_with_previous(path);
                }
            }
            MenuCommand::CompareWithBranch => {
                // 文件比较单个文件；目录和空白处比较所属整个仓库。
                let is_file = path.as_deref().is_some_and(|p| {
                    (self.editor.workspace.as_ref())
                        .and_then(|ws| ws.row_of(p).map(|i| ws.rows()[i].kind))
                        == Some(EntryKind::File)
                });
                let compare_target = if is_file {
                    path
                } else {
                    self.tree_repository(path.as_deref()).or(path)
                };
                if let Some(path) = compare_target {
                    self.open_compare_branch_picker(path);
                }
            }
            MenuCommand::CommitCheck(on) => self.stage_paths(&[target], on),
            MenuCommand::GitAddFile => self.stage_paths(&[target], true),
            MenuCommand::GitCommitFile => self.commit_file(&target),
            MenuCommand::GitRollbackFile => self.confirm_commit_rollback(vec![target]),
            MenuCommand::NewFile | MenuCommand::NewFolder => {
                // 右键时已选中了那一行（空白处则取消选中），新建的位置由选中的行决定。
                self.start_new_entry(command == MenuCommand::NewFolder);
            }
            MenuCommand::TreeFilter => self.open_tree_filter(),
            MenuCommand::TreeSortOrder(i) => {
                if let Some(&choice) = winc_config::TreeSortOrder::ALL.get(i) {
                    self.set_tree_sort_order(choice);
                }
            }
            MenuCommand::AddFolder => self.ask_add_folder(),
            MenuCommand::RemoveFolder => self.remove_folder(&target),
            MenuCommand::OpenWithDefaultApp => self.open_with_default_app(&target),
            MenuCommand::Reveal => self.reveal_in_file_manager(&target),
            MenuCommand::OpenInNewWindow => {
                if let Some(path) = path {
                    self.open_tree_entry_in_new_window(&path);
                }
            }
            MenuCommand::OpenInTerminal => self.open_in_terminal(Some(&target)),
            MenuCommand::RunScript => self.run_script(&target),
            MenuCommand::FindInFolder => self.find_in_folder(&target),
            MenuCommand::CopyPath => self.copy_path(&target, false),
            MenuCommand::CopyRelativePath => self.copy_path(&target, true),
            MenuCommand::CopyFileName => self.copy_file_names(&[target]),
            MenuCommand::CopyAsPrompt if path.is_some() => self.copy_as_prompt(vec![target]),
            MenuCommand::Rename => self.start_rename(&target),
            MenuCommand::Delete => self.ask_delete(&target),
            MenuCommand::Cut => self.cut_entries(std::slice::from_ref(&target)),
            MenuCommand::Copy => self.copy_entry(&target),
            MenuCommand::CopyImage => self.copy_image_file(target),
            // 右键时已选中了那一行（空白处则取消选中），粘贴到的目录由选中的行决定。
            MenuCommand::Paste => self.paste_into_tree(),
            MenuCommand::Download => self.pick(Pick::Download(vec![target])),
            _ => {}
        }
    }

    /// 菜单目标编号优先于当前焦点，包括其他栏和拆分出的终端。
    pub(super) fn activate_terminal_menu_target(&mut self, id: u16) -> Option<usize> {
        let group = self.terminal.group_of(id)?;
        self.focus_terminal_group(group);
        self.select_terminal_id(id)
    }

    fn run_terminal_command(&mut self, command: MenuCommand, block: Option<u32>) {
        match (command, block) {
            (MenuCommand::CopyCommand, Some(id)) => return self.copy_terminal_command(id),
            (MenuCommand::CopyOutput, Some(id)) => return self.copy_terminal_output(id),
            (MenuCommand::Rerun, Some(id)) => return self.rerun_terminal_command(id),
            _ => {}
        }
        match command {
            MenuCommand::Copy => self.terminal_copy(false),
            MenuCommand::Paste => self.terminal_paste(),
            MenuCommand::SelectAll => self.terminal_select_all(),
            MenuCommand::TerminalFind => self.open_terminal_find(),
            MenuCommand::TerminalClear => self.clear_terminal(),
            MenuCommand::TerminalMaximize => self.toggle_terminal_maximized(),
            MenuCommand::TerminalDock => self.toggle_terminal_position(),
            MenuCommand::NewTerminal => self.new_terminal_tab(),
            MenuCommand::SplitTerminal(axis) => self.split_terminal(axis),
            MenuCommand::MoveTerminalRight | MenuCommand::MoveTerminalDown => {
                self.move_terminal_to_new_group();
            }
            MenuCommand::MoveTerminalToDock(_) => self.move_terminal_to_other_dock(),
            MenuCommand::MoveTerminalToEditor => self.move_terminal_to_editor(),
            MenuCommand::MoveTerminalToPanel => self.move_terminal_to_panel(),
            MenuCommand::CloseTerminal => self.close_terminal_pane(),
            _ => {}
        }
    }

    fn run_editor_command(&mut self, command: MenuCommand, id: DocumentId) {
        if self.run_lsp_command(command, id) {
            return;
        }
        if self.editor.active().map(|d| d.id) != Some(id) {
            return;
        }
        match command {
            MenuCommand::ToggleBlame => self.toggle_blame(),
            MenuCommand::MergeBlame(part) => self.toggle_merge_blame(part),
            MenuCommand::GitAction(action) => {
                self.run_action(action);
            }
            MenuCommand::Cut => self.copy(true),
            MenuCommand::Copy => self.copy(false),
            MenuCommand::HexCopyText => self.copy_hex(true),
            MenuCommand::SelectAll if self.hex_active() => self.select_all_hex(),
            MenuCommand::HexGoTo => self.open_goto(),
            MenuCommand::Paste => self.paste(),
            MenuCommand::PastePlain => self.paste_plain(),
            MenuCommand::Format => self.format_active(),
            MenuCommand::FormatSelection => self.format_selection(),
            MenuCommand::Fix => self.fix_active(),
            MenuCommand::CompareWithClipboard | MenuCommand::CompareSelectionWithClipboard => {
                self.compare_with_clipboard()
            }
            MenuCommand::CompareWithSaved => self.compare_with_saved(),
            MenuCommand::CompareWithBranch => self.git_compare_active_with_branch(),
            MenuCommand::CompareWithPrevious => self.git_compare_active_with_previous(),
            MenuCommand::GoToDefinition => self.go_to_definition(),
            MenuCommand::GoToDefinitionBeside => self.go_to_definition_beside(),
            MenuCommand::LspNavigate(kind) => self.go_to_lsp_symbol(kind),
            MenuCommand::OpenLink => self.open_caret_link(),
            MenuCommand::CopyPath
            | MenuCommand::CopyRelativePath
            | MenuCommand::OpenWithDefaultApp
            | MenuCommand::Reveal
            | MenuCommand::RevealInTree => {
                if let Some(path) = self
                    .link_at_caret()
                    .and_then(|link| link.url)
                    .and_then(|url| self.resolve_link_path(&url))
                {
                    self.run_link_file_command(command, &path);
                }
            }
            MenuCommand::FindReferences => self.find_references(),
            MenuCommand::FindInFiles => {
                self.run_action(Action::FindInFiles);
            }
            MenuCommand::LspCodeActions => self.show_lsp_actions(),
            MenuCommand::LspRename => self.show_lsp_rename(),
            MenuCommand::AddBookmark => self.set_bookmark(true),
            MenuCommand::RemoveBookmark => self.set_bookmark(false),
            MenuCommand::ListBookmarks => self.list_bookmarks(),
            MenuCommand::ToggleBreakpoint => self.toggle_breakpoint(None),
            MenuCommand::CopyReference => self.copy_reference(false),
            _ => {}
        }
    }

    /// 执行提交视图中仓库标题行的菜单命令，都作用于该仓库的根目录 `root`。
    fn run_repository_command(&mut self, command: MenuCommand, root: &Path) {
        match command {
            MenuCommand::GitFetch
            | MenuCommand::GitPull
            | MenuCommand::GitPullRebase
            | MenuCommand::GitPullMerge
            | MenuCommand::GitPush => self.run_repo_sync_command(root.to_path_buf(), command),
            MenuCommand::GitAction(Action::GitShowLog) => self.git_show_log_for(root.to_path_buf()),
            MenuCommand::CompareWithBranch => {
                self.open_compare_branch_picker(root.to_path_buf());
            }
            MenuCommand::OpenInNewWindow => self.new_window(Some(root.to_path_buf())),
            MenuCommand::Reveal => self.reveal_in_file_manager(root),
            MenuCommand::OpenInTerminal => self.open_in_terminal(Some(root)),
            MenuCommand::CopyPath => self.copy_path(root, false),
            MenuCommand::CopyRelativePath => self.copy_path(root, true),
            _ => {}
        }
    }

    fn run_tab_command(&mut self, command: MenuCommand, id: DocumentId) {
        if self.editor.document(id).is_some_and(|doc| doc.terminal) {
            match command {
                MenuCommand::MoveTerminalToPanel => {
                    self.move_editor_terminal_to_panel(id);
                    return;
                }
                MenuCommand::RenameTerminal => {
                    self.open_editor_terminal_rename(id);
                    return;
                }
                _ => {}
            }
        }
        let Some(index) = self.tab_index(id) else {
            return;
        };
        let docs = self.editor.tabs();
        let path = docs[index].path.clone();
        let targets: Vec<_> = self.tab_targets(index).collect();
        let selection = || targets.iter().map(|&i| docs[i].id).collect::<Vec<_>>();

        match command {
            MenuCommand::Save if targets.len() > 1 => self.save_documents(&selection()),
            MenuCommand::Save => self.save_tab(id, false),
            MenuCommand::SaveAs => self.pick(Pick::SaveAs(id)),
            MenuCommand::Rename => self.open_tab_rename(id),
            MenuCommand::CompareFiles => {
                if let [left, right] = targets.as_slice() {
                    self.compare_with_tab(*left, docs[*right].id);
                }
            }
            MenuCommand::CompareWithActive => self.compare_with_active(id),
            MenuCommand::CompareWithTab(i) => self.compare_with_tab(i, id),
            MenuCommand::FileHistory => {
                if let Some(path) = path {
                    self.git_file_history(&path);
                }
            }
            MenuCommand::CompareWithPrevious => {
                if let Some(path) = path {
                    self.git_compare_with_previous(path);
                }
            }
            MenuCommand::CompareWithBranch => {
                if let Some(path) = path {
                    self.open_compare_branch_picker(path);
                }
            }
            MenuCommand::CommitCheck(on) => {
                if let Some(path) = path {
                    self.stage_paths(&[path], on);
                }
            }
            MenuCommand::GitAddFile => {
                if let Some(path) = path {
                    self.stage_paths(&[path], true);
                }
            }
            MenuCommand::GitCommitFile => {
                if let Some(path) = path {
                    self.commit_file(&path);
                }
            }
            MenuCommand::GitRollbackFile => {
                if let Some(path) = path {
                    self.confirm_commit_rollback(vec![path]);
                }
            }
            MenuCommand::GitIgnore(file, kind) => {
                if let Some(path) = path {
                    self.git_ignore(&path, file, kind);
                }
            }
            MenuCommand::Close => self.close_tabs(selection()),
            MenuCommand::MoveToNewWindow => self.move_tabs_to_new_window(&selection()),
            MenuCommand::CopyToNewWindow => self.copy_tabs_to_new_window(&selection()),
            MenuCommand::MoveToOtherWindow => self.move_tabs_to_other_window(&selection()),
            MenuCommand::SplitRight | MenuCommand::SplitDown => {
                self.activate_tab(index);
                let down = command == MenuCommand::SplitDown;
                self.split_editor(if down { Axis::Column } else { Axis::Row });
            }
            MenuCommand::MoveToSplitRight | MenuCommand::MoveToSplitDown => {
                self.activate_tab(index);
                let down = command == MenuCommand::MoveToSplitDown;
                self.move_to_split(if down { Axis::Column } else { Axis::Row });
            }
            MenuCommand::ReadOnly(on) => self.set_read_only(id, on),
            MenuCommand::RunScript => {
                if let Some(path) = path {
                    self.run_script(&path);
                }
            }
            MenuCommand::PinTab(pinned) => self.pin_tabs(&targets, pinned),
            MenuCommand::CloseOthers
            | MenuCommand::CloseRight
            | MenuCommand::CloseLeft
            | MenuCommand::CloseSaved
            | MenuCommand::CloseAll => {
                self.close_tabs(tabs_to_close(docs, &targets, command).collect());
            }
            MenuCommand::CopyPath | MenuCommand::CopyRelativePath => {
                if let Some(path) = self.document_file_target(id).map(Path::to_owned) {
                    self.copy_path(&path, command == MenuCommand::CopyRelativePath);
                }
            }
            MenuCommand::CopyFileName => {
                if let Some(path) = self.document_file_target(id).map(Path::to_owned) {
                    self.copy_file_names(&[path]);
                }
            }
            MenuCommand::OpenWithDefaultApp => {
                if let Some(path) = path {
                    self.open_with_default_app(&path);
                }
            }
            MenuCommand::Reveal => {
                if let Some(path) = self.document_reveal_path(id).map(Path::to_owned) {
                    self.reveal_in_file_manager(&path);
                }
            }
            MenuCommand::RevealInTree => {
                if let Some(path) = path {
                    self.show_files();
                    self.reveal_path(&path);
                }
            }
            _ => {}
        }
    }

    /// 固定预览标签时使其成为普通标签。
    pub(in crate::app) fn pin_tabs(&mut self, indices: &[usize], pinned: bool) {
        if pinned {
            for &index in indices {
                self.keep_tab(index);
            }
        }
        self.editor.pin_tabs(indices, pinned);
        self.remember_session();
        self.relayout();
        self.request_redraw();
    }

    /// 文件树里选中的文件（不含目录），按显示顺序。
    pub(in crate::app) fn tree_selected_files(&self) -> Vec<PathBuf> {
        let Some(ws) = self.editor.workspace.as_ref() else {
            return Vec::new();
        };
        ws.rows()
            .iter()
            .enumerate()
            .filter(|&(i, e)| e.kind == EntryKind::File && ws.is_selected(i))
            .map(|(_, e)| e.path.clone())
            .collect()
    }

    /// 在编辑区打开文件树里选中的各个文件（目录跳过），最后一个成为当前标签；焦点留在文件树。
    pub(in crate::app) fn open_tree_selection(&mut self) {
        let selection = self.editor.workspace.as_ref().map(|w| w.selection());
        let files = self.tree_selected_files();
        for path in &files {
            self.editor.choose_spelling(path);
            self.open_path(path);
        }
        if files.is_empty() {
            return;
        }
        // 打开时文件树会跟着定位到当前文件，选区随之收成一行；打开完再选回去。
        if let (Some(ws), Some(selection)) = (&mut self.editor.workspace, selection) {
            ws.select_paths(&selection);
        }
        self.set_focus(Focus::Tree);
    }

    /// 执行指向本地/工作区文件的链接右键菜单命令。
    fn run_link_file_command(&mut self, command: MenuCommand, path: &Path) {
        match command {
            MenuCommand::CopyPath => self.copy_path(path, false),
            MenuCommand::CopyRelativePath => self.copy_path(path, true),
            MenuCommand::OpenWithDefaultApp => self.open_with_default_app(path),
            MenuCommand::Reveal => self.reveal_in_file_manager(path),
            MenuCommand::RevealInTree => {
                self.show_files();
                self.reveal_path(path);
            }
            _ => {}
        }
    }
}
