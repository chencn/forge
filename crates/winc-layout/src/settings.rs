//! 设置卡片的几何：分类、各项设置的行和控件、快捷键一页。

use super::*;

use std::borrow::Cow;

use winc_config::AutoPair;
use winc_i18n::t;

mod about;
mod choices;
mod controls;
mod descriptions;
mod header;
mod keys;
mod listed;
mod names;
mod nav;
mod pages;
mod parts;
mod plugins;
mod required;
pub use plugins::{
    CommunityAction, CommunityPluginRow, CommunityView, DETAIL_PAD_X, DETAIL_PAD_Y,
    PLUGIN_SETTING_INDENT, PROVIDES_GAP, PluginFilePageLine, PluginInputsListed, PluginKeyLine,
    PluginKeysListed, PluginPageRow, PluginRunsListed, PluginShownLine, PluginValueRow,
    ProvidesLine, ProvidesValue, plugin_category_label, plugin_check_rect, plugin_detail_lines,
    plugin_header_menu_rect, plugin_row_menu_rect, plugin_search_rect, provides_layout,
    shown_lines,
};
pub use plugins::{InstalledDetailTab, MarketDetailTab, PluginSplit, PluginTab};

pub use about::*;
pub use choices::*;
pub use controls::*;
pub use keys::*;
pub use listed::*;
pub use pages::*;
pub use parts::*;
pub use required::*;

/// 一页中的一组设置项，共用一块底色，可以带标题。
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    /// 组标题；为 `None` 时不显示标题。
    pub title: Option<&'static str>,
    /// 组内的设置项，从上到下排列。
    pub items: Vec<Setting>,
}

