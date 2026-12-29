//! 命令：显示名、英文名、分组、所属模块、能否在差异和终端里执行，以及是否在命令面板中列出。

use super::*;

mod english;
mod group;
mod list;
mod pinyin;
mod title;

pub use list::ACTIONS;

/// 可以用快捷键或命令面板执行的命令。
///
/// 变体按所属分组（[`Group`]）依次排列；各命令的显示名见 [`Action::title`] 和 [`Action::english`]。
#[allow(missing_docs)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    ShowCommands,
    QuickOpen,
    GoToSymbol,
    GoToLine,
    GoToDefinition,
    /// 在旁边窗格转到光标处符号的定义。
    GoToDefinitionBeside,
    /// 转到光标处符号的实现，只由语言服务器查找。
    GoToImplementation,
    /// 转到光标处符号的父级类型或接口，只由语言服务器查找。
    GoToSupertypes,
    /// 转到光标处符号的声明。
    GoToDeclaration,
    /// 转到光标处符号的类型定义。
    GoToTypeDefinition,
    /// 在 C/C++/Objective-C 头文件与源文件之间切换。
    SwitchHeaderSource,
    /// 切换到同一目录中与当前文件主名相同的文件。
    GoToRelatedFile,
    OpenLink,
    FindReferences,
    GoBack,
    GoForward,
    /// 显示近期跳转历史浮窗（借鉴 IDEA Recent Locations）。
    JumpHistory,
    Settings,
    ExportSettings,
    /// 打开全局配置文件（`config.json`）。
    OpenConfigFile,
    /// 打开或新建当前项目的配置文件（`.winc/config.json`）。
    OpenProjectConfigFile,
    ImportSettings,
    ReleaseNotes,
    RecentNotices,
    KeyboardShortcuts,
    RecordKeys,
    /// 新建插件：填写标识、名称和位置后生成插件目录，并登记为开发插件。
    NewPlugin,
    /// 新建代码插件：同新建插件，生成带页面和 Python 主进程的插件目录。
    NewCodePlugin,
    /// 打开当前语言的用户片段文件，文件不存在时新建。
    EditSnippets,
    /// 打开当前语言的项目片段文件，文件不存在时新建。
    EditProjectSnippets,

    NewFile,
    /// 在当前文件或选中项所在目录中新建文件。
    NewFileInCurrentFolder,
    /// 在当前工作区根目录中新建文件。
    NewFileInRoot,
    NewWindow,
    /// 从磁盘重新加载：重新扫描打开的目录，按磁盘核对已打开的文档，重启中断的监视。
    ReloadFromDisk,
    OpenFile,
    OpenFolder,
    /// 选择 WSL 发行版中的目录并打开（仅 Windows 且已安装发行版时可用）。
    OpenWslFolder,
    /// 把一个目录加为窗口的附加目录。
    AddFolder,
    /// 把窗口中的目录另存为项目文件。
    SaveProjectAs,
    /// 选择项目文件并打开。
    OpenProject,
    RemoteConnect,
    RemoteDisconnect,
    /// 把打开的目录所在主机上的一个端口转发到本机。
    RemoteForwardPort,
    OpenRecent,
    /// 清空最近列表。
    ClearRecent,
    /// 列出本窗口在当前目录中最近打开过的文件。
    OpenRecentFile,
    Save,
    /// 保存当前文档，这一次不做保存时的格式化、修复和整理。
    SaveWithoutFormatting,
    SaveAs,
    /// 依次保存所有有未保存修改的文档，未命名的逐个选择保存位置。
    SaveAll,
    CloseTab,
    CloseOtherTabs,
    CloseAllTabs,
    /// 固定或取消固定当前标签。
    TogglePinTab,
    ReopenClosed,
    NextTab,
    PreviousTab,
    FocusTab1,
    FocusTab2,
    FocusTab3,
    FocusTab4,
    FocusTab5,
    FocusTab6,
    FocusTab7,
    FocusTab8,
    FocusTab9,
    /// 切到当前窗格的最后一个标签页。
    SelectLastTab,
    /// 按最近使用的顺序切换标签页（见 `App::switch_tab`）。
    SwitchTab,
    /// 按最近使用的顺序反向切换标签页。
    SwitchTabBack,
    SplitRight,
    SplitDown,
    MoveToSplitRight,
    MoveToSplitDown,
    /// 把当前标签（多选时为选中的各个）连同未保存的修改移到新窗口。
    MoveToNewWindow,
    /// 在新窗口中打开当前标签（多选时为选中的各个）的副本，保留原窗口中的标签。
    CopyToNewWindow,
    /// 将选中的标签移到另一个已打开的窗口。
    MoveToOtherWindow,
    Unsplit,
    NextPane,
    PreviousPane,
    /// 切换是否展开前台窗格（见 `App::toggle_expanded_pane`）。
    ToggleExpandedPane,
    CloseFolder,
    CloseWindow,
    CopyPath,
    CopyRelativePath,
    /// 复制当前文件（焦点在文件树、搜索结果时为选中的那一项）的文件名。
    CopyFileName,
    /// 将文件树中选中的文件或目录复制为提示词。
    CopyAsPrompt,
    CopyReference,
    CopyAbsoluteReference,
    RevealInFinder,
    CopyActivePath,
    CopyKeyPath,
    RevealActiveFile,
    RevealActiveInTree,
    OpenInTerminal,
    /// 退出后再次启动，恢复上次的目录、标签和未保存的内容。
    Restart,
    Quit,

    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
    ToggleComment,
    ToggleBlockComment,
    /// Markdown 中切换粗体（`**`）。
    MarkdownBold,
    /// Markdown 中切换斜体（`*`）。
    MarkdownItalic,
    /// Markdown 中切换行内代码（`` ` ``）。
    MarkdownCode,
    /// Markdown 中切换删除线（`~~`）。
    MarkdownStrikethrough,
    /// Markdown 中切换高亮（`==`）。
    MarkdownHighlight,
    /// Markdown 中设为一级标题；已经是时改回正文。
    MarkdownHeading1,
    /// Markdown 中设为二级标题。
    MarkdownHeading2,
    /// Markdown 中设为三级标题。
    MarkdownHeading3,
    /// Markdown 中设为四级标题。
    MarkdownHeading4,
    /// Markdown 中设为五级标题。
    MarkdownHeading5,
    /// Markdown 中设为六级标题。
    MarkdownHeading6,
    /// Markdown 中标题改回正文。
    MarkdownParagraph,
    /// Markdown 中选中的各行加上或去掉一层引用。
    MarkdownQuote,
    /// Markdown 中选中的各行改为有序列表，或去掉列表记号。
    MarkdownOrderedList,
    /// Markdown 中选中的各行改为无序列表，或去掉列表记号。
    MarkdownBulletList,
    /// Markdown 中切换当前行或选中各行的任务勾选框，没有勾选框的行加上未勾选的勾选框。
    MarkdownToggleTask,
    /// Markdown 中把选中的各行放进代码块，或插入一个空的代码块。
    MarkdownCodeBlock,
    /// Markdown 中把选中的各行放进公式块，或插入一个空的公式块。
    MarkdownMathBlock,
    /// Markdown 中插入两列的表格。
    MarkdownTable,
    /// Markdown 中把选中的文字做成链接；剪贴板里是网址时作为地址。
    MarkdownLink,
    /// Markdown 中插入图片；选中的文字作为替代文字。
    MarkdownImage,
    /// Markdown 中切换专注模式。
    MarkdownFocusMode,
    /// LaTeX 中切换专注模式。
    LatexFocusMode,
    /// Markdown 中切换打字机模式。
    MarkdownTypewriterMode,
    /// Markdown 中粘贴为纯文本。
    MarkdownPastePlain,
    DeleteLine,
    DeleteAllLeft,
    /// 与方向键、`Home` `End`、`⌫` `⌦` 相同的命令：macOS 上两套方案按各自编辑器的默认键位绑定
    /// `⌃` 字母键（见 `winc_app::app::App::press_editor_key`）。
    CursorLeft,
    CursorRight,
    CursorUp,
    CursorDown,
    CursorHome,
    CursorEnd,
    /// 光标移到这一行的第 0 列、末尾：不按折行分段，也不停在首个非空白字符处。
    CursorLineStart,
    CursorLineEnd,
    /// 光标移到上一个、下一个段落边界（空行或只含空白的行），以及扩展选区的两个方向。
    CursorParagraphUp,
    CursorParagraphDown,
    SelectParagraphUp,
    SelectParagraphDown,
    DeleteLeft,
    DeleteRight,
    DeleteAllRight,
    /// 剪切光标到行尾的文字；光标在行尾时剪切换行符。
    CutToLineEnd,
    TransposeLetters,
    /// 在光标处换行，光标留在原处。
    InsertLineBreak,
    InsertLineBelow,
    InsertLineAbove,
    /// 把光标所在行滚到编辑区中间。
    ScrollToCenter,
    /// 编辑区向上滚动一行，光标不动。
    ScrollLineUp,
    /// 编辑区向下滚动一行，光标不动。
    ScrollLineDown,
    IndentLines,
    OutdentLines,
    MoveLinesUp,
    MoveLinesDown,
    CopyLinesUp,
    CopyLinesDown,
    /// 重复选中的文字，没有选区时向下复制整行。
    DuplicateLineOrSelection,
    JoinLines,
    ExpandSelection,
    ShrinkSelection,
    SelectLine,
    AddCursorAbove,
    AddCursorBelow,
    AddNextOccurrence,
    SkipToNextOccurrence,
    SelectAllOccurrences,
    RemoveSecondaryCursors,
    AddCursorsToLineEnds,
    CursorUndo,
    CursorRedo,
    ColumnSelectUp,
    ColumnSelectDown,
    ColumnSelectLeft,
    ColumnSelectRight,
    JumpToBracket,
    TransformToUppercase,
    TransformToLowercase,
    /// 切换选中文本或光标所在词的大小写。
    TransformToggleCase,
    TransformToTitlecase,
    SortLinesAscending,
    SortLinesDescending,
    /// 删除重复行，每组相同的行保留第一行。选区覆盖多行时处理这些行，否则处理整个文件。
    RemoveDuplicateLines,
    /// 删除空行和只含空白的行，处理的范围同 [`Action::RemoveDuplicateLines`]。
    RemoveBlankLines,
    TrimTrailingWhitespace,
    /// 把 `\uXXXX` 转义换成字符，或把 ASCII 以外的字符写成转义；没有选区时转换整个文件。
    UnescapeUnicode,
    EscapeUnicode,
    /// 美化 JSON：转换选区；没有选区时转换整个文件（文件是一个 JSON 值时），
    /// 或光标所在行中包住光标的 JSON。
    PrettyPrintJson,
    /// 压缩 JSON，转换的范围同 [`Action::PrettyPrintJson`]。
    MinifyJson,
    IndentUsingSpaces,
    IndentUsingTabs,
    ConvertIndentationToSpaces,
    ConvertIndentationToTabs,
    DetectIndentation,
    ChangeEndOfLine,
    ChangeLanguageMode,
    /// 插入代码片段。
    InsertSnippet,
    Fold,
    Unfold,
    ToggleFold,
    FoldRecursively,
    UnfoldRecursively,
    FoldAll,
    UnfoldAll,
    FoldLevel1,
    FoldLevel2,
    FoldLevel3,
    FoldLevel4,
    FoldLevel5,
    FoldLevel6,
    FoldLevel7,
    ToggleBookmark,
    NextBookmark,
    PreviousBookmark,
    ListBookmarks,
    ClearBookmarks,
    Format,
    FormatSelection,
    Fix,
    /// 把当前文档（有选区时是选中部分）与剪贴板中的文字比较。
    CompareWithClipboard,
    /// 把当前文档与磁盘上已保存的版本比较。
    CompareWithSaved,

    Find,
    Replace,
    FindNext,
    FindPrevious,
    HighlightWord,
    ClearWordHighlights,
    ReplaceOne,
    ReplaceAll,
    SelectAllMatches,
    ToggleCase,
    ToggleWord,
    ToggleRegex,
    FilterLines,
    FindInFiles,
    OpenSearchDialog,
    ReplaceInFiles,
    ReplaceAllInFiles,
    NextResult,
    PreviousResult,

    RenameFile,
    DeleteFile,
    DeleteFilePermanently,
    OpenSelected,
    PreviewSelected,
    FindInFolder,
    /// 折叠文件树中的所有已展开目录。
    CollapseAllFolders,

    ToggleSidebar,
    FocusSidebar,
    ShowFiles,
    ShowOutline,
    /// 显示或隐藏问题面板。
    ToggleProblems,
    /// 在浏览器中打开当前网页文件。
    OpenInBrowser,
    IncreaseFontSize,
    DecreaseFontSize,
    ResetFontSize,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    /// 进入或退出窗口全屏。
    ToggleFullScreen,
    /// 切换当前窗口是否置顶。
    ToggleAlwaysOnTop,
    ThemeAuto,
    ThemeLight,
    ThemeDark,
    ToggleStickyScroll,
    /// 开启或关闭 Vim 模式。
    ToggleVimMode,
    ToggleWordWrap,
    /// 显示或隐藏编辑区右侧的缩略图。
    ToggleMinimap,
    /// 显示或隐藏行号。
    ToggleLineNumbers,
    /// 显示或隐藏状态栏。
    ToggleStatusBar,
    /// 全部显示或不显示空白符。
    ToggleWhitespace,
    TogglePreview,
    ShowPreviewSource,
    ShowPreviewSplit,
    ShowPreviewOnly,
    /// 选择当前文档的预览提供者。
    PreviewWith,
    /// 在预览中定位源文档的插入点。
    RevealInPreview,
    /// 返回预览位置对应的源代码。
    GoToSource,
    /// 把当前标签设为只读或恢复为可以编辑。
    ToggleReadOnly,
    /// 把窗口里的全部标签设为只读或恢复。
    ToggleReadOnlyAll,
    /// 启动当前文档的语言服务器。
    LspStart,
    /// 停止当前文档的语言服务器。
    LspStop,
    /// 重启当前文档的语言服务器。
    LspRestart,
    /// 跳到当前文档的下一处诊断。
    LspNextProblem,
    /// 跳到当前文档的上一处诊断。
    LspPreviousProblem,
    /// 显示光标处的语言服务器说明。
    LspHover,
    /// 请求语言服务器补全。
    LspComplete,
    /// 显示光标处的代码操作。
    LspCodeActions,
    /// 重命名光标处的符号。
    LspRename,
    NextDifference,
    PreviousDifference,
    /// 两个文件的比较中：把光标处的一段改动复制到左侧的文件。
    DiffCopyToLeft,
    /// 两个文件的比较中：把光标处的一段改动复制到右侧的文件。
    DiffCopyToRight,
    /// 差异里的下一个文件。
    NextDiffFile,
    /// 差异里的上一个文件。
    PreviousDiffFile,
    /// 切换差异的单栏显示和并排显示。
    ToggleDiffLayout,
    /// 打开差异对应的工作区文件，定位到当前查看的位置。
    DiffOpenSource,
    GitShowChanges,
    /// 打开「未提交的更改」标签：所有未提交的更改按文件依次排在一个标签里。
    GitShowAllChanges,
    /// 点击提交视图中的文件时是否在「未提交的更改」标签中查看（`git.combinedDiff`）。
    GitToggleCombinedDiff,
    /// 更改列表：显示选中文件的差异，焦点移到差异上。
    ChangesShowDiff,
    /// 更改列表：在编辑区打开选中的文件。
    ChangesOpenSource,
    /// 更改列表：回滚选中的文件（先确认）。
    ChangesRollback,
    GitShowLog,
    GitGoToRevision,
    /// 日志：编辑选中提交的说明。
    GitRewordCommit,
    /// 日志：转到选中提交的子提交。
    GitGoToChildCommit,
    /// 日志：转到选中提交的父提交（合并提交是第一个父提交）。
    GitGoToParentCommit,
    /// 日志：刷新提交日志、分支、工作树与未提交的更改。
    GitRefreshLog,
    /// 在只读标签中打开 Git 操作的输出。
    GitShowOutput,
    /// 用设置的模型生成提交信息；正在生成时取消。
    GitGenerateCommitMessage,
    /// 克隆仓库。
    GitClone,
    /// 在当前目录中初始化仓库。
    GitInit,
    /// 打开提交视图并展开位置选择器。
    GitSwitchRepository,
    GitAddRepository,
    GitSwitchWorktree,
    GitNewWorktree,
    /// 展开分支选择器（提交视图里从分支行，否则从状态栏）。
    GitSwitchBranch,
    /// 打开新建分支的对话框（从当前分支）。
    GitNewBranch,
    /// 选择一个分支合并到当前分支。
    GitMergeBranch,
    /// 获取远程仓库的更新。
    GitFetch,
    /// 拉取当前分支的上游。
    GitPull,
    /// 拉取当前分支的上游并变基。
    GitPullRebase,
    /// 打开拉取对话框：选远程和分支拉取到当前分支。
    GitPullFrom,
    /// 推送当前分支（没有上游时推上去并设为上游）。
    GitPush,
    /// 打开推送对话框：选远程和目标分支推送。
    GitPushTo,
    /// 和上游同步：先拉取再推送。
    GitSync,
    /// 储藏工作区里的更改（输入说明）。
    GitStash,
    /// 把全部更改加入暂存区，未跟踪的文件除外。
    GitStageAll,
    /// 把暂存区中的全部内容移出暂存区。
    GitUnstageAll,
    /// 把当前文件的更改加入暂存区。
    GitStageFile,
    GitFileHistory,
    /// 将当前文件与指定分支或标签中的版本比较。
    GitCompareWithBranch,
    /// 将当前文件与上一版本比较。
    GitCompareWithPrevious,
    /// 当前文件中选中的几行的历史。
    GitSelectionHistory,
    GitBlame,
    ShowCommit,
    /// 打开提交视图并聚焦改动文件列表。
    GitFocusChanges,
    GitRevertChange,
    ToggleTerminal,
    /// 显示或隐藏终端面板，与焦点位置无关。
    ToggleTerminalPanel,
    /// 展开或收起另一侧的停靠面板。
    ToggleOtherTerminalPanel,
    /// 启用终端模块；模块关闭时列出，使内置终端可以从命令面板找到。
    EnableTerminal,
    /// 运行当前选中的配置；运行中时重新运行。
    RunConfiguration,
    /// 在终端中运行当前标签的文件（见 `App::run_active_file`）。
    RunCurrentFile,
    /// 选择运行按钮和新建的终端使用的 Python 解释器（见 `App::open_python_picker`）。
    SelectPythonInterpreter,
    /// 停止当前选中的配置。
    StopConfiguration,
    /// 打开运行配置文件。
    EditRunConfigurations,
    /// 开始调试，程序停下时继续运行（见 `App::start_debugging`）。
    StartDebugging,
    /// 结束调试。
    StopDebugging,
    /// 结束调试后以同一个配置重新开始。
    RestartDebugging,
    /// 暂停正在调试的程序。
    PauseDebugging,
    /// 单步跳过。
    StepOver,
    /// 单步进入。
    StepInto,
    /// 单步跳出。
    StepOut,
    /// 切换光标所在行的断点。
    ToggleBreakpoint,
    /// 在辅助栏中显示调试面板。
    ShowDebugPanel,
    /// 发送 `.http` 文件中光标所在的请求（见 `App::send_http_request`）。
    SendHttpRequest,
    ClearTerminal,
    /// 复制终端的选区。
    TerminalCopy,
    /// 把剪贴板粘贴到终端（见 `App::terminal_paste`）。
    TerminalPaste,
    NewTerminal,
    /// 在当前编辑器窗格新建终端，不打开终端面板（见 `App::new_editor_terminal`）。
    NewEditorTerminal,
    /// 选一台 SSH 主机，在其上新建终端，不打开远端目录（见 `App::open_terminal_host_picker`）。
    NewSshTerminal,
    CloseTerminal,
    NextTerminal,
    PreviousTerminal,
    SplitTerminal,
    SplitTerminalRight,
    SplitTerminalDown,
    /// 终端：把正在看的标签移到正在用的一栏后面新加的一栏（见 `App::move_terminal_to_new_group`）。
    MoveTerminalToGroup,
    /// 将终端标签移到另一侧的停靠面板。
    MoveTerminalToOtherDock,
    /// 把当前终端标签移到编辑区，保留运行中的程序。
    MoveTerminalToEditor,
    /// 把编辑区中的终端标签移回终端面板。
    MoveTerminalToPanel,
    NextTerminalPane,
    PreviousTerminalPane,
    FocusTerminal1,
    FocusTerminal2,
    FocusTerminal3,
    FocusTerminal4,
    FocusTerminal5,
    FocusTerminal6,
    FocusTerminal7,
    FocusTerminal8,
    FocusTerminal9,
    FindInTerminal,
    MaximizeTerminal,
    /// 把终端翻到回滚缓冲的最上面。
    ScrollTerminalTop,
    /// 把终端翻回最新的输出。
    ScrollTerminalBottom,
    ToggleTerminalPosition,
    InstallShellCommand,
    UninstallShellCommand,
    RenameTerminal,
    PreviousCommand,
    NextCommand,
    FoldOutput,
    UnfoldOutput,
    NextError,
    PreviousError,
    SendToTerminal,
}

