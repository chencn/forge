//! 执行键位表中的命令。
//!
//! 快捷键和命令面板都经由 [`App::run_action`] 执行，每个命令只有一处实现。

use winc_core::transform::{Case, JsonLayout};
use winc_editor::panes::Axis;
use winc_editor::{Command, EntryKind, FoldCommand};
use winc_lsp::NavigationKind::{Declaration, Implementation, Supertypes, TypeDefinition};
use winc_preview::markdown::paragraph::Kind;
use winit::keyboard::NamedKey;

use super::*;
use crate::app::plugins::SnippetPlace;
use winc_keymap::{Action, Context, Group};
use winc_layout::{PanelButton, SearchButton, SettingsPage, SidebarView};

impl App {
    /// 执行 `action`，返回是否已处理。
    ///
    /// 当前上下文无法执行时（例如查找条未打开时的「替换这一处」）返回 `false`，
    /// 按键事件交还给焦点所在的控件继续处理。
    pub(in crate::app) fn run_action(&mut self, action: Action) -> bool {
        use Action::*;

        if !self.action_available(action) {
            return false;
        }
        // 就地重命名期间，编辑名称的命令由 `run` 限制在名称之内，其余命令先确认重命名。
        if self.lsp_renaming() && !renames_inline(action) {
            self.commit_lsp_rename();
        }
        if matches!(action, Copy | SelectAll)
            && self.plugins.is_some()
            && matches!(
                self.focus,
                Focus::Editor
                    | Focus::SidebarPage
                    | Focus::PanelPage
                    | Focus::DockPage
                    | Focus::SectionPage(_)
            )
            && let Some(doc) = self.keyboard_page()
        {
            self.page_text_action(doc, action == SelectAll);
            return true;
        }
        if self.run_field_action(action) {
            return true;
        }
        if matches!(action, Undo | Redo)
            && self.plugins.is_some()
            && matches!(
                self.focus,
                Focus::Editor
                    | Focus::SidebarPage
                    | Focus::PanelPage
                    | Focus::DockPage
                    | Focus::SectionPage(_)
            )
            && self.ink_history(action == Redo)
        {
            return true;
        }
        // 「未提交的更改」中编辑的命令（复制、粘贴、撤销等）交给当前段，按差异标签处理。
        if (action.group() == winc_keymap::Group::Edit
            || matches!(action, Save | SaveWithoutFormatting))
            && let Some(done) = self.in_combined_current(|app| app.run_action(action))
        {
            return done;
        }
        if action == Copy && self.vim_side_copy() {
            return true;
        }
        if let Some(done) = self.diff_edit_action(action) {
            return done;
        }

        let editing = |app: &mut App, command: Command| {
            if app.editor.active.is_some() {
                app.set_focus(Focus::Editor);
                app.run(command);
            }
        };
        let panel = self.key_context() == Context::Panel;
        // 焦点在终端里：复制、全选作用于终端的选区（粘贴见 `paste`）。
        if self.focus == Focus::Terminal {
            match action {
                Copy => {
                    self.terminal_copy(false);
                    return true;
                }
                SelectAll => {
                    self.terminal_select_all();
                    return true;
                }
                _ => {}
            }
        }

        // Vim 的普通与可视模式下，撤销、重做、复制、剪切、粘贴由 Vim 层按对应的命令执行。
        let vim_keys = if self.vim.is_some() && self.focus == Focus::Editor && !self.lsp_renaming()
        {
            self.vim_equivalent(action)
        } else {
            None
        };

        match action {
            ShowCommands => self.toggle_palette(),
            QuickOpen => {
                if self.overlays.picker.open
                    && self.picker_in_text_mode()
                    && !self.picker_lists_commands()
                    && !self.picker_lists_symbols()
                {
                    self.close_picker();
                } else {
                    self.open_picker();
                }
            }
            // 和 `⌘P` 一样，已经在列符号时再按一次关掉。
            GoToSymbol if self.overlays.picker.open && self.picker_lists_symbols() => {
                self.close_picker()
            }
            GoToSymbol => self.open_symbols(),
            GoToLine => self.open_goto(),
            GoToDefinition => self.go_to_definition(),
            GoToDefinitionBeside => self.go_to_definition_beside(),
            GoToImplementation => self.go_to_lsp_symbol(Implementation),
            GoToSupertypes => self.go_to_lsp_symbol(Supertypes),
            GoToDeclaration => self.go_to_lsp_symbol(Declaration),
            GoToTypeDefinition => self.go_to_lsp_symbol(TypeDefinition),
            SwitchHeaderSource => self.switch_header_source(),
            GoToRelatedFile => self.go_to_related_file(),
            OpenLink => self.open_caret_link(),
            FindReferences => self.find_references(),
            GoBack => self.navigate_history(false),
            GoForward => self.navigate_history(true),
            JumpHistory => self.list_jump_history(),
            Settings => self.open_settings(),
            ExportSettings => self.pick(Pick::ExportSettings),
            OpenConfigFile => self.open_global_config(),
            OpenProjectConfigFile => self.open_project_config(),
            ImportSettings => self.pick(Pick::ImportSettings),
            ReleaseNotes => self.open_release_notes(crate::release_notes::Scope::All),
            RecentNotices => self.open_notice_history(),
            KeyboardShortcuts => {
                self.open_settings_target(crate::winc::SettingsTarget::Page(SettingsPage::Keys));
            }
            RecordKeys if self.settings.open => self.toggle_recording(),
            RecordKeys => return false,
            NewPlugin => self.open_new_plugin_dialog(false),
            NewCodePlugin => self.open_new_plugin_dialog(true),
            EditSnippets => self.edit_snippet_file(SnippetPlace::User),
            EditProjectSnippets => self.edit_snippet_file(SnippetPlace::Project),

            NewFile => self.new_file(),
            NewFileInCurrentFolder => self.start_new_file_in_current_folder(),
            NewFileInRoot => self.start_new_file_in_root(),
            NewWindow => self.new_window(None),
            ReloadFromDisk => self.reload_from_disk(),
            OpenFile => self.choose_remote_or_pick(Pick::Open),
            OpenFolder => self.choose_folder_to_open(),
            OpenWslFolder => self.open_wsl_folder(),
            AddFolder => self.ask_add_folder(),
            SaveProjectAs => self.ask_save_project(),
            OpenProject => self.choose_remote_or_pick(Pick::OpenProject),
            RemoteConnect => self.open_remote_picker(),
            RemoteDisconnect => self.remote_disconnect(),
            RemoteForwardPort => self.open_forward_port_dialog(),
            OpenRecent => self.open_recent_folders(),
            ClearRecent => self.ask_clear_recent(),
            OpenRecentFile => self.open_recent_files(),
            Save => self.save_active(),
            SaveWithoutFormatting => self.save_active_as_is(),
            SaveAll => self.save_all(),
            SaveAs => {
                if let Some(id) = self
                    .editor
                    .active()
                    .filter(|doc| !doc.terminal)
                    .map(|doc| doc.id)
                {
                    self.pick(Pick::SaveAs(id));
                }
            }
            // Git 面板（日志或筛选输入框）获得焦点时关闭面板中显示的日志，不关闭编辑区的标签。
            CloseTab if self.git_panel_focused() => {
                self.close_panel_log(self.git.panel.at);
            }
            CloseTab => {
                if let Some(index) = self.editor.active {
                    self.close_tab(index);
                }
            }
            CloseOtherTabs => {
                if let Some(id) = self.editor.active().map(|d| d.id) {
                    let others = (self.editor.tabs().iter()).filter(|d| !d.is_pinned());
                    self.close_tabs(others.map(|d| d.id).filter(|&other| other != id).collect());
                }
            }
            CloseAllTabs => {
                let all = (self.editor.tabs().iter()).filter(|d| !d.is_pinned());
                self.close_tabs(all.map(|d| d.id).collect());
            }
            TogglePinTab => {
                if let Some(index) = self.editor.active {
                    let targets: Vec<_> = self.tab_targets(index).collect();
                    self.pin_tabs(&targets, !self.editor.documents[index].is_pinned());
                }
            }
            ReopenClosed => self.reopen_closed(),
            SplitRight => self.split_editor(Axis::Row),
            SplitDown => self.split_editor(Axis::Column),
            MoveToSplitRight => self.move_to_split(Axis::Row),
            MoveToSplitDown => self.move_to_split(Axis::Column),
            MoveToNewWindow => self.move_tabs_to_new_window(&self.tab_selection()),
            CopyToNewWindow => self.copy_tabs_to_new_window(&self.tab_selection()),
            MoveToOtherWindow => self.move_tabs_to_other_window(&self.tab_selection()),
            Unsplit => self.unsplit_editor(),
            NextPane => self.cycle_pane(true),
            PreviousPane => self.cycle_pane(false),
            ToggleExpandedPane => self.toggle_expanded_pane(),
            SplitTerminal => self.split_terminal(None),
            SplitTerminalRight => self.split_terminal(Some(Axis::Row)),
            SplitTerminalDown => self.split_terminal(Some(Axis::Column)),
            MoveTerminalToGroup => self.move_terminal_to_new_group(),
            MoveTerminalToOtherDock => self.move_terminal_to_other_dock(),
            MoveTerminalToEditor => self.move_terminal_to_editor(),
            MoveTerminalToPanel => self.move_terminal_to_panel(),
            NextTerminalPane => self.cycle_terminal_pane(true),
            PreviousTerminalPane => self.cycle_terminal_pane(false),
            NextTab => self.cycle_tab(true),
            PreviousTab => self.cycle_tab(false),
            FocusTab1 | FocusTab2 | FocusTab3 | FocusTab4 | FocusTab5 | FocusTab6 | FocusTab7
            | FocusTab8 | FocusTab9 => {
                if let Some(index) = action.tab_index() {
                    self.focus_tab_number(index);
                }
            }
            SelectLastTab => self.focus_last_tab(),
            SwitchTab => self.switch_tab(true),
            SwitchTabBack => self.switch_tab(false),
            CloseFolder => self.close_folder(),
            // 只有一个窗口，关闭窗口就是退出，未保存的内容按退出的流程备份或询问。
            CloseWindow => self.request_close_window(),
            CopyPath | CopyRelativePath | CopyActivePath | CopyFileName => {
                self.copy_path_action(action)
            }
            RevealInFinder | RevealActiveFile => match self.reveal_action_path(action) {
                Ok(path) => self.reveal_in_file_manager(&path),
                Err(message) => self.flash(message),
            },
            CopyAsPrompt => {
                let paths = self
                    .editor
                    .workspace
                    .as_ref()
                    .map_or_else(Vec::new, winc_editor::Workspace::selection);
                self.copy_as_prompt(paths);
            }
            CopyKeyPath => self.copy_key_path(),
            CopyReference => self.copy_reference(false),
            CopyAbsoluteReference => self.copy_reference(true),
            OpenInTerminal => {
                let target = self.shortcut_target();
                self.open_in_terminal(target.as_deref());
            }
            RevealActiveInTree => self.locate_active_in_tree(),
            Restart => self.restart(),
            Quit => self.ask_quit(),

            Undo | Redo | Cut | Copy | Paste if vim_keys.is_some() => {
                self.vim_feed(vim_keys.unwrap_or_default());
            }
            // 两个文件的比较只读：撤销、重做作用于从这里复制过去的改动。
            Undo | Redo if self.file_pair_active() => self.step_file_copy(action == Redo),
            Undo => editing(self, Command::Undo),
            Redo => editing(self, Command::Redo),
            // 文件树中剪切选中的文件或目录：粘贴到文件树时移过去。
            Cut if self.focus == Focus::Tree => {
                let paths = self.tree_targets();
                if paths.is_empty() {
                    return false;
                }
                self.cut_entries(&paths);
            }
            Cut => self.copy(true),
            // 文件树中复制选中的文件或目录本身，可以粘贴到系统文件管理器、文件树或
            // Markdown 文档中。
            Copy if self.focus == Focus::Tree => {
                let paths = self.tree_targets();
                if paths.is_empty() {
                    return false;
                }
                self.copy_entries(&paths);
            }
            Copy if self.focus == Focus::SearchDock => self.copy_docked_search_line(),
            Copy => self.copy(false),
            Paste => self.paste(),
            // 焦点在列表上时全选留在所在的面板，不切换到编辑区。
            SelectAll if self.focus == Focus::CommitList => {
                let files = self.commit_files();
                self.select_commit_files(files);
            }
            SelectAll if self.focus == Focus::Results => {
                self.set_focus(Focus::GlobalQuery);
                self.run_field_action(SelectAll);
            }
            SelectAll if self.focus == Focus::SearchDock => {
                self.set_focus(Focus::SearchDialog);
                self.run_field_action(SelectAll);
            }
            SelectAll if matches!(self.focus, Focus::Outline | Focus::Settings | Focus::Debug) => {}
            SelectAll if self.markdown_focused() => self.markdown_select_all(),
            SelectAll if self.table_focused() => self.table_select_all(),
            SelectAll if self.focus == Focus::Tree => {
                if let Some(ws) = &mut self.editor.workspace {
                    ws.select_all();
                }
            }
            SelectAll if self.hex_active() => self.select_all_hex(),
            SelectAll => editing(self, Command::SelectAll),
            // 语言没有任何注释写法（纯文本、日志、CSV）：说明一声，不是没反应。
            ToggleComment
                if (self.editor.active()).is_some_and(|doc| {
                    let language = doc.highlighter.language();
                    language.line_comments.is_empty() && language.block_comments.is_empty()
                }) =>
            {
                let name = self.editor.active().map(|d| d.highlighter.language().name);
                self.flash(winc_i18n::t!(
                    "editor-no-comment",
                    language = name.unwrap_or_default()
                ));
            }
            ToggleComment => editing(self, Command::ToggleComment),
            ToggleBlockComment => editing(self, Command::ToggleBlockComment),
            MarkdownBold => self.live_format("**"),
            MarkdownItalic => self.live_format("*"),
            MarkdownCode => self.live_format("`"),
            MarkdownStrikethrough => self.live_format("~~"),
            MarkdownHighlight => self.live_format("=="),
            MarkdownHeading1 => self.markdown_paragraph(Kind::Heading(1)),
            MarkdownHeading2 => self.markdown_paragraph(Kind::Heading(2)),
            MarkdownHeading3 => self.markdown_paragraph(Kind::Heading(3)),
            MarkdownHeading4 => self.markdown_paragraph(Kind::Heading(4)),
            MarkdownHeading5 => self.markdown_paragraph(Kind::Heading(5)),
            MarkdownHeading6 => self.markdown_paragraph(Kind::Heading(6)),
            MarkdownParagraph => self.markdown_paragraph(Kind::Heading(0)),
            MarkdownQuote => self.markdown_paragraph(Kind::Quote),
            MarkdownOrderedList => self.markdown_paragraph(Kind::Ordered),
            MarkdownBulletList => self.markdown_paragraph(Kind::Bullet),
            MarkdownToggleTask => self.markdown_toggle_task(),
            MarkdownCodeBlock => self.markdown_fenced("```"),
            MarkdownMathBlock => self.markdown_fenced("$$"),
            MarkdownTable => self.markdown_table(),
            MarkdownLink => self.markdown_link(false),
            MarkdownImage => self.markdown_link(true),
            MarkdownFocusMode => self.settings_toggle(winc_layout::Setting::MarkdownFocus),
            LatexFocusMode => self.settings_toggle(winc_layout::Setting::LatexFocus),
            MarkdownPastePlain => self.paste_plain(),
            MarkdownTypewriterMode => {
                self.settings_toggle(winc_layout::Setting::MarkdownTypewriter);
            }
            DeleteLine => editing(self, Command::DeleteLine),
            DeleteAllLeft => editing(self, Command::DeleteToLineStart),
            CursorLeft => self.press_editor_key(NamedKey::ArrowLeft),
            CursorRight => self.press_editor_key(NamedKey::ArrowRight),
            CursorUp => self.press_editor_key(NamedKey::ArrowUp),
            CursorDown => self.press_editor_key(NamedKey::ArrowDown),
            CursorHome => self.press_editor_key(NamedKey::Home),
            CursorEnd => self.press_editor_key(NamedKey::End),
            CursorLineStart | CursorLineEnd => {
                let extend = self.pointer.modifiers.shift_key();
                self.run_key_command(if action == CursorLineStart {
                    Command::WholeLineStart { extend }
                } else {
                    Command::WholeLineEnd { extend }
                });
            }
            CursorParagraphUp => self.run_key_command(Command::ParagraphUp { extend: false }),
            CursorParagraphDown => self.run_key_command(Command::ParagraphDown { extend: false }),
            SelectParagraphUp => self.run_key_command(Command::ParagraphUp { extend: true }),
            SelectParagraphDown => self.run_key_command(Command::ParagraphDown { extend: true }),
            DeleteLeft => self.press_editor_key(NamedKey::Backspace),
            DeleteRight => self.press_editor_key(NamedKey::Delete),
            DeleteAllRight => editing(self, Command::DeleteToLineEnd),
            CutToLineEnd => self.cut_to_line_end(),
            TransposeLetters => editing(self, Command::TransposeChars),
            InsertLineBreak => editing(self, Command::LineBreakInsert),
            InsertLineBelow => editing(self, Command::OpenLine { below: true }),
            InsertLineAbove => editing(self, Command::OpenLine { below: false }),
            ScrollToCenter => self.recenter_caret(),
            ScrollLineUp | ScrollLineDown => return self.scroll_one_line(action == ScrollLineDown),
            IndentLines => editing(self, Command::IndentLines),
            OutdentLines => editing(self, Command::Outdent),
            MoveLinesUp => editing(self, Command::MoveLines { down: false }),
            MoveLinesDown => editing(self, Command::MoveLines { down: true }),
            CopyLinesUp => editing(self, Command::CopyLines { down: false }),
            CopyLinesDown => editing(self, Command::CopyLines { down: true }),
            // Vim 的行选择到达末行时不含换行符，按整行复制，副本才另起一行。
            DuplicateLineOrSelection if self.vim_linewise_caret().is_some() => {
                editing(self, Command::CopyLines { down: true });
            }
            DuplicateLineOrSelection => editing(self, Command::Duplicate),
            JoinLines => editing(self, Command::JoinLines),
            ExpandSelection => editing(self, Command::ExpandSelection),
            ShrinkSelection => editing(self, Command::ShrinkSelection),
            SelectLine => editing(self, Command::SelectLine),
            AddCursorAbove => self.add_cursor_vertically(false),
            AddCursorBelow => self.add_cursor_vertically(true),
            AddNextOccurrence => self.add_next_occurrence(false),
            SkipToNextOccurrence => self.add_next_occurrence(true),
            SelectAllOccurrences => self.select_all_occurrences(),
            // 只有一个光标时不处理，`Esc` 交给编辑区（关闭查找条、收起选区）。
            // 表格上的 `Esc`：只留当前格。
            RemoveSecondaryCursors if self.table_focused() => {
                return self.table_key(
                    &winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape),
                    false,
                );
            }
            RemoveSecondaryCursors => return self.remove_secondary_cursors(),
            AddCursorsToLineEnds => self.add_cursors_to_line_ends(),
            CursorUndo => self.step_cursors(false),
            CursorRedo => self.step_cursors(true),
            ColumnSelectUp => self.extend_columns(0, -1),
            ColumnSelectDown => self.extend_columns(0, 1),
            ColumnSelectLeft => self.extend_columns(-1, 0),
            ColumnSelectRight => self.extend_columns(1, 0),
            // 查找条没开着时不处理，`⌥↩` 交给编辑区（换行）。
            SelectAllMatches => return self.select_all_matches(),
            JumpToBracket => editing(self, Command::JumpToBracket),
            TransformToUppercase => editing(self, Command::ChangeCase(Case::Upper)),
            TransformToLowercase => editing(self, Command::ChangeCase(Case::Lower)),
            TransformToggleCase => editing(self, Command::ChangeCase(Case::Toggle)),
            TransformToTitlecase => editing(self, Command::ChangeCase(Case::Title)),
            SortLinesAscending => editing(self, Command::SortLines { descending: false }),
            SortLinesDescending => editing(self, Command::SortLines { descending: true }),
            RemoveDuplicateLines => editing(self, Command::RemoveDuplicateLines),
            RemoveBlankLines => editing(self, Command::RemoveBlankLines),
            TrimTrailingWhitespace => {
                if let Some(id) = self
                    .editor
                    .active()
                    .filter(|d| d.is_large() && d.readonly_reason().is_none())
                    .map(|d| d.id)
                {
                    self.trim_large_trailing_whitespace(id);
                } else {
                    editing(self, Command::TrimTrailingWhitespace);
                }
            }
            UnescapeUnicode | EscapeUnicode => {
                // 所有选区都是空的才转换整个文件，否则只转换选中的部分。
                let whole = (self.editor.active())
                    .is_some_and(|d| d.selections().0.iter().all(|s| s.is_empty()));
                editing(
                    self,
                    if action == UnescapeUnicode {
                        Command::UnescapeUnicode { whole }
                    } else {
                        Command::EscapeUnicode { whole }
                    },
                );
            }
            PrettyPrintJson => self.reformat_json(JsonLayout::Pretty),
            MinifyJson => self.reformat_json(JsonLayout::Compact),
            IndentUsingSpaces => self.use_indent(false),
            IndentUsingTabs => self.use_indent(true),
            ConvertIndentationToSpaces => self.convert_indentation(false),
            ConvertIndentationToTabs => self.convert_indentation(true),
            DetectIndentation => self.detect_indentation(),
            ChangeEndOfLine => self.open_line_ending_menu(),
            ChangeLanguageMode => self.open_language_menu(),
            InsertSnippet => self.open_snippet_picker(),
            Fold => self.run_fold(FoldCommand::Fold),
            Unfold => self.run_fold(FoldCommand::Unfold),
            ToggleFold => self.run_fold(FoldCommand::Toggle),
            FoldRecursively => self.run_fold(FoldCommand::FoldRecursively),
            UnfoldRecursively => self.run_fold(FoldCommand::UnfoldRecursively),
            FoldAll => self.run_fold(FoldCommand::FoldAll),
            UnfoldAll => self.run_fold(FoldCommand::UnfoldAll),
            FoldLevel1 => self.run_fold(FoldCommand::FoldLevel(1)),
            FoldLevel2 => self.run_fold(FoldCommand::FoldLevel(2)),
            FoldLevel3 => self.run_fold(FoldCommand::FoldLevel(3)),
            FoldLevel4 => self.run_fold(FoldCommand::FoldLevel(4)),
            FoldLevel5 => self.run_fold(FoldCommand::FoldLevel(5)),
            FoldLevel6 => self.run_fold(FoldCommand::FoldLevel(6)),
            FoldLevel7 => self.run_fold(FoldCommand::FoldLevel(7)),
            ToggleBookmark => self.toggle_bookmark(),
            NextBookmark => self.cycle_bookmark(true),
            PreviousBookmark => self.cycle_bookmark(false),
            ListBookmarks => self.list_bookmarks(),
            ClearBookmarks => self.clear_bookmarks(),
            Format => self.format_active(),
            FormatSelection => {
                if self.editor.active().is_some_and(|d| d.selection.is_empty()) {
                    self.flash(winc_i18n::t!("cmd-no-selection"));
                } else {
                    self.format_selection();
                }
            }
            Fix => self.fix_active(),
            CompareWithClipboard => self.compare_with_clipboard(),
            CompareWithSaved => self.compare_with_saved(),

            // 日志里 `⌘F` 是提交筛选输入框，不进入分支、标签搜索。
            Find if self.log_find_target() => {
                self.set_focus(Focus::LogFilter);
                self.git.log.filter.select_all();
                self.request_redraw();
            }
            // 文件树中 `⌘F` 是文件树的过滤框。
            Find if matches!(self.focus, Focus::Tree | Focus::TreeFilter) => {
                self.open_tree_filter()
            }
            // 焦点在终端、终端查找框或终端标签的改名框中时，查找命令作用于终端，改名先提交。
            Find | FindNext | FindPrevious
                if self.key_context() == Context::Terminal && self.terminal.tab().is_some() =>
            {
                self.finish_terminal_rename(true);
                if action == Find || self.terminal.find.is_none() {
                    self.open_terminal_find();
                } else {
                    self.terminal_find_step(action == FindPrevious);
                }
            }
            Find => self.open_search(false),
            Replace => self.open_search(true),
            FindNext => self.find_again(false),
            FindPrevious => self.find_again(true),
            HighlightWord => return self.toggle_word_highlight(),
            // 没有高亮时不处理，`⇧Esc` 按 `Esc` 关闭查找条、收起选区。
            ClearWordHighlights if self.word_highlights.is_empty() => return false,
            ClearWordHighlights => {
                self.word_highlights.clear();
                self.request_redraw();
            }
            ReplaceOne if self.bars.find.open => self.replace_current(),
            ReplaceAll if self.bars.find.open => self.replace_all(),
            ReplaceOne | ReplaceAll => return false,
            ToggleCase | ToggleWord | ToggleRegex
                if matches!(
                    self.focus,
                    Focus::SearchDialog | Focus::SearchMask | Focus::SearchExclude
                ) =>
            {
                self.toggle_search_dialog_option(match action {
                    ToggleCase => PanelButton::Case,
                    ToggleWord => PanelButton::Word,
                    _ => PanelButton::Regex,
                })
            }
            ToggleCase | ToggleWord | ToggleRegex if panel => {
                self.press_panel_button(match action {
                    ToggleCase => PanelButton::Case,
                    ToggleWord => PanelButton::Word,
                    _ => PanelButton::Regex,
                })
            }
            ToggleCase | ToggleWord | ToggleRegex if self.bars.find.open => self
                .press_search_button(match action {
                    ToggleCase => SearchButton::Case,
                    ToggleWord => SearchButton::Word,
                    _ => SearchButton::Regex,
                }),
            ToggleCase | ToggleWord | ToggleRegex => return false,
            FilterLines => {
                if !self.bars.find.open {
                    self.open_search(false);
                }
                self.press_search_button(SearchButton::Filter);
            }
            FindInFiles if self.search_style() == winc_config::SearchStyle::Dialog => {
                self.open_search_dialog()
            }
            FindInFiles => self.open_global_search(false),
            OpenSearchDialog if self.focus.in_panel() => self.open_search_dialog_from_panel(),
            OpenSearchDialog => self.open_search_dialog(),
            ReplaceInFiles => self.open_global_search(true),
            ReplaceAllInFiles => self.ask_replace_all(),
            NextResult => self.next_result(false),
            PreviousResult => self.next_result(true),

            FindInFolder => {
                let target = self
                    .shortcut_target()
                    .or_else(|| self.editor.root().map(Path::to_path_buf));
                let Some(path) = target else {
                    return false;
                };
                self.find_in_folder(&path);
            }
            RenameFile | DeleteFile | DeleteFilePermanently => {
                let Some(path) = self.shortcut_target() else {
                    return false;
                };
                match action {
                    RenameFile => self.start_rename(&path),
                    // 文件树里删除选中的各项。
                    _ if self.focus == Focus::Tree => {
                        let paths = self.tree_targets();
                        self.ask_delete_all(paths, action == DeleteFilePermanently);
                    }
                    _ => self.ask_delete_all(vec![path], action == DeleteFilePermanently),
                }
            }
            OpenSelected => self.open_selected(false),
            PreviewSelected => self.open_selected(true),

            ToggleSidebar => self.toggle_sidebar(),
            CollapseAllFolders => self.run_tree_tool(winc_layout::TreeTool::CollapseAll),
            FocusSidebar => self.focus_sidebar(),
            ShowFiles => self.toggle_files(),
            IncreaseFontSize => self.step_font_size(Some(true)),
            DecreaseFontSize => self.step_font_size(Some(false)),
            ResetFontSize => self.step_font_size(None),
            ZoomIn => self.step_zoom(Some(true)),
            ZoomOut => self.step_zoom(Some(false)),
            ResetZoom => self.step_zoom(None),
            ToggleFullScreen => self.toggle_fullscreen(),
            ToggleAlwaysOnTop => self.toggle_always_on_top(),
            ThemeAuto => self.set_theme_choice(ThemeChoice::Auto),
            ThemeLight => self.set_theme_choice(ThemeChoice::Light),
            ThemeDark => self.set_theme_choice(ThemeChoice::Dark),
            ToggleStickyScroll => self.settings_toggle(winc_layout::Setting::StickyScroll),
            ToggleVimMode => self.settings_toggle(winc_layout::Setting::VimMode),
            PreviewWith => self.preview_menu(),
            GoToSource | RevealInPreview => self.preview_jump(action == RevealInPreview),
            TogglePreview => self.toggle_preview(),
            ShowPreviewSource => self.choose_preview_mode(winc_editor::PreviewMode::Source),
            ShowPreviewSplit => self.choose_preview_mode(winc_editor::PreviewMode::Split),
            ShowPreviewOnly => self.choose_preview_mode(winc_editor::PreviewMode::Preview),
            ToggleReadOnly => self.toggle_read_only(),
            ToggleReadOnlyAll => self.set_read_only_all(!self.editor.all_locked()),
            ToggleWordWrap => self.toggle_word_wrap(),
            ToggleLineNumbers => self.settings_toggle(winc_layout::Setting::LineNumbers),
            ToggleStatusBar => self.settings_toggle(winc_layout::Setting::StatusBar),
            // 其他选项都按「全部显示」切换；再次切换时不显示。
            ToggleWhitespace => {
                use winc_config::RenderWhitespace::{All, None};
                let all = self.config.render_whitespace == Some(All);
                self.set_render_whitespace(if all { None } else { All });
            }
            ToggleMinimap => self.settings_toggle(winc_layout::Setting::Minimap),
            // 差异标签里在两侧的改动之间跳；普通文件里在行号栏标出的改动之间跳。
            LspHover => self.show_lsp_hover(),
            LspComplete => self.show_lsp_completion(),
            LspCodeActions => self.show_lsp_actions(),
            LspRename => self.show_lsp_rename(),
            LspNextProblem | LspPreviousProblem => self.step_lsp_problem(action == LspNextProblem),
            LspStart | LspStop | LspRestart => {
                let Some(id) = self.editor.active().map(|doc| doc.id) else {
                    return false;
                };
                let command = match action {
                    LspStart => crate::app::MenuCommand::LspStart,
                    LspStop => crate::app::MenuCommand::LspStop,
                    _ => crate::app::MenuCommand::LspRestart,
                };
                self.run_lsp_command(command, id);
            }
            NextDifference | PreviousDifference => {
                let forward = action == NextDifference;
                if self.combined_active() {
                    self.step_combined_change(forward);
                } else if self.editor.active().is_some_and(|d| d.diff.is_some()) {
                    self.jump_difference(forward);
                } else if self.jump_conflict(forward) {
                    // 有合并冲突的文件里先在冲突之间跳。
                } else if !self.jump_change(forward) {
                    return false;
                }
            }
            NextDiffFile | PreviousDiffFile if self.combined_active() => {
                self.step_combined_file(action == NextDiffFile);
            }
            NextDiffFile | PreviousDiffFile => {
                if !self.editor.active().is_some_and(|d| d.diff.is_some()) {
                    return false;
                }
                self.step_diff_file(action == NextDiffFile);
            }
            DiffCopyToLeft | DiffCopyToRight => {
                use winc_editor::diff_view::{LEFT, RIGHT};
                let side = if action == DiffCopyToLeft {
                    LEFT
                } else {
                    RIGHT
                };
                self.copy_file_hunk_here(side);
            }
            ToggleDiffLayout => {
                if !self.diff_active() && !self.combined_active() {
                    return false;
                }
                self.settings_toggle(winc_layout::Setting::DiffInline);
            }
            DiffOpenSource => self.open_diff_file(),
            GitShowChanges => self.git_show_changes(),
            GitShowAllChanges => self.open_combined(None),
            GitToggleCombinedDiff => self.toggle_combined_diff(),
            ChangesShowDiff | ChangesOpenSource | ChangesRollback => {
                return self.run_changes_action(action);
            }
            GitShowLog => {
                let selected = self
                    .editor
                    .workspace
                    .as_ref()
                    .filter(|ws| self.focus == Focus::Tree && !ws.multi_selected())
                    .and_then(|ws| ws.current_path())
                    .and_then(|path| self.git_root_at(path));
                if let Some(root) = selected {
                    self.git_show_log_for(root);
                } else if self.git.panel.docked {
                    self.toggle_git_panel();
                } else {
                    self.git_show_log();
                }
            }
            GitGoToRevision => self.open_go_to_revision(),
            GitRewordCommit => self.reword_selected_commit(),
            GitGoToChildCommit => self.go_to_log_relative(false),
            GitGoToParentCommit => self.go_to_log_relative(true),
            GitRefreshLog => self.refresh_log(),
            GitShowOutput => self.show_git_output(),
            GitGenerateCommitMessage => {
                // 生成的信息填入提交视图的信息框，提交视图未显示时先打开。
                if !self.commit_shown() {
                    self.show_commit();
                }
                self.generate_commit_message();
            }
            GitClone => self.open_clone_dialog(),
            GitInit => self.git_init(),
            GitSwitchRepository => self.switch_location(true),
            GitAddRepository => self.open_add_repository_dialog(),
            GitSwitchWorktree => self.switch_location(false),
            GitNewWorktree => self.open_worktree_dialog(),
            // 这几个命令要在仓库里：不在时说明，不弹空的选择器、不跑注定失败的 `git`。
            GitSwitchBranch | GitNewBranch | GitMergeBranch | GitStash | GitSync | GitFetch
            | GitPull | GitPullRebase | GitPullFrom | GitPush | GitPushTo | GitStageAll
            | GitUnstageAll | GitStageFile
                if self.git.root.is_none() =>
            {
                self.flash(winc_i18n::t!("git-not-a-repository"));
            }
            // 拉取自…、推送到…按当前分支选目标：游离的 `HEAD` 上没有分支可用。
            GitPullFrom | GitPushTo if !self.on_branch() => {
                self.flash(winc_i18n::t!("git-not-on-branch"));
            }
            GitSwitchBranch => self.switch_branch_from_command(),
            GitNewBranch => self.open_branch_dialog(None, None),
            GitMergeBranch => self.open_merge_branch_picker(),
            GitStash => self.open_stash_prompt(),
            GitSync => self.git_sync(),
            GitPullFrom => self.open_pull_dialog(),
            GitPushTo => self.push_to(),
            GitStageAll => self.stage_all(true),
            GitUnstageAll => self.stage_all(false),
            GitStageFile => self.stage_current_file(),
            GitFetch | GitPull | GitPullRebase | GitPush => {
                use crate::app::input::context_menu::MenuCommand;
                let command = match action {
                    GitFetch => MenuCommand::GitFetch,
                    GitPull => MenuCommand::GitPull,
                    GitPullRebase => MenuCommand::GitPullRebase,
                    _ => MenuCommand::GitPush,
                };
                self.run_branch_command(command);
            }
            GitFileHistory => self.git_current_file_history(),
            GitCompareWithBranch => self.git_compare_active_with_branch(),
            GitCompareWithPrevious => self.git_compare_active_with_previous(),
            GitSelectionHistory => self.git_selection_history(),
            GitBlame => self.toggle_blame(),
            GitRevertChange if self.combined_active() => {
                if self.in_combined_current(App::revert_caret_hunk) != Some(true) {
                    self.flash(winc_i18n::t!("git-diff-none-at-caret"));
                }
            }
            GitRevertChange if self.editor.active().is_some_and(|d| d.diff.is_some()) => {
                self.revert_diff_hunk_here();
            }
            GitRevertChange => self.revert_change_at_caret(),
            ShowCommit => self.show_commit(),
            GitFocusChanges => self.focus_commit_list(),
            ShowOutline => self.show_outline(),
            ToggleProblems => self.click_problems_button(),
            OpenInBrowser => self.open_in_browser(),
            ToggleTerminal => self.toggle_terminal(),
            ToggleTerminalPanel => self.click_terminal_button(),
            ToggleOtherTerminalPanel => self.toggle_other_terminal_dock(),
            EnableTerminal => self.settings_toggle(winc_layout::Setting::TerminalModule),
            RunConfiguration => self.run_current_config(),
            RunCurrentFile => self.run_active_file(),
            SelectPythonInterpreter => self.open_python_picker(),
            StopConfiguration => self.stop_toolbar_run(),
            EditRunConfigurations => self.edit_run_configs(),
            StartDebugging => self.start_debugging(),
            StopDebugging => self.stop_debugging(),
            RestartDebugging => self.restart_debugging(),
            PauseDebugging => self.pause_debugging(),
            StepOver => self.step_debugging(crate::app::debug::Step::Over),
            StepInto => self.step_debugging(crate::app::debug::Step::Into),
            StepOut => self.step_debugging(crate::app::debug::Step::Out),
            ToggleBreakpoint => self.toggle_breakpoint(None),
            ShowDebugPanel => self.show_debug_tab(),
            SendHttpRequest => return self.send_http_request(None),
            ClearTerminal => self.clear_terminal(),
            TerminalCopy => self.terminal_copy(false),
            TerminalPaste => self.terminal_paste(),
            NewTerminal => self.new_default_terminal_tab(),
            NewEditorTerminal => self.new_editor_terminal(None),
            NewSshTerminal => self.open_terminal_host_picker(),
            CloseTerminal => self.close_terminal_pane(),
            NextTerminal => self.cycle_terminal_tab(true),
            PreviousTerminal => self.cycle_terminal_tab(false),
            FocusTerminal1 | FocusTerminal2 | FocusTerminal3 | FocusTerminal4 | FocusTerminal5
            | FocusTerminal6 | FocusTerminal7 | FocusTerminal8 | FocusTerminal9 => {
                if let Some(index) = action.terminal_index() {
                    self.focus_terminal_number(index);
                }
            }
            // 焦点在查找框里时关闭；否则打开，或者回到开着的查找框。
            FindInTerminal if self.focus == Focus::TerminalFind => self.close_terminal_find(),
            FindInTerminal if self.terminal.tab().is_some() => self.open_terminal_find(),
            FindInTerminal => return false,
            MaximizeTerminal => self.toggle_terminal_maximized(),
            ScrollTerminalTop => self.scroll_terminal(isize::MAX),
            ScrollTerminalBottom => self.scroll_terminal(isize::MIN),
            ToggleTerminalPosition => self.toggle_terminal_position(),
            InstallShellCommand => self.install_shell_command(),
            UninstallShellCommand => self.uninstall_shell_command(),
            RenameTerminal => self.open_terminal_rename(self.terminal.active),
            PreviousCommand => self.jump_terminal_command(false),
            NextCommand => self.jump_terminal_command(true),
            FoldOutput => self.fold_terminal_output(true),
            UnfoldOutput => self.fold_terminal_output(false),
            NextError => self.step_terminal_error(true),
            PreviousError => self.step_terminal_error(false),
            SendToTerminal => self.send_to_terminal(),
        }
        self.request_redraw();
        true
    }

    /// 复制路径、相对路径或文件名：文件树、搜索结果和更改列表有焦点时取其中选中的各项，
    /// 否则（以及「复制当前文件路径」）取当前标签所代表的文件。
    fn copy_path_action(&mut self, action: Action) {
        let active_only = action == Action::CopyActivePath;
        let from_editor =
            active_only || !matches!(self.focus, Focus::Tree | Focus::Results | Focus::CommitList);
        let paths = if from_editor {
            self.editor
                .active()
                .and_then(|doc| self.document_file_target(doc.id))
                .map(Path::to_owned)
                .into_iter()
                .collect()
        } else if self.focus == Focus::CommitList {
            self.commit_selection()
        } else if self.focus == Focus::Tree {
            let workspace = self.editor.workspace.as_ref();
            workspace.map(|w| w.selection()).unwrap_or_default()
        } else {
            self.shortcut_target().into_iter().collect()
        };
        match paths.as_slice() {
            [] if from_editor && self.combined_active() => {
                self.flash(winc_i18n::t!("git-combined-select-file"));
            }
            [] if active_only => self.flash(winc_i18n::t!("cmd-no-file-for-tab")),
            [] => self.flash(winc_i18n::t!("cmd-no-selected-file")),
            paths if action == Action::CopyFileName => self.copy_file_names(paths),
            paths => self.copy_paths(paths, action == Action::CopyRelativePath),
        }
    }

    /// 「在文件管理器中显示」所指的文件：文件树、搜索结果和更改列表有焦点时取其中选中的一项，
    /// 否则取当前标签所代表的文件；没有时返回提示文字。
    fn reveal_action_path(&self, action: Action) -> Result<PathBuf, &'static str> {
        match (action, self.focus) {
            (Action::RevealInFinder, Focus::Tree | Focus::Results) => self
                .shortcut_target()
                .ok_or(winc_i18n::t!("cmd-no-selected-file")),
            (Action::RevealInFinder, Focus::CommitList) => {
                let paths = self.commit_selection();
                let [path] = paths.as_slice() else {
                    return Err(winc_i18n::t!("cmd-reveal-select-one-file"));
                };
                self.local_entry_type(path)
                    .map(|_| path.clone())
                    .ok_or(winc_i18n::t!("cmd-no-local-file-to-reveal"))
            }
            _ => {
                if let Some(path) = self
                    .editor
                    .active()
                    .and_then(|doc| self.document_reveal_path(doc.id))
                {
                    return Ok(path.to_path_buf());
                }
                if self.combined_active()
                    && self.combined_tab().and_then(|tab| tab.current).is_none()
                {
                    Err(winc_i18n::t!("git-combined-select-file"))
                } else if self.diff_active() || self.combined_active() {
                    Err(winc_i18n::t!("cmd-no-local-file-to-reveal"))
                } else if action == Action::RevealActiveFile {
                    Err(winc_i18n::t!("cmd-no-file-for-tab"))
                } else {
                    Err(winc_i18n::t!("cmd-no-selected-file"))
                }
            }
        }
    }

    /// 命令当前是否可用：属于某个模块的命令只在模块开着时可用。
    pub(in crate::app) fn action_available(&self, action: Action) -> bool {
        if self.focus == Focus::Editor
            && action.group() == Group::Edit
            && !matches!(action, Action::Copy | Action::SelectAll)
            && self.preview_has_focus()
        {
            return false;
        }
        match action {
            Action::Save | Action::SaveWithoutFormatting | Action::SaveAs
                if self.editor.active().is_some_and(|doc| doc.terminal) =>
            {
                return false;
            }
            Action::DiffCopyToLeft | Action::DiffCopyToRight if !self.file_pair_active() => {
                return false;
            }
            Action::DiffOpenSource => {
                return matches!(self.focus, Focus::Editor | Focus::Picker)
                    && self.diff_source_path().is_some();
            }
            // 对话框沿用搜索面板的键位，但它的结果不能替换，按键不作用于侧栏中的结果。
            Action::ReplaceAllInFiles
                if matches!(
                    self.focus,
                    Focus::SearchDialog | Focus::SearchMask | Focus::SearchExclude
                ) =>
            {
                return false;
            }
            Action::GitFocusChanges if self.git.root.is_none() => return false,
            Action::ToggleProblems if !self.lsp_problems_enabled() => return false,
            Action::RunConfiguration
            | Action::EditProjectSnippets
            | Action::OpenProjectConfigFile
            | Action::CollapseAllFolders
            | Action::NewFileInCurrentFolder
            | Action::NewFileInRoot
                if self.editor.root().is_none() =>
            {
                return false;
            }
            Action::TogglePinTab => {
                return self
                    .editor
                    .active
                    .is_some_and(|i| i < self.editor.tab_count());
            }
            Action::ToggleAlwaysOnTop => return self.can_toggle_always_on_top(),
            Action::OpenWslFolder if crate::system::wsl_distributions().is_empty() => {
                return false;
            }
            // 焦点不在文件树或没有选中项时不可用：快捷键不被占用，交给其他控件处理。
            Action::CopyAsPrompt => {
                return self.focus == Focus::Tree
                    && self
                        .editor
                        .workspace
                        .as_ref()
                        .is_some_and(|ws| ws.current_path().is_some());
            }
            Action::InsertSnippet if !self.can_insert_plugin_snippet() => return false,
            Action::LspComplete
                if self.focus != Focus::GitPanel
                    && (self.snippet_completion_available()
                        || self.completion_plugin_declared()) =>
            {
                return true;
            }
            Action::RunCurrentFile if !self.may_run_active_file() => return false,
            Action::PreviewWith => return self.provider_width() > 0.,
            Action::GoToSource | Action::RevealInPreview => return self.preview_page().is_some(),
            Action::OpenInBrowser if self.browser_page().is_none() => return false,
            Action::ShowPreviewSource | Action::ShowPreviewSplit | Action::ShowPreviewOnly => {
                return self.can_show_preview();
            }
            Action::ToggleOtherTerminalPanel => {
                return self.terminal.other.open || self.other_terminal_button();
            }
            // 两侧面板都在用时，各终端分别移到另一侧，不再整体换位置。
            Action::ToggleTerminalPosition if self.terminal.other_dock_in_use() => return false,
            Action::MoveTerminalToEditor | Action::MoveTerminalToOtherDock
                if self.terminal.editor_at(self.terminal.group_at).is_some()
                    || self.terminal.tab().is_none() =>
            {
                return false;
            }
            Action::MoveTerminalToPanel
                if !self.terminal_in_editor()
                    || !self.editor.active().is_some_and(|doc| doc.terminal) =>
            {
                return false;
            }
            // 编辑提交说明只在日志里可用；其余位置同一个键执行其他命令。
            Action::GitRewordCommit if !self.log_focused() => return false,
            // 日志中的 F2 只编辑提交说明，不重命名符号。
            Action::LspRename if self.log_focused() => return false,
            // 差异里没有语言服务器的问题：同一个键（Eclipse 方案的「下一处标注」）转到下一处改动。
            Action::LspNextProblem | Action::LspPreviousProblem
                if self.combined_active()
                    || self.editor.active().is_some_and(|d| d.diff.is_some()) =>
            {
                return false;
            }
            // 语言服务器作用于编辑区文档的命令在 Git 面板中不可用，同一个键交给面板处理。
            Action::LspNextProblem
            | Action::LspPreviousProblem
            | Action::LspHover
            | Action::LspComplete
            | Action::LspCodeActions
            | Action::LspRename
                if self.focus == Focus::GitPanel =>
            {
                return false;
            }
            // 没有支持代码操作的服务器时不可用：IDEA 方案中同一个键 `⌥↩` 选中全部匹配。
            Action::LspCodeActions if !self.lsp_code_actions_available() => return false,
            // 命令面板只列出当前文档的服务器支持的跳转。
            Action::GoToImplementation if !self.lsp_navigation_available(Implementation) => {
                return false;
            }
            Action::GoToSupertypes if !self.lsp_navigation_available(Supertypes) => {
                return false;
            }
            Action::GoToDeclaration if !self.lsp_navigation_available(Declaration) => {
                return false;
            }
            Action::GoToTypeDefinition if !self.lsp_navigation_available(TypeDefinition) => {
                return false;
            }
            Action::SwitchHeaderSource if !self.switch_header_source_available() => {
                return false;
            }
            Action::GoToRelatedFile if !self.go_to_related_file_available() => return false,
            // Git 面板中的日志获得焦点时，编辑、查找文字的命令不作用于编辑区的文档；复制和查找
            // 按日志处理（复制提交号、筛选），日志自己的命令照常执行。
            _ if self.focus == Focus::GitPanel
                && matches!(action.group(), Group::Edit | Group::Find)
                && !matches!(
                    action,
                    Action::Copy
                        | Action::Find
                        | Action::GitRewordCommit
                        | Action::GitGoToChildCommit
                        | Action::GitGoToParentCommit
                        | Action::GitGoToRevision
                ) =>
            {
                return false;
            }
            // 转到子提交、父提交只在日志的提交列表上可用：文件列表里 `←` 是返回。
            Action::GitGoToChildCommit | Action::GitGoToParentCommit
                if !self.log_list_focused() =>
            {
                return false;
            }
            // 刷新日志只在焦点位于日志视图时可用：编辑区里 `⌘R` 继续执行替换等命令。
            Action::GitRefreshLog if !self.log_focused() => return false,
            // 只有打开的目录还不是仓库时才能初始化。
            Action::GitInit if self.editor.root().is_none() || self.git.root.is_some() => {
                return false;
            }
            Action::StopConfiguration if !self.run_config_running() => return false,
            // 可编辑的预览中 `⇧↩`、`⌘↩` 另有用途（段内换行、勾选任务项、表格加行），交给预览。
            Action::InsertLineBelow | Action::InsertLineAbove if self.markdown_live() => {
                return false;
            }
            // 写作命令只在编辑 Markdown 时可用；其余位置同一个键执行其他命令。专注、打字机模式
            // 不受 `markdown.shortcuts` 影响。
            Action::MarkdownFocusMode | Action::MarkdownTypewriterMode => {
                if !self.markdown_writing() {
                    return false;
                }
            }
            Action::LatexFocusMode if !self.writes_source(winc_editor::PreviewKind::Latex) => {
                return false;
            }
            action if action.markdown_only() && !self.markdown_keys() => return false,
            Action::EditRunConfigurations if self.editor.root().is_none() => return false,
            Action::StartDebugging if !self.can_start_debugging() => return false,
            Action::StopDebugging
                if !self.debugging() && !self.debug_building() && !self.debug_waiting() =>
            {
                return false;
            }
            Action::RestartDebugging
                if !self.debugging()
                    || self.debug_building()
                    || self.debug.state() == Some(&crate::app::debug::State::Ending) =>
            {
                return false;
            }
            Action::PauseDebugging
                if !matches!(self.debug.state(), Some(crate::app::debug::State::Running)) =>
            {
                return false;
            }
            Action::StepOver | Action::StepInto | Action::StepOut if !self.debug_stopped() => {
                return false;
            }
            Action::ToggleBreakpoint if !self.takes_breakpoints() => return false,
            // 只在 `.http` 请求文件中可用；其余文件中同一个键执行其他命令。
            Action::SendHttpRequest if !self.active_is_http() => return false,
            // 窗格的命令只在有东西可拆、可换时可用，否则同一个键执行其他命令或交给终端。
            Action::SplitRight | Action::SplitDown if self.editor.active.is_none() => {
                return false;
            }
            Action::MoveToSplitRight | Action::MoveToSplitDown
                if self.editor.active.is_none() || self.editor.tab_count() < 2 =>
            {
                return false;
            }
            Action::MoveToOtherWindow if !self.link.shared.other_sessions() => return false,
            Action::MoveToNewWindow | Action::CopyToNewWindow | Action::MoveToOtherWindow
                if !self
                    .editor
                    .active()
                    .is_some_and(crate::app::workspace::tab_windows::movable) =>
            {
                return false;
            }
            Action::Unsplit
            | Action::NextPane
            | Action::PreviousPane
            | Action::ToggleExpandedPane
                if !self.editor.panes.is_split() =>
            {
                return false;
            }
            Action::NextTerminalPane | Action::PreviousTerminalPane
                if self.terminal.tab().is_none_or(|t| t.pane_count() < 2) =>
            {
                return false;
            }
            // 只有打开的目录在远端主机上时才有连接可断开。
            Action::RemoteDisconnect
                if !self.editor.root().is_some_and(winc_backend::is_remote) =>
            {
                return false;
            }
            // 在主机上新建终端要用到远程模块。
            Action::NewSshTerminal if !self.remote_enabled() => return false,
            // 转发端口要用到打开的目录所在主机的连接。
            Action::RemoteForwardPort if self.port_host().is_none() => return false,
            // 模块已经启用时没有要启用的；启用后内置终端的各条命令列出。
            Action::EnableTerminal if self.terminal_enabled() => return false,
            // Windows 安装包、deb 包已经把 `winc` 放进 `PATH`，没有要安装的。
            Action::InstallShellCommand | Action::UninstallShellCommand
                if crate::shell_command::placement().is_none() =>
            {
                return false;
            }
            _ => {}
        }
        // 终端报错标记开着或当前文档已有诊断时，语言服务器模块关闭也可以在问题之间移动。
        let problem = matches!(action, Action::LspNextProblem | Action::LspPreviousProblem);
        let problems = self.marks_terminal_errors()
            || (self.editor.active()).is_some_and(winc_editor::Document::has_diagnostics);
        problem && problems || self.module_enabled(action.module())
    }

    /// 模块 `module` 是否开着；不属于任何模块（`None`）时总是开着。
    pub(in crate::app) fn module_enabled(&self, module: Option<winc_keymap::Module>) -> bool {
        match module {
            Some(winc_keymap::Module::Git) => self.git_enabled(),
            Some(winc_keymap::Module::Terminal) => self.terminal_enabled(),
            Some(winc_keymap::Module::Remote) => self.remote_enabled(),
            Some(winc_keymap::Module::Lsp) => self.lsp_enabled(),
            Some(winc_keymap::Module::Plugins) => self.plugins_enabled(),
            Some(winc_keymap::Module::Debug) => self.debug_enabled(),
            None => true,
        }
    }

    /// 打开文件树中选中的条目：目录切换展开状态，文件在编辑区打开，选中了多项时打开其中的
    /// 各个文件。
    ///
    /// `keep_focus` 为真时焦点保留在文件树，便于继续用方向键选择下一项；启用预览标签时在
    /// 预览标签中打开。
    fn open_selected(&mut self, keep_focus: bool) {
        let Some(ws) = &self.editor.workspace else {
            return;
        };
        if ws.multi_selected() {
            self.open_tree_selection();
            return;
        }
        let Some(index) = ws.selected else {
            return;
        };
        let entry = &ws.rows()[index];
        if entry.kind == EntryKind::Dir {
            self.set_dir_expanded(index, None);
            return;
        }
        let path = entry.path.clone();
        self.editor.choose_spelling(&path);
        if keep_focus && self.preview_on_click() {
            self.preview_path(&path);
        } else {
            self.open_path(&path);
        }
        // 预览后焦点留在文件树；文件树没有显示时（从命令面板执行）焦点留在打开的编辑区。
        if keep_focus
            && self.panels.sidebar.visible
            && self.panels.sidebar.view == SidebarView::Files
        {
            self.set_focus(Focus::Tree);
        }
    }

    /// 将焦点移到侧栏（`⌘0`）：侧栏已收起时先展开，焦点落在当前显示的视图上。
    fn focus_sidebar(&mut self) {
        if !self.panels.sidebar.visible {
            self.set_sidebar(true);
        }
        let focus = match self.panels.sidebar.view {
            SidebarView::Files => Focus::Tree,
            SidebarView::Search => Focus::GlobalQuery,
            SidebarView::Commit => self.commit_view_focus(),
            SidebarView::Plugin(_) => Focus::SidebarPage,
        };
        self.set_focus(focus);
    }
}

/// 命令 `action` 在就地重命名期间是否只编辑名称或在名称内移动光标，不必先确认重命名。
fn renames_inline(action: Action) -> bool {
    use Action::*;
    matches!(
        action,
        LspRename
            | Copy
            | Cut
            | Paste
            | MarkdownPastePlain
            | Undo
            | Redo
            | SelectAll
            | CursorLeft
            | CursorRight
            | CursorHome
            | CursorEnd
            | DeleteLeft
            | DeleteRight
            | DeleteAllLeft
            | DeleteAllRight
    )
}
