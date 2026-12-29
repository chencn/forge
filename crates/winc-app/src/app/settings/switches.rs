//! 设置中的开关：读出当前的状态，切换并让改动生效。

use super::*;

impl App {
    /// 开关 `setting` 当前是否开启。
    pub(crate) fn switch_on(&self, setting: Setting) -> bool {
        match setting {
            Setting::TrimTrailingWhitespace => {
                self.config.files_trim_trailing_whitespace == Some(true)
            }
            Setting::InsertFinalNewline => self.config.files_insert_final_newline == Some(true),
            Setting::FormatOnSave => (self.config.format_on_save)
                .unwrap_or_else(|| !self.plugin_format_on_save_languages().is_empty()),
            Setting::FixOnSave => self.config.fix_on_save == Some(true),
            Setting::OrganizeImportsOnSave => self.config.organize_imports_on_save == Some(true),
            Setting::LspAutoStart => self.config.lsp_auto_start == Some(true),
            Setting::LspInlayHints => self.lsp_inlays_enabled(),
            Setting::LspProblems => self.config.lsp_problems == Some(true),
            Setting::HotExit => self.config.hot_exit != Some(false),
            Setting::CloseWithoutSaving => self.config.close_without_saving == Some(true),
            Setting::ConfirmClose => self.config.confirm_close == Some(true),
            Setting::QuitOnLastWindowClose => self.config.quit_on_last_window_close == Some(true),
            Setting::CloseWhenEmpty => self.config.close_when_empty == Some(true),
            Setting::RestoreFolder => self.config.restore_folder != Some(false),
            Setting::RecordRecentFolders => self.config.record_recent_folders != Some(false),
            Setting::RecordRecentFiles => self.records_recent_files(),
            Setting::DetectLanguageOnPaste => self.config.detect_language_on_paste != Some(false),
            Setting::DragAndDrop => self.config.drag_and_drop != Some(false),
            Setting::AutoPair(pair) => self.config.auto_pairs.enabled(pair),
            Setting::StickyScroll => self.config.sticky_scroll != Some(false),
            Setting::VimMode => self.config.vim_enabled == Some(true),
            Setting::VimFindBar => self.config.vim_find_bar == Some(true),
            Setting::VimRelativeNumber => self.config.vim_relative_number == Some(true),
            Setting::VimYankHighlight => self.config.vim_yank_highlight != Some(0),
            Setting::InsertSpaces => self.config.insert_spaces != Some(false),
            Setting::WordWrap => self.config.word_wrap == Some(true),
            Setting::AlignColumns => self.config.align_columns != Some(false),
            Setting::WholeLines => self.config.whole_lines == Some(true),
            Setting::Minimap => self.config.minimap == Some(true),
            Setting::UnsavedChanges => self.marks_unsaved_changes(),
            Setting::RenderLineEndings => self.config.render_line_endings == Some(true),
            Setting::RenderControlCharacters => self.render_control_characters(),
            Setting::ColorDecorators => self.config.color_decorators != Some(false),
            Setting::InlineDiagnostics => self.config.inline_diagnostics == Some(true),
            Setting::HoverAbove => self.config.hover_above == Some(true),
            Setting::PreviewImagesOnHover => self.config.preview_images_on_hover == Some(true),
            Setting::BracketColorization => self.bracket_pair_colorization(),
            Setting::HighlightActiveBracketPair => self.highlight_active_bracket_pair(),
            Setting::CursorBlinking => self.config.cursor_blinking != Some(false),
            Setting::EditorLigatures => self.config.editor_font_ligatures == Some(true),
            Setting::ItalicComments => self.italic_comments(),
            Setting::WheelZoom => self.config.wheel_zoom != Some(false),
            Setting::HttpResponseBeside => self.config.http_split_response == Some(true),
            Setting::OpenPlacesBeside => self.config.open_places_beside != Some(false),
            Setting::Outline => self.config.outline != Some(false),
            Setting::LineNumbers => self.line_numbers_shown(),
            Setting::DiffInline => self.config.diff_inline == Some(true),
            Setting::DiffAlign => self.config.diff_align_unchanged == Some(true),
            Setting::DiffCollapse => self.config.diff_collapse_unchanged != Some(false),
            Setting::DiffIndentHeuristic => self.config.diff_indent_heuristic != Some(false),
            Setting::StatusBar => self.config.status_bar != Some(false),
            Setting::FullTabNames => self.config.full_tab_names != Some(false),
            Setting::TabBarNavigation => self.config.tab_bar_navigation != Some(false),
            Setting::TabActionCloseVisibility => self.tab_close_button_visible(),
            Setting::CloseTabOnDoubleClick => self.close_tab_on_double_click(),
            Setting::RenameOnTabClick => self.config.rename_on_tab_click != Some(false),
            Setting::NewFileOnDoubleClick => self.config.new_file_on_double_click == Some(true),
            Setting::RestoreWindow => self.config.restore_window != Some(false),
            Setting::OpenFilesInNewWindow => self.config.open_files_in_new_window == Some(true),
            Setting::Animations => self.animations_on(),
            Setting::SmoothScrolling => self.smooth_scrolling(),
            Setting::CompactFolders => self.config.compact_folders != Some(false),
            Setting::TreeDetails => self.tree_details(),
            Setting::TreeStickyScroll => self.config.tree_sticky_scroll != Some(false),
            Setting::TreeIndentGuides => self.config.tree_show_indent_guides != Some(false),
            Setting::ExpandLongNames => !self.long_names_in_tooltip(),
            Setting::AutoReveal => self.auto_reveal(),
            Setting::ConfirmDragAndDrop => self.config.confirm_drag_and_drop != Some(false),
            Setting::PreviewOnClick => self.config.preview_on_click == Some(true),
            Setting::RemoteImages => self.config.markdown_remote_images != Some(false),
            Setting::MarkdownFitTables => self.config.markdown_fit_tables == Some(true),
            Setting::MarkdownLineNumbers => self.config.markdown_line_numbers != Some(false),
            Setting::MarkdownStrictBreaks => self.config.markdown_strict_breaks == Some(true),
            Setting::MarkdownFrontVertical => self.config.markdown_front_vertical == Some(true),
            Setting::MarkdownOutline => self.config.markdown_outline != Some(false),
            Setting::MarkdownNumberHeadings => self.config.markdown_number_headings == Some(true),
            Setting::MarkdownDrag => self.config.markdown_drag == Some(true),
            Setting::MarkdownShortcuts => self.config.markdown_shortcuts != Some(false),
            Setting::MarkdownFocus => self.config.markdown_focus == Some(true),
            Setting::LatexFocus => self.config.latex_focus == Some(true),
            Setting::MarkdownTypewriter => self.config.markdown_typewriter == Some(true),
            Setting::MarkdownSelectionToolbar => {
                self.config.markdown_selection_toolbar != Some(false)
            }
            Setting::CheckUpdates => self.config.update_auto_check != Some(false),
            Setting::AiVerifyCertificate => self.config.ai_verify_certificate != Some(false),
            Setting::SystemTitleBar => self.config.ui_native_title_bar == Some(true),
            Setting::GitModule => self.git_enabled(),
            Setting::ProxyGit => self.config.network_proxy_git != Some(false),
            Setting::ProxyAi => self.config.network_proxy_ai != Some(false),
            Setting::GitConfirmPush => self.config.git_confirm_push != Some(false),
            Setting::GitRememberCredentials => self.config.git_remember_credentials != Some(false),
            Setting::GitTrustAllRepositories => {
                self.config.git_trust_all_repositories == Some(true)
            }
            Setting::GitInlineBlame => self.config.git_inline_blame != Some(false),
            Setting::GitCommitHistory => self.config.git_commit_history == Some(true),
            Setting::GitLineCounts => self.config.git_line_counts != Some(false),
            Setting::GitAutoFetch => self.config.git_auto_fetch == Some(true),
            Setting::GitLogAllBranches => self.config.git_log_all_branches != Some(false),
            Setting::GitGenerateCommitMessage => {
                self.config.git_generate_commit_message == Some(true)
            }
            Setting::GitTree => self.git_commit_tree_on(),
            Setting::GitStagingArea => self.config.git_staging_area_on(),
            Setting::GitConfirmCommitAll => self.config.git_confirm_commit_all != Some(false),
            Setting::GitCombinedDiff => self.config.git_combined_diff == Some(true),
            Setting::TerminalModule => self.terminal_enabled(),
            Setting::RemoteModule => self.remote_enabled(),
            Setting::PluginsModule => self.plugins_enabled(),
            Setting::PluginCheckUpdates => self.config.plugins_check_updates != Some(false),
            Setting::Plugin(index) | Setting::PluginHeader(index) => self.plugin_on(index),
            Setting::PluginOwnSettings(plugin) => self.plugin_settings_own(plugin),
            Setting::PluginFilePage(_, row) => (self.settings.listed.plugin_file_page(row))
                .is_some_and(|line| self.state.file_page_on(&line.plugin, &line.page)),
            Setting::PluginValue(..) => {
                self.plugin_value(setting)
                    .and_then(winc_config::Json::as_bool)
                    == Some(true)
            }
            Setting::RemoteRememberPasswords => self.config.remote_remember_passwords == Some(true),
            Setting::RemoteGitIdentity => self.config.remote_git_identity == Some(true),
            Setting::ExplorerMenu => self.settings.integration.menu,
            Setting::FileAssociations => self.settings.integration.types,
            Setting::TerminalCursorBlinking => self.terminal_cursor_blinks(),
            Setting::TerminalCopyOnSelect => self.config.terminal_copy_on_select == Some(true),
            Setting::TerminalConfirmClose => self.config.terminal_confirm_close != Some(false),
            Setting::TerminalRestoreSession => self.config.terminal_restore_session != Some(false),
            Setting::TerminalRestoreOutput => self.config.terminal_restore_output != Some(false),
            Setting::TerminalPrompt => self.config.terminal_prompt != Some(false),
            Setting::TerminalGitEditor => self.config.terminal_git_editor == Some(true),
            Setting::TerminalApplicationPriority => {
                self.config.terminal_application_priority == Some(true)
            }
            Setting::TerminalMarkErrors => self.marks_terminal_errors(),
            Setting::TerminalShellIntegration => {
                self.config.terminal_shell_integration != Some(false)
            }
            _ => false,
        }
    }