/// 可选模块。
///
/// 属于模块的命令只在模块开着时出现在命令面板里、响应快捷键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Module {
    /// Git 模块。
    Git,
    /// 终端模块。
    Terminal,
    /// 远程模块。
    Remote,
    /// 语言服务器模块。
    Lsp,
    /// 插件模块。
    Plugins,
    /// 调试模块。
    Debug,
}

impl Action {
    /// 按显示顺序聚焦第 1 至第 9 个终端的命令，供数字键绑定和编号查询共用。
    pub const TERMINAL_FOCUS: [Self; 9] = [
        Self::FocusTerminal1,
        Self::FocusTerminal2,
        Self::FocusTerminal3,
        Self::FocusTerminal4,
        Self::FocusTerminal5,
        Self::FocusTerminal6,
        Self::FocusTerminal7,
        Self::FocusTerminal8,
        Self::FocusTerminal9,
    ];

    /// 按顺序切到编辑区第 1 至第 9 个标签页的命令，供数字键绑定和编号查询共用。
    pub const TAB_FOCUS: [Self; 9] = [
        Self::FocusTab1,
        Self::FocusTab2,
        Self::FocusTab3,
        Self::FocusTab4,
        Self::FocusTab5,
        Self::FocusTab6,
        Self::FocusTab7,
        Self::FocusTab8,
        Self::FocusTab9,
    ];

