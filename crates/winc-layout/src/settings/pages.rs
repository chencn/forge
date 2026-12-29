//! 设置的分类：各页的标题、每页分组列出的设置项，以及每个设置项所在的页。

use std::sync::OnceLock;

use super::*;

static SHELL_TYPES_AVAILABLE: OnceLock<fn() -> bool> = OnceLock::new();

/// 注册判断 Windows「关联文件类型」设置项是否可用的回调。
pub fn set_shell_types_available(check: fn() -> bool) {
    let _ = SHELL_TYPES_AVAILABLE.set(check);
}

fn shell_types_available() -> bool {
    SHELL_TYPES_AVAILABLE.get().is_some_and(|check| check())
}

/// 设置的一个分类，对应左侧分类栏中的一项和右侧的一页。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsPage {
    /// 通用：界面语言、启动、窗口、保存、最近打开、网络代理、系统集成和设置文件。
    #[default]
    General,
    /// 外观：主题、界面字体、界面的组成部分和背景图片。
    Appearance,
    /// 编辑器：编辑区的字体、文本、显示、括号、光标、自动配对、新建文件的语言和 Vim 模式。
    Editor,
    /// 文件：标签页、文件树、路径与过滤、大纲和在文件中查找。
    Files,
    /// Markdown：预览的版式、渲染和侧边辅助，写作辅助、粘贴图片和 LaTeX 程序。
    Markdown,
    /// 格式化：保存时的格式化和修复，以及各语言的工具命令。
    Format,
    /// 语言服务器：自动启动，以及各语言使用的服务器和检查结果。
    LanguageServices,
    /// 插件：已安装的插件及其权限。
    Plugins,
    /// Git：Git 模块的选项，以及生成提交信息所用的模型服务，模块关闭时不列出。
    Git,
    /// 终端：默认 shell、面板位置、字体、字号、字重和终端行为。
    Terminal,
    /// 调试：各调试适配器在本机的命令；模块关闭时不列出。
    Debug,
    /// 远程：SSH 远程的选项；模块关闭时不列出。
    Remote,
    /// 模块：可选模块的开关。
    Modules,
    /// 快捷键：只列出键位，不含设置项，整页由 [`KeysLayout`] 单独布局。
    Keys,
    /// 关于：版本、更新和相关链接。
    About,
}

/// 各可选模块是否开启：决定分类栏列出哪些页。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Modules {
    /// Git 模块是否开启。
    pub git: bool,
    /// 终端模块是否开启。
    pub terminal: bool,
    /// 远程模块是否开启。
    pub remote: bool,
    /// 插件模块是否开启。
    pub plugins: bool,
    /// 是否有插件提供语言服务器。
    pub lsp: bool,
    /// 是否有插件提供调试适配器。
    pub debug: bool,
}

impl SettingsPage {
    /// 全部分类，顺序与分类栏从上到下的顺序一致。
    pub const ALL: [SettingsPage; 15] = [
        SettingsPage::General,
        SettingsPage::Appearance,
        SettingsPage::Editor,
        SettingsPage::Files,
        SettingsPage::Markdown,
        SettingsPage::Format,
        SettingsPage::LanguageServices,
        SettingsPage::Git,
        SettingsPage::Terminal,
        SettingsPage::Debug,
        SettingsPage::Remote,
        SettingsPage::Plugins,
        SettingsPage::Modules,
        SettingsPage::Keys,
        SettingsPage::About,
    ];

    /// 返回分类栏列出的分类，顺序同 [`Self::ALL`]，不含已关闭的模块的页。没有插件提供语言服务器
    /// 或调试适配器时不列出对应的页。
    pub fn listed(modules: Modules) -> impl Iterator<Item = SettingsPage> {
        Self::ALL.into_iter().filter(move |&page| match page {
            SettingsPage::Git => modules.git,
            SettingsPage::Terminal => modules.terminal,
            // 调试在终端中运行程序。
            SettingsPage::Debug => modules.terminal && modules.debug,
            SettingsPage::LanguageServices => modules.lsp,
            SettingsPage::Remote => modules.remote,
            SettingsPage::Plugins => modules.plugins,
            _ => true,
        })
    }

