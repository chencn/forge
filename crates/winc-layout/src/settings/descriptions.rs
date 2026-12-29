//! 设置项名称下方的说明文字。

use super::*;

impl Setting {
    /// 返回名称下方的说明文字，没有说明时返回 `None`。
    ///
    /// 格式化命令的说明随状态变化，不在此处给出。终端模块的说明含开关终端的快捷键，按当前系统和
    pub fn description(self) -> Option<Cow<'static, str>> {
        if self == Setting::TerminalModule {
            let text = match winc_keymap::shortcut(winc_keymap::Action::ToggleTerminal) {
                Some(key) => Cow::Owned(t!("settings-terminal-module-desc-key", key = key)),
                None => Cow::Borrowed(t!("settings-terminal-module-desc")),
            };
            return Some(text);
        }
        // 冲突的键：说明它在编辑区对应的命令。
        if let Setting::VimKey(c) = self {
            let stroke = winc_keymap::Stroke {
                key: winc_keymap::KeyCode::Char(c),
                mods: winc_keymap::Mods::CTRL,
            };
            let binding = winc_keymap::editor_binding(stroke)?;
            let action = binding.action.title();
            return Some(Cow::Owned(t!("settings-vim-key-desc", action = action)));
        }
        let text = match self {
            Setting::SystemTitleBar => Some(t!("settings-system-title-bar-desc")),
            Setting::Zoom => Some(t!("settings-ui-zoom-desc")),
            Setting::AutoSave => Some(t!("settings-auto-save-desc")),
            Setting::HotExit => Some(t!("settings-hot-exit-desc")),
            Setting::CloseWithoutSaving => Some(t!("settings-close-without-saving-desc")),
            Setting::ConfirmClose => Some(t!("settings-confirm-close-desc")),
            Setting::QuitOnLastWindowClose => Some(t!("settings-quit-on-last-window-close-desc")),
            Setting::CloseWhenEmpty => Some(t!("settings-close-when-empty-desc")),
            Setting::RestoreFolder => Some(t!("settings-restore-folder-desc")),
            Setting::StartupView => Some(t!("settings-startup-view-desc")),
            Setting::CopyPathSeparator => Some(t!("settings-copy-path-separator-desc")),
            Setting::CopyRelativePathSeparator => {
                Some(t!("settings-copy-relative-path-separator-desc"))
            }
            Setting::RecordRecentFolders => Some(t!("settings-record-recent-folders-desc")),
            Setting::RecordRecentFiles => Some(t!("settings-record-recent-files-desc")),
            Setting::DefaultLanguage => Some(t!("settings-default-language-desc")),
            Setting::DetectLanguageOnPaste => Some(t!("settings-detect-language-on-paste-desc")),
            Setting::DragAndDrop => Some(t!("settings-drag-and-drop-desc")),
            Setting::AutoPair(pair) => Some(auto_pair_desc(pair)),
            Setting::DropFolder => Some(t!("settings-drop-folder-desc")),
            Setting::FindInFiles => Some(t!("settings-find-in-files-desc")),
            Setting::StickyScroll => Some(t!("settings-sticky-scroll-desc")),
            Setting::VimMode => Some(t!("settings-vim-mode-desc")),
            Setting::VimClipboard => Some(t!("settings-vim-clipboard-desc")),
            Setting::VimRelativeNumber => Some(t!("settings-vim-relative-number-desc")),
            Setting::VimFindBar => Some(t!("settings-vim-find-bar-desc")),
            Setting::VimYankHighlight => Some(t!("settings-vim-yank-highlight-desc")),
            Setting::InsertSpaces => Some(t!("settings-insert-spaces-desc")),
            Setting::WordWrap => Some(t!("settings-word-wrap-desc")),
            Setting::AlignColumns => Some(t!("settings-align-columns-desc")),
            Setting::WholeLines => Some(t!("settings-whole-lines-desc")),
            Setting::Outline => Some(t!("settings-outline-desc")),
            Setting::OutlinePosition => Some(t!("settings-outline-position-desc")),
            Setting::CompactFolders => Some(t!("settings-compact-folders-desc")),
            Setting::TreeSortOrder => Some(t!("settings-tree-sort-order-desc")),
            Setting::TreeDetails => Some(t!("settings-tree-details-desc")),
            Setting::TreeStickyScroll => Some(t!("settings-tree-sticky-scroll-desc")),
            Setting::TreeIndentGuides => Some(t!("settings-tree-indent-guides-desc")),
            Setting::ExpandLongNames => Some(t!("settings-expand-long-names-desc")),
            Setting::FilesExclude => Some(t!("settings-files-exclude-desc")),
            Setting::AutoReveal => Some(t!("settings-auto-reveal-desc")),
            Setting::ConfirmDragAndDrop => Some(t!("settings-confirm-drag-and-drop-desc")),
            Setting::PreviewOnClick => Some(t!("settings-preview-on-click-desc")),
            Setting::Minimap => Some(t!("settings-minimap-desc")),
            Setting::UnsavedChanges => Some(t!("settings-unsaved-changes-desc")),
            Setting::RenderLineEndings => Some(t!("settings-render-line-endings-desc")),
            Setting::RenderControlCharacters => Some(t!("settings-render-control-characters-desc")),
            Setting::ColorDecorators => Some(t!("settings-color-decorators-desc")),
            Setting::InlineDiagnostics => Some(t!("settings-inline-diagnostics-desc")),
            Setting::HoverAbove => Some(t!("settings-hover-above-desc")),
            Setting::PreviewImagesOnHover => Some(t!("settings-preview-images-on-hover-desc")),
            Setting::EditorLigatures => Some(t!("settings-editor-ligatures-desc")),
            Setting::ItalicComments => Some(t!("settings-italic-comments-desc")),
            Setting::WheelZoom => Some(t!("settings-wheel-zoom-desc")),
            Setting::HttpResponseBeside => Some(t!("settings-http-response-beside-desc")),
            Setting::OpenPlacesBeside => Some(t!("settings-open-places-beside-desc")),
            Setting::MaxTabs => Some(t!("settings-max-tabs-desc")),
            Setting::LineNumbers => Some(t!("settings-line-numbers-desc")),
            Setting::DiffInline => Some(t!("settings-diff-inline-desc")),
            Setting::DiffAlign => Some(t!("settings-diff-align-desc")),
            Setting::DiffCollapse => Some(t!("settings-diff-collapse-desc")),
            Setting::DiffIndentHeuristic => Some(t!("settings-diff-indent-heuristic-desc")),
            Setting::RenderWhitespace => Some(t!("settings-render-whitespace-desc")),
            Setting::BracketColorization => Some(t!("settings-bracket-colorization-desc")),
            Setting::IndentGuides => Some(t!("settings-indent-guides-desc")),
            Setting::BracketGuides => Some(t!("settings-bracket-guides-desc")),
            Setting::BracketGuidesHorizontal => Some(t!("settings-bracket-guides-horizontal-desc")),
            Setting::HighlightActiveBracketPair => {
                Some(t!("settings-highlight-active-bracket-pair-desc"))
            }
            Setting::EditorRulers => Some(t!("settings-editor-rulers-desc")),
            Setting::WordSeparators => Some(t!("settings-editor-word-separators-desc")),
            Setting::StatusBar => Some(t!("settings-status-bar-desc")),
            Setting::FullTabNames => Some(t!("settings-full-tab-names-desc")),
            Setting::TabBarNavigation => Some(t!("settings-tab-bar-navigation-desc")),
            Setting::TabActionCloseVisibility => {
                Some(t!("settings-tab-action-close-visibility-desc"))
            }
            Setting::CloseTabOnDoubleClick => Some(t!("settings-close-tab-on-double-click-desc")),
            Setting::RenameOnTabClick => Some(t!("settings-rename-on-tab-click-desc")),
            Setting::NewFileOnDoubleClick => Some(t!("settings-new-file-on-double-click-desc")),
            Setting::RestoreWindow => Some(t!("settings-restore-window-desc")),
            Setting::OpenFolderInNewWindow => Some(t!("settings-open-folder-in-new-window-desc")),
            Setting::OpenFilesInNewWindow => Some(t!("settings-open-files-in-new-window-desc")),
            Setting::Animations => Some(t!("settings-animations-desc")),
            Setting::SmoothScrolling => Some(t!("settings-smooth-scrolling-desc")),
            Setting::MouseWheelSpeed => Some(t!("settings-mouse-wheel-speed-desc")),
            Setting::BackgroundImage => Some(t!("settings-background-image-desc")),
            Setting::BackgroundFit => Some(t!("settings-background-fit-desc")),
            Setting::BackgroundOpacity => Some(t!("settings-background-opacity-desc")),
            Setting::RemoteImages => Some(t!("settings-remote-images-desc")),
            Setting::CursorStyle => Some(t!("settings-cursor-style-desc")),
            Setting::CursorBlinking => Some(t!("settings-cursor-blinking-desc")),
            Setting::SmoothCaret => Some(t!("settings-smooth-caret-desc")),
            Setting::TextWidth => Some(t!("settings-text-width-desc")),
            Setting::MarkdownFitTables => Some(t!("settings-markdown-fit-tables-desc")),
            Setting::SplitPreviewPosition => Some(t!("settings-split-preview-position-desc")),
            Setting::MarkdownLineNumbers => Some(t!("settings-markdown-line-numbers-desc")),
            Setting::MarkdownStrictBreaks => Some(t!("settings-markdown-strict-breaks-desc")),
            Setting::MarkdownFrontVertical => Some(t!("settings-markdown-front-vertical-desc")),
            Setting::MarkdownOutline => Some(t!("settings-markdown-outline-desc")),
            Setting::MarkdownNumberHeadings => Some(t!("settings-markdown-number-headings-desc")),
            Setting::MarkdownDrag => Some(t!("settings-markdown-drag-desc")),
            Setting::MarkdownShortcuts => Some(t!("settings-markdown-shortcuts-desc")),
            Setting::MarkdownFocus => Some(t!("settings-markdown-focus-desc")),
            Setting::MarkdownTypewriter => Some(t!("settings-markdown-typewriter-desc")),
            Setting::MarkdownSelectionToolbar => {
                Some(t!("settings-markdown-selection-toolbar-desc"))
            }
            Setting::MarkdownImageFolder => Some(t!("settings-markdown-image-folder-desc")),
            Setting::MarkdownImageName => Some(t!("settings-markdown-image-name-desc")),
            Setting::CheckUpdates => Some(t!("settings-check-updates-desc")),
            // 绘制时换成当前的更新状态（`UpdateState`）。
            Setting::Updates => Some(t!("settings-updates-off")),
            Setting::Keymap => Some(t!("settings-keys-keymap-description")),
            Setting::KeyMatches => Some(t!("settings-key-matches-desc")),
            Setting::TrimTrailingWhitespace => Some(t!("settings-trim-trailing-whitespace-desc")),
            Setting::InsertFinalNewline => Some(t!("settings-insert-final-newline-desc")),
            Setting::FormatOnSave => Some(t!("settings-format-on-save-desc")),
            Setting::FixOnSave => Some(t!("settings-fix-on-save-desc")),
            Setting::OrganizeImportsOnSave => Some(t!("settings-organize-imports-on-save-desc")),
            Setting::SkipOnSave => Some(t!("settings-skip-on-save-desc")),
            Setting::LspAutoStart => Some(t!("settings-lsp-auto-start-desc")),
            Setting::LspInlayHints => Some(t!("settings-lsp-inlay-hints-desc")),
            Setting::LspProblems => Some(t!("settings-lsp-problems-desc")),
            Setting::LspInitializeTimeout => Some(t!("settings-lsp-initialize-timeout-desc")),
            Setting::GitModule => Some(t!("settings-git-module-desc")),
            Setting::RemoteModule => Some(t!("settings-remote-module-desc")),
            Setting::PluginsModule => Some(t!("settings-plugins-module-desc")),
            Setting::RemoteGitIdentity => Some(t!("settings-remote-git-identity-desc")),
            Setting::RemoteServerDir => Some(t!("settings-remote-server-dir-desc")),
            Setting::HostShell => Some(t!("settings-host-shell-desc")),
            Setting::HostServerDir => Some(t!("settings-host-server-dir-desc")),
            Setting::PluginOwnSettings(_) => Some(t!("settings-plugin-own-desc")),
            Setting::PluginCheckUpdates => Some(t!("settings-plugin-check-updates-desc")),
            Setting::GithubToken => Some(t!("settings-plugin-github-token-desc")),
            Setting::Plugin(_) => Some(""),
            Setting::RemoteRememberPasswords => Some(t!("settings-remote-remember-passwords-desc")),
            Setting::ExplorerMenu => Some(t!("settings-explorer-menu-desc")),
            Setting::FileAssociations => Some(t!("settings-file-associations-desc")),
            Setting::DefaultApps => Some(t!("settings-default-apps-desc")),
            Setting::OpenConfig => Some(t!("settings-open-config-desc")),
            Setting::OpenProjectConfig => Some(t!("settings-open-project-config-desc")),
            Setting::ExportSettings => Some(t!("settings-export-desc")),
            Setting::ImportSettings => Some(t!("settings-import-desc")),
            Setting::GitConfirmPush => Some(t!("settings-git-confirm-push-desc")),
            Setting::GitRememberCredentials => Some(t!("settings-git-remember-credentials-desc")),
            Setting::GitTrustAllRepositories => Some(t!("settings-git-trust-all-desc")),
            Setting::Proxy => Some(t!("settings-proxy-desc")),
            Setting::ProxyGit => Some(t!("settings-proxy-git-desc")),
            Setting::ProxyAi => Some(t!("settings-proxy-ai-desc")),
            Setting::GitInlineBlame => Some(t!("settings-git-inline-blame-desc")),
            Setting::GitInlineBlameHoverDelay => {
                Some(t!("settings-git-inline-blame-hover-delay-desc"))
            }
            Setting::GitCommitHistory => Some(t!("settings-git-commit-history-desc")),
            Setting::GitLineCounts => Some(t!("settings-git-line-counts-desc")),
            Setting::GitAutoFetch => Some(t!("settings-git-auto-fetch-desc")),
            Setting::GitLogAllBranches => Some(t!("settings-git-log-all-branches-desc")),
            Setting::GitTree => Some(t!("settings-git-tree-desc")),
            Setting::GitStagingArea => Some(t!("settings-git-staging-area-desc")),
            Setting::GitConfirmCommitAll => Some(t!("settings-git-confirm-commit-all-desc")),
            Setting::GitCombinedDiff => Some(t!("settings-git-combined-diff-desc")),
            Setting::GitOpenWorktree => Some(t!("settings-git-open-worktree-desc")),
            Setting::GitLogPlacement => Some(t!("settings-git-log-placement-desc")),
            Setting::GitScanDepth => Some(t!("settings-git-scan-depth-desc")),
            Setting::GitPullMode => Some(t!("settings-git-pull-desc")),
            Setting::GitPath => Some(t!("settings-git-path-desc")),
            Setting::GitGenerateCommitMessage => {
                Some(t!("settings-git-generate-commit-message-desc"))
            }
            Setting::AiBaseUrl => Some(t!("settings-ai-base-url-desc")),
            Setting::AiApiKey => Some(t!("settings-ai-api-key-desc")),
            Setting::AiProtocol => Some(t!("settings-ai-protocol-desc")),
            Setting::AiModel => Some(t!("settings-ai-model-desc")),
            Setting::AiReasoningEffort => Some(t!("settings-ai-effort-desc")),
            Setting::AiCommitPrompt => Some(t!("settings-ai-commit-prompt-desc")),
            Setting::AiTimeout => Some(t!("settings-ai-timeout-desc")),
            Setting::TerminalStartFolder => Some(t!("settings-terminal-start-folder-desc")),
            Setting::AiVerifyCertificate => Some(t!("settings-ai-verify-certificate-desc")),
            Setting::LatexPath => Some(t!("settings-latex-path-desc")),
            Setting::LatexFocus => Some(t!("settings-latex-focus-desc")),
            Setting::TerminalShell => Some(t!("settings-terminal-shell-desc")),
            Setting::TerminalCursorStyle => Some(t!("settings-terminal-cursor-style-desc")),
            Setting::TerminalTheme => Some(t!("settings-terminal-theme-desc")),
            Setting::TerminalCursorBlinking => Some(t!("settings-terminal-cursor-blinking-desc")),
            Setting::TerminalCopyOnSelect => Some(t!("settings-terminal-copy-on-select-desc")),
            Setting::TerminalRightClick => Some(t!("settings-terminal-right-click-desc")),
            Setting::TerminalConfirmClose => Some(t!("settings-terminal-confirm-close-desc")),
            Setting::TerminalRestoreSession => Some(t!("settings-terminal-restore-session-desc")),
            Setting::TerminalRestoreOutput => Some(t!("settings-terminal-restore-output-desc")),
            Setting::TerminalPrompt => Some(t!("settings-terminal-prompt-desc")),
            Setting::TerminalGitEditor => Some(t!("settings-terminal-git-editor-desc")),
            Setting::TerminalShellIntegration => {
                Some(t!("settings-terminal-shell-integration-desc"))
            }
            Setting::TerminalMarkErrors => Some(t!("settings-terminal-mark-errors-desc")),
            Setting::TerminalOptionAsMeta => Some(t!("settings-terminal-option-as-meta-desc")),
            Setting::TerminalApplicationPriority => {
                Some(t!("settings-terminal-application-priority-desc"))
            }
            _ => None,
        };
        text.map(Cow::Borrowed)
    }
}