    /// 返回切换标签页命令的标签下标（从 0 起），其他命令返回 `None`。
    pub fn tab_index(self) -> Option<usize> {
        Self::TAB_FOCUS.iter().position(|action| *action == self)
    }

    /// 返回终端聚焦命令的标签下标（从 0 起），其他命令返回 `None`。
    pub fn terminal_index(self) -> Option<usize> {
        Self::TERMINAL_FOCUS
            .iter()
            .position(|action| *action == self)
    }

    /// 返回命令在配置文件中的名字：变体名，首字母小写（如 `quickOpen`）。
    pub fn id(self) -> String {
        let name = format!("{self:?}");
        let mut chars = name.chars();
        chars.next().map_or_else(String::new, |first| {
            first.to_ascii_lowercase().to_string() + chars.as_str()
        })
    }

    /// 按配置文件中的名字 `id` 返回命令；不认识时返回 `None`。
    pub fn from_id(id: &str) -> Option<Action> {
        ACTIONS.iter().copied().find(|action| action.id() == id)
    }

    /// 按插件快捷键的作用范围查找编辑区可用的内置命令。
    pub fn editor_step(id: &str) -> Option<Action> {
        Self::from_id(id).filter(|action| action.unbound_scope().covers(Context::Editor))
    }

    /// 返回没有预设快捷键时，自定义绑定的生效范围。
    pub fn unbound_scope(self) -> super::When {
        match self {
            Self::CopyAsPrompt | Self::FindInFolder => super::When::Tree,
            Self::DiffCopyToLeft
            | Self::DiffCopyToRight
            | Self::DiffOpenSource
            | Self::GoToDefinitionBeside
            | Self::GoToSupertypes
            | Self::GoToDeclaration
            | Self::GoToTypeDefinition
            | Self::OpenLink
            | Self::SwitchHeaderSource
            | Self::SendToTerminal => super::When::Editor,
            Self::RenameTerminal
            | Self::SplitTerminal
            | Self::SplitTerminalRight
            | Self::SplitTerminalDown
            | Self::MoveTerminalToGroup
            | Self::MoveTerminalToOtherDock
            | Self::MoveTerminalToEditor
            | Self::MoveTerminalToPanel
            | Self::NextTerminalPane
            | Self::PreviousTerminalPane
            | Self::MaximizeTerminal
            | Self::ToggleTerminalPosition => super::When::Terminal,
            _ if self.group() == super::Group::Edit => super::When::Editor,
            _ => super::When::Global,
        }
    }