    /// 返回分类的稳定持久化键名，用于记住上次停留的分类页。
    pub fn key(self) -> &'static str {
        match self {
            SettingsPage::General => "general",
            SettingsPage::Appearance => "appearance",
            SettingsPage::Editor => "editor",
            SettingsPage::Files => "files",
            SettingsPage::Markdown => "markdown",
            SettingsPage::Format => "format",
            SettingsPage::LanguageServices => "languageServices",
            SettingsPage::Git => "git",
            SettingsPage::Terminal => "terminal",
            SettingsPage::Debug => "debug",
            SettingsPage::Remote => "remote",
            SettingsPage::Plugins => "plugins",
            SettingsPage::Modules => "modules",
            SettingsPage::Keys => "keys",
            SettingsPage::About => "about",
        }
    }

    /// 按 [`Self::key`] 还原分类页；未知键名返回 `None`。
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|page| page.key() == key)
    }

    /// 返回分类的标题。
    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::General => t!("settings-page-general"),
            SettingsPage::Appearance => t!("settings-page-appearance"),
            SettingsPage::Editor => t!("settings-page-editor"),
            SettingsPage::Files => t!("settings-page-files"),
            SettingsPage::Markdown => t!("settings-page-markdown"),
            SettingsPage::Format => t!("settings-page-format"),
            SettingsPage::LanguageServices => t!("settings-page-language-services"),
            SettingsPage::Plugins => t!("settings-page-plugins"),
            SettingsPage::Git => t!("settings-page-git"),
            SettingsPage::Terminal => t!("settings-page-terminal"),
            SettingsPage::Debug => t!("settings-page-debug"),
            SettingsPage::Remote => t!("settings-page-remote"),
            SettingsPage::Modules => t!("settings-page-modules"),
            SettingsPage::Keys => t!("settings-page-keys"),
            SettingsPage::About => t!("settings-page-about"),
        }
    }

    /// 返回这一页的各组设置项，组内的项从上到下排列。
    ///
    /// 格式化页中每种语言占一行，Vim 分组下每个冲突的键占一行，由 `listed` 给出。
    pub fn sections(self, listed: &Listed) -> Vec<Section> {
        use Setting as S;
        let plain = |items: Vec<Setting>| Section { title: None, items };
        let group = |title: &'static str, items: Vec<Setting>| Section {
            title: Some(title),
            items,
        };
        match self {
            SettingsPage::Plugins => listed.plugin_sections(),
            SettingsPage::General => {
                // 「随最后一个窗口退出」只在 macOS 上列出：其他平台上关闭最后一个窗口总是退出。
                let mut window = vec![
                    S::RestoreWindow,
                    S::OpenFolderInNewWindow,
                    S::OpenFilesInNewWindow,
                    S::CloseWhenEmpty,
                    S::ConfirmClose,
                ];
                if cfg!(target_os = "macos") {
                    window.push(S::QuitOnLastWindowClose);
                }
                let mut sections = vec![
                    group(t!("settings-group-language"), vec![S::Language]),
                    group(
                        t!("settings-group-launch"),
                        vec![S::RestoreFolder, S::StartupView],
                    ),
                    group(t!("settings-group-window"), window),
                    group(
                        t!("settings-group-saving"),
                        vec![S::AutoSave, S::HotExit, S::CloseWithoutSaving],
                    ),
                    group(
                        t!("settings-group-recent"),
                        vec![S::RecordRecentFolders, S::RecordRecentFiles],
                    ),
                    group(
                        t!("settings-group-network"),
                        vec![S::Proxy, S::ProxyGit, S::ProxyAi],
                    ),
                ];
                // 只在 Windows 上列出；各文件类型的登记由安装程序写在当前用户之下时才能改。
                if cfg!(windows) {
                    let mut items = vec![S::ExplorerMenu];
                    if shell_types_available() {
                        items.push(S::FileAssociations);
                    }
                    items.push(S::DefaultApps);
                    sections.push(group(t!("settings-group-integration"), items));
                }
                sections.push(group(
                    t!("settings-group-settings-file"),
                    vec![
                        S::OpenConfig,
                        S::OpenProjectConfig,
                        S::ExportSettings,
                        S::ImportSettings,
                    ],
                ));
                sections
            }
            SettingsPage::Appearance => {
                let mut interface = vec![S::Zoom, S::StatusBar, S::Animations];
                if cfg!(any(windows, target_os = "macos")) {
                    interface.push(S::SmoothScrolling);
                }
                interface.push(S::MouseWheelSpeed);
                if !cfg!(target_os = "macos") {
                    interface.push(S::SystemTitleBar);
                }
                vec![
                    group(t!("settings-group-theme"), {
                        let mut rows = vec![S::Theme, S::ImportTheme];
                        if let Some(replace) = listed.theme_import {
                            rows.extend([S::ThemePreview, S::SaveTheme]);
                            if replace {
                                rows.push(S::ReplaceTheme);
                            }
                            rows.push(S::CancelTheme);
                        }
                        rows
                    }),
                    // 两组下面各有「新建主题」，以该组选中的主题为起点。
                    group(
                        t!("settings-light-theme"),
                        vec![S::LightTheme, S::NewTheme(false)],
                    ),
                    group(
                        t!("settings-dark-theme"),
                        vec![S::DarkTheme, S::NewTheme(true)],
                    ),
                    group(
                        t!("settings-group-font"),
                        vec![S::UiFont, S::UiSize, S::FontWeight],
                    ),
                    group(t!("settings-group-interface"), interface),
                    group(
                        t!("settings-group-background"),
                        vec![S::BackgroundImage, S::BackgroundFit, S::BackgroundOpacity],
                    ),
                ]
            }
            SettingsPage::Editor => vec![
                group(
                    t!("settings-group-font"),
                    vec![
                        S::EditorFont,
                        S::EditorSize,
                        S::EditorLineHeight,
                        S::EditorFontWeight,
                        S::EditorLigatures,
                        S::ItalicComments,
                        S::WheelZoom,
                    ],
                ),
                group(
                    t!("settings-group-text"),
                    vec![
                        S::TabWidth,
                        S::InsertSpaces,
                        S::WordWrap,
                        S::WholeLines,
                        S::AlignColumns,
                        S::DragAndDrop,
                        S::WordSeparators,
                    ],
                ),
                group(
                    t!("settings-group-display"),
                    vec![
                        S::LineNumbers,
                        S::EditorRulers,
                        S::Minimap,
                        S::StickyScroll,
                        S::UnsavedChanges,
                        S::RenderWhitespace,
                        S::RenderLineEndings,
                        S::RenderControlCharacters,
                        S::ColorDecorators,
                    ],
                ),
                group(
                    t!("settings-group-diagnostics"),
                    vec![S::InlineDiagnostics, S::HoverAbove, S::PreviewImagesOnHover],
                ),
                group(
                    t!("settings-group-brackets"),
                    vec![
                        S::BracketColorization,
                        S::IndentGuides,
                        S::BracketGuides,
                        S::BracketGuidesHorizontal,
                        S::HighlightActiveBracketPair,
                    ],
                ),
                group(
                    t!("settings-group-cursor"),
                    vec![S::CursorStyle, S::CursorBlinking, S::SmoothCaret],
                ),
                group(
                    t!("settings-group-auto-pair"),
                    AutoPair::ALL.into_iter().map(S::AutoPair).collect(),
                ),
                group(
                    t!("settings-group-new-files"),
                    vec![S::DefaultLanguage, S::DetectLanguageOnPaste],
                ),
                group(
                    t!("settings-group-vim"),
                    vec![
                        S::VimMode,
                        S::VimClipboard,
                        S::VimFindBar,
                        S::VimRelativeNumber,
                        S::VimYankHighlight,
                    ],
                ),
                // Vim 模式开着、有冲突的键时列出。
                group(
                    t!("settings-group-vim-keys"),
                    listed.vim_keys.iter().map(|&c| S::VimKey(c)).collect(),
                ),
            ]
            .into_iter()
            .filter(|section| !section.items.is_empty())
            .collect(),
            SettingsPage::Files => vec![
                group(
                    t!("settings-group-tabs"),
                    vec![
                        S::PreviewOnClick,
                        S::CloseTabOnDoubleClick,
                        S::RenameOnTabClick,
                        S::NewFileOnDoubleClick,
                        S::FullTabNames,
                        S::TabBarNavigation,
                        S::TabActionCloseVisibility,
                        S::MaxTabs,
                        S::HttpResponseBeside,
                        S::OpenPlacesBeside,
                    ],
                ),
                group(
                    t!("settings-group-tree"),
                    vec![
                        S::TreeSortOrder,
                        S::TreeDetails,
                        S::TreeStickyScroll,
                        S::TreeIndentGuides,
                        S::ExpandLongNames,
                        S::CompactFolders,
                        S::AutoReveal,
                        S::ConfirmDragAndDrop,
                    ],
                ),
                group(
                    t!("settings-group-paths"),
                    vec![
                        S::CopyPathSeparator,
                        S::CopyRelativePathSeparator,
                        S::FilesExclude,
                        S::DropFolder,
                    ],
                ),
                group(
                    t!("settings-group-outline"),
                    vec![S::Outline, S::OutlinePosition],
                ),
                group(t!("settings-group-find"), vec![S::FindInFiles]),
            ],
            SettingsPage::Markdown => vec![
                group(
                    t!("settings-group-font"),
                    vec![S::MarkdownFont, S::MarkdownSize],
                ),
                group(
                    t!("settings-group-layout"),
                    vec![S::TextWidth, S::MarkdownFitTables, S::SplitPreviewPosition],
                ),
                group(
                    t!("settings-group-rendering"),
                    vec![
                        S::MarkdownStrictBreaks,
                        S::MarkdownFrontVertical,
                        S::MarkdownNumberHeadings,
                        S::RemoteImages,
                    ],
                ),
                group(
                    t!("settings-group-side-aids"),
                    vec![S::MarkdownLineNumbers, S::MarkdownOutline, S::MarkdownDrag],
                ),
                group(
                    t!("settings-group-writing"),
                    vec![
                        S::MarkdownShortcuts,
                        S::MarkdownFocus,
                        S::MarkdownTypewriter,
                        S::MarkdownSelectionToolbar,
                    ],
                ),
                group(
                    t!("settings-group-images"),
                    vec![S::MarkdownImageFolder, S::MarkdownImageName],
                ),
                group(
                    t!("settings-group-latex"),
                    vec![S::LatexPath, S::LatexFocus],
                ),
            ],
            SettingsPage::Terminal => {
                let mut behavior = vec![
                    S::TerminalCopyOnSelect,
                    S::TerminalRightClick,
                    S::TerminalConfirmClose,
                    S::TerminalRestoreSession,
                    S::TerminalRestoreOutput,
                    S::TerminalApplicationPriority,
                ];
                // 其他平台的 Alt 一律视为 Meta，不列出该项。
                if cfg!(target_os = "macos") {
                    behavior.push(S::TerminalOptionAsMeta);
                }
                vec![
                    group(
                        t!("settings-group-shell"),
                        vec![S::TerminalShell, S::TerminalStartFolder],
                    ),
                    group(
                        t!("settings-group-terminal-integration"),
                        vec![
                            S::TerminalPrompt,
                            S::TerminalShellIntegration,
                            S::TerminalMarkErrors,
                            S::TerminalGitEditor,
                        ],
                    ),
                    group(
                        t!("settings-group-font"),
                        vec![
                            S::TerminalFont,
                            S::TerminalSize,
                            S::TerminalLineHeight,
                            S::TerminalFontWeight,
                        ],
                    ),
                    group(
                        t!("settings-group-cursor"),
                        vec![
                            S::TerminalTheme,
                            S::TerminalCursorStyle,
                            S::TerminalCursorBlinking,
                        ],
                    ),
                    group(
                        t!("settings-group-panel"),
                        vec![S::TerminalPosition, S::TerminalTabPosition],
                    ),
                    group(t!("settings-group-behavior"), behavior),
                ]
            }
            SettingsPage::Git => {
                let mut groups = vec![
                    group(
                        t!("settings-group-git-basics"),
                        vec![
                            S::GitPath,
                            S::GitOpenWorktree,
                            S::GitLogPlacement,
                            S::GitLogAllBranches,
                            S::GitScanDepth,
                            S::GitTrustAllRepositories,
                        ],
                    ),
                    group(
                        t!("settings-group-git-changes"),
                        vec![
                            S::GitStagingArea,
                            S::GitConfirmCommitAll,
                            S::GitTree,
                            S::GitLineCounts,
                            S::GitCommitHistory,
                        ],
                    ),
                    group(
                        t!("settings-group-diff"),
                        vec![
                            S::GitCombinedDiff,
                            S::DiffInline,
                            S::DiffAlign,
                            S::DiffCollapse,
                            S::DiffIndentHeuristic,
                            S::GitInlineBlame,
                            S::GitInlineBlameHoverDelay,
                        ],
                    ),
                    group(
                        t!("settings-group-remote"),
                        vec![
                            S::GitPullMode,
                            S::GitConfirmPush,
                            S::GitRememberCredentials,
                            S::GitAutoFetch,
                        ],
                    ),
                ];
                // 放在常用设置之后，避免已信任仓库较多时把「更改」「差异」「远程」挤到下方。
                if !listed.git_trusted_repos.is_empty() {
                    let mut rows: Vec<Setting> = (0..listed.git_trusted_repos.len())
                        .map(S::GitTrustedRepo)
                        .collect();
                    if listed.git_trusted_repos.len() >= 2 {
                        rows.push(S::GitClearTrustedRepos);
                    }
                    groups.push(group(t!("settings-group-git-trusted"), rows));
                }
                // 模型只用于生成提交信息，开启后再展开下方相关设置。
                let mut ai_rows = vec![S::GitGenerateCommitMessage];
                if listed.ai_commit_enabled {
                    ai_rows.push(S::AiCommitPrompt);
                }
                groups.push(group(t!("settings-group-ai-commit"), ai_rows));
                if listed.ai_commit_enabled {
                    let headers = listed.ai_headers.iter().map(|&name| S::AiHeader(name));
                    groups.extend([
                        group(
                            t!("settings-group-ai-api"),
                            vec![
                                S::AiBaseUrl,
                                S::AiApiKey,
                                S::AiProtocol,
                                S::AiModel,
                                S::AiReasoningEffort,
                                S::AiTimeout,
                                S::AiVerifyCertificate,
                            ],
                        ),
                        // 与语言服务器页相同：没有请求头时只有「添加请求头…」。
                        group(
                            t!("settings-group-ai-headers"),
                            headers.chain([S::AddAiHeader]).collect(),
                        ),
                    ]);
                }
                groups
            }
            SettingsPage::Remote => {
                let remote_env = listed.remote_env.iter().map(|&name| S::RemoteEnv(name));
                let mut sections = vec![
                    group(
                        t!("settings-group-sign-in"),
                        vec![S::RemoteRememberPasswords],
                    ),
                    group(t!("settings-group-git"), vec![S::RemoteGitIdentity]),
                    group(
                        t!("settings-group-remote-defaults"),
                        vec![S::RemoteServerDir],
                    ),
                    group(
                        t!("settings-group-remote-env"),
                        remote_env.chain([S::AddRemoteEnv]).collect(),
                    ),
                ];
                // 打开的目录在远端主机上时列出这台主机的设置，标题中写明主机。
                if let Some(host) = listed.remote_host {
                    let title = kept(&t!("settings-group-host", host = host));
                    let env = listed.host_env.iter().map(|&name| S::HostEnv(name));
                    sections.extend([
                        group(title, vec![S::HostShell, S::HostServerDir]),
                        group(
                            t!("settings-group-host-env"),
                            env.chain([S::AddHostEnv]).collect(),
                        ),
                    ]);
                }
                sections
            }
            SettingsPage::Debug => vec![group(
                t!("settings-group-debug-adapters"),
                (listed.debug_adapters.iter())
                    .map(|&name| S::DebugAdapter(name))
                    .collect(),
            )],
            SettingsPage::Modules => vec![plain(vec![
                S::GitModule,
                S::TerminalModule,
                S::RemoteModule,
                S::PluginsModule,
            ])],
            SettingsPage::Format => {
                let tools = |ids: &[&'static str], make: fn(&'static str) -> Setting, add| {
                    ids.iter().map(|&id| make(id)).chain([add]).collect()
                };
                // 打开的目录在远端主机上时，格式化命令按主机编辑，组标题写明主机。修复命令只有
                // 全局的设置。
                let format_title = match listed.remote_host {
                    Some(host) => kept(&t!("settings-section-format-tools-host", host = host)),
                    None => t!("settings-section-format-tools"),
                };
                vec![
                    group(
                        t!("settings-group-on-save"),
                        vec![
                            S::TrimTrailingWhitespace,
                            S::InsertFinalNewline,
                            S::FormatOnSave,
                            S::FixOnSave,
                            S::OrganizeImportsOnSave,
                            S::SkipOnSave,
                        ],
                    ),
                    // 没有列出的语言时只有「添加语言…」，直接跟在组标题下面。
                    group(
                        format_title,
                        tools(&listed.format, S::FormatCommand, S::AddLanguage),
                    ),
                    group(
                        t!("settings-section-fix-tools"),
                        tools(&listed.fix, S::FixCommand, S::AddFixLanguage),
                    ),
                ]
            }
            SettingsPage::LanguageServices => {
                let servers = listed.lsp.iter().map(|&(id, slot)| S::LspCommand(id, slot));
                // 与格式化页相同：远端主机上按主机编辑，组标题写明主机。
                let servers_title = match listed.remote_host {
                    Some(host) => kept(&t!("settings-section-lsp-servers-host", host = host)),
                    None => t!("settings-section-lsp-servers"),
                };
                let mut sections = vec![
                    plain(vec![
                        S::LspAutoStart,
                        S::LspInlayHints,
                        S::LspProblems,
                        S::LspInitializeTimeout,
                    ]),
                    group(servers_title, servers.collect()),
                ];
                sections.retain(|section| !section.items.is_empty());
                sections.extend(listed.plugin_lsp_sections());
                sections
            }
            SettingsPage::Keys => Vec::new(),
            SettingsPage::About => vec![
                plain(vec![S::Version]),
                group(
                    t!("settings-group-updates"),
                    vec![S::CheckUpdates, S::Updates],
                ),
                // 官网与仓库同址、仓库尚无 LICENSE，Website/License 两行暂不列出。
                group(
                    t!("settings-group-links"),
                    vec![
                        S::ReleaseNotes,
                        S::Repository,
                        S::Community,
                        S::Discord,
                        S::Sponsor,
                    ],
                ),
            ],
        }
    }

    /// 返回这一页的第一项；切换到这一页时选中第一项。
    pub fn first(self, listed: &Listed) -> Setting {
        match self {
            SettingsPage::Keys => Setting::KeySearch,
            SettingsPage::Plugins => Setting::PluginSearch,
            page => page.sections(listed)[0].items[0],
        }
    }
}

