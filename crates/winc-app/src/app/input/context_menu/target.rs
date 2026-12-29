//! 菜单所作用的位置和对象。

use super::*;

/// 菜单所作用的目标：右键点击的位置，或弹出菜单的按钮。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuTarget {
    /// 菜单打开时的文档、预览提供者和选中项。
    PreviewProviders(
        DocumentId,
        std::sync::Arc<[(Option<crate::app::plugins::file_pages::FilePage>, String)]>,
        Option<usize>,
    ),
    /// 页面文字所在的标签和可选的输入框内容版本。
    PageCopy(DocumentId, Option<u64>),
    /// 插件页面上右键点中的图片。
    PageImage(DocumentId, crate::app::plugins::pages::MediaSource),
    /// 插件页面下拉菜单的标签、标识、打开时的选项、可选分组名和选中项。
    PageSelect(
        DocumentId,
        String,
        std::sync::Arc<[String]>,
        Option<std::sync::Arc<[Option<String>]>>,
        Option<u16>,
    ),
    /// 点击插件的标注后弹出的菜单。
    PluginNotes(std::sync::Arc<crate::app::plugins::code::NoteMenu>),
    /// 插件列表顶部的「添加插件」菜单。
    InstallPlugin,
    /// 插件列表顶部的分类筛选菜单。
    PluginCategory,
    /// 已安装的插件目录。
    Plugin(PathBuf),
    /// 社区插件列表中的一项。
    CommunityPlugin(usize),
    /// 插件设置的选项菜单。
    PluginChoice(Setting),
    /// 插件运行时输入对话框的选项菜单。
    PluginInputChoice(usize),
    /// 片段选择器或补全列表中的一个代码片段。
    Snippet(std::sync::Arc<crate::app::plugins::SnippetEntry>),
    /// 辅助栏标签栏上的一个辅助标签。
    AuxTab(crate::app::AuxTab),
    /// 底部面板「搜索」结果列表中的一行。
    SearchDock(usize),
    /// 文件树下方大纲的标题行。
    OutlineHeader,
    /// 文件树下方插件收缩栏的标题行。
    SectionHeader,
    /// 文件树中的一项，`None` 表示空白处，即根目录。
    Tree(Option<PathBuf>),
    /// 标签栏中的一个标签。
    Tab(DocumentId),
    /// 编辑区中当前标签的文字。
    Editor(DocumentId),
    /// 当前标签显示的图片（图片、SVG 的预览，含分栏预览右侧的 SVG）。
    Picture,
    /// Markdown 预览（分栏右边，或只看预览时整个编辑区），可带有点中的链接。
    Markdown(Option<MarkdownMenuLink>),
    /// Markdown 预览中块把手上的单元：一个顶层块，或顶层列表中的一项。带着弹出菜单时的文档
    /// 标识与版本号：菜单打开期间文档变了（外部重新读入、后台改动）时，块序号可能已经指向别的
    /// 块，菜单里的命令不再执行。
    MarkdownBlock(Element, DocStamp),
    /// 差异标签里的文字：`true` 是右侧（工作区，可以编辑），`false` 是左侧。
    Diff(DocumentId, bool),
    /// 差异标签中两侧的行号栏、逐行追溯一栏。
    DiffGutter(DocumentId),
    /// 逐行追溯一栏中已提交的一行。
    Blame(Box<crate::app::git::blame::BlamedLine>),
    /// 侧栏顶部的项目名。
    Project,
    /// 最近目录或文件的一行。
    Recent(PathBuf, bool),
    /// 设置的格式化页中格式化工具（修复工具）一组下面的「添加语言…」。
    AddLanguage(Task),
    /// 设置的格式化页中的「排除的语言」。
    SkipOnSave,
    /// 设置的外观页中的「语言」。
    Locale,
    /// 「首次设置」中的「主题」：深色（`true`）或浅色主题的列表。
    NamedTheme(bool),
    /// 设置的编辑器页中的「空白符」。
    Whitespace,
    /// 设置中的括号对引导线，`Setting::BracketGuides` 为竖向、`BracketGuidesHorizontal` 为横向。
    BracketGuides(Setting),
    /// 设置的编辑器页中的「Vim 剪贴板」。
    VimClipboard,
    /// 设置的编辑器页中「快捷键冲突」的一行：`Ctrl` 与这个字符的组合。
    VimKey(char),
    /// 设置的 Git 页中的「打开工作树」。
    OpenWorktree,
    /// 设置的「通用」页中的「启动页面」。
    StartupView,
    /// 设置的 Git 页中的「拉取方式」。
    PullMode,
    /// 设置的 Git 页中的「接口协议」。
    AiProtocol,
    /// 设置页的「日志位置」。
    LogPlacement,
    /// 设置的「通用」页中的「打开目录」。
    OpenFolderIn,
    /// 设置的编辑器页中的「拖入目录」。
    DropFolder,
    /// 设置的文件页中的文件树「排序方式」。
    TreeSortOrder,
    /// 「在文件中查找」设置的选项菜单。
    SearchStyle,
    /// 设置的编辑器页中的「自动保存」。
    AutoSave,
    /// 设置中「光标样式」一行的选项菜单，编辑器页和终端页由所属的设置项区分。
    CursorStyle(Setting),
    /// 设置中复制路径的分隔符一行的选项菜单，完整路径和相对路径由所属的设置项区分。
    PathSeparator(Setting),
    /// 设置的编辑器页中的「光标移动」。
    SmoothCaret,
    /// 设置的外观页中的「界面缩放」。
    Zoom,
    /// 设置的外观页中的「背景图片」。
    BackgroundImage,
    /// 设置的 Git 页中的「提交信息提示词」。
    CommitPrompt,
    /// 设置的外观页中的「背景显示方式」。
    BackgroundFit,
    /// 设置中「Markdown 预览正文宽度」的选项菜单。
    TextWidth,
    /// 选择分栏时预览所在的一侧。
    SplitPreviewPosition,
    /// 设置中「大纲位置」的选项菜单。
    OutlinePosition,
    /// 设置中「新建文件的默认语言」的选项菜单：纯文本和全部语言。
    DefaultLanguage,
    /// 设置的终端页中的「默认 Shell」。
    DefaultShell,
    /// 设置的远程页中打开的目录所在主机的「默认 shell」，菜单项与 [`Self::DefaultShell`] 相同。
    HostShell,
    /// 设置中的「代理」菜单。
    Proxy,
    /// 设置的终端页中的「位置」。
    TerminalPosition,
    /// 设置的终端页中的「标签位置」。
    TerminalTabPosition,
    /// 设置的终端页中的「Meta 键」。
    OptionAsMeta,
    /// 设置的终端页中的「右键单击」。
    RightClick,
    /// 设置中终端「终端外观」菜单。
    TerminalTheme,
    /// 状态栏当前文件项的大纲菜单。
    FileOutline,
    /// 设置中字体一行的下拉按钮。
    Font(Setting),
    /// 设置的格式化页中一种语言的格式化（修复）工具。
    Tool(Task, &'static str),
    /// 设置的语言服务器页中一种语言（语言 id）的第几个服务器（从 0 起，0 为主服务器）。
    LspServer(&'static str, usize),
    /// 状态栏中一个文档的缩进。
    Indent(DocumentId),
    /// 状态栏中一个文档的行尾。
    LineEnding(DocumentId),
    /// 状态栏中一个文档的编码。
    Encoding(DocumentId),
    /// 状态栏中一个文档的只读标记。
    ReadOnly(DocumentId),
    /// 「快捷键」页中的一行。
    Shortcut(winc_keymap::RowId),
    /// 「外观」页中深色（`true`）或浅色主题列表里第几个用户主题的缩略图。
    ThemeFile(bool, usize),
    /// 外观设置中的 VS Code 配色来源菜单。
    ImportTheme,
    /// 「快捷键」页「键位方案」一行的值。
    Keymap,
    /// 状态栏中一个文档的语言。
    Language(DocumentId),
    /// 可编辑的预览中，原文位置（字节偏移）所在的围栏代码块的语言。
    CodeLanguage(usize),
    /// 分支选择器里第几个分支（[`crate::app::git::GitState::branches`] 的下标）的操作。
    BranchOps(usize),
    /// 分支选择器中第几个标签（`GitState::tags` 的下标）行尾的「⋯」。
    TagOps(usize),
    /// 位置选择器里一个位置的操作：目录，以及它在当前仓库的工作树列表里的下标。
    Location(PathBuf, Option<usize>),
    /// 提交视图标题行的「⋯」。
    CommitMore,
    /// 提交视图「提交 ⌄」拆分按钮的箭头。
    CommitButton,
    /// 提交视图底部「上一次提交」那一栏的「⋯」。
    LastCommit,
    /// 文件树工具栏的「⋯」：收起的各个工具。
    TreeTools,
    /// 插件工具栏的「⋯」：放不下而收起的插件按钮。
    PluginOverflow,
    /// 标签栏最右端「⌄」弹出的标签列表。
    TabList,
    /// 表格预览底栏左侧列表按钮弹出的全部工作表/数据表列表。
    TableSheets,
    /// 编辑区有终端时标签栏的「+」弹出的菜单：新建文件、新建终端。
    NewTab,
    /// 右键点击标签栏「+」按钮：新建文件、打开文件/目录、最近打开的文件等。
    NewTabContext,
    /// 搜索历史下拉列表：`true` 为全局搜索面板，`false` 为编辑区查找条。
    SearchHistory(bool),
    /// LaTeX 预览右上角的错误数弹出的错误列表。
    LatexProblems,
    /// 状态栏中的语言服务器菜单。
    Lsp(DocumentId),
    /// 按文件分组的语言服务器问题列表。
    LspProblems,
    /// 光标处的代码操作菜单。
    LspActions,
    /// 终端面板标签栏上的运行配置列表。
    RunConfigs,
    /// 调试面板工具栏上的调试配置名：选择配置。
    DebugConfigs,
    /// 调试面板变量列表中的一项：弹出菜单时记录变量的值。
    DebugVariable(String),
    /// 运行窗口动作条的「更多」。
    RunMore,
    /// Maven 工具窗口标题栏的「更多」。
    MavenTools,
    /// 终端面板标签栏上可选的 shell。
    TerminalShells,
    /// 辅助栏右上角「⋯」更多菜单：所在的停靠面板和当前显示的辅助标签。
    TerminalMore(crate::app::terminal::Dock, Option<crate::app::AuxTab>),
    /// 右侧窄栏竖向模式下顶栏左侧弹出的终端会话列表。
    TerminalPicker,
    /// 弹出菜单时的仓库和选区，后续刷新不改变命令目标。
    CommitFile(PathBuf, Vec<PathBuf>),
    /// 提交视图改动列表里的一个分组标题行（勾选式下管理自定义变更列表）：仓库根目录与分组。
    CommitGroup(PathBuf, crate::app::CommitGroup),
    /// 提交视图中一个仓库的标题行（含「没有更改的仓库」下的各行）：该仓库的根目录。
    Repository(PathBuf),
    /// 推送对话框的远程。
    FormRemote,
    /// 交互式变基列表第几行的处理方式。
    RebaseAction(usize),
    /// 提交视图里第几条储藏的菜单：应用、应用并删除、删除。
    StashRow(usize),
    /// 提交视图里储藏太多时「还有 N 条」弹出的菜单：每条储藏一个子菜单。
    StashList,
    /// 状态栏的位置菜单：弹出时的各个位置，菜单项按下标对应。
    StatusPlaces(Vec<Place>),
    /// 状态栏远程按钮的转发菜单：打开的目录所在的主机，弹出时的各个转发，以及没能恢复的转发，
    /// 菜单项按下标对应。
    Ports(
        winc_backend::Target,
        Vec<winc_backend::remote::PortForward>,
        Vec<winc_config::ForwardPort>,
    ),
    /// 日志标题栏的日期筛选。
    LogDate,
    /// 日志标题栏的「⋯」：显示哪几列。
    LogColumns,
    /// 日志里的一个提交（完整的提交号）。
    LogCommit(String),
    /// 日志里选中的一段提交（完整的提交号，新的在前）。
    LogCommits(Vec<String>),
    /// 提交视图中提交历史里的一个提交（完整的提交号）。
    HistoryCommit(String),
    /// 日志详情（或比较）里改动的一个文件：文件列表里的下标和文件的路径。
    LogFile(usize, PathBuf),
    /// 终端标签栏上的一个标签（编号），第二项为真时是竖向列表中拆分出的一个终端。
    TerminalTab(u16, bool),
    /// 右键点着的终端编号和命令块编号，菜单打开后不随当前焦点改变。
    Terminal(u16, Option<u32>),
    /// 全局搜索结果里的一行：文件的路径和该文件中第几处匹配（`None` 是文件行），和
    /// `GlobalSearch::selected` 的记法相同。
    SearchResult(PathBuf, Option<usize>),
    /// 状态栏路径一段的目录菜单（没有系统菜单时，各行是文件和目录，见 `PopupRow::Entry`）。
    Folder,
}

impl MenuTarget {
    /// 菜单命令是否依赖当前仓库或仓库列表；仓库切换或移除后必须关闭以免跨仓库误操作。
    pub(in crate::app) fn is_git_repository_scoped(&self) -> bool {
        matches!(
            self,
            Self::BranchOps(_)
                | Self::TagOps(_)
                | Self::Location(..)
                | Self::CommitMore
                | Self::CommitButton
                | Self::LastCommit
                | Self::CommitFile(..)
                | Self::CommitGroup(..)
                | Self::Repository(_)
                | Self::FormRemote
                | Self::RebaseAction(_)
                | Self::StashRow(_)
                | Self::StashList
                | Self::StatusPlaces(_)
                | Self::LogCommit(_)
                | Self::LogCommits(_)
                | Self::HistoryCommit(_)
                | Self::LogFile(..)
        )
    }
}