    /// 是否是在差异里导航的命令：跳到改动、切换文件。
    pub fn navigates_diff(self) -> bool {
        use Action::*;
        matches!(
            self,
            NextDifference | PreviousDifference | NextDiffFile | PreviousDiffFile
        )
    }

    /// 是否为只在编辑 Markdown 时可用的命令：行内格式、段落类型、插入块和链接，以及专注、
    /// 打字机模式。
    pub fn markdown_only(self) -> bool {
        use Action::*;
        matches!(
            self,
            MarkdownBold
                | MarkdownItalic
                | MarkdownCode
                | MarkdownStrikethrough
                | MarkdownHighlight
                | MarkdownHeading1
                | MarkdownHeading2
                | MarkdownHeading3
                | MarkdownHeading4
                | MarkdownHeading5
                | MarkdownHeading6
                | MarkdownParagraph
                | MarkdownQuote
                | MarkdownOrderedList
                | MarkdownBulletList
                | MarkdownToggleTask
                | MarkdownCodeBlock
                | MarkdownMathBlock
                | MarkdownTable
                | MarkdownLink
                | MarkdownImage
                | MarkdownFocusMode
                | MarkdownTypewriterMode
                | MarkdownPastePlain
        )
    }

    /// 光标在差异标签右侧时，是否把命令交给右侧对应的源文档执行。
    ///
    /// 「编辑」分组的命令默认交给右侧，另加保存和「选中全部匹配」。不交的有：等同于方向键、删除键
    /// 的命令（照真的按键处理），只作用于视图的滚到中间、折叠与书签，改整份文件设置的缩进、换行符
    /// 和语言模式命令，打开代码片段选择器的命令，以及另开差异的比较命令。
    pub fn edits_in_diff(self) -> bool {
        use Action::*;
        match self {
            Save | SaveWithoutFormatting | SelectAllMatches => true,
            Fold
            | Unfold
            | ToggleFold
            | FoldRecursively
            | UnfoldRecursively
            | FoldAll
            | UnfoldAll
            | FoldLevel1
            | FoldLevel2
            | FoldLevel3
            | FoldLevel4
            | FoldLevel5
            | FoldLevel6
            | FoldLevel7
            | ToggleBookmark
            | ToggleBreakpoint
            | NextBookmark
            | PreviousBookmark
            | ListBookmarks
            | ClearBookmarks
            | IndentUsingSpaces
            | IndentUsingTabs
            | ConvertIndentationToSpaces
            | ConvertIndentationToTabs
            | DetectIndentation
            | ChangeEndOfLine
            | ChangeLanguageMode
            | InsertSnippet
            | CompareWithClipboard
            | CompareWithSaved
            | CursorLeft
            | CursorRight
            | CursorUp
            | CursorDown
            | CursorHome
            | CursorEnd
            | DeleteLeft
            | DeleteRight
            | ScrollToCenter
            | MarkdownBold
            | MarkdownItalic
            | MarkdownCode
            | MarkdownStrikethrough
            | MarkdownHighlight
            | MarkdownHeading1
            | MarkdownHeading2
            | MarkdownHeading3
            | MarkdownHeading4
            | MarkdownHeading5
            | MarkdownHeading6
            | MarkdownParagraph
            | MarkdownQuote
            | MarkdownOrderedList
            | MarkdownBulletList
            | MarkdownToggleTask
            | MarkdownCodeBlock
            | MarkdownMathBlock
            | MarkdownTable
            | MarkdownLink
            | MarkdownImage
            | MarkdownFocusMode
            | LatexFocusMode
            | MarkdownTypewriterMode
            | MarkdownPastePlain => false,
            _ => self.group() == Group::Edit,
        }
    }