impl Setting {
    /// 返回该设置项所在的页。
    pub fn page(self) -> SettingsPage {
        use Setting as S;
        match self {
            S::Language
            | S::RestoreFolder
            | S::StartupView
            | S::RestoreWindow
            | S::OpenFolderInNewWindow
            | S::OpenFilesInNewWindow
            | S::RecordRecentFolders
            | S::RecordRecentFiles => SettingsPage::General,
            S::AutoSave
            | S::HotExit
            | S::CloseWithoutSaving
            | S::ConfirmClose
            | S::CloseWhenEmpty
            | S::QuitOnLastWindowClose => SettingsPage::General,
            S::Proxy | S::ProxyGit | S::ProxyAi => SettingsPage::General,
            S::CheckUpdates => SettingsPage::About,
            S::Theme | S::LightTheme | S::DarkTheme | S::UiFont | S::UiSize | S::FontWeight => {
                SettingsPage::Appearance
            }
            S::Zoom | S::StatusBar | S::Animations | S::SmoothScrolling | S::SystemTitleBar => {
                SettingsPage::Appearance
            }
            S::MouseWheelSpeed
            | S::BackgroundImage
            | S::BackgroundFit
            | S::BackgroundOpacity
            | S::NewTheme(_)
            | S::ImportTheme
            | S::ThemePreview
            | S::SaveTheme
            | S::ReplaceTheme
            | S::CancelTheme => SettingsPage::Appearance,
            S::EditorFont
            | S::EditorSize
            | S::EditorLineHeight
            | S::EditorFontWeight
            | S::TabWidth
            | S::InsertSpaces => SettingsPage::Editor,
            S::EditorLigatures | S::ItalicComments | S::WheelZoom => SettingsPage::Editor,
            S::LineNumbers | S::WordWrap | S::EditorRulers | S::WordSeparators => {
                SettingsPage::Editor
            }
            S::AlignColumns => SettingsPage::Editor,
            S::Minimap
            | S::StickyScroll
            | S::RenderWhitespace
            | S::RenderLineEndings
            | S::RenderControlCharacters => SettingsPage::Editor,
            S::BracketColorization
            | S::IndentGuides
            | S::BracketGuides
            | S::BracketGuidesHorizontal
            | S::HighlightActiveBracketPair => SettingsPage::Editor,
            S::UnsavedChanges | S::InlineDiagnostics | S::ColorDecorators => SettingsPage::Editor,
            S::HoverAbove | S::PreviewImagesOnHover => SettingsPage::Editor,
            S::WholeLines | S::CursorStyle | S::SmoothCaret => SettingsPage::Editor,
            S::CursorBlinking | S::DragAndDrop | S::AutoPair(_) => SettingsPage::Editor,
            S::FullTabNames
            | S::TabBarNavigation
            | S::TabActionCloseVisibility
            | S::CloseTabOnDoubleClick
            | S::RenameOnTabClick
            | S::NewFileOnDoubleClick
            | S::MaxTabs
            | S::HttpResponseBeside
            | S::OpenPlacesBeside => SettingsPage::Files,
            S::DefaultLanguage | S::DetectLanguageOnPaste | S::VimMode | S::VimClipboard => {
                SettingsPage::Editor
            }
            S::VimFindBar | S::VimRelativeNumber => SettingsPage::Editor,
            S::VimYankHighlight | S::VimKey(_) => SettingsPage::Editor,
            S::PreviewOnClick
            | S::DropFolder
            | S::TreeSortOrder
            | S::TreeDetails
            | S::TreeStickyScroll
            | S::TreeIndentGuides
            | S::ExpandLongNames
            | S::FilesExclude
            | S::CompactFolders
            | S::ConfirmDragAndDrop
            | S::CopyPathSeparator
            | S::CopyRelativePathSeparator
            | S::Outline
            | S::OutlinePosition
            | S::FindInFiles => SettingsPage::Files,
            S::AutoReveal => SettingsPage::Files,
            S::MarkdownFont
            | S::MarkdownSize
            | S::TextWidth
            | S::MarkdownFitTables
            | S::MarkdownLineNumbers
            | S::MarkdownStrictBreaks
            | S::MarkdownFrontVertical
            | S::MarkdownOutline
            | S::MarkdownNumberHeadings
            | S::MarkdownDrag => SettingsPage::Markdown,
            S::RemoteImages | S::MarkdownShortcuts | S::MarkdownFocus | S::MarkdownTypewriter => {
                SettingsPage::Markdown
            }
            S::MarkdownSelectionToolbar
            | S::LatexPath
            | S::LatexFocus
            | S::SplitPreviewPosition => SettingsPage::Markdown,
            S::MarkdownImageFolder | S::MarkdownImageName => SettingsPage::Markdown,
            S::TrimTrailingWhitespace | S::InsertFinalNewline => SettingsPage::Format,
            S::FormatOnSave | S::FixOnSave | S::SkipOnSave | S::FormatCommand(_) => {
                SettingsPage::Format
            }
            S::OrganizeImportsOnSave => SettingsPage::Format,
            S::FixCommand(_) | S::AddLanguage | S::AddFixLanguage => SettingsPage::Format,
            S::LspAutoStart
            | S::LspInlayHints
            | S::LspProblems
            | S::LspInitializeTimeout
            | S::LspCommand(..) => SettingsPage::LanguageServices,
            S::PluginValue(_, _, _, page) => page,
            S::TerminalShell | S::TerminalPosition | S::TerminalTabPosition | S::TerminalFont => {
                SettingsPage::Terminal
            }
            S::TerminalSize
            | S::TerminalLineHeight
            | S::TerminalFontWeight
            | S::TerminalCopyOnSelect => SettingsPage::Terminal,
            S::TerminalRightClick
            | S::TerminalTheme
            | S::TerminalCursorStyle
            | S::TerminalCursorBlinking => SettingsPage::Terminal,
            S::TerminalConfirmClose
            | S::TerminalStartFolder
            | S::TerminalPrompt
            | S::TerminalShellIntegration
            | S::TerminalMarkErrors
            | S::TerminalGitEditor => SettingsPage::Terminal,
            S::TerminalRestoreSession
            | S::TerminalRestoreOutput
            | S::TerminalApplicationPriority
            | S::TerminalOptionAsMeta => SettingsPage::Terminal,
            S::GitPath
            | S::GitOpenWorktree
            | S::GitLogPlacement
            | S::GitStagingArea
            | S::GitConfirmCommitAll
            | S::GitTree
            | S::DiffInline
            | S::DiffAlign
            | S::DiffCollapse
            | S::DiffIndentHeuristic => SettingsPage::Git,
            S::GitCombinedDiff | S::GitScanDepth => SettingsPage::Git,
            S::GitInlineBlame
            | S::GitInlineBlameHoverDelay
            | S::GitPullMode
            | S::GitConfirmPush
            | S::GitAutoFetch
            | S::GitLogAllBranches => SettingsPage::Git,
            S::GitCommitHistory | S::GitLineCounts => SettingsPage::Git,
            S::GitRememberCredentials
            | S::GitTrustAllRepositories
            | S::GitTrustedRepo(_)
            | S::GitClearTrustedRepos => SettingsPage::Git,
            S::GitGenerateCommitMessage
            | S::AiBaseUrl
            | S::AiApiKey
            | S::AiProtocol
            | S::AiModel
            | S::AiReasoningEffort
            | S::AiCommitPrompt
            | S::AiTimeout
            | S::AiVerifyCertificate
            | S::AiHeader(_)
            | S::AddAiHeader => SettingsPage::Git,
            S::ExplorerMenu | S::FileAssociations | S::DefaultApps => SettingsPage::General,
            S::OpenConfig | S::OpenProjectConfig | S::ExportSettings | S::ImportSettings => {
                SettingsPage::General
            }
            S::InstallPlugin
            | S::PluginSearch
            | S::PluginCategory
            | S::PluginUpdateAll
            | S::PluginCheckUpdates
            | S::GithubToken
            | S::Plugin(_)
            | S::PluginHeader(_)
            | S::PluginActions(_)
            | S::PluginBreadcrumb
            | S::PluginReset(..)
            | S::PluginResetAll(_)
            | S::PluginGlobalScope
            | S::PluginOwnSettings(_)
            | S::PluginProject
            | S::PluginProblem(..)
            | S::PluginRequired(..)
            | S::PluginDetails(_)
            | S::PluginProvides(_)
            | S::PluginRun(..)
            | S::PluginLog(_)
            | S::PluginShown(..)
            | S::PluginFilePage(..)
            | S::PluginRememberedEmpty(_)
            | S::PluginRememberedValue(..)
            | S::PluginEditInputs(_)
            | S::PluginForgetInputs(_)
            | S::PluginKeysNote(_)
            | S::PluginShownNote
            | S::PluginKey(..)
            | S::PluginsEmpty
            | S::PluginStarter
            | S::CommunityLoad
            | S::CommunityRefresh
            | S::CommunityStatus
            | S::CommunityRetry
            | S::CommunityPlugin(_) => SettingsPage::Plugins,
            S::GitModule | S::TerminalModule | S::RemoteModule | S::PluginsModule => {
                SettingsPage::Modules
            }
            S::DebugAdapter(_) => SettingsPage::Debug,
            S::RemoteRememberPasswords | S::RemoteGitIdentity => SettingsPage::Remote,
            S::RemoteServerDir
            | S::RemoteEnv(_)
            | S::AddRemoteEnv
            | S::HostShell
            | S::HostServerDir
            | S::HostEnv(_)
            | S::AddHostEnv => SettingsPage::Remote,
            S::Version | S::Updates | S::ReleaseNotes | S::Website | S::Repository => {
                SettingsPage::About
            }
            S::Community | S::Discord | S::Sponsor | S::License => SettingsPage::About,
            S::Keymap | S::KeyMatches | S::KeySearch => SettingsPage::Keys,
        }
    }
}