    /// 切换开关 `setting` 的状态。
    pub(in crate::app) fn settings_toggle(&mut self, setting: Setting) {
        if setting == Setting::StickyScroll {
            self.caches.sticky_cache.clear();
        }
        self.settings_set_switch(setting, !self.switch_on(setting));
    }

    /// 切换设置中的「大纲」开关。
    pub(in crate::app) fn toggle_outline_setting(&mut self) {
        self.settings_set_switch(Setting::Outline, !self.switch_on(Setting::Outline));
    }

    pub(super) fn settings_set_switch(&mut self, setting: Setting, on: bool) {
        if !on && matches!(setting, Setting::PluginsModule) {
            self.after_page_messages(None, None, |app| {
                app.apply_switch(Setting::PluginsModule, false)
            });
            return;
        }
        self.apply_switch(setting, on);
    }

    fn apply_switch(&mut self, setting: Setting, on: bool) {
        if self.switch_on(setting) == on {
            return;
        }
        self.vim_forget_option(setting);
        match setting {
            Setting::TrimTrailingWhitespace => {
                self.config.files_trim_trailing_whitespace = Some(on)
            }
            Setting::InsertFinalNewline => self.config.files_insert_final_newline = Some(on),
            Setting::FormatOnSave => self.config.format_on_save = Some(on),
            Setting::FixOnSave => self.config.fix_on_save = Some(on),
            Setting::OrganizeImportsOnSave => self.config.organize_imports_on_save = Some(on),
            Setting::LspAutoStart => {
                self.config.lsp_auto_start = Some(on);
                if on {
                    self.auto_start_lsp();
                }
            }
            Setting::LspInlayHints => {
                self.config.lsp_inlay_hints = Some(on);
                self.lsp_inlays_changed();
            }
            Setting::LspProblems => {
                self.config.lsp_problems = Some(on);
                self.sync_problems_tab();
            }
            Setting::HotExit => self.config.hot_exit = Some(on),
            Setting::CloseWithoutSaving => self.config.close_without_saving = Some(on),
            Setting::ConfirmClose => self.config.confirm_close = Some(on),
            Setting::QuitOnLastWindowClose => self.config.quit_on_last_window_close = Some(on),
            Setting::CloseWhenEmpty => self.config.close_when_empty = Some(on),
            Setting::RestoreFolder => self.config.restore_folder = Some(on),
            Setting::RecordRecentFolders => self.config.record_recent_folders = Some(on),
            Setting::RecordRecentFiles => self.config.record_recent_files = Some(on),
            Setting::DetectLanguageOnPaste => self.config.detect_language_on_paste = Some(on),
            Setting::DragAndDrop => self.config.drag_and_drop = Some(on),
            Setting::AutoPair(pair) => self.config.auto_pairs.set(pair, Some(on)),
            Setting::StickyScroll => self.config.sticky_scroll = Some(on),
            Setting::VimMode => {
                self.config.vim_enabled = Some(on);
                self.vim_apply_config();
            }
            Setting::VimFindBar => self.config.vim_find_bar = Some(on),
            Setting::VimRelativeNumber => self.config.vim_relative_number = Some(on),
            // 关闭记为 0 毫秒，打开恢复默认的时长。
            Setting::VimYankHighlight => self.config.vim_yank_highlight = (!on).then_some(0),
            Setting::InsertSpaces => self.config.insert_spaces = Some(on),
            Setting::WordWrap => self.config.word_wrap = Some(on),
            Setting::AlignColumns => {
                self.config.align_columns = Some(on);
                self.editor.set_align_columns(on);
                self.relayout();
            }
            Setting::WholeLines => self.config.whole_lines = Some(on),
            Setting::Minimap => self.config.minimap = Some(on),
            Setting::UnsavedChanges => self.config.mark_unsaved_changes = Some(on),
            Setting::RenderLineEndings => self.config.render_line_endings = Some(on),
            Setting::RenderControlCharacters => {
                self.config.render_control_characters = Some(on);
                self.editor.set_render_controls(on);
                self.caches.sticky_cache.clear();
                self.relayout();
                self.clamp_scroll();
            }
            Setting::ColorDecorators => self.config.color_decorators = Some(on),
            Setting::InlineDiagnostics => self.config.inline_diagnostics = Some(on),
            Setting::HoverAbove => self.config.hover_above = Some(on),
            Setting::PreviewImagesOnHover => self.config.preview_images_on_hover = Some(on),
            Setting::BracketColorization => self.config.bracket_pair_colorization = Some(on),
            Setting::HighlightActiveBracketPair => {
                self.config.highlight_active_bracket_pair = Some(on)
            }
            Setting::CursorBlinking => self.config.cursor_blinking = Some(on),
            Setting::EditorLigatures => self.config.editor_font_ligatures = Some(on),
            Setting::ItalicComments => self.config.editor_italic_comments = Some(on),
            Setting::WheelZoom => self.config.wheel_zoom = Some(on),
            Setting::HttpResponseBeside => self.config.http_split_response = Some(on),
            Setting::OpenPlacesBeside => self.config.open_places_beside = Some(on),
            Setting::Outline => self.config.outline = Some(on),
            Setting::LineNumbers => self.config.line_numbers = Some(on),
            Setting::DiffInline => self.config.diff_inline = Some(on),
            Setting::DiffAlign => self.config.diff_align_unchanged = Some(on),
            Setting::DiffCollapse => self.config.diff_collapse_unchanged = Some(on),
            Setting::DiffIndentHeuristic => self.config.diff_indent_heuristic = Some(on),
            Setting::StatusBar => self.config.status_bar = Some(on),
            Setting::FullTabNames => self.config.full_tab_names = Some(on),
            Setting::TabBarNavigation => self.config.tab_bar_navigation = Some(on),
            Setting::TabActionCloseVisibility => self.config.tab_action_close_visibility = Some(on),
            Setting::CloseTabOnDoubleClick => self.config.close_tab_on_double_click = Some(on),
            Setting::RenameOnTabClick => self.config.rename_on_tab_click = Some(on),
            Setting::NewFileOnDoubleClick => self.config.new_file_on_double_click = Some(on),
            Setting::RestoreWindow => self.config.restore_window = Some(on),
            Setting::OpenFilesInNewWindow => self.config.open_files_in_new_window = Some(on),
            Setting::Animations => self.config.ui_animations = Some(on),
            Setting::SmoothScrolling => self.config.smooth_scrolling = Some(on),
            Setting::CompactFolders => self.config.compact_folders = Some(on),
            Setting::TreeDetails => self.config.tree_show_details = Some(on),
            Setting::TreeStickyScroll => self.config.tree_sticky_scroll = Some(on),
            Setting::TreeIndentGuides => self.config.tree_show_indent_guides = Some(on),
            Setting::AutoReveal => self.config.tree_auto_reveal = Some(on),
            Setting::ConfirmDragAndDrop => self.config.confirm_drag_and_drop = Some(on),
            Setting::PreviewOnClick => self.config.preview_on_click = Some(on),
            Setting::RemoteImages => self.config.markdown_remote_images = Some(on),
            Setting::MarkdownFitTables => self.config.markdown_fit_tables = Some(on),
            Setting::MarkdownLineNumbers => self.config.markdown_line_numbers = Some(on),
            Setting::MarkdownStrictBreaks => self.config.markdown_strict_breaks = Some(on),
            Setting::MarkdownFrontVertical => self.config.markdown_front_vertical = Some(on),
            Setting::MarkdownOutline => self.config.markdown_outline = Some(on),
            Setting::MarkdownNumberHeadings => self.config.markdown_number_headings = Some(on),
            Setting::MarkdownDrag => {
                self.config.markdown_drag = Some(on);
                if !on {
                    self.cancel_markdown_block_drag();
                    self.preview.markdown.drag.clear_hover();
                    self.preview.markdown.drag.dismissed_at = None;
                }
                self.refresh_pointer_hover();
                self.relayout();
            }
            Setting::MarkdownShortcuts => self.config.markdown_shortcuts = Some(on),
            Setting::MarkdownFocus => self.config.markdown_focus = Some(on),
            Setting::LatexFocus => self.config.latex_focus = Some(on),
            Setting::MarkdownTypewriter => self.config.markdown_typewriter = Some(on),
            Setting::MarkdownSelectionToolbar => self.config.markdown_selection_toolbar = Some(on),
            Setting::CheckUpdates => self.config.update_auto_check = Some(on),
            Setting::AiVerifyCertificate => self.config.ai_verify_certificate = Some(on),
            Setting::SystemTitleBar => self.config.ui_native_title_bar = Some(on),
            Setting::GitModule => self.config.git_enabled = Some(on),
            Setting::ProxyGit => {
                self.config.network_proxy_git = Some(on);
                winc_editor::proxy::configure(&self.config);
            }
            Setting::ProxyAi => {
                self.config.network_proxy_ai = Some(on);
                winc_editor::proxy::configure(&self.config);
            }
            Setting::GitConfirmPush => self.config.git_confirm_push = Some(on),
            Setting::GitRememberCredentials => {
                self.config.git_remember_credentials = Some(on);
                if !on {
                    crate::app::git::question::forget_credentials();
                }
            }
            Setting::GitTrustAllRepositories => self.config.git_trust_all_repositories = Some(on),
            Setting::GitTree => self.config.git_commit_tree = Some(on),
            Setting::GitStagingArea => self.config.git_staging_area = Some(on),
            Setting::GitConfirmCommitAll => self.config.git_confirm_commit_all = Some(on),
            Setting::GitCombinedDiff => self.config.git_combined_diff = Some(on),
            Setting::GitInlineBlame => self.config.git_inline_blame = Some(on),
            Setting::GitCommitHistory => self.config.git_commit_history = Some(on),
            Setting::GitLineCounts => self.config.git_line_counts = Some(on),
            Setting::GitAutoFetch => self.config.git_auto_fetch = Some(on),
            Setting::GitLogAllBranches => self.config.git_log_all_branches = Some(on),
            Setting::GitGenerateCommitMessage => {
                self.config.git_generate_commit_message = Some(on);
                self.sync_ai_commit_visibility();
            }
            Setting::TerminalModule => self.config.terminal_enabled = Some(on),
            Setting::RemoteModule => self.config.remote_enabled = Some(on),
            Setting::PluginsModule => {
                if !on && self.keep_editing_pages_anywhere(None) {
                    return;
                }
                self.config.plugins_enabled = Some(on);
            }
            Setting::PluginCheckUpdates => self.config.plugins_check_updates = Some(on),
            Setting::Plugin(index) | Setting::PluginHeader(index) => {
                return self.set_plugin(index, on);
            }
            Setting::PluginOwnSettings(plugin) => return self.set_plugin_settings_own(plugin, on),
            Setting::PluginFilePage(_, row) => return self.set_file_page_on(row, on),
            Setting::PluginValue(..) => {
                return self.set_plugin_value(setting, winc_config::Json::Bool(on));
            }
            Setting::RemoteGitIdentity => self.config.remote_git_identity = Some(on),
            Setting::RemoteRememberPasswords => {
                self.config.remote_remember_passwords = Some(on);
                if !on {
                    crate::app::remote::passwords::forget_all();
                }
            }
            Setting::ExplorerMenu => {
                crate::shell_integration::show_menu(on);
                self.settings.integration = crate::shell_integration::read();
            }
            Setting::FileAssociations => {
                crate::shell_integration::list_types(on);
                self.settings.integration = crate::shell_integration::read();
            }
            Setting::TerminalCursorBlinking => self.config.terminal_cursor_blinking = Some(on),
            Setting::TerminalCopyOnSelect => self.config.terminal_copy_on_select = Some(on),
            Setting::TerminalConfirmClose => self.config.terminal_confirm_close = Some(on),
            Setting::TerminalRestoreSession => self.config.terminal_restore_session = Some(on),
            Setting::TerminalRestoreOutput => self.config.terminal_restore_output = Some(on),
            Setting::TerminalPrompt => self.config.terminal_prompt = Some(on),
            Setting::ExpandLongNames => self.config.ui_expand_long_names = Some(on),
            Setting::TerminalGitEditor => {
                self.config.terminal_git_editor = Some(on);
                self.settings.new_terminal_hint = on && self.terminal.tab_count() > 0;
            }
            Setting::TerminalApplicationPriority => {
                self.config.terminal_application_priority = Some(on)
            }
            Setting::TerminalShellIntegration => self.config.terminal_shell_integration = Some(on),
            Setting::TerminalMarkErrors => {
                self.config.terminal_mark_errors = Some(on);
                if !on {
                    self.clear_run_problems();
                }
            }
            _ => return,
        }
        // 由命令切换（如 ⌥Z 自动换行）时看不到开关，不必播放动画；开关在设置浮层和「首次设置」
        // 中可见。
        let visible = self.settings.open || self.setup_shown();
        self.settings.switch_slide = self
            .clock(super::animation::SWITCH_SLIDE)
            .filter(|_| visible)
            .map(|clock| (setting, clock));
        if setting == Setting::InsertSpaces {
            self.editor
                .set_indent_defaults(self.config.insert_spaces, self.config.tab_width);
            self.refresh_language_defaults();
        }
        if setting == Setting::WordWrap {
            self.word_wrap_changed();
        }
        if matches!(
            setting,
            Setting::Minimap | Setting::LineNumbers | Setting::StatusBar | Setting::Outline
        ) {
            self.relayout();
        }
        // 关掉大纲时焦点在大纲上的，交给文件树（大纲在辅助栏中时交给编辑区）。
        if setting == Setting::Outline && !on && self.focus == Focus::Outline {
            let docked = self.config.outline_position.unwrap_or_default();
            let focus = if docked == winc_config::OutlinePosition::Sidebar {
                Focus::Tree
            } else {
                Focus::Editor
            };
            self.set_focus(focus);
        }
        if matches!(setting, Setting::DiffInline | Setting::DiffAlign) {
            self.apply_diff_layout();
        }
        if setting == Setting::DiffCollapse {
            self.apply_diff_collapse();
        }
        if setting == Setting::DiffIndentHeuristic {
            self.apply_diff_indent_heuristic();
        }
        if setting == Setting::GitTree {
            self.apply_commit_layout();
        }
        if setting == Setting::GitStagingArea {
            self.apply_staging_view();
        }
        if setting == Setting::GitCombinedDiff {
            self.apply_combined_view();
        }
        if setting == Setting::GitLineCounts {
            self.apply_git_line_counts();
        }
        // 关闭预览标签时，现有的预览标签成为普通标签。
        if setting == Setting::PreviewOnClick && !on {
            self.retain_preview_tabs(|_| false);
        }
        // 关掉以后不再沿用：之后再打开时从下一次关闭窗口开始记录。
        if setting == Setting::RestoreWindow && !on {
            self.update_state(move |state| state.window = None);
        }
        if setting == Setting::CompactFolders {
            self.apply_compact_folders();
        }
        if setting == Setting::TreeDetails {
            self.apply_tree_details();
        }
        if setting == Setting::RemoteImages {
            self.preview.markdown.forget_images();
        }
        if setting == Setting::GitModule {
            self.git_folder_changed();
        }
        if setting == Setting::GitTrustAllRepositories {
            self.git_trust_all_changed();
        }
        if setting == Setting::RemoteModule {
            match on {
                true => self.prepare_remote_servers(false),
                false => self.stop_remote(),
            }
        }
        if matches!(
            setting,
            Setting::PluginsModule | Setting::PluginCheckUpdates | Setting::TerminalModule
        ) {
            self.plugins_config_changed();
        }
        if setting == Setting::SystemTitleBar {
            self.sync_title_bar();
            self.relayout();
        }
        // 关闭终端模块时辅助进程和里面的 shell 一起结束；开着时等用户按 ⌃` 再启动。
        if setting == Setting::TerminalModule {
            if !on {
                self.stop_terminal();
            }
            self.reload_run_configs();
            self.debug_module_changed();
        }
        if matches!(
            setting,
            Setting::TerminalRestoreSession | Setting::TerminalRestoreOutput
        ) && !on
        {
            self.stop_terminal_outputs();
        }
        self.save_config();
        self.request_redraw();
    }
}
