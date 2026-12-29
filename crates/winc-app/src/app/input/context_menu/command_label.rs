//! 菜单命令的标题：按命令给出界面上显示的文字。

use winc_i18n::t;

use super::*;

/// 返回菜单项的标题；带数据的项（最近的目录、工作树）由调用方给出标题，这里返回空串。
pub(super) fn command_label(command: MenuCommand) -> &'static str {
    match command {
        MenuCommand::PluginContribution(_)
        | MenuCommand::PageOption(_)
        | MenuCommand::PluginButton(_)
        | MenuCommand::OpenWith(_) => "",
        MenuCommand::CustomizeSnippet(false) => t!("menu-customize-snippet"),
        MenuCommand::CustomizeSnippet(true) => t!("menu-customize-snippet-project"),
        MenuCommand::GitAction(action) => {
            let title = action.title();
            let rest = title.split_once(['：', ':']).map(|(_, rest)| rest);
            rest.map_or(title, str::trim_start)
        }
        MenuCommand::NewFile => t!("menu-new-file"),
        MenuCommand::NewFolder => t!("menu-new-folder"),
        MenuCommand::AddFolder => t!("cmd-add-folder"),
        MenuCommand::RemoveFolder => t!("menu-remove-folder"),
        MenuCommand::RenameGroup => t!("menu-rename-group"),
        MenuCommand::RenameRecent => t!("menu-recent-rename"),
        MenuCommand::PinRecent(true) => t!("menu-recent-pin"),
        MenuCommand::PinRecent(false) => t!("menu-recent-unpin"),
        MenuCommand::OpenRecentEntry(false) => t!("common-open"),
        MenuCommand::OpenRecentEntry(true) => t!("menu-open-in-new-window"),
        MenuCommand::RemoveRecentEntry => t!("menu-remove-from-recent"),
        MenuCommand::SaveProjectAs => t!("cmd-save-project-as"),
        MenuCommand::OpenProject => t!("cmd-open-project"),
        MenuCommand::SaveProject => t!("menu-save-project"),
        MenuCommand::ChangeProjectIcon => t!("cmd-change-project-icon"),
        MenuCommand::ResetProjectIcon => t!("cmd-reset-project-icon"),
        MenuCommand::OpenGroup(_) => t!("menu-open-group"),
        MenuCommand::GroupFolder(..) => "",
        MenuCommand::OpenWithDefaultApp => t!("common-open-with-default-app"),
        MenuCommand::Reveal | MenuCommand::LocationReveal => crate::system::reveal_label(),
        MenuCommand::OpenInNewWindow => t!("menu-open-in-new-window"),
        MenuCommand::OpenInTerminal => t!("menu-open-in-terminal"),
        MenuCommand::RunScript => t!("menu-run-in-terminal"),
        MenuCommand::FindInFolder => t!("cmd-find-in-folder"),
        MenuCommand::CopyPath => t!("cmd-copy-path"),
        MenuCommand::CopyRelativePath => t!("cmd-copy-relative-path"),
        MenuCommand::CopyFileName => t!("cmd-copy-file-name"),
        MenuCommand::CopyAsPrompt => t!("menu-copy-as-prompt"),
        MenuCommand::CopyReference => t!("cmd-copy-reference"),
        MenuCommand::Rename => t!("cmd-rename-file"),
        MenuCommand::Delete => t!("cmd-delete-file"),
        MenuCommand::Download => t!("menu-download"),
        MenuCommand::Save => t!("cmd-save"),
        MenuCommand::SaveAs => t!("cmd-save-as"),
        MenuCommand::Close => t!("common-close"),
        MenuCommand::CloseOthers => t!("cmd-close-other-tabs"),
        MenuCommand::PinTab(true) => t!("menu-pin-tab"),
        MenuCommand::PinTab(false) => t!("menu-unpin-tab"),
        MenuCommand::SplitRight => t!("cmd-split-right"),
        MenuCommand::SplitDown => t!("cmd-split-down"),
        MenuCommand::MoveToSplitRight => t!("cmd-move-to-split-right"),
        MenuCommand::MoveToSplitDown => t!("cmd-move-to-split-down"),
        MenuCommand::MoveToNewWindow => t!("cmd-move-to-new-window"),
        MenuCommand::CopyToNewWindow => t!("cmd-copy-to-new-window"),
        MenuCommand::MoveToOtherWindow => t!("cmd-move-to-other-window"),
        MenuCommand::CloseRight => t!("menu-close-tabs-right"),
        MenuCommand::CloseLeft => t!("menu-close-tabs-left"),
        MenuCommand::OpenFiles => t!("cmd-open-selected"),
        MenuCommand::CompareFiles => t!("menu-compare-selected"),
        MenuCommand::CommitCheck(true) => t!("menu-commit-check"),
        MenuCommand::CommitCheck(false) => t!("menu-commit-uncheck"),
        MenuCommand::CloseSaved => t!("menu-close-saved-tabs"),
        MenuCommand::ReadOnly(true) => t!("menu-set-read-only"),
        MenuCommand::ReadOnly(false) => t!("menu-clear-read-only"),
        MenuCommand::ReadOnlyAll(true) => t!("menu-set-read-only-all"),
        MenuCommand::ReadOnlyAll(false) => t!("menu-clear-read-only-all"),
        MenuCommand::ShortcutChange => t!("menu-shortcut-change"),
        MenuCommand::ShortcutAdd => t!("menu-shortcut-add"),
        MenuCommand::ShortcutRemove => t!("menu-shortcut-remove"),
        MenuCommand::ShortcutReset => t!("menu-shortcut-reset"),
        MenuCommand::KeymapPreset(preset) => preset.title(),
        MenuCommand::ResetAllShortcuts => t!("menu-shortcuts-reset-all"),
        MenuCommand::PluginGrant(..)
        | MenuCommand::PluginChoice(_)
        | MenuCommand::PluginPick(_) => "",
        MenuCommand::PickPluginFolder => t!("settings-plugin-pick-folder"),
        MenuCommand::PickPluginArchive => t!("settings-plugin-pick-archive"),
        MenuCommand::PluginCategory(category) => winc_layout::plugin_category_label(category),
        MenuCommand::InstallPluginGit => t!("settings-plugin-install-git"),
        MenuCommand::PickDevelopmentPluginFolder => t!("settings-plugin-install-development"),
        MenuCommand::NewPlugin => t!("settings-plugin-new"),
        MenuCommand::NewCodePlugin => t!("settings-plugin-new-code"),
        MenuCommand::OpenPluginsFolder => t!("settings-plugins-open-folder"),
        MenuCommand::InstallCommunityPlugin => t!("settings-plugin-community-install"),
        MenuCommand::OpenCommunityPluginUrl => t!("settings-plugin-community-open-url"),
        MenuCommand::ViewCommunityReadme => t!("settings-plugin-community-readme"),
        MenuCommand::ViewCommunityOverview => t!("settings-plugin-community-overview"),
        MenuCommand::UpdatePluginFromGit => t!("settings-plugin-update-git"),
        MenuCommand::ViewPluginOverview => winc_layout::PluginDoc::Overview.label(),
        MenuCommand::ViewPluginReadme => winc_layout::PluginDoc::Readme.label(),
        MenuCommand::ViewPluginChangelog => winc_layout::PluginDoc::Changelog.label(),
        MenuCommand::OpenPluginFolder => t!("settings-plugin-open-folder"),
        MenuCommand::RestartPluginProcess => t!("settings-plugin-restart-process"),
        MenuCommand::ShowPluginProcessLog => t!("settings-plugin-show-log"),
        MenuCommand::RemovePlugin => t!("settings-plugin-remove"),
        MenuCommand::ReportPlugin | MenuCommand::ReportCommunityPlugin => {
            t!("settings-plugin-report")
        }
        MenuCommand::ImportThemeFile => t!("theme-import-file"),
        MenuCommand::ImportTheme(_) => "",
        MenuCommand::EditTheme => t!("menu-edit-theme"),
        MenuCommand::DeleteTheme => t!("menu-delete-theme"),
        MenuCommand::CloseAll => t!("cmd-close-all-tabs"),
        MenuCommand::RevealInTree => t!("menu-reveal-in-tree"),
        MenuCommand::RunEdit => t!("cmd-edit-run-configurations"),
        MenuCommand::RunRescan => t!("cmd-rescan-run-configurations"),
        MenuCommand::RunRerun => t!("cmd-run-rerun"),
        MenuCommand::RunStop => t!("cmd-run-stop"),
        MenuCommand::RunClearAll => t!("cmd-run-clear-all"),
        MenuCommand::RunCloseSession => t!("cmd-run-close-session"),
        MenuCommand::MavenMaximize => t!("maven-panel-maximize"),
        MenuCommand::MavenRestore => t!("maven-panel-restore"),
        MenuCommand::MavenClose => t!("maven-panel-close"),
        MenuCommand::LspStart => t!("cmd-lsp-start"),
        MenuCommand::LspStop => t!("cmd-lsp-stop"),
        MenuCommand::LspRestart => t!("cmd-lsp-restart"),
        MenuCommand::LspLog => t!("lsp-log"),
        MenuCommand::LspInfo(_) | MenuCommand::LspLogOf(_) => "",
        MenuCommand::LspProblems => t!("lsp-problems"),
        MenuCommand::LspRevoke => t!("lsp-revoke"),
        MenuCommand::LspInstallPlugin => t!("lsp-install-plugin"),
        MenuCommand::LspSilence => t!("lsp-silence"),
        MenuCommand::LspProblem(_)
        | MenuCommand::LspProblemFile(_)
        | MenuCommand::LspProblemsHidden
        | MenuCommand::LspApplyAction(_)
        | MenuCommand::LspActionGroup(_) => "",
        MenuCommand::LspCodeActions => t!("cmd-lsp-code-actions"),
        MenuCommand::LspRename => t!("cmd-lsp-rename"),
        MenuCommand::LatexRunRc => t!("latex-rc-run"),
        MenuCommand::ClearRecent => t!("menu-clear-recent"),
        MenuCommand::ImportKeymapFile => t!("settings-keys-import-file"),
        MenuCommand::RemoveRecentFolder(_)
        | MenuCommand::OpenRecent(_)
        | MenuCommand::ImportKeymap(_)
        | MenuCommand::ShowTab(_)
        | MenuCommand::ShowTableSheet(_)
        | MenuCommand::CompareWithTab(_)
        | MenuCommand::LatexProblem(_)
        | MenuCommand::RunSelect(_)
        | MenuCommand::DebugSelect(_)
        | MenuCommand::NewTerminalShell(_)
        | MenuCommand::NewEditorTerminalShell(_)
        | MenuCommand::PickTerminal(..)
        | MenuCommand::OpenRecentFile(_)
        | MenuCommand::PickSearchHistory(_)
        | MenuCommand::DefaultShell(Some(_))
        | MenuCommand::Zoom(_)
        | MenuCommand::TerminalDock
        | MenuCommand::OpenRecentInNewWindow(_)
        | MenuCommand::NamedTheme(..) => "",
        MenuCommand::DefaultShell(None) => t!("settings-terminal-shell-default"),
        MenuCommand::DefaultShellCustom => t!("settings-terminal-shell-custom"),
        MenuCommand::ProxyMode(ProxyMode::System) => t!("settings-proxy-system"),
        MenuCommand::ProxyMode(ProxyMode::Environment) => t!("settings-proxy-environment"),
        MenuCommand::ProxyMode(ProxyMode::Custom) => t!("settings-proxy-custom"),
        MenuCommand::SplitPreviewPosition(position) => {
            winc_layout::split_preview_position_label(position)
        }
        MenuCommand::OutlinePosition(position) => winc_layout::outline_position_label(position),
        MenuCommand::MoveOutline(position) => winc_layout::outline_move_label(position),
        MenuCommand::ToggleOutline => t!("workspace-outline-show"),
        MenuCommand::MoveAuxTabs(true) => t!("workspace-aux-move-right"),
        MenuCommand::MoveAuxTabs(false) => t!("workspace-aux-move-bottom"),
        MenuCommand::TerminalPosition(false) => t!("settings-terminal-position-bottom"),
        MenuCommand::TerminalPosition(true) => t!("settings-terminal-position-right"),
        MenuCommand::TerminalTabPosition(false) => t!("settings-terminal-tab-position-top"),
        MenuCommand::TerminalTabPosition(true) => t!("settings-terminal-tab-position-right"),
        MenuCommand::OptionAsMeta(i) => winc_config::OptionAsMeta::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::option_as_meta_label(choice)),
        MenuCommand::RightClick(i) => winc_config::TerminalRightClick::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::right_click_label(choice)),
        MenuCommand::TerminalTheme(i) => winc_config::ThemeChoice::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::terminal_theme_label(choice)),
        MenuCommand::OutlineItem(_) | MenuCommand::OutlineEmpty => "",
        MenuCommand::NewWorktree => t!("menu-new-worktree"),
        MenuCommand::LocationThisWindow => t!("git-location-this-window"),
        MenuCommand::LocationNewWindow => t!("git-location-new-window"),
        MenuCommand::LocationMerge => t!("git-branch-merge-into-current"),
        MenuCommand::LocationRemove => t!("git-location-remove"),
        // 文字来自当时的分支和位置（`App::menu_label`）。
        MenuCommand::StatusPlace(_) => "",
        MenuCommand::LocationPrune => t!("git-location-prune"),
        MenuCommand::LocationForget => t!("git-location-forget"),
        MenuCommand::GitFetch => t!("menu-git-fetch"),
        MenuCommand::GitPull => t!("menu-git-pull"),
        MenuCommand::GitPush => t!("menu-git-push"),
        MenuCommand::GitPullRebase => t!("menu-git-pull-rebase"),
        MenuCommand::GitPullMerge => t!("menu-git-pull-merge"),
        MenuCommand::GitAddRemote => t!("git-remote-add"),
        MenuCommand::GitRemote(op, _) => op.label(),
        MenuCommand::PickerTag(None, _) => t!("git-branch-checkout"),
        MenuCommand::PickerTag(Some(op), _) => op.label(),
        MenuCommand::GitContinue => t!("menu-git-continue"),
        MenuCommand::GitSkip => t!("menu-git-skip"),
        MenuCommand::GitShowDiff => t!("menu-git-show-diff"),
        MenuCommand::BlameShowCommit => t!("git-blame-open-commit"),
        MenuCommand::GitOpenFile => t!("menu-git-open-file"),
        MenuCommand::GitAddFile => t!("menu-git-add"),
        MenuCommand::GitCommitFile => t!("menu-git-commit-file"),
        MenuCommand::GitRollbackFile => t!("menu-git-roll-back"),
        MenuCommand::GitResolveConflict(winc_editor::git::ConflictSide::Ours) => {
            t!("git-conflict-use-current")
        }
        MenuCommand::GitResolveConflict(winc_editor::git::ConflictSide::Theirs) => {
            t!("git-conflict-use-incoming")
        }
        MenuCommand::GitMarkResolved => t!("git-merge-mark-resolved"),
        MenuCommand::GitStashFiles => t!("menu-git-stash-files"),
        MenuCommand::CommitChangelistNew => t!("git-changelist-new"),
        MenuCommand::CommitChangelistRename => t!("git-changelist-rename"),
        MenuCommand::CommitChangelistDelete => t!("git-changelist-delete"),
        MenuCommand::CommitChangelistSetActive => t!("git-changelist-set-active"),
        MenuCommand::CommitChangelistMove(None) => t!("git-commit-group-changes"),
        MenuCommand::CommitChangelistMove(Some(_)) => "",
        MenuCommand::GitIgnore(_, kind) => kind.label(),
        MenuCommand::DiffCopyToLeft => t!("cmd-diff-copy-to-left"),
        MenuCommand::DiffCopyToRight => t!("cmd-diff-copy-to-right"),
        MenuCommand::GitRevertHunk => t!("menu-git-roll-back-change"),
        MenuCommand::FileHistory => t!("menu-git-file-history"),
        MenuCommand::LogCheckout => t!("menu-log-checkout"),
        MenuCommand::LogNewBranch => t!("menu-log-new-branch"),
        MenuCommand::LogNewWorktree => t!("menu-log-new-worktree"),
        MenuCommand::LogCherryPick => t!("menu-log-cherry-pick"),
        MenuCommand::LogRevert => t!("menu-log-revert"),
        MenuCommand::LogResetSoft => t!("menu-log-reset-soft"),
        MenuCommand::LogResetMixed => t!("menu-log-reset-mixed"),
        MenuCommand::LogResetHard => t!("menu-log-reset-hard"),
        MenuCommand::LogNewTag => t!("menu-log-new-tag"),
        MenuCommand::LogTag(op, _) => op.label(),
        MenuCommand::LogInteractiveRebase => t!("menu-log-interactive-rebase"),
        MenuCommand::LogReword => t!("menu-log-reword"),
        MenuCommand::LogFixup => t!("menu-log-fixup"),
        MenuCommand::LogSquashInto => t!("menu-log-squash-into"),
        MenuCommand::LogSquashCommits => t!("menu-log-squash-commits"),
        MenuCommand::LogCompareCommits => t!("menu-log-compare-commits"),
        MenuCommand::LogDropCommit => t!("menu-log-drop-commit"),
        MenuCommand::LogUndoCommit => t!("menu-log-undo-commit"),
        MenuCommand::LogPushUpTo => t!("menu-log-push-up-to"),
        MenuCommand::LogGoToChild => t!("menu-log-go-to-child"),
        MenuCommand::LogGoToParent => t!("menu-log-go-to-parent"),
        MenuCommand::RebaseAction(action) => crate::app::git::rebase::action_label(action),
        MenuCommand::LogCopyOid => t!("menu-log-copy-oid"),
        MenuCommand::LogCopyShortOid => t!("menu-log-copy-short-oid"),
        MenuCommand::LogGoTo => t!("menu-log-go-to"),
        MenuCommand::LogCompareWorktree => t!("menu-log-compare-worktree"),
        MenuCommand::LogCompareRevision => t!("menu-log-compare-revision"),
        MenuCommand::LogShowRefs => t!("menu-log-show-refs"),
        MenuCommand::LogShowInLog => t!("menu-log-show-in-log"),
        MenuCommand::LogCopyMessage => t!("menu-log-copy-message"),
        MenuCommand::LogCopyPatch => t!("menu-log-copy-patch"),
        MenuCommand::LogOpenInBrowser => t!("git-open-in-browser"),
        MenuCommand::LogCopyWebLink => t!("git-copy-web-link"),
        MenuCommand::LogCompareWithLocal => t!("menu-log-compare-with-local"),
        MenuCommand::LogRestoreFile => t!("menu-log-restore-file"),
        MenuCommand::ToggleBlame => t!("menu-git-blame"),
        MenuCommand::MergeBlame(_) => t!("menu-git-blame"),
        MenuCommand::GitStash => t!("menu-git-stash"),
        MenuCommand::CommitRun => t!("git-commit-button"),
        MenuCommand::CommitDiscardAll => t!("menu-commit-discard-all"),
        MenuCommand::CommitDiscardChecked => t!("menu-commit-discard-checked"),
        MenuCommand::CommitCheckAll(true) => t!("menu-commit-check-all"),
        MenuCommand::CommitCheckAll(false) => t!("menu-commit-uncheck-all"),
        MenuCommand::CommitTree => t!("menu-commit-tree"),
        MenuCommand::CommitList => t!("menu-commit-list"),
        MenuCommand::CommitChangeList => t!("menu-commit-change-list"),
        MenuCommand::CommitSortBy(sort) => match sort {
            crate::app::CommitSort::Path => t!("menu-commit-sort-path"),
            crate::app::CommitSort::Name => t!("menu-commit-sort-name"),
            crate::app::CommitSort::Status => t!("menu-commit-sort-status"),
        },
        MenuCommand::CommitAllRepositories => t!("menu-commit-all-repositories"),
        MenuCommand::CommitStagingArea => t!("menu-commit-staging-area"),
        MenuCommand::CommitExpandAll => t!("menu-commit-expand-all"),
        MenuCommand::CommitCollapseAll => t!("menu-commit-collapse-all"),
        MenuCommand::GitShowOutput => t!("menu-git-show-output"),
        MenuCommand::CommitUndo => t!("menu-commit-undo"),
        MenuCommand::CommitCopyOid => t!("menu-log-copy-oid"),
        MenuCommand::CommitPush => t!("menu-commit-and-push"),
        MenuCommand::CommitSync => t!("menu-commit-and-sync"),
        MenuCommand::CommitAmend => t!("menu-commit-amend"),
        MenuCommand::CommitSignOff => t!("menu-commit-sign-off"),
        MenuCommand::CommitCheckTodo => t!("menu-commit-check-todo"),
        MenuCommand::CommitReformat => t!("menu-commit-reformat"),
        MenuCommand::CommitFix => t!("cmd-fix"),
        MenuCommand::CommitMessage(_) | MenuCommand::CommitCoAuthor(_) => "",
        MenuCommand::CommitNoVerify => t!("menu-commit-no-verify"),
        MenuCommand::TreeRefresh => t!("workspace-tree-tool-refresh"),
        MenuCommand::TreeCollapseAll => t!("menu-tree-collapse-all"),
        MenuCommand::ToggleOpenEditors => t!("workspace-open-editors"),
        MenuCommand::ToggleOutlineSection => t!("workspace-outline-title"),
        MenuCommand::TreeLocate => t!("menu-tree-locate"),
        MenuCommand::TreeFilter => t!("menu-tree-filter"),
        MenuCommand::SelectAll => t!("cmd-select-all"),
        MenuCommand::RevealSource => t!("menu-reveal-source"),
        MenuCommand::MarkdownLineNumbers => t!("menu-markdown-line-numbers"),
        MenuCommand::TerminalFind => t!("cmd-find"),
        MenuCommand::TerminalClear => t!("menu-terminal-clear"),
        MenuCommand::TerminalMaximize => t!("menu-terminal-maximize"),
        MenuCommand::NewTerminal => t!("cmd-new-terminal"),
        MenuCommand::NewUntitled => t!("cmd-new-file"),
        MenuCommand::OpenFile => t!("cmd-open-file"),
        MenuCommand::ClearSearchHistory => t!("workspace-find-history-clear"),
        MenuCommand::EmptySearchHistory => t!("workspace-find-history-empty"),
        MenuCommand::NewEditorTerminal => t!("cmd-new-terminal"),
        MenuCommand::NewSshTerminal => t!("cmd-new-ssh-terminal"),
        MenuCommand::SplitTerminal(None) => t!("cmd-split-terminal"),
        MenuCommand::SplitTerminal(Some(Axis::Row)) => t!("cmd-split-terminal-right"),
        MenuCommand::SplitTerminal(Some(Axis::Column)) => t!("cmd-split-terminal-down"),
        MenuCommand::MoveTerminalRight => t!("menu-terminal-move-right"),
        MenuCommand::MoveTerminalDown => t!("menu-terminal-move-down"),
        MenuCommand::MoveTerminalToDock(true) => t!("menu-terminal-move-to-right-panel"),
        MenuCommand::MoveTerminalToDock(false) => t!("menu-terminal-move-to-bottom-panel"),
        MenuCommand::MoveTerminalToEditor => t!("terminal-move-to-editor"),
        MenuCommand::MoveTerminalToPanel => t!("terminal-move-to-panel"),
        MenuCommand::RenameTerminal => t!("cmd-rename-file"),
        MenuCommand::CloseTerminal => t!("menu-terminal-close"),
        MenuCommand::CloseOtherTerminals => t!("cmd-close-other-tabs"),
        MenuCommand::CopyCommand => t!("menu-terminal-copy-command"),
        MenuCommand::CopyOutput => t!("menu-terminal-copy-output"),
        MenuCommand::Rerun => t!("menu-terminal-rerun"),
        MenuCommand::ReplaceResult(true) => t!("cmd-replace-all"),
        MenuCommand::ReplaceResult(false) => t!("cmd-replace"),
        MenuCommand::DismissResult => t!("menu-search-dismiss"),
        MenuCommand::CopyAllSearchResults => t!("workspace-search-tool-copy-all"),
        MenuCommand::OpenSearchInEditor => t!("workspace-search-tool-open-in-editor"),
        MenuCommand::Table(op) => match op {
            "row-above" => t!("menu-table-insert-row-above"),
            "row" => t!("menu-table-insert-row-below"),
            "column-left" => t!("menu-table-insert-column-left"),
            "column" => t!("menu-table-insert-column-right"),
            "delete-row" => t!("preview-table-delete-row"),
            "delete-column" => t!("preview-table-delete-column"),
            "left" => t!("menu-table-align-left"),
            "center" => t!("menu-table-align-center"),
            "right" => t!("menu-table-align-right"),
            "delete" => t!("preview-table-delete"),
            _ => "",
        },
        MenuCommand::GitStashOp(op, _) => op.label(),
        MenuCommand::GitDropAllStashes => t!("git-stash-drop-all"),
        MenuCommand::LogSince(0) => t!("menu-log-all-dates"),
        MenuCommand::LogColumn(column) => column.label(),
        MenuCommand::LogFirstParent => t!("git-log-first-parent"),
        MenuCommand::LogSince(_) | MenuCommand::FormRemote(_) => "",
        MenuCommand::GitAbort => t!("git-operation-abort"),
        MenuCommand::GitBranch(op, _) => op.label(),
        MenuCommand::Language(i) | MenuCommand::SkipOnSave(i) => {
            winc_syntax::languages().get(i).map_or("", |l| l.name)
        }
        MenuCommand::BracketGuides(_, i) => winc_config::BracketGuides::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::bracket_guides_label(choice)),
        MenuCommand::Whitespace(i) => winc_config::RenderWhitespace::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::whitespace_label(choice)),
        MenuCommand::VimClipboard(i) => winc_config::VimClipboard::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::vim_clipboard_label(choice)),
        MenuCommand::VimKeyOwner(vim) => winc_layout::vim_key_owner_label(vim),
        MenuCommand::OpenWorktree(i) => winc_config::WorktreeOpen::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::open_worktree_label(choice)),
        MenuCommand::StartupView(i) => winc_config::StartupView::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::startup_view_label(choice)),
        MenuCommand::PullMode(i) => winc_config::PullMode::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::pull_mode_label(choice)),
        MenuCommand::AiProtocol(i) => {
            (winc_config::AiProtocol::ALL.get(i)).map_or("", |&choice| choice.name())
        }
        MenuCommand::LogPlacement(i) => winc_config::LogPlacement::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::log_placement_label(choice)),
        MenuCommand::SearchStyle(i) => winc_config::SearchStyle::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::search_style_label(choice)),
        MenuCommand::OpenFolderIn(i) => winc_layout::OPEN_FOLDER_CHOICES
            .get(i)
            .map_or("", |&choice| winc_layout::open_folder_label(choice)),
        MenuCommand::DropFolder(i) => winc_config::FolderDrop::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::drop_folder_label(choice)),
        MenuCommand::TreeSortOrder(i) => winc_config::TreeSortOrder::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::tree_sort_order_label(choice)),
        MenuCommand::AutoSave(i) => winc_config::AutoSave::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::auto_save_label(choice)),
        MenuCommand::PathSeparator(i) => winc_config::PathSeparator::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::path_separator_label(choice)),
        MenuCommand::CursorStyle(i) => winc_config::CursorStyle::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::cursor_style_label(choice)),
        MenuCommand::SmoothCaret(i) => winc_config::SmoothCaret::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::smooth_caret_label(choice)),
        MenuCommand::Locale(_) => "",
        MenuCommand::FontDefault => t!("settings-font-default"),
        MenuCommand::Font(i) | MenuCommand::FallbackFont(i) => cpui_render::installed_fonts()
            .get(i)
            .map_or("", |family| family.name.as_str()),
        MenuCommand::NewWindow => t!("cmd-new-window"),
        MenuCommand::MoreRecent => t!("workspace-recent-more"),
        MenuCommand::BackgroundChoose => t!("settings-background-choose"),
        MenuCommand::BackgroundNone => t!("settings-background-none"),
        MenuCommand::CommitPromptEdit => t!("settings-ai-commit-prompt-edit"),
        MenuCommand::CommitPromptReset => t!("settings-reset"),
        MenuCommand::PastePlain => t!("menu-paste-plain"),
        MenuCommand::OpenImage => t!("menu-open-image"),
        MenuCommand::CopyImage => t!("menu-copy-image"),
        MenuCommand::CopyLinkText => t!("menu-copy-link-text"),
        MenuCommand::CopyLinkUrl => t!("menu-copy-link-url"),
        MenuCommand::ImageWidth(percent) => match percent {
            25 => "25%",
            50 => "50%",
            75 => "75%",
            100 => "100%",
            _ => t!("menu-image-original-size"),
        },
        MenuCommand::TextWidth(i) => winc_config::TextWidth::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::text_width_label(choice)),
        MenuCommand::BackgroundFit(i) => winc_config::BackgroundFit::ALL
            .get(i)
            .map_or("", |&choice| winc_layout::background_fit_label(choice)),
        MenuCommand::OpenFolder => t!("cmd-open-folder"),
        MenuCommand::OpenWslFolder(i) => crate::system::wsl_distributions()
            .get(i)
            .map_or("", String::as_str),
        MenuCommand::RemoteConnect => t!("workspace-remote-menu"),
        MenuCommand::RemoteHost(i) => (crate::app::remote::hosts().get(i))
            .copied()
            .unwrap_or_default(),
        MenuCommand::RemoteOther => t!("workspace-remote-other"),
        MenuCommand::RemoteDisconnect => t!("workspace-remote-disconnect"),
        MenuCommand::CloseFolder => t!("cmd-close-folder"),
        MenuCommand::CloseProject => t!("menu-close-project"),
        MenuCommand::Cut => t!("cmd-cut"),
        MenuCommand::Copy => t!("cmd-copy"),
        MenuCommand::CopyMarkdown => t!("menu-copy-markdown"),
        MenuCommand::Paste => t!("cmd-paste"),
        MenuCommand::ForwardPort => t!("workspace-port-forward"),
        MenuCommand::PortOpen(_) => t!("workspace-port-open"),
        MenuCommand::PortCopy(_) => t!("workspace-port-copy"),
        MenuCommand::PortStop(_) => t!("workspace-port-stop"),
        MenuCommand::PortRetry(_) => t!("workspace-port-retry"),
        MenuCommand::PortForget(_) => t!("workspace-port-forget"),
        MenuCommand::GoToDefinition => t!("cmd-go-to-definition"),
        MenuCommand::GoToDefinitionBeside => t!("cmd-go-to-definition-beside"),
        MenuCommand::LspNavigate(kind) => navigation_action(kind).title(),
        MenuCommand::OpenLink => t!("cmd-open-link"),
        MenuCommand::FindReferences => t!("cmd-find-references"),
        MenuCommand::FindInFiles => t!("cmd-find-in-files"),
        MenuCommand::AddBookmark => t!("menu-add-bookmark"),
        MenuCommand::RemoveBookmark => t!("menu-remove-bookmark"),
        MenuCommand::ToggleBreakpoint => t!("cmd-toggle-breakpoint"),
        MenuCommand::ListBookmarks => t!("cmd-list-bookmarks"),
        MenuCommand::Format => t!("cmd-format"),
        MenuCommand::CompareWithClipboard => t!("menu-compare-with-clipboard"),
        MenuCommand::CompareSelectionWithClipboard => {
            t!("menu-compare-selection-with-clipboard")
        }
        MenuCommand::CompareWithSaved => t!("menu-compare-with-saved"),
        MenuCommand::CompareWithBranch => t!("menu-compare-with-branch"),
        MenuCommand::CompareWithPrevious => t!("menu-compare-with-previous"),
        MenuCommand::CompareWithActive => t!("menu-compare-with-active-tab"),
        MenuCommand::FormatSelection => t!("cmd-format-selection"),
        MenuCommand::Fix => t!("cmd-fix"),
        MenuCommand::ToolAuto => t!("format-tool-auto"),
        MenuCommand::ToolPreset(i) => PRESETS.get(i).map_or("", |p| p.name),
        MenuCommand::ToolCustom => t!("format-tool-custom-command"),
        MenuCommand::ToolInstall => t!("format-install-link"),
        MenuCommand::ToolRemove => t!("format-tool-remove"),
        MenuCommand::ToolDisable => t!("format-tool-disable"),
        // 文字由 `App::lsp_server_label` 给出。
        MenuCommand::LspServerChoice(_) => "",
        MenuCommand::LspDefault => t!("settings-reset"),
        MenuCommand::LspAddServer => t!("settings-lsp-add-server"),
        MenuCommand::LspServerSettings => t!("settings-lsp-server-settings"),
        MenuCommand::HostUseGlobal => t!("settings-host-use-global"),
        MenuCommand::IndentUsingSpaces => t!("cmd-indent-using-spaces"),
        MenuCommand::IndentUsingTabs => t!("cmd-indent-using-tabs"),
        MenuCommand::IndentSize(n) => ["1", "2", "3", "4", "5", "6", "7", "8"]
            .get(n.wrapping_sub(1))
            .copied()
            .unwrap_or(""),
        MenuCommand::ConvertToSpaces => t!("cmd-convert-indentation-to-spaces"),
        MenuCommand::ConvertToTabs => t!("cmd-convert-indentation-to-tabs"),
        MenuCommand::DetectIndentation => t!("cmd-detect-indentation"),
        MenuCommand::LineEnding(eol) => eol.label(),
        MenuCommand::ReopenEncoding(i) | MenuCommand::SaveEncoding(i) => {
            CHOICES.get(i).map_or("", |(_, label)| label)
        }
        MenuCommand::ReopenHex => t!("editor-encoding-hex"),
        MenuCommand::HexCopyText => t!("menu-hex-copy-text"),
        MenuCommand::HexGoTo => t!("menu-hex-go-to"),
        MenuCommand::UseLanguage(i) => winc_syntax::languages().get(i).map_or("", |l| l.name),
        MenuCommand::UsePlainText => winc_syntax::detect("").name,
        MenuCommand::SearchLanguage => t!("menu-search-language"),
        MenuCommand::DetectLanguage => t!("menu-detect-language"),
        // 块菜单的各项：标题随目标类型而定。
        MenuCommand::MarkdownBlock(op) => op.label(),
    }
}