/// 返回搜索 `query` 时正文列出的各组：每页中名称或说明含有 `query` 的设置项
/// （[`Setting::matches`]）合为一组，以页名为标题，页名或组标题含有 `query` 时是该页或该组的
/// 全部设置项。
pub fn search_sections(query: &str, listed: &Listed, modules: Modules) -> Vec<Section> {
    let query = query.trim().to_lowercase();
    let query = query.as_str();
    let named = move |title: &str| title.to_lowercase().contains(query);
    let found = SettingsPage::listed(modules).map(|page| {
        let whole = named(page.title());
        let items: Vec<Setting> = if page == SettingsPage::Keys {
            let keymap = (whole || Setting::Keymap.matches(query)).then_some(Setting::Keymap);
            let commands = (winc_keymap::count_matches(query) > 0).then_some(Setting::KeyMatches);
            keymap.into_iter().chain(commands).collect()
        } else if page == SettingsPage::Plugins {
            listed.search_plugins(whole, named)
        } else {
            let items = page.sections(listed).into_iter().flat_map(|section| {
                let whole = whole || section.title.is_some_and(named);
                (section.items.into_iter())
                    .filter(|s| s.control() != SettingControl::Action)
                    // 插件模块开启时，插件的设置在插件页的结果中列出。
                    .filter(move |s| !(modules.plugins && matches!(s, Setting::PluginValue(..))))
                    .filter(move |s| {
                        let value = listed.plugin_value(*s);
                        whole
                            || s.matches(query)
                            || listed.names_server(*s, query)
                            || value.is_some_and(|v| named(&v.title) || named(&v.description))
                    })
            });
            items.collect()
        };
        Section {
            title: Some(page.title()),
            items,
        }
    });
    found.filter(|s| !s.items.is_empty()).collect()
}