    /// 焦点在终端里时，带 ⌘ 的全局快捷键是否还作用于这个命令。
    ///
    /// 编辑和文档内查找的命令针对编辑区里的文档，在终端里按下不能改到看不见的文档，交给终端
    /// （粘贴由终端自己处理；复制、全选在终端里另有绑定；全局「在文件中查找/替换」不依赖编辑区
    /// 文档，在终端里同样可用）。按最近使用切换标签页的两个方向都交给终端：其默认键单按 `Ctrl`，
    /// 正向本来就交给终端程序。
    pub fn reaches_terminal(self) -> bool {
        let switch = matches!(self, Action::SwitchTab | Action::SwitchTabBack);
        let global_search = matches!(
            self,
            Action::FindInFiles | Action::OpenSearchDialog | Action::ReplaceInFiles
        );
        self == Action::Paste
            || global_search
            || !switch && !matches!(self.group(), Group::Edit | Group::Find)
    }

    /// 是否在命令面板中列出。
    ///
    /// 不列出的命令：命令面板自身（`ShowCommands`）、`RecordKeys`、剪贴板命令、`Quit`、等同于
    /// 方向键和删除键的命令，以及
    /// 只在特定位置有意义、离开该位置就无法执行的命令（文件树中选中的项、查找条和搜索面板的
    /// 开关与翻页）。
    pub fn in_palette(self) -> bool {
        use Action::*;
        !matches!(
            self,
            ShowCommands
                | RecordKeys
                | Cut
                | Copy
                | Paste
                | TerminalCopy
                | TerminalPaste
                | FindNext
                | FindPrevious
                | ReplaceOne
                | ReplaceAll
                | SelectAllMatches
                | ColumnSelectUp
                | ColumnSelectDown
                | ColumnSelectLeft
                | ColumnSelectRight
                | CursorLeft
                | CursorRight
                | CursorUp
                | CursorDown
                | CursorHome
                | CursorEnd
                | CursorLineStart
                | CursorLineEnd
                | DeleteLeft
                | DeleteRight
                | ToggleCase
                | ToggleWord
                | ToggleRegex
                | ReplaceAllInFiles
                | NextResult
                | PreviousResult
                | CopyAsPrompt
                | RenameFile
                | DeleteFile
                | DeleteFilePermanently
                | OpenSelected
                | PreviewSelected
                | FindInFolder
                | Quit
        )
    }
}