/// 一个设置项。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Setting {
    /// 主题。
    Theme,
    /// 浅色外观时用的主题。
    LightTheme,
    /// 深色外观时用的主题。
    DarkTheme,
    /// 界面语言。
    #[default]
    Language,
    /// 编辑区字体。
    EditorFont,
    /// 编辑区字号。
    EditorSize,
    /// 编辑区行高与字号之比（`editor.lineHeight`）。
    EditorLineHeight,
    /// 编辑区字重（`editor.fontWeight`）。
    EditorFontWeight,
    /// 编辑区的连字（`editor.fontLigatures`）。
    EditorLigatures,
    /// 代码注释使用斜体（`editor.italicComments`）。
    ItalicComments,
    /// 按住 Ctrl（macOS 为 ⌘）滚动滚轮时缩放（`editor.wheelZoom`）。
    WheelZoom,
    /// 在请求文件旁边的窗格里显示 HTTP 响应（`editor.httpResponseBeside`）。
    HttpResponseBeside,
    /// 单击位置浮窗中的一项时在旁边的窗格打开（`editor.openPlacesBeside`）。
    OpenPlacesBeside,
    /// Tab 宽度。
    TabWidth,
    /// 按 Tab 键时使用空格替代制表符（`editor.insertSpaces`）。
    InsertSpaces,
    /// 标签数量上限（`editor.maxTabs`）。
    MaxTabs,
    /// 自动保存。
    AutoSave,
    /// 热退出：退出时不逐个询问是否保存，下次打开时恢复未保存的修改。
    HotExit,
    /// 关闭标签时不询问保存，直接放弃未保存的修改（`editor.closeWithoutSaving`）。
    CloseWithoutSaving,
    /// 关闭窗口或退出前先确认。
    ConfirmClose,
    /// macOS 上关闭最后一个窗口时退出应用（`editor.quitOnLastWindowClose`）。
    QuitOnLastWindowClose,
    /// 没有打开目录的窗口关闭最后一个标签后随之关闭（`editor.closeWhenEmpty`）。
    CloseWhenEmpty,
    /// 启动时打开上次退出时打开的目录和标签。
    RestoreFolder,
    /// 启动且无可恢复的内容时打开的页面（`editor.startupView`）。
    StartupView,
    /// 打开的目录记入最近列表（`editor.recordRecentFolders`）。
    RecordRecentFolders,
    /// 打开的文件记入最近列表（`editor.recordRecentFiles`）。
    RecordRecentFiles,
    /// 新建文件的默认语言（`editor.defaultLanguage`）。
    DefaultLanguage,
    /// 粘贴时按内容识别语言（`editor.detectLanguageOnPaste`）。
    DetectLanguageOnPaste,
    /// 拖动选中的文字来移动或复制（`editor.dragAndDrop`）。
    DragAndDrop,
    /// 某组括号或引号的自动配对开关。
    AutoPair(AutoPair),
    /// 粘滞滚动：滚动时在编辑区顶部钉住当前所在的函数、类和标题。
    StickyScroll,
    /// 编辑区光标的形状（`editor.cursorStyle`）。
    CursorStyle,
    /// 光标是否闪烁（`editor.cursorBlinking`）。
    CursorBlinking,
    /// 光标移动时滑到新位置的方式。
    SmoothCaret,
    /// Vim 模式。
    VimMode,
    /// Vim 模式下无名寄存器与系统剪贴板的同步方式。
    VimClipboard,
    /// Vim 模式下 `/`、`?` 使用查找条。
    VimFindBar,
    /// Vim 模式下的相对行号。
    VimRelativeNumber,
    /// Vim 模式下复制之后高亮被复制的范围。
    VimYankHighlight,
    /// 「快捷键冲突」一组中的一行：`Ctrl` 与这个字符的组合交给 Vim 还是编辑器
    /// （`vim.handleKeys`）。
    VimKey(char),
    /// 自动换行。
    WordWrap,
    /// 长行参考线所在的列（`editor.rulers`）。
    EditorRulers,
    /// 自定义按词移动与双击选词的分词符集合（`editor.wordSeparators`）。
    WordSeparators,
    /// 在行尾标出换行符（`editor.renderLineEndings`）。
    RenderLineEndings,
    /// 用标签标出不可见的控制字符（`editor.renderControlCharacters`）。
    RenderControlCharacters,
    /// 在颜色字面量之前显示色块（`editor.colorDecorators`）。
    ColorDecorators,
    /// 在错误和警告所在行的行尾显示说明并为该行着色（`editor.inlineDiagnostics`）。
    InlineDiagnostics,
    /// 悬停说明和诊断卡片优先显示在所在行的上方（`editor.hoverAbove`）。
    HoverAbove,
    /// 指针停在图片路径上时显示预览（`editor.previewImagesOnHover`）。
    PreviewImagesOnHover,
    /// CSV、TSV 按列对齐显示。
    AlignColumns,
    /// 超长行显示全部内容（`wholeLines`）。
    WholeLines,
    /// 编辑区右侧的缩略图。
    Minimap,
    /// 在行号栏标出未保存的修改（`editor.markUnsavedChanges`）。
    UnsavedChanges,
    /// 大纲：当前文件的符号列表。
    Outline,
    /// 大纲的位置：侧栏文件视图的底部，或编辑区右侧（`editor.outlinePosition`）。
    OutlinePosition,
    /// 显示行号。
    LineNumbers,
    /// 差异单栏显示。
    DiffInline,
    /// 并排的差异中未更改的行左右始终在同一排（`editor.diffAlignUnchanged`）。
    DiffAlign,
    /// 差异中折叠较长的未更改内容。
    DiffCollapse,
    /// 差异按缩进启发式切分纯新增/纯删除（`editor.diffIndentHeuristic`）。
    DiffIndentHeuristic,
    /// 何时显示空格和制表符。
    RenderWhitespace,
    /// 按嵌套层级为括号对着色的彩虹括号（`editor.bracketPairColorization`）。
    BracketColorization,
    /// 编辑区缩进参考线（`editor.indentGuides`）。
    IndentGuides,
    /// 竖向括号对引导线（`editor.bracketPairGuides`）。
    BracketGuides,
    /// 横向括号对引导线（`editor.bracketPairGuidesHorizontal`）。
    BracketGuidesHorizontal,
    /// 用激活色高亮光标所在的括号对（`editor.highlightActiveBracketPair`）。
    HighlightActiveBracketPair,
    /// 显示状态栏。
    StatusBar,
    /// 编辑器的标签按文件名加宽，不截短文件名。
    FullTabNames,
    /// 在标签栏最左侧显示后退和前进按钮（`editor.tabBarNavigation`）。
    TabBarNavigation,
    /// 在编辑器标签页上显示关闭按钮（`editor.tabActionCloseVisibility`）。
    TabActionCloseVisibility,
    /// 双击编辑器的标签时关闭该标签（`editor.closeTabOnDoubleClick`）。
    CloseTabOnDoubleClick,
    /// 单击当前标签时重命名其文件（`editor.renameOnTabClick`）。
    RenameOnTabClick,
    /// 双击标签栏的空白处新建未命名文件（`editor.newFileOnDoubleClick`）。
    NewFileOnDoubleClick,
    /// 记住窗口大小和位置。
    RestoreWindow,
    /// 窗口中已打开目录时再打开另一个目录的默认位置（`editor.openFolderInNewWindow`）。
    OpenFolderInNewWindow,
    /// 从窗口外打开的不在任何窗口目录中的文件不加入当前窗口（`editor.openFilesInNewWindow`）。
    OpenFilesInNewWindow,
    /// 播放界面的过渡动画。
    Animations,
    /// 鼠标滚轮和 Windows 触控板平滑滚动（`editor.smoothScrolling`）。
    SmoothScrolling,
    /// 鼠标滚轮每格滚动距离的倍数（`editor.mouseWheelScrollSensitivity`）。
    MouseWheelSpeed,
    /// 窗口的背景图片（`ui.backgroundImage`）。
    BackgroundImage,
    /// 背景图片的显示方式（`ui.backgroundFit`）。
    BackgroundFit,
    /// 背景图片的不透明度（`ui.backgroundOpacity`）。
    BackgroundOpacity,
    /// 文件树把连续的单子目录合并显示为一行。
    CompactFolders,
    /// 文件树的排序方式（`tree.sortOrder`）。
    TreeSortOrder,
    /// 复制完整路径的分隔符（`tree.copyPathSeparator`）。
    CopyPathSeparator,
    /// 复制相对路径的分隔符（`tree.copyRelativePathSeparator`）。
    CopyRelativePathSeparator,
    /// 鼠标停在文件树的文件上时显示大小和修改时间（`tree.showDetails`）。
    TreeDetails,
    /// 滚动文件树时将上级目录固定在顶部（`tree.stickyScroll`）。
    TreeStickyScroll,
    /// 显示文件树的缩进参考线（`tree.showIndentGuides`）。
    TreeIndentGuides,
    /// 侧栏中放不下的名称悬停时是否展开（`ui.expandLongNames`）。
    ExpandLongNames,
    /// 文件树、快速打开和全局搜索排除的条目（`files.exclude`）。
    FilesExclude,
    /// 切换、打开文件时在文件树中定位该文件。
    AutoReveal,
    /// 在文件树中拖动移动文件或目录前确认（`tree.confirmDragAndDrop`）。
    ConfirmDragAndDrop,
    /// 预览标签：在文件树中单击文件时在预览标签中打开。
    PreviewOnClick,
    /// Markdown 预览联网加载网址的图片。
    RemoteImages,
    /// Markdown 预览正文的最大宽度（`markdown.textWidth`）。
    TextWidth,
    /// Markdown 预览中比正文宽的表格限制在正文宽度以内（`markdown.fitTablesToTextWidth`）。
    MarkdownFitTables,
    /// 分栏模式下预览所在的一侧。
    SplitPreviewPosition,
    /// Markdown 预览正文的字体（`markdown.font`）。
    MarkdownFont,
    /// Markdown 预览正文的字号（`markdown.size`）。
    MarkdownSize,
    /// Markdown 预览显示行号（`markdown.lineNumbers`）。
    MarkdownLineNumbers,
    /// Markdown 预览中段落里的单个换行按空格连接（`markdown.strictLineBreaks`）。
    MarkdownStrictBreaks,
    /// Markdown 预览中的 front matter 一键一行排成两列（`markdown.frontVertical`）。
    MarkdownFrontVertical,
    /// Markdown 预览左侧显示标题目录（`markdown.outline`）。
    MarkdownOutline,
    /// Markdown 预览为标题显示层级编号（`markdown.numberHeadings`）。
    MarkdownNumberHeadings,
    /// Markdown 预览显示块把手：拖动排序、在上下插入新块（`markdown.drag`）。
    MarkdownDrag,
    /// Markdown 文件的源代码也使用写作快捷键（`markdown.shortcuts`）。
    MarkdownShortcuts,
    /// 编辑 Markdown 时淡化光标所在段落以外的文字（`markdown.focusMode`）。
    MarkdownFocus,
    /// 编辑 Markdown 时光标所在的行停在中间（`markdown.typewriterMode`）。
    MarkdownTypewriter,
    /// 选中文字后显示格式工具栏（`markdown.selectionToolbar`）。
    MarkdownSelectionToolbar,
    /// 粘贴的图片保存到的目录，相对于 Markdown 文件（`markdown.imageFolder`）。
    MarkdownImageFolder,
    /// 粘贴的图片的文件名（`markdown.imageName`）。
    MarkdownImageName,
    /// 编译 LaTeX 的程序（`latex.path`）。
    LatexPath,
    /// 编辑 LaTeX 时淡化光标所在段落以外的文字（`latex.focusMode`）。
    LatexFocus,
    /// 定时检查更新。
    CheckUpdates,
    /// 联网命令的代理方式和地址（`network.systemProxy`、`network.proxy`）。
    Proxy,
    /// 用户自己的 `git` 命令是否使用代理（`network.proxyGit`）。
    ProxyGit,
    /// 提交信息的 AI 请求是否使用代理（`network.proxyAi`）。
    ProxyAi,
    /// 「关于」页的版本号，只读。
    Version,
    /// 「关于」页的更新状态和「检查更新」按钮。
    Updates,
    /// 「关于」页的「更新日志」：在阅读标签中打开，列出各版的更改。
    ReleaseNotes,
    /// 「关于」页的官网链接。forge 的 `homepage` 与仓库同址，关于页暂不列出此行。
    Website,
    /// 「关于」页的源代码仓库（GitHub）链接。
    Repository,
    /// 「关于」页的社区群组（Telegram）链接。
    Community,
    /// 「关于」页的 Discord 邀请链接。
    Discord,
    /// 「关于」页的赞助页链接。
    Sponsor,
    /// 「关于」页的开源许可：许可证名称，链接到许可证全文。
    /// forge 仓库尚无 `LICENSE` 文件，关于页暂不列出此行。
    License,
    /// 界面字体。
    UiFont,
    /// 界面字号。
    UiSize,
    /// 全部文字的字重。
    FontWeight,
    /// 界面缩放（`ui.zoom`）：整个窗口按同一比例放大或缩小。
    Zoom,
    /// 用系统的标题栏和边框，而不是由应用在顶栏中绘制窗口按钮（macOS 以外的平台）。
    SystemTitleBar,
    /// 保存时删除行尾空白（`files.trimTrailingWhitespace`）。
    TrimTrailingWhitespace,
    /// 保存时在文件末尾补换行（`files.insertFinalNewline`）。
    InsertFinalNewline,
    /// 保存时格式化。
    FormatOnSave,
    /// 保存时修复问题。
    FixOnSave,
    /// 保存时整理导入。
    OrganizeImportsOnSave,
    /// 保存时跳过的语言。
    SkipOnSave,
    /// 某种语言（语言 id）的格式化命令。
    FormatCommand(&'static str),
    /// 为所有项目直接启动语言服务器，不再询问。
    LspAutoStart,
    /// 显示语言服务器的内联提示。
    LspInlayHints,
    /// 在状态栏显示问题面板的开关（`lsp.problems`）。
    LspProblems,
    /// 语言服务器初始化超时（秒）。
    LspInitializeTimeout,
    /// 某种语言（语言 id）的第几个语言服务器（从 0 起，0 为主服务器）的命令。
    LspCommand(&'static str, usize),
    /// 某种语言（语言 id）的修复命令。
    FixCommand(&'static str),
    /// 格式化工具一组下面的「添加语言…」。
    AddLanguage,
    /// 修复工具一组下面的「添加语言…」。
    AddFixLanguage,
    /// 深色（`true`）或浅色主题列表下面的「新建主题」。
    NewTheme(bool),
    /// 选择 VS Code 配色来源。
    ImportTheme,
    /// 待导入主题的代码示例。
    ThemePreview,
    /// 保存为新的主题（同名时另存）。
    SaveTheme,
    /// 替换预览中已有的同名主题。
    ReplaceTheme,
    /// 放弃预览。
    CancelTheme,
    /// 新建终端时运行的 shell（`terminal.shell`）。
    TerminalShell,
    /// 没有打开目录时新终端的启动目录（`terminal.startFolder`）。
    TerminalStartFolder,
    /// 终端面板的位置：编辑区下方或右侧。
    TerminalPosition,
    /// 终端标签的位置：顶部或右侧。
    TerminalTabPosition,
    /// 终端字体。
    TerminalFont,
    /// 终端字号。
    TerminalSize,
    /// 终端行高与字号之比（`terminal.lineHeight`）。
    TerminalLineHeight,
    /// 终端字重（`terminal.fontWeight`）。
    TerminalFontWeight,
    /// 终端默认光标形状（`terminal.cursorStyle`）。
    TerminalCursorStyle,
    /// 终端外观配色（跟随主题 / 浅色 / 深色）。
    TerminalTheme,
    /// 终端默认光标是否闪烁（`terminal.cursorBlinking`）。
    TerminalCursorBlinking,
    /// 终端中选中文字时自动复制。
    TerminalCopyOnSelect,
    /// 在终端里右键单击的作用（`terminal.rightClick`）。
    TerminalRightClick,
    /// 关闭仍有程序运行的终端标签前确认。
    TerminalConfirmClose,
    /// 重新打开目录时恢复上次的终端标签与工作目录（`terminal.restoreSession`）。
    TerminalRestoreSession,
    /// 重新打开目录时终端先显示上次的输出（`terminal.restoreOutput`）。
    TerminalRestoreOutput,
    /// 用户未设置提示符时使用应用提示符。
    TerminalPrompt,
    /// 内置终端中的 `git` 在本应用中编辑提交信息（`terminal.gitEditor`）。
    TerminalGitEditor,
    /// 注入 shell 集成，按命令分块。
    TerminalShellIntegration,
    /// 命令失败时标出输出指向的代码行（`terminal.markErrors`）。
    TerminalMarkErrors,
    /// 暂停内容增强的快捷键，保留终端管理和复制、粘贴。
    TerminalApplicationPriority,
    /// 终端中用作 Meta 键的 ⌥（只在 macOS 上列出）。
    TerminalOptionAsMeta,
    /// Git 模块的开关。
    GitModule,
    /// 发布、推送或同步分支前确认（`git.confirmPush`）。
    GitConfirmPush,
    /// 允许记住 HTTP(S) 密码（`git.rememberCredentials`）。
    GitRememberCredentials,
    /// 信任所有仓库的配置（`git.trustAllRepositories`）。
    GitTrustAllRepositories,
    /// 已信任的单个 Git 仓库（`Listed::git_trusted_repos` 下标），右侧带「撤销」按钮。
    GitTrustedRepo(usize),
    /// 清除全部已信任的 Git 仓库。
    GitClearTrustedRepos,
    /// 光标所在行末尾的追溯提示（`git.inlineBlame`）。
    GitInlineBlame,
    /// 行尾 Git Blame 悬浮卡片显示延迟（毫秒）。
    GitInlineBlameHoverDelay,
    /// 提交视图中的提交历史（`git.commitHistory`）。
    GitCommitHistory,
    /// 提交视图中的增删行数（`git.lineCounts`）。
    GitLineCounts,
    /// 定时在后台获取（`git.autoFetch`）。
    GitAutoFetch,
    /// Git 历史默认列出全部分支。
    GitLogAllBranches,
    /// 提交视图的更改列表按目录排成树；记在状态文件里，与「⋯」菜单中的是同一个开关。
    GitTree,
    /// 提交视图显示暂存区（`git.stagingArea`）；关闭时用勾选决定提交的内容。
    GitStagingArea,
    /// 暂存区为空时，提交全部更改前确认（`git.confirmCommitAll`）。
    GitConfirmCommitAll,
    /// 点击提交视图中的文件时在「未提交的更改」标签中查看（`git.combinedDiff`）；与差异标题栏
    /// 和「未提交的更改」工具栏上的按钮是同一个开关。
    GitCombinedDiff,
    /// 点击工作树时在哪个窗口打开它（`git.openWorktree`）。
    GitOpenWorktree,
    /// 日志和文件历史显示在 Git 面板中还是编辑区的标签中（`git.logPlacement`）。
    GitLogPlacement,
    /// 在打开的目录下查找仓库的层数（`git.repositoryScanDepth`）。
    GitScanDepth,
    /// 拉取、同步时合并还是变基（`git.pull`）。
    GitPullMode,
    /// 把目录拖进已打开目录的窗口时怎样处理（`dropFolder`）。
    DropFolder,
    /// 「在文件中查找」打开在侧栏还是对话框中。
    FindInFiles,
    /// `git` 程序的路径（`git.path`）；未设置时在 `PATH` 里查找。
    GitPath,
    /// 是否在提交视图中用模型生成提交信息（`git.generateCommitMessage`）。
    GitGenerateCommitMessage,
    /// 模型服务的地址（`ai.baseUrl`）；未设置时使用协议的官方地址。
    AiBaseUrl,
    /// 模型服务的密钥，保存在系统凭据存储中；没有保存时使用配置文件中的 `ai.apiKey`。
    AiApiKey,
    /// 模型服务的接口协议（`ai.protocol`）。
    AiProtocol,
    /// 调用的模型（`ai.model`）；未设置时无法调用模型。
    AiModel,
    /// 推理强度（`ai.reasoningEffort`）；未设置时使用模型的默认值。
    AiReasoningEffort,
    /// 生成提交信息的提示词：内置的，或配置目录中的自定义文件。
    AiCommitPrompt,
    /// 等待模型响应的最长时间（`ai.timeout`，秒）。
    AiTimeout,
    /// 验证模型服务的证书（`ai.verifyCertificate`）。
    AiVerifyCertificate,
    /// 「请求头」一组中名为该值的请求头（`ai.headers` 中的一项），右侧填写值。
    AiHeader(&'static str),
    /// 「请求头」一组末尾的「添加请求头…」：按「名称: 值」填写一项。
    AddAiHeader,
    /// 终端模块的开关。
    TerminalModule,
    /// 远程模块的开关。
    RemoteModule,
    /// 插件模块的开关。
    PluginsModule,
    /// 一个内置调试适配器在本机的命令（`debug.adapters` 中的一项）。
    DebugAdapter(&'static str),
    /// 选择安装来源。
    InstallPlugin,
    /// 插件列表的筛选框，供键盘导航定位。
    PluginSearch,
    /// 插件列表顶部的分类筛选按钮。
    PluginCategory,
    /// 插件列表顶部的可用更新数与「全部更新」按钮。
    PluginUpdateAll,
    /// 定期检查从 Git 安装的插件有无更新（`plugins.checkUpdates`）。
    PluginCheckUpdates,
    /// 第几项已安装的插件。
    Plugin(usize),
    /// 插件设置页的名称、状态与开关。
    PluginHeader(usize),
    /// 插件设置页的操作菜单，供键盘导航定位。
    PluginActions(usize),
    /// 插件设置页返回列表的路径段，供键盘导航定位。
    PluginBreadcrumb,
    /// 指定插件设置的恢复默认按钮，供键盘导航定位。
    PluginReset(usize, usize, winc_config::plugin::SettingType),
    /// 恢复指定插件的全部全局设置。
    PluginResetAll(usize),
    /// 插件全局设置的生效范围。
    PluginGlobalScope,
    /// 当前项目是否使用单独的插件设置。
    PluginOwnSettings(usize),
    /// 插件记住值所属的项目。
    PluginProject,
    /// 插件设置页中的一条问题说明。
    PluginProblem(usize, usize),
    /// 插件设置页「需要的程序」一组中的一行（插件序号与行序号）。
    PluginRequired(usize, usize),
    /// 插件设置页的详细说明。
    PluginDetails(usize),
    /// 插件设置页「提供」一组：插件提供的各类贡献及启动的程序。
    PluginProvides(usize),
    /// 插件设置页「后台命令」一组中一个正在运行的命令（插件序号与运行编号），带「停止」按钮。
    PluginRun(usize, u64),
    /// 插件设置页「后台命令」一组中的输出记录，带「查看」按钮。
    PluginLog(usize),
    /// 插件设置页「按钮与命令」一组中的一行：插件与行的序号。
    PluginShown(usize, usize),
    /// 插件设置页「打开文件」一组的一行：插件序号，行号。开关控制是否用这个页面打开匹配的文件。
    PluginFilePage(usize, usize),
    /// 插件设置所在的插件、设置序号、类型与这一行所在的页：插件页或语言服务器页。
    PluginValue(usize, usize, winc_config::plugin::SettingType, SettingsPage),
    /// 插件记住的运行时输入为空时的提示行。
    PluginRememberedEmpty(usize),
    /// 插件记住的一条运行时输入（插件序号与列表序号）。
    PluginRememberedValue(usize, usize),
    /// 打开插件记住值编辑对话框的按钮。
    PluginEditInputs(usize),
    /// 清除当前项目插件记住值的按钮。
    PluginForgetInputs(usize),
    /// 插件设置页「快捷键」一组标题下方的说明，参数为插件是否未开启。
    PluginKeysNote(bool),
    /// 插件设置页「按钮与命令」一组标题下方的说明：插件未开启的原因。
    PluginShownNote,
    /// 插件设置页「快捷键」一组中的一行（插件序号与组内的行序号）。
    PluginKey(usize, usize),
    /// 没有安装插件时的说明。
    PluginsEmpty,
    /// 没有安装插件时的入门操作。
    PluginStarter,
    /// 请求加载插件列表。
    CommunityLoad,
    /// 刷新社区插件列表。
    CommunityRefresh,
    /// 社区插件列表加载中或空列表提示。
    CommunityStatus,
    /// 社区插件列表加载失败与重试按钮。
    CommunityRetry,
    /// 社区插件列表中的第几项仓库。
    CommunityPlugin(usize),
    /// 社区插件列表访问 GitHub 接口所用的令牌，保存在系统凭据存储中。
    GithubToken,
    /// 允许记住远程连接的 SSH 登录密码（`remote.rememberPasswords`）。
    RemoteRememberPasswords,
    /// 在远端主机上提交时，主机上没有的 Git 用户名和邮箱取本机的设置（`remote.gitIdentity`）。
    RemoteGitIdentity,
    /// 所有远端主机默认的服务程序安装目录（`remote.serverDir`）。
    RemoteServerDir,
    /// 所有远端主机默认的环境变量（`remote.env` 中的一项），右侧填写值。
    RemoteEnv(&'static str),
    /// 「默认环境变量」一组末尾的「添加变量…」：按「名称=值」填写一项。
    AddRemoteEnv,
    /// 打开的目录所在主机上终端默认使用的 shell（`remote.hosts` 中这台主机的 `shell`）。
    HostShell,
    /// 打开的目录所在主机上服务程序的安装目录（这台主机的 `serverDir`）。
    HostServerDir,
    /// 「环境变量」一组中名为该值的变量（这台主机的 `env` 中的一项），右侧填写值。
    HostEnv(&'static str),
    /// 「环境变量」一组末尾的「添加变量…」：按「名称=值」填写一项。
    AddHostEnv,
    /// 资源管理器的右键菜单（Windows），记在注册表里。
    ExplorerMenu,
    /// 把 Winc 列为各文件类型的候选程序（Windows 上由安装程序装在当前用户之下时）。
    FileAssociations,
    /// 登记 Forge 并打开 Windows 的「默认应用」设置页（Windows）。
    DefaultApps,
    /// 打开全局配置文件（`config.json`）。
    OpenConfig,
    /// 打开或新建当前项目的配置文件（`.winc/config.json`）。
    OpenProjectConfig,
    /// 导出设置。
    ExportSettings,
    /// 用导出的文件替换当前的配置。
    ImportSettings,
    /// 键位方案；只在搜索结果中作为一行列出，「快捷键」页顶部另有一份。
    Keymap,
    /// 搜索结果中名称或按键与搜索内容相符的命令：点击后在「快捷键」页中查看。
    KeyMatches,
    /// 「快捷键」页顶部的搜索框。
    ///
    /// 该页没有设置项，选中这一项即表示停留在该页。
    KeySearch,
}

impl Setting {
    /// 名称或说明中是否含有 `query`；`query` 须已去掉首尾空白并转为小写，比较时不区分大小写。
    pub fn matches(self, query: &str) -> bool {
        let has = |text: &str| text.to_lowercase().contains(query);
        has(self.label()) || self.description().is_some_and(|text| has(&text))
    }

    /// 返回搜索 `query` 时列出的设置项，顺序与搜索结果中从上到下的顺序相同（见
    /// [`search_sections`]）；键盘上下移动按此顺序进行。
    pub fn found(query: &str, listed: &Listed, modules: Modules) -> Vec<Setting> {
        (search_sections(query, listed, modules).into_iter())
            .flat_map(|section| section.items)
            .collect()
    }

    /// 返回列出的各页（见 [`SettingsPage::listed`]）的全部设置项，顺序为从第一页到最后一页、
    /// 每页从上到下。
    ///
    /// 键盘上下移动按此顺序进行，越过一页的首尾时切换到相邻页。
    pub fn all(listed: &Listed, modules: Modules) -> Vec<Setting> {
        SettingsPage::listed(modules)
            .flat_map(|page| match page {
                // 「快捷键」页没有设置项，移动到该页即选中该页的搜索框。
                SettingsPage::Keys => vec![Setting::KeySearch],
                page => page
                    .sections(listed)
                    .into_iter()
                    .flat_map(|section| section.items)
                    .collect(),
            })
            .collect()
    }
}

/// 计算设置浮层布局所需的界面状态。
#[derive(Debug, Clone, Copy)]
pub struct SettingsView<'a> {
    /// 当前页。
    pub page: SettingsPage,
    /// 分类栏顶部搜索框中的文字；不为空白时正文换成搜索结果。
    pub query: &'a str,
    /// 随状态列出的行（格式化页的语言、Vim 的冲突键）。
    pub listed: &'a Listed,
    /// 分类栏中「终端」一项的显示比例（0 到 1，开关终端模块时渐变，见
    /// [`SettingsPage::listed`]）。
    pub terminal: f32,
    /// 分类栏中「Git」一项的显示比例，同 [`Self::terminal`]。
    pub git: f32,
    /// 分类栏中「远程」一项的显示比例，同 [`Self::terminal`]。
    pub remote: f32,
    /// 是否显示插件页。
    pub plugins: bool,
    /// 是否显示语言服务器页。
    pub lsp: bool,
    /// 是否显示调试页，显示比例同 [`Self::terminal`]。
    pub debug: bool,
    /// 正在输入的设置项：输入格式化命令时换成更宽的输入框。
    pub editing: Option<Setting>,
    /// 分类列表的滚动量（像素）。
    pub nav_scroll: f32,
    /// 正文的滚动量（像素）。
    pub scroll: f32,
    /// 插件分栏右侧详情区的滚动量（像素）。
    pub detail_scroll: f32,
    /// 卡片相对窗口中央的偏移（逻辑像素），见 [`settings_card`]。
    pub offset: (f32, f32),
    /// 是否作为独立设置窗口铺满整个窗口，不画模态卡片边距与关闭按钮。
    pub standalone: bool,
    /// 独立窗口标题栏右端的窗口按钮区域。
    pub controls: Rect,
    /// 独立窗口左侧分类栏顶部为系统交通灯或左端窗口按钮留出的高度（逻辑像素）。
    pub nav_top: f32,
}

/// 返回设置卡片在窗口 `window` 中的位置：从中央移动 `offset`，四周至少留出 `SETTINGS_MARGIN`。
pub fn settings_card(window: Rect, (dx, dy): (f32, f32)) -> Rect {
    let w = SETTINGS_W.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
    let h = SETTINGS_H.min(window.h - SETTINGS_MARGIN * 2.0).max(0.0);
    // 窗口过小时上下限颠倒，以下限为准，不用 `clamp`。
    let place = |start: f32, span: f32, size: f32, d: f32| {
        let centered = start + (span - size) / 2.0 + d;
        centered
            .min(start + span - SETTINGS_MARGIN - size)
            .max(start + SETTINGS_MARGIN)
            .round()
    };
    Rect::new(
        place(window.x, window.w, w, dx),
        place(window.y, window.h, h, dy),
        w,
        h,
    )
}

/// 设置浮层的整套几何。
///
/// 绘制、悬停和点击都从这里取位置，保证三者一致。
///
/// 卡片在整个窗口中居中（它覆盖侧栏和编辑区），大小固定，换页时不变化；窗口放不下时缩小到窗口以内。
/// 左侧是分类栏，右侧上方是标题和关闭按钮，下方是这一页的各组设置项，放不下时滚动。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SettingsLayout {
    /// 设置卡片。
    pub card: Rect,
    /// 左侧的分类栏。
    pub nav: Rect,
    /// 分类栏顶部的搜索框。
    pub search: Rect,
    /// 分类列表可滚动的区域，搜索框固定在上方。
    pub nav_body: Rect,
    /// 分类列表限制到有效范围内的滚动量。
    pub nav_scroll: f32,
    /// 分类列表的最大滚动量。
    pub nav_max_scroll: f32,
    /// 分类栏中的每一项及其位置。
    pub pages: Vec<(SettingsPage, Rect)>,
    /// 正在显示的页。
    pub page: SettingsPage,
    /// 是否在显示搜索结果（搜索框不为空白）：此时正文是 [`search_sections`] 的各组，分类栏中
    /// 不标出当前页。
    pub searching: bool,
    /// 右栏标题行，在独立窗口中避开窗口按钮。
    pub header: Rect,
    /// 插件设置页中用于返回列表的路径段。
    pub plugin_back: Option<Rect>,
    /// 关闭按钮。
    pub close: Rect,
    /// 标题下方可以滚动的区域。
    pub body: Rect,
    /// 每组的底色区域。
    pub groups: Vec<Rect>,
    /// 组上方的标题：标题所在行的位置和标题文字。
    pub headings: Vec<(Rect, Cow<'static, str>)>,
    /// 组内行与行之间的细线。
    pub separators: Vec<Rect>,
    /// 各设置行。
    pub rows: Vec<SettingRow>,
    /// 插件列表页的顶部标签与左右分栏几何；非插件列表页时为 `None`。
    pub plugin_split: Option<PluginSplit>,
    /// 「关于」页最下方版权与许可声明所在的行；其他页和搜索时为 `None`。
    pub footer: Option<Rect>,
    /// 内容的总高度（像素），用于计算最大滚动量。
    pub content_h: f32,
}

/// 一行设置：名称在左，控件靠右。
///
/// `row` 是整行，选中时的圆角底色铺满整行。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SettingRow {
    /// 这一行对应的设置项。
    pub setting: Setting,
    /// 整行的矩形。
    pub row: Rect,
    /// 控件的矩形。
    pub control: Rect,
}

impl SettingsLayout {
    /// 计算设置浮层的几何。`close_on_left` 为真时关闭按钮放在卡片的左上角（桌面把窗口的关闭按钮
    /// 放在左边时），分类栏的搜索框让到它右边。
    ///
    /// `measure` 按文字的种类返回其宽度（逻辑像素）：说明放不下一行时折行，该行随之加高；
    /// 文字按钮随标签加宽。
    pub fn compute(
        window: Rect,
        close_on_left: bool,
        view: &SettingsView<'_>,
        themes: &Themes,
        measure: &mut dyn FnMut(&str, SettingsText) -> f32,
    ) -> Self {
        let &SettingsView {
            page,
            query,
            listed,
            terminal,
            git,
            remote,
            plugins,
            lsp,
            debug,
            editing,
            nav_scroll,
            scroll,
            detail_scroll,
            offset,
            standalone,
            nav_top,
            ..
        } = view;
        let searching = !query.trim().is_empty();
        let card = if standalone {
            window
        } else {
            settings_card(window, offset)
        };

        let nav = Rect::new(card.x, card.y, SETTINGS_NAV_W.min(card.w), card.h);
        let right = Rect::new(nav.right(), card.y, (card.w - nav.w).max(0.0), card.h);
        let (header, close, search_x) = header::parts(card, right, close_on_left, view);
        // 「Git」「终端」「调试」「远程」四项的高度按显示比例收放，下方各项随之滑动。
        let nav::NavParts {
            search,
            list: nav_body,
            scroll: nav_scroll,
            max_scroll: nav_max_scroll,
            pages,
        } = nav::NavParts::compute(nav, search_x, nav_top, nav_scroll, |page| match page {
            SettingsPage::Terminal => terminal,
            SettingsPage::Debug => terminal * f32::from(u8::from(debug)),
            SettingsPage::LanguageServices => f32::from(u8::from(lsp)),
            SettingsPage::Git => git,
            SettingsPage::Remote => remote,
            SettingsPage::Plugins => f32::from(u8::from(plugins)),
            _ => 1.0,
        });
        let plugin_back = listed
            .plugin_page
            .filter(|_| page == SettingsPage::Plugins && !searching)
            .map(|_| plugins::plugin_back_rect(header, close, measure));
        let body = Rect::new(
            right.x,
            header.bottom(),
            right.w,
            (right.bottom() - header.bottom()).max(0.0),
        );

        let avail_w = (body.w - SETTINGS_PAD * 2.0).max(0.0);
        let group_w = if standalone {
            avail_w.min(680.0)
        } else {
            avail_w
        };
        let x = body.x + ((body.w - group_w) / 2.0).round();
        let mut y = body.y - super::drawn_scroll(scroll);
        let mut groups = Vec::new();
        let mut headings = Vec::new();
        let mut separators = Vec::new();
        let mut rows = Vec::new();
        let mut plugin_split = None;

        if page == SettingsPage::Plugins && !searching && listed.plugin_page.is_none() {
            rows.push(plugins::plugin_tools_row(
                header,
                header::controls_right(header, close, right.right()),
                measure,
            ));
            let res = plugins::compute_plugin_split(
                body,
                listed,
                scroll,
                detail_scroll,
                editing,
                themes,
                measure,
            );
            rows.extend(res.rows);
            if res.handles_body {
                let content_h = res.content_h;
                return SettingsLayout {
                    card,
                    nav,
                    search,
                    nav_body,
                    nav_scroll,
                    nav_max_scroll,
                    pages,
                    page,
                    searching,
                    header,
                    plugin_back,
                    close,
                    body,
                    groups,
                    headings,
                    separators,
                    rows,
                    plugin_split: Some(res.split),
                    footer: None,
                    content_h,
                };
            }
            plugin_split = Some(res.split);
            y = body.y + plugins::PLUGIN_TAB_BAR_H + 14.0 - super::drawn_scroll(scroll);
        }

        let sections = if searching {
            let modules = Modules {
                git: git > 0.0,
                terminal: terminal > 0.0,
                remote: remote > 0.0,
                plugins,
                lsp,
                debug,
            };
            search_sections(query, listed, modules)
        } else {
            page.sections(listed)
        };
        let mut placed = false;
        for section in sections {
            // 插件列表的搜索框和「添加插件」在标题行中，不随正文滚动。
            if section.items == [Setting::InstallPlugin] {
                if plugin_split.is_none() {
                    rows.push(plugins::plugin_tools_row(
                        header,
                        header::controls_right(header, close, right.right()),
                        measure,
                    ));
                }
                continue;
            }
            if std::mem::replace(&mut placed, true) {
                y += SETTINGS_GROUP_GAP;
            }
            let mut items = section.items.into_iter().peekable();
            if let Some(title) = section.title {
                // 与组的底色左对齐。
                let mut line = Rect::new(x, y, group_w, SETTINGS_TITLE);
                rows.extend(plugins::take_heading_action(
                    &mut items, &mut line, listed, measure,
                ));
                headings.push((line, listed.section_heading(title)));
                y += SETTINGS_TITLE;
            }
            // 正在输入的「添加请求头…」作为组的最后一行，右侧是输入框。
            let (in_group, below): (Vec<Setting>, Vec<Setting>) =
                items.partition(|&s| s.control() != SettingControl::Action || editing == Some(s));

            // 一组里各项都有说明时才写说明：各行等高。
            let described = in_group.iter().all(|s| s.description().is_some());
            let top = y;
            for (n, setting) in in_group.into_iter().enumerate() {
                if n > 0 {
                    let inner = group_w - SETTINGS_INSET * 2.0;
                    separators.push(Rect::new(x + SETTINGS_INSET, y, inner.max(0.0), 1.0));
                }
                let editing = editing == Some(setting);
                let place = (Rect::new(x, y, group_w, 0.0), editing, described);
                let h = listed
                    .plugin_row_height(setting, place, searching, measure)
                    .unwrap_or_else(|| {
                        row_height(setting, place, themes, &mut |text| {
                            measure(text, SettingsText::Description)
                        })
                    });
                let row = Rect::new(x, y, group_w, h);
                let control = control_rect(setting, row, editing);
                rows.push(SettingRow {
                    setting,
                    row,
                    control,
                });
                y += h;
            }
            if y > top {
                groups.push(Rect::new(x, top, group_w, y - top));
            }

            // 组下方的文字按钮：左边与组对齐，悬停底色只覆盖按钮自身的大小。
            for setting in below {
                y += 8.0;
                let action = ActionButton::new(setting, listed);
                let w = action.width(measure(action.label, SettingsText::Label), group_w);
                let row = Rect::new(x, y, w, SETTINGS_LINK_H);
                rows.push(SettingRow {
                    setting,
                    row,
                    control: row,
                });
                y += SETTINGS_LINK_H;
            }
        }

        // 「关于」页最下方：版权与许可声明，不可点击。
        let footer = (page == SettingsPage::About && !searching).then(|| {
            y += SETTINGS_FOOTER_GAP;
            let line = Rect::new(x, y, group_w, SETTINGS_DESC_LINE);
            y += SETTINGS_DESC_LINE;
            line
        });

        SettingsLayout {
            card,
            nav,
            search,
            nav_body,
            nav_scroll,
            nav_max_scroll,
            pages,
            page,
            searching,
            header,
            plugin_back,
            close,
            body,
            groups,
            headings,
            separators,
            rows,
            plugin_split,
            footer,
            content_h: y + scroll - body.y + SETTINGS_BOTTOM,
        }
    }

    /// 返回 `setting` 所在的行；没有时返回 `None`。
    pub fn row(&self, setting: Setting) -> Option<&SettingRow> {
        self.rows.iter().find(|r| r.setting == setting)
    }

    /// 返回正文的最大滚动量（像素）。
    pub fn max_scroll(&self) -> f32 {
        (self.content_h - self.body.h).max(0.0)
    }

    /// 卡片顶部与标题行同高的一条，横跨两栏：其中没有部件的地方可以拖动卡片。
    pub fn title_strip(&self) -> Rect {
        Rect::new(self.card.x, self.card.y, self.card.w, self.header.h)
    }
}
