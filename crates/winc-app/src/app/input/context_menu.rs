//! 右键菜单（文件树、标签栏和编辑区）、点击项目名弹出的最近项目菜单，以及状态栏和设置中的
//! 菜单。
//!
//! 每个菜单先用 [`MenuEntry`] 描述各项（文字、快捷键、图标、子菜单），再交给平台显示；
//! 选中后返回 [`MenuCommand`]，由 [`App::run_menu_command`] 统一执行。

use std::path::{Path, PathBuf};
use winc_editor::encoding::CHOICES;
use winc_editor::panes::Axis;

#[cfg(target_os = "macos")]
use cpui_render::Snapshot;
use winc_core::{Indent, LineEnding};
use winc_editor::format::{Auto, PRESETS, Task};
use winc_editor::{DocumentId, EntryKind};
use winc_lsp::NavigationKind;

use super::*;
use crate::app::git::location_picker::Place;
use crate::app::preview::markdown::drag::{DocStamp, Element};
use crate::app::settings::ProxyMode;
use crate::icons;
use winc_keymap::{Action, Context, Stroke};
use winc_layout::hit;

mod block;
mod checks;
mod command_label;
mod font_samples;
mod labels;
mod menu_icon;
mod menus;
mod paths;
mod picker;
mod popup;
mod prepare;
mod present;
mod run;
mod target;
mod targets;
pub use target::MenuTarget;

pub(crate) use block::BlockOp;
use command_label::command_label;
pub(crate) use font_samples::{FontSample, FontSamples};
use labels::submenu_lead;
pub(crate) use menu_icon::MenuIcon;
pub use menus::*;
pub(crate) use popup::{
    CHECK_COLUMN, GRID_COLS, ICON_COLUMN, POPUP_PAD, PopupCell, PopupLevel, PopupMenu, PopupRow,
    ProjectAction, ProjectActionRow, ProjectRow, RecentProjectRow, folder_level, grid_below,
    grid_from_below,
};

/// 返回跳转目标对应的快捷键命令。
fn navigation_action(kind: NavigationKind) -> Action {
    match kind {
        NavigationKind::Implementation => Action::GoToImplementation,
        NavigationKind::Supertypes => Action::GoToSupertypes,
        NavigationKind::Declaration => Action::GoToDeclaration,
        NavigationKind::TypeDefinition => Action::GoToTypeDefinition,
    }
}

/// 菜单项上显示的文字：标题、标题下方的一行小字，以及悬停提示。
#[derive(Debug, Clone, PartialEq)]
pub struct MenuLabel {
    /// 标题。
    pub title: String,
    /// 标题下方的小字。
    pub subtitle: Option<String>,
    /// 悬停提示。
    pub tooltip: Option<String>,
}

impl MenuLabel {
    /// 只有标题的文字。
    pub(crate) fn plain(title: &str) -> MenuLabel {
        MenuLabel {
            title: title.to_owned(),
            subtitle: None,
            tooltip: None,
        }
    }
}

/// 菜单项左边图标的宽和高（逻辑像素），等于 `icons::folder` 绘制的目录图标的尺寸 15×12。
const MENU_ICON: (f32, f32) = (15.0, 12.0);

/// 弹出系统菜单的按钮。
///
/// 菜单打开期间，按钮绘制为按下的样子。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuButton {
    /// 插件页面的下拉选择框。
    PageSelect,
    /// 侧栏顶部的项目名。
    Project,
    /// 提交视图标题行的「⋯」。
    CommitMore,
    /// 提交视图「提交 ⌄」拆分按钮的箭头。
    CommitButton,
    /// 提交视图底部「上一次提交」那一栏的「⋯」。
    LastCommit,
    /// 文件树工具栏收起按钮以后的「⋯」。
    TreeMore,
    /// 插件工具栏收起按钮以后的「⋯」。
    PluginOverflow,
    /// 栏上打开菜单的内置按钮。
    Bar(BarButtonId),
    /// 插件列表顶部的「添加插件」。
    AddPlugin,
    /// 插件列表顶部的分类筛选按钮。
    PluginCategory,
    /// 插件设置页标题行的「⋯」，参数为安装列表中的序号。
    PluginMenu(usize),
    /// 标签栏无法容纳全部标签时显示在最右端的「⌄」。
    TabList,
    /// 表格预览底栏最左侧的「全部表」列表图标按钮。
    TableSheets,
    /// 编辑区有终端时标签栏的「+」：新建文件或终端。
    NewTab,
    /// 查找条或全局搜索的搜索历史下拉按钮（`true` 为全局搜索）。
    SearchHistory(bool),
    /// 终端面板标签栏上的运行配置名。
    RunConfigs,
    /// 调试面板工具栏上的调试配置名。
    DebugConfigs,
    /// 运行窗口第二行动作条的「更多」。
    RunMore,
    /// 终端面板标签栏上「+」右边选 shell 的按钮。
    TerminalShells,
    /// 辅助栏右上角的「⋯」更多菜单按钮。
    TerminalMore,
    /// 右侧窄栏竖向模式下，顶栏左侧展开终端会话列表的下拉胶囊。
    TerminalPicker,
    /// 状态栏路径中的第几段（从 0 起）。
    Crumb(usize),
    /// 状态栏右侧的缩进、行尾等项。
    Status(StatusItem),
}

/// 菜单中的一条命令。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    /// 插件页面下拉菜单中的选项序号。
    PageOption(usize),
    /// 插件提供的菜单命令。
    PluginContribution(usize),
    /// 插件工具栏「更多」菜单中的按钮，参数为打开菜单时记下的按钮标识的序号。
    PluginButton(usize),
    /// 把代码片段复制到用户片段文件（`false`）或项目片段文件（`true`）以便修改。
    CustomizeSnippet(bool),
    /// 选择要安装的插件目录。
    PickPluginFolder,
    /// 选择要安装的插件压缩包。
    PickPluginArchive,
    /// 从 Git 地址安装插件。
    InstallPluginGit,
    /// 选择要作为开发插件加载的目录。
    PickDevelopmentPluginFolder,
    /// 打开新建插件的对话框。
    NewPlugin,
    /// 打开新建代码插件的对话框。
    NewCodePlugin,
    /// 用文件管理器打开已安装插件的父目录。
    OpenPluginsFolder,
    /// 从社区插件列表安装插件。
    InstallCommunityPlugin,
    /// 在浏览器中打开社区插件仓库页面。
    OpenCommunityPluginUrl,
    /// 在阅读标签中打开社区插件仓库的说明。
    ViewCommunityReadme,
    /// 在阅读标签中打开社区插件仓库中各插件的介绍。
    ViewCommunityOverview,
    /// 从已记录的 Git 地址更新插件。
    UpdatePluginFromGit,
    /// 在阅读标签中打开插件目录中的介绍。
    ViewPluginOverview,
    /// 在阅读标签中打开插件目录中的说明文件。
    ViewPluginReadme,
    /// 在阅读标签中打开插件目录中的更新日志。
    ViewPluginChangelog,
    /// 用文件管理器打开插件目录。
    OpenPluginFolder,
    /// 停止代码插件的进程并重新启动。
    RestartPluginProcess,
    /// 打开代码插件的输出记录。
    ShowPluginProcessLog,
    /// 移除插件。
    RemovePlugin,
    /// 举报已安装的插件。
    ReportPlugin,
    /// 举报市场中的插件。
    ReportCommunityPlugin,
    /// 更改一项插件权限。
    PluginGrant(usize, bool),
    /// 选择一项插件设置值。
    PluginChoice(usize),
    /// 插件列表筛选的分类，`None` 为全部分类。
    PluginCategory(Option<winc_config::plugin::Category>),
    /// 带 `discover` 的选项菜单中的一项。
    PluginPick(usize),
    /// 「打开方式」子菜单中的一项：0 为文本编辑器，其余为打开该文件的第几个插件页面（从 1 起）。
    OpenWith(usize),
    NewFile,
    NewFolder,
    /// 把一个目录加为窗口的附加目录。
    AddFolder,
    /// 从窗口中移除附加的目录，不改动磁盘上的内容。
    RemoveFolder,
    /// 给窗口中的这组目录起名。
    RenameGroup,
    /// 为最近目录设置别名。
    RenameRecent,
    /// 置顶（`true`）或取消置顶右键点击的最近目录。
    PinRecent(bool),
    /// 打开右键点击的最近条目。
    OpenRecentEntry(bool),
    /// 移除右键点击的最近条目。
    RemoveRecentEntry,
    /// 把窗口中的目录另存为项目文件。
    SaveProjectAs,
    /// 选择项目文件并打开。
    OpenProject,
    /// 保存尚无项目文件的项目。
    SaveProject,
    /// 选择图片作为当前项目的图标。
    ChangeProjectIcon,
    /// 移除当前项目的图标，恢复默认徽章。
    ResetProjectIcon,
    /// 关闭项目，窗口中是项目时代替「关闭目录」。
    CloseProject,
    /// 最近列表第几项是一组目录时，其子菜单的第一项：打开这一组。
    OpenGroup(usize),
    /// 最近列表第几项这一组中的第几个目录（0 为打开的目录）：单独打开它。
    GroupFolder(usize, usize),
    /// 用系统为该类文件设置的默认应用打开；目录在系统文件管理器中打开。
    OpenWithDefaultApp,
    /// 在系统文件管理器中显示。
    Reveal,
    OpenInTerminal,
    /// 在终端中运行文件树里的脚本文件。
    RunScript,
    /// 只在该目录中做全局搜索。
    FindInFolder,
    CopyPath,
    CopyRelativePath,
    CopyFileName,
    /// 将文件树中选中的文件复制为 Markdown 提示词。
    CopyAsPrompt,
    /// 编辑区：复制 `路径:行`。
    CopyReference,
    Rename,
    Delete,
    /// 文件树里多选时：在编辑区打开选中的各个文件（目录跳过）；搜索结果里：打开这一行所在的
    /// 文件，匹配行还选中这一处。
    OpenFiles,
    /// 文件树或标签栏里正好选中两个文件时，并排比较它们。
    CompareFiles,
    /// 保存右键点击的标签。
    Save,
    /// 为右键点击的标签选择新的保存路径。
    SaveAs,
    Close,
    CloseOthers,
    /// 固定（`true`）或取消固定标签。
    PinTab(bool),
    CloseRight,
    CloseLeft,
    /// 关闭所有没有未保存修改的标签。
    CloseSaved,
    CloseAll,
    /// 在右边、下边拆出新窗格打开这个标签。
    SplitRight,
    SplitDown,
    /// 把这个标签移到右边、下边新拆出的窗格。
    MoveToSplitRight,
    MoveToSplitDown,
    /// 把标签设为只读（`true`）或恢复为可以编辑。
    ReadOnly(bool),
    /// 把窗口里的全部标签设为只读（`true`）或恢复。
    ReadOnlyAll(bool),
    /// 「快捷键」页：按新键取代命令原有的快捷键。
    ShortcutChange,
    /// 「快捷键」页：给命令再加一个快捷键。
    ShortcutAdd,
    /// 「快捷键」页：移除命令的全部快捷键。
    ShortcutRemove,
    /// 「快捷键」页：恢复命令在键位方案中的快捷键。
    ShortcutReset,
    /// 「快捷键」页：改用一个键位方案。
    KeymapPreset(winc_keymap::Preset),
    /// 「快捷键」页：从第几处来源（`SettingsState::import_sources` 的下标）导入快捷键。
    ImportKeymap(usize),
    /// 「快捷键」页：选择独立的键位方案文件导入。
    ImportKeymapFile,
    /// 「快捷键」页：恢复全部命令的默认快捷键。
    ResetAllShortcuts,
    /// 「外观」页：在编辑区打开用户主题的文件。
    EditTheme,
    /// 「外观」页：确认后将用户主题文件移到回收站。
    DeleteTheme,
    /// 选择本地 VS Code 配色文件。
    ImportThemeFile,
    /// 扩展清单列出的第几个配色主题。
    ImportTheme(usize),
    /// 在文件树中显示并选中该文件。
    RevealInTree,
    /// 标签列表：切换到指定标签，参数为 `documents` 的下标。
    ShowTab(usize),
    /// 表格预览底栏「全部表」菜单：切换到指定工作表/数据表，参数为 `sheets` 的下标。
    ShowTableSheet(usize),
    /// LaTeX 编译的错误列表：打开出错的文件并跳到那一行，参数为第几个错误。
    LatexProblem(usize),
    /// 启动当前文档的语言服务器。
    LspStart,
    /// 停止当前文档的语言服务器。
    LspStop,
    /// 重新启动当前文档的语言服务器。
    LspRestart,
    /// 状态栏语言服务器菜单顶部展示的服务器名称与版本号（只读展示项）。
    LspInfo(usize),
    /// 显示服务器日志。
    LspLog,
    /// 文档使用多个服务器时显示其中一个的日志，参数为服务器在文档中的顺序（从 0 起）。
    LspLogOf(usize),
    /// 列出所有运行中服务器的诊断。
    LspProblems,
    /// 安装提供此语言的服务器的官方插件。
    LspInstallPlugin,
    /// 停用此项目的语言服务器：停止服务器并清除启用记录，再次打开时重新询问。
    LspRevoke,
    /// 不再为此项目显示语言服务器启动提示。
    LspSilence,
    /// 打开问题列表中的一项。
    LspProblem(usize),
    /// 问题列表中的文件标题，参数为该组第一项的下标。
    LspProblemFile(usize),
    /// 问题列表末尾的说明：超过上限而未列出的条数。
    LspProblemsHidden,
    /// 打开光标处的代码操作。
    LspCodeActions,
    /// 执行服务器返回的一项代码操作。
    LspApplyAction(usize),
    /// 代码操作菜单中一组的标题，参数为该组第一项的下标。
    LspActionGroup(usize),
    /// 为符号输入新名称。
    LspRename,
    /// LaTeX 编译的错误列表：询问要不要运行项目中没有运行的 `latexmkrc`。
    LatexRunRc,
    /// 选中第几个运行配置。
    RunSelect(usize),
    /// 选中第几个调试配置。
    DebugSelect(usize),
    /// 用第几个 shell 新建终端。
    NewTerminalShell(usize),
    /// 终端面板「+」菜单：选一台 SSH 主机，在其上新建终端。
    NewSshTerminal,
    /// 打开运行配置文件。
    RunEdit,
    /// 重新运行当前运行配置。
    RunRerun,
    /// 停止当前运行配置。
    RunStop,
    /// 关闭当前项目里的全部运行会话。
    RunClearAll,
    /// 关闭当前运行会话。
    RunCloseSession,
    /// 最大化 Maven 工具窗口。
    MavenMaximize,
    /// 还原 Maven 工具窗口。
    MavenRestore,
    /// 收起 Maven 工具窗口。
    MavenClose,
    /// 重新读取/识别当前目录下的运行配置。
    RunRescan,
    /// 项目名菜单：最近列表中的目录，参数为列表下标（从 0 起）。
    OpenRecent(usize),
    /// 移除菜单弹出时该位置显示的目录。
    RemoveRecentFolder(usize),
    /// 询问是否清空最近列表。
    ClearRecent,
    /// 项目名菜单：最近列表未列全时的「更多…」，在「打开最近的项目」面板中查找其余各项。
    MoreRecent,
    /// 项目名菜单（按住 `⌥`）：在新窗口中打开最近列表中的目录。
    OpenRecentInNewWindow(usize),
    /// 项目菜单：新建窗口。
    NewWindow,
    /// 文件树菜单：在新窗口中打开所选目录或文件。
    OpenInNewWindow,
    /// 标签菜单：把标签连同未保存的修改移到新窗口。
    MoveToNewWindow,
    /// 标签菜单：在新窗口中打开标签副本，保留原窗口中的标签。
    CopyToNewWindow,
    /// 将选中的标签移到另一个已打开的窗口。
    MoveToOtherWindow,
    OpenFolder,
    /// 项目菜单：打开 WSL 发行版中的目录。
    OpenWslFolder(usize),
    /// 项目菜单：连接到 SSH 主机，输入主机和目录。
    RemoteConnect,
    /// 项目菜单的 SSH 子菜单：连接 `ssh` 配置中的第几个主机（见 `remote::hosts`）。
    RemoteHost(usize),
    /// 项目菜单的 SSH 子菜单：连接没有列出的主机。
    RemoteOther,
    /// 项目菜单：关闭打开的远端目录并断开到该主机的连接。
    RemoteDisconnect,
    /// 转发菜单：把远端主机上的一个端口转发到本机。
    ForwardPort,
    /// 转发菜单中第几个转发：在浏览器中打开本机的地址。
    PortOpen(usize),
    /// 转发菜单中第几个转发：复制本机的地址。
    PortCopy(usize),
    /// 转发菜单中第几个转发：停止转发，连接保留。
    PortStop(usize),
    /// 转发菜单中第几个没能恢复的转发：重新转发。
    PortRetry(usize),
    /// 转发菜单中第几个没能恢复的转发：不再为这台主机记住它。
    PortForget(usize),
    CloseFolder,
    /// 提交视图「⋯」：新建工作树（输入新分支的名字）。
    NewWorktree,
    /// 位置选择器的操作菜单：在当前窗口打开这个位置。
    LocationThisWindow,
    /// 位置选择器的操作菜单：在新窗口打开这个位置。
    LocationNewWindow,
    /// 位置选择器的操作菜单：在系统的文件管理器里显示。
    LocationReveal,
    /// 位置选择器的操作菜单：把这个工作树的分支合并到当前分支。
    LocationMerge,
    /// 位置选择器的操作菜单：移除这个工作树。
    LocationRemove,
    /// 位置选择器的操作菜单：清理目录已不存在的工作树。
    LocationPrune,
    /// 位置选择器的操作菜单：把仓库从列表中移除（不删除文件），再次手动添加前不再列出。
    LocationForget,
    Cut,
    Copy,
    /// Markdown 预览中复制选区对应的 Markdown 原文（保留标题、列表、粗体、公式等格式）。
    CopyMarkdown,
    Paste,
    /// 远端的文件树：把这一项（多选时选中的各项）下载到本机的一个目录。
    Download,
    GoToDefinition,
    GoToDefinitionBeside,
    /// 转到当前文档的语言服务器支持的符号位置。
    LspNavigate(NavigationKind),
    /// 打开光标处的链接。
    OpenLink,
    FindReferences,
    /// 有选区时在文件中查找选中的文字。
    FindInFiles,
    /// 在当前行添加书签。
    AddBookmark,
    /// 删除当前行的书签。
    RemoveBookmark,
    /// 列出当前文档的全部书签。
    ListBookmarks,
    /// 设置或移除当前行的断点。
    ToggleBreakpoint,
    Format,
    FormatSelection,
    Fix,
    /// 编辑区菜单「比较」中的一项：把整篇文档与剪贴板中的文字比较。
    CompareWithClipboard,
    /// 同 [`MenuCommand::CompareWithClipboard`]，有选区时比较选中部分。
    CompareSelectionWithClipboard,
    /// 编辑区菜单「比较」中的一项：把文档与磁盘上已保存的版本比较。
    CompareWithSaved,
    /// 将文件与指定 Git 分支或标签中的版本比较。
    CompareWithBranch,
    CompareWithPrevious,
    /// 标签菜单中的一项：把这个标签与当前标签比较。
    CompareWithActive,
    /// 标签菜单「与其他标签比较」中的一项：把这个标签与第 `i` 个标签比较，参数为 `documents` 的
    /// 下标。
    CompareWithTab(usize),
    /// 设置中「添加语言…」菜单的一项，参数为语言在 `winc_syntax::languages()` 中的序号（从 0 起）。
    Language(usize),
    /// 设置中「排除的语言」菜单的一项：切换某种语言保存时是否跳过格式化和修复，
    /// 参数为语言序号（从 0 起）。
    SkipOnSave(usize),
    /// 设置中「语言」菜单的一项，参数为 [`LocaleChoice::ALL`](winc_i18n::LocaleChoice::ALL)
    /// 中的序号（从 0 起）。
    Locale(usize),
    /// 「首次设置」中「主题」菜单的一项：深色（`true`）或浅色主题列表中的序号（从 0 起）。
    NamedTheme(bool, usize),
    /// 设置中「空白符」菜单的一项，参数为
    /// [`RenderWhitespace::ALL`](winc_config::RenderWhitespace::ALL) 中的序号（从 0 起）。
    Whitespace(usize),
    /// 括号对引导线的设置项，以及 [`BracketGuides::ALL`](winc_config::BracketGuides::ALL) 中的
    /// 序号（从 0 起）。
    BracketGuides(Setting, usize),
    /// 设置中「Vim 剪贴板」菜单的一项，参数为
    /// [`VimClipboard::ALL`](winc_config::VimClipboard::ALL) 中的序号（从 0 起）。
    VimClipboard(usize),
    /// 设置中「快捷键冲突」一行的菜单项：交给 Vim（`true`）或编辑器。
    VimKeyOwner(bool),
    /// 设置中「打开工作树」菜单的一项，参数为
    /// [`WorktreeOpen::ALL`](winc_config::WorktreeOpen::ALL) 中的序号（从 0 起）。
    OpenWorktree(usize),
    /// 设置中「启动页面」菜单的一项，参数为 [`StartupView::ALL`](winc_config::StartupView::ALL)
    /// 中的序号（从 0 起）。
    StartupView(usize),
    /// 设置中「拉取方式」菜单的一项，参数为 [`PullMode::ALL`](winc_config::PullMode::ALL) 中的
    /// 序号（从 0 起）。
    PullMode(usize),
    /// 设置中「接口协议」菜单的一项，参数为 [`AiProtocol::ALL`](winc_config::AiProtocol::ALL)
    /// 中的序号（从 0 起）。
    AiProtocol(usize),
    /// 设置页「日志位置」菜单中的第几项（`winc_config::LogPlacement::ALL` 的下标）。
    LogPlacement(usize),
    /// 设置中「打开目录」菜单的一项，参数为
    /// [`OPEN_FOLDER_CHOICES`](winc_layout::OPEN_FOLDER_CHOICES) 中的序号（从 0 起）。
    OpenFolderIn(usize),
    /// 设置中「拖入目录」菜单的一项，参数为
    /// [`FolderDrop::ALL`](winc_config::FolderDrop::ALL) 中的序号（从 0 起）。
    DropFolder(usize),
    /// 设置中文件树「排序方式」菜单的一项，参数为
    /// [`TreeSortOrder::ALL`](winc_config::TreeSortOrder::ALL) 中的序号（从 0 起）。
    TreeSortOrder(usize),
    /// 「在文件中查找」设置的选项：[`SearchStyle::ALL`](winc_config::SearchStyle::ALL) 中的序号。
    SearchStyle(usize),
    /// 设置中「自动保存」菜单的一项，参数为
    /// [`AutoSave::ALL`](winc_config::AutoSave::ALL) 中的序号（从 0 起）。
    AutoSave(usize),
    /// 设置中「光标样式」菜单的一项，参数为
    /// [`CursorStyle::ALL`](winc_config::CursorStyle::ALL) 中的序号（从 0 起）。
    CursorStyle(usize),
    /// 设置中「复制路径的分隔符」菜单的一项，参数为
    /// [`PathSeparator::ALL`](winc_config::PathSeparator::ALL) 中的序号（从 0 起）。
    PathSeparator(usize),
    /// 设置中「光标移动」菜单的一项，参数为
    /// [`SmoothCaret::ALL`](winc_config::SmoothCaret::ALL) 中的序号（从 0 起）。
    SmoothCaret(usize),
    /// 设置中「默认 Shell」菜单的一项：`None` 为系统默认，`Some(i)` 为检测到的第 `i` 个 shell
    /// （从 0 起）。
    DefaultShell(Option<usize>),
    /// 设置中「默认 Shell」菜单的「自定义命令…」，进入输入框。
    DefaultShellCustom,
    /// 代理菜单的一项。
    ProxyMode(ProxyMode),
    /// 设置中「界面缩放」菜单的一项，参数为 [`ZOOM_STEPS`](crate::app::settings::ZOOM_STEPS)
    /// 中的序号（从 0 起）。
    Zoom(usize),
    /// 背景图片菜单：选择一张图片。
    BackgroundChoose,
    /// 背景图片菜单：不使用背景图片。
    BackgroundNone,
    /// 提交信息提示词菜单：在编辑区编辑。
    CommitPromptEdit,
    /// 提交信息提示词菜单：恢复内置的提示词。
    CommitPromptReset,
    /// 设置中「背景显示方式」菜单的一项，参数为
    /// [`BackgroundFit::ALL`](winc_config::BackgroundFit::ALL) 中的序号（从 0 起）。
    BackgroundFit(usize),
    /// [`TextWidth::ALL`](winc_config::TextWidth::ALL) 中的序号（从 0 起）。
    TextWidth(usize),
    /// 分栏时预览所在的位置。
    SplitPreviewPosition(winc_config::SplitPosition),
    /// 设置中「大纲位置」菜单的一项。
    OutlinePosition(winc_config::OutlinePosition),
    /// 大纲标题行、大纲标签菜单中的一项：把大纲移到文件树下方或某个辅助栏。
    MoveOutline(winc_config::OutlinePosition),
    /// 大纲、插件收缩栏标题行菜单中的一项：显示或关闭大纲。
    ToggleOutline,
    /// 辅助标签菜单中的一项：把这个辅助标签移到右侧（`true`）或下方的辅助栏。
    MoveAuxTabs(bool),
    /// 设置中终端「位置」菜单的一项：`true` 为右侧，`false` 为底部。
    TerminalPosition(bool),
    /// 设置中终端「标签位置」菜单的一项：`true` 为右侧，`false` 为顶部。
    TerminalTabPosition(bool),
    /// 设置中「Meta 键」菜单的一项，参数为
    /// [`OptionAsMeta::ALL`](winc_config::OptionAsMeta::ALL) 中的序号（从 0 起）。
    OptionAsMeta(usize),
    /// 设置中终端「右键单击」菜单的一项，参数为
    /// [`TerminalRightClick::ALL`](winc_config::TerminalRightClick::ALL) 中的序号（从 0 起）。
    RightClick(usize),
    /// 设置中终端「终端外观」菜单的一项，参数为
    /// [`ThemeChoice::ALL`](winc_config::ThemeChoice::ALL) 中的序号（从 0 起）。
    TerminalTheme(usize),
    /// 状态栏当前文件大纲菜单的一项，参数为 `OutlineState::items` 中的下标。
    OutlineItem(usize),
    /// 状态栏当前文件大纲菜单为空时的禁用说明项。
    OutlineEmpty,
    /// 设置中字体菜单的「系统默认」（终端字体为「跟随编辑器」）。
    FontDefault,
    /// 设置中字体菜单的一项，参数为 [`cpui_render::installed_fonts`] 中的序号（从 0 起）。
    Font(usize),
    /// 设置中字体菜单「后备字体」中的一项，参数同 [`MenuCommand::Font`]：加入或移出字体列表。
    FallbackFont(usize),
    /// 设置中某种语言的格式化（修复）工具：自动选择。
    ToolAuto,
    /// 设置中某种语言的格式化（修复）工具：预设，参数为 `PRESETS` 中的序号（从 0 起）。
    ToolPreset(usize),
    /// 设置中某种语言的格式化（修复）工具：自定义命令，进入输入框。
    ToolCustom,
    /// 设置中某种语言的格式化（修复）工具：显示安装方法。
    ToolInstall,
    /// 设置中某种语言的格式化工具：把这种语言从列表中移除。
    ToolRemove,
    /// 停用这种语言的工具或语言服务器。
    ToolDisable,
    /// 设置中某种语言的语言服务器：参数为 `App::lsp_choices` 中从 0 起的序号。
    LspServerChoice(usize),
    /// 设置中某种语言的语言服务器：删除配置的命令，恢复按插件声明的顺序选取。
    LspDefault,
    /// 设置中某种语言的语言服务器：添加一个与主服务器同时运行的服务器。
    LspAddServer,
    /// 设置中某种语言的语言服务器：在配置文件中编辑这个服务器的设置（`lsp.servers`）。
    LspServerSettings,
    /// 设置中某种语言的格式化工具或语言服务器：去掉打开的目录所在主机的命令，改用全局的设置。
    HostUseGlobal,
    IndentUsingSpaces,
    IndentUsingTabs,
    /// 缩进宽度：空格缩进时为空格数，制表符缩进时为一个 Tab 占的列数。
    IndentSize(usize),
    /// 把已有的缩进转换为空格。
    ConvertToSpaces,
    /// 把已有的缩进转换为制表符。
    ConvertToTabs,
    /// 从内容中重新检测缩进方式。
    DetectIndentation,
    /// 更换行尾。
    LineEnding(LineEnding),
    /// 通过编码重新打开，参数为编码在 `encoding::CHOICES` 中的序号（从 0 起）。
    ReopenEncoding(usize),
    /// 改按十六进制查看文件的字节。
    ReopenHex,
    /// 十六进制视图：把选中的字节按文字复制。
    HexCopyText,
    /// 十六进制视图：转到偏移。
    HexGoTo,
    /// 通过编码保存，参数为编码在 `encoding::CHOICES` 中的序号（从 0 起）。
    SaveEncoding(usize),
    /// 状态栏语言菜单：改用这种语言，参数为语言在 `winc_syntax::languages()` 中的序号（从 0 起）。
    UseLanguage(usize),
    /// 状态栏语言菜单：改为纯文本。
    UsePlainText,
    /// 状态栏语言菜单：打开可搜索筛选的语言选择面板。
    SearchLanguage,
    /// 状态栏语言菜单：按文件名重新识别。
    DetectLanguage,
    /// Git：获取所有远程。
    GitFetch,
    /// Git：拉取。
    GitPull,
    /// 拉取并把本地提交变基到上游（`pull --rebase`）。
    GitPullRebase,
    /// 拉取并合并（`git pull --no-rebase`）：拉取方式设为变基时按住 ⌥ 换出。
    GitPullMerge,
    /// 添加远程仓库。
    GitAddRemote,
    /// 对第几个远程仓库做的事。
    GitRemote(crate::app::git::branch::RemoteOp, usize),
    /// Git：推送当前分支。
    GitPush,
    /// Git：继续停下来的合并、变基……（合并是打开提交视图去完成）。
    GitContinue,
    /// 菜单项「Git：中止停下来的合并、变基……」。
    /// 分支选择器中对第几个标签做的事：`None` 是签出，其余见
    /// [`TagOp`](crate::app::git::branch::TagOp)。
    PickerTag(Option<crate::app::git::branch::TagOp>, usize),
    GitAbort,
    /// 跳过变基、拣选、还原正在处理的提交，继续处理其后的提交。
    GitSkip,
    /// 对分支列表里第几个分支做的事。
    GitBranch(crate::app::git::branch::BranchOp, usize),
    /// 提交视图里的文件：打开它和 `HEAD` 的差异。逐行追溯中的一行：打开所属提交对文件的改动。
    GitShowDiff,
    /// 逐行追溯中的一行：在日志中选中所属的提交。
    BlameShowCommit,
    /// 提交视图里的文件：在编辑区打开文件本身。
    GitOpenFile,
    /// 变更列表模式下从文件右键添加到 Git（`git add`）。
    GitAddFile,
    /// 变更列表模式下从文件右键提交此文件（切到提交面板、仅勾选此文件并聚焦输入框）。
    GitCommitFile,
    /// 提交视图里的文件：回滚这一个文件（先确认）。
    GitRollbackFile,
    /// 提交视图里的冲突文件：整份采用当前（`Ours`）或传入（`Theirs`）版本并标记为已解决（先确认）。
    GitResolveConflict(winc_editor::git::ConflictSide),
    /// 提交视图里的冲突文件：将冲突标记已清除的文件直接标记为已解决（`git add`）。
    GitMarkResolved,
    /// 提交视图：储藏选中的文件（先输入说明）。
    GitStashFiles,
    /// 提交视图、文件树：把未跟踪的文件或目录按给定的范围加入 `.gitignore` 或
    /// `.git/info/exclude`。
    GitIgnore(
        winc_editor::git::IgnoreFile,
        crate::app::git::commit::IgnoreKind,
    ),
    /// 提交视图里多选时：勾上（`true`）或勾掉选中的各个文件。
    CommitCheck(bool),
    /// 两个文件的比较：把光标处的一段改动复制到左侧的文件。
    DiffCopyToLeft,
    /// 两个文件的比较：把光标处的一段改动复制到右侧的文件。
    DiffCopyToRight,
    /// 差异里的文字：把光标处的一处改动换回 `HEAD` 的样子。
    GitRevertHunk,
    /// 文件树、标签上的文件：打开它的 Git 历史。
    FileHistory,
    /// 状态栏的位置菜单：切换到第几个位置。
    StatusPlace(usize),
    /// 推送对话框的远程：远程列表里第几个。
    FormRemote(usize),
    /// 日志列表显示、隐藏一列。
    LogColumn(crate::app::git::log::LogColumn),
    /// 日志视图选项：切换是否仅显示第一父提交（`--first-parent`）。
    LogFirstParent,
    /// 日志的日期筛选：只看最近几天的提交，0 是全部日期。
    LogSince(u32),
    /// 日志里的提交：签出（有本地分支指着它就签出该分支，没有就签出提交本身，先确认）。
    LogCheckout,
    /// 日志里的提交：从这里新建分支（输入名字）。
    LogNewBranch,
    /// 日志：在新工作树中签出这个提交（有能签出的本地分支指着它时签出该分支）。
    LogNewWorktree,
    /// 日志里的提交：拣选到当前分支（cherry-pick）。
    LogCherryPick,
    /// 日志里的提交：撤销（revert，新提交一次反过来的改动）。
    LogRevert,
    /// 日志里的提交：把当前分支重置到这里，保留改动并暂存（`reset --soft`）。
    LogResetSoft,
    /// 同上，保留改动不暂存（`reset --mixed`）。
    LogResetMixed,
    /// 同上，丢弃改动（`reset --hard`，先确认）。
    LogResetHard,
    /// 日志里的提交：在这里打一个标签（输入名字）。
    LogNewTag,
    /// 从这个提交开始交互式变基。
    LogInteractiveRebase,
    /// 日志里的提交：编辑提交说明（`HEAD` 修改上一次提交，更早的提交变基）。
    LogReword,
    /// 日志里的提交：把要提交的更改修正到它（`fixup!`），只留它原来的说明。
    LogFixup,
    /// 日志里的提交：把要提交的更改压缩到它（`squash!`），两段说明都留下。
    LogSquashInto,
    /// 日志里选中的一段提交：压缩成一个提交，说明在对话框里编辑。
    LogSquashCommits,
    /// 日志里选中的两个提交：比较两者。
    LogCompareCommits,
    /// 日志里的提交：删除它，之后的提交重新应用（先确认）。
    LogDropCommit,
    /// 日志里 `HEAD` 指向的提交：撤销提交，更改留在暂存区（先确认）。
    LogUndoCommit,
    /// 日志里的提交：把它和之前的提交推送到远程（推送对话框）。
    LogPushUpTo,
    /// 日志里的提交：转到它的子提交。
    LogGoToChild,
    /// 日志里的提交：转到它的父提交。
    LogGoToParent,
    /// 交互式变基列表一行的处理方式。
    RebaseAction(winc_editor::git::RebaseAction),
    /// 对提交上第几个标签做的事。
    LogTag(crate::app::git::branch::TagOp, usize),
    /// 日志里的提交：复制完整的提交号。
    LogCopyOid,
    /// 日志里的提交：复制前 7 位提交号。
    LogCopyShortOid,
    /// 日志里的提交：复制完整的说明。
    LogCopyMessage,
    /// 日志里的提交：复制它的补丁（`git format-patch`）。
    LogCopyPatch,
    /// 在浏览器中打开远程仓库里的这个提交。
    LogOpenInBrowser,
    /// 复制远程仓库里这个提交的网页链接。
    LogCopyWebLink,
    /// 日志里改动的一个文件：把它在这个提交里的版本和工作区里的版本并排比较。
    LogCompareWithLocal,
    /// 日志详情中的文件：将该文件恢复为此提交/版本的内容到工作区。
    LogRestoreFile,
    /// 日志：转到提交号、分支或标签。
    LogGoTo,
    /// 日志里的提交：与当前本地工作区比较。
    LogCompareWorktree,
    /// 日志里的提交：与输入的提交号、分支或标签比较。
    LogCompareRevision,
    /// 日志里的提交：在弹窗中展示全部引用（分支与标签）。
    LogShowRefs,
    /// 提交历史里的提交：在日志中选中它。
    LogShowInLog,
    /// 编辑区：开关逐行追溯（开着时打勾）。
    ToggleBlame,
    /// 开关三栏审阅中第 `part` 栏（左 0、结果 1、右 2）的逐行追溯。
    MergeBlame(usize),
    /// 提交视图「⋯」：储藏改动（输入说明）。
    GitStash,
    /// 提交视图「⋯」：对第几条储藏做的事。
    GitStashOp(crate::app::git::branch::StashOp, usize),
    /// 删除列表中的全部储藏。
    GitDropAllStashes,
    /// 提交视图的「⋯」里的一条 Git 命令：与命令面板中的同名命令相同，标题去掉前面的「Git：」。
    GitAction(Action),
    /// 提交视图的「⋯」：提交，与提交按钮相同。
    CommitRun,
    /// 提交视图的「⋯」：放弃全部已跟踪文件的更改（先确认）。
    CommitDiscardAll,
    /// 提交视图：新建自定义变更列表。
    CommitChangelistNew,
    /// 提交视图：重命名自定义变更列表。
    CommitChangelistRename,
    /// 提交视图：删除自定义变更列表（不丢弃文件修改，文件回到默认列表）。
    CommitChangelistDelete,
    /// 提交视图：设为活动变更列表。
    CommitChangelistSetActive,
    /// 提交视图：将选中文件移动到指定变更列表（`None` 为默认列表）。
    CommitChangelistMove(Option<u32>),
    /// 变更列表中放弃当前仓库已勾选文件的更改（先确认）。
    CommitDiscardChecked,
    /// 提交视图的「⋯」：变更列表里勾上（为真）或取消勾选全部文件。
    CommitCheckAll(bool),
    /// 提交视图的「⋯」：按目录排成树（排成树时打勾）。
    CommitTree,
    /// 提交视图的「⋯」：平铺成列表，每个文件一行（平铺时打勾）。
    CommitList,
    /// 提交视图的「⋯」：变更列表，用勾选框决定提交什么（是这种视图时打勾）。
    CommitChangeList,
    /// 提交视图的「⋯」：各组里文件的排序方式（是这种方式时打勾）。
    CommitSortBy(crate::app::CommitSort),
    /// 提交视图：在当前仓库的更改之后列出其他仓库的更改（开着时打勾）。
    CommitAllRepositories,
    /// 提交视图：显示暂存区，列表分出「已暂存的更改」一组（开着时打勾）。
    CommitStagingArea,
    /// 提交视图的「⋯」：展开所有组和目录。
    CommitExpandAll,
    /// 提交视图的「⋯」：收起所有组。
    CommitCollapseAll,
    /// 提交视图的「⋯」：在只读标签中打开 Git 操作的输出。
    GitShowOutput,
    /// 撤销上一次提交（先确认）。
    CommitUndo,
    /// 复制上一次提交的提交号。
    CommitCopyOid,
    /// 「提交 ⌄」：提交以后继续推送。
    CommitPush,
    /// 「提交 ⌄」：提交以后与上游同步（先拉取再推送）。
    CommitSync,
    /// 「提交 ⌄」（卡片太窄、底行放不下勾选框时）和「上一次提交」的「⋯」：开关「修改上一次
    /// 提交」（开着时打勾）。
    CommitAmend,
    /// 提交按钮的菜单：这个仓库提交时附加签署行（开着时打勾）。
    CommitSignOff,
    /// 提交按钮的菜单：下一次提交不运行钩子（开着时打勾，提交成功后关闭）。
    CommitNoVerify,
    /// 提交按钮的菜单：提交前检查新增的 TODO（开着时打勾）。
    CommitCheckTodo,
    /// 提交按钮的菜单：提交前格式化要提交的文件（开着时打勾）。
    CommitReformat,
    /// 提交按钮的菜单：提交前修复要提交的文件中的问题（开着时打勾）。
    CommitFix,
    /// 提交按钮的菜单：最近的第几条提交信息。
    CommitMessage(usize),
    /// 提交按钮的菜单：添加第几个共同作者。
    CommitCoAuthor(usize),
    /// 文件树工具栏的「⋯」：刷新目录。
    TreeRefresh,
    /// 文件树工具栏的「⋯」：折叠所有目录。
    TreeCollapseAll,
    /// 文件树工具栏的「⋯」：定位当前文件。
    TreeLocate,
    /// 文件树工具栏的「⋯」：显示或隐藏「已打开的编辑器」面板。
    ToggleOpenEditors,
    /// 文件树工具栏的「⋯」：启用或关闭「大纲」面板（联动设置 `editor.outline`）。
    ToggleOutlineSection,
    /// 打开文件树的过滤框。
    TreeFilter,
    SelectAll,
    /// Markdown 预览：把光标放到右键点中的字在原文中的位置，切回文字（只看预览时改为分栏）。
    RevealSource,
    /// Markdown 预览：显示行号（显示时打勾）。
    MarkdownLineNumbers,
    /// 终端：查找。
    TerminalFind,
    /// 终端：清屏和回滚缓冲。
    TerminalClear,
    /// 终端：最大化面板（最大化时打勾）。
    TerminalMaximize,
    /// 把终端面板停靠到另一边。
    TerminalDock,
    NewTerminal,
    /// 标签栏「+」菜单的「新建文件」：在当前窗格新建未命名文件。
    NewUntitled,
    /// 打开系统文件对话框选择文件。
    OpenFile,
    /// 打开最近文件列表中的第 `i` 项。
    OpenRecentFile(usize),
    /// 选中搜索历史中的第 `i` 项（最新在前）。
    PickSearchHistory(usize),
    /// 清空搜索历史。
    ClearSearchHistory,
    /// 空搜索历史占位项（不可点击）。
    EmptySearchHistory,
    /// 标签栏「+」菜单的「新建终端」：在当前窗格新建终端，使用默认 shell。
    NewEditorTerminal,
    /// 标签栏「+」菜单中的一个 shell（`App::terminal_shell_list` 中的序号）：用它在当前窗格
    /// 新建终端。
    NewEditorTerminalShell(usize),
    /// 终端：拆分标签，新终端在当前终端的目录里启动。方向为空时跟随停靠位置。
    SplitTerminal(Option<Axis>),
    /// 终端：向右分栏（面板在下方时）。
    MoveTerminalRight,
    /// 终端：向下分栏（面板在右侧时）。
    MoveTerminalDown,
    /// 将终端标签移到另一侧的面板。
    MoveTerminalToDock(bool),
    /// 把终端标签移到编辑区。
    MoveTerminalToEditor,
    /// 把编辑区里的终端标签移回终端面板。
    MoveTerminalToPanel,
    /// 终端标签：改名字。
    RenameTerminal,
    CloseTerminal,
    /// 终端标签：关闭其他终端标签。
    CloseOtherTerminals,
    /// 右侧窄栏下拉终端列表：切到第 `0` 个标签（若拆分则切到第 `1` 个窗格）。
    PickTerminal(usize, Option<usize>),
    /// 终端：右键点着的命令块的命令行。
    CopyCommand,
    /// 终端：右键点着的命令块的整段输出。
    CopyOutput,
    /// 终端：再运行一次右键点着的命令。
    Rerun,
    /// 搜索结果：替换这一行，`true` 是文件行（替换这个文件里剩下的全部匹配），`false` 是匹配行
    /// （只替换这一处）。
    ///
    /// 替换输入展开时才有。
    ReplaceResult(bool),
    /// 搜索结果：把这一行从结果中移除，不改文件。
    DismissResult,
    /// 搜索结果：复制当前全部匹配行到剪贴板。
    CopyAllSearchResults,
    /// 搜索结果：将当前全部搜索结果导出到新的编辑器标签页。
    OpenSearchInEditor,
    /// 可编辑的预览中光标位于表格内时的表格操作：增删行和列、修改对齐、删除整张表。
    ///
    /// 操作名与表格工具栏共用，见 `view::preview::markdown` 的 `table_tools`。
    Table(&'static str),
    /// 把右键点击的图片的宽度改为正文宽度的百分比，0 表示去掉写明的大小。
    ImageWidth(u32),
    /// 可编辑的预览：粘贴为纯文本。
    PastePlain,
    /// 在新标签中打开右键点击的本地图片。
    OpenImage,
    /// 把图片的像素复制到剪贴板：图片预览、Markdown 预览中的图片、文件树中的图片文件。
    CopyImage,
    /// 复制预览链接的显示文字。
    CopyLinkText,
    /// 复制预览链接的地址。
    CopyLinkUrl,
    /// 块把手菜单里的一项操作：复制、剪切、粘贴、删除、插入块、转换为。
    MarkdownBlock(BlockOp),
}

/// 行尾菜单中可列出的行尾；CR 只在文件原本就是 CR 时才列出。
const LINE_ENDINGS: [LineEnding; 3] = [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr];

/// 缩进宽度菜单中列出的宽度范围，1 到 8（空格数，或一个 Tab 占的列数）。
pub const INDENT_SIZES: std::ops::RangeInclusive<usize> = 1..=8;

impl MenuCommand {
    /// 是否由插件模块执行：插件贡献的菜单命令和片段的自定义。
    pub fn runs_in_plugins(self) -> bool {
        matches!(
            self,
            MenuCommand::PluginContribution(_)
                | MenuCommand::PluginButton(_)
                | MenuCommand::CustomizeSnippet(_)
                | MenuCommand::OpenWith(_)
        )
    }

    /// 返回菜单项的标题；带数据的项（最近的目录、工作树）由调用方给出标题，这里返回空串。
    pub fn label(self) -> &'static str {
        command_label(self)
    }

    /// 返回键位表中对应的命令，菜单右侧据此显示该命令的快捷键；没有对应命令时返回 `None`。
    pub fn action(self) -> Option<Action> {
        Some(match self {
            MenuCommand::GitAction(action) => action,
            // 日志中 ⌘C 复制选中提交的提交号；右键时选中的就是这个提交。
            MenuCommand::LogCopyOid => Action::Copy,
            MenuCommand::LogGoTo => Action::GitGoToRevision,
            MenuCommand::LogReword => Action::GitRewordCommit,
            MenuCommand::LogGoToChild => Action::GitGoToChildCommit,
            MenuCommand::LogGoToParent => Action::GitGoToParentCommit,
            MenuCommand::Reveal => Action::RevealInFinder,
            MenuCommand::OpenInTerminal => Action::OpenInTerminal,
            MenuCommand::FindInFolder => Action::FindInFolder,
            MenuCommand::CopyPath => Action::CopyPath,
            MenuCommand::CopyRelativePath => Action::CopyRelativePath,
            MenuCommand::CopyAsPrompt => Action::CopyAsPrompt,
            MenuCommand::CopyReference => Action::CopyReference,
            MenuCommand::Rename => Action::RenameFile,
            MenuCommand::Delete => Action::DeleteFile,
            MenuCommand::Save => Action::Save,
            MenuCommand::SaveAs => Action::SaveAs,
            MenuCommand::Close => Action::CloseTab,
            MenuCommand::CloseOthers => Action::CloseOtherTabs,
            MenuCommand::SplitRight => Action::SplitRight,
            MenuCommand::SplitDown => Action::SplitDown,
            MenuCommand::MoveToSplitRight => Action::MoveToSplitRight,
            MenuCommand::MoveToSplitDown => Action::MoveToSplitDown,
            MenuCommand::MoveToNewWindow => Action::MoveToNewWindow,
            MenuCommand::CopyToNewWindow => Action::CopyToNewWindow,
            MenuCommand::MoveToOtherWindow => Action::MoveToOtherWindow,
            MenuCommand::ReadOnly(_) => Action::ToggleReadOnly,
            MenuCommand::ReadOnlyAll(_) => Action::ToggleReadOnlyAll,
            MenuCommand::CloseAll => Action::CloseAllTabs,
            MenuCommand::NewWindow => Action::NewWindow,
            MenuCommand::MoreRecent => Action::OpenRecent,
            MenuCommand::OpenFolder => Action::OpenFolder,
            MenuCommand::CloseFolder | MenuCommand::CloseProject => Action::CloseFolder,
            MenuCommand::Cut => Action::Cut,
            MenuCommand::Copy => Action::Copy,
            MenuCommand::Paste => Action::Paste,
            MenuCommand::PastePlain => Action::MarkdownPastePlain,
            MenuCommand::SelectAll => Action::SelectAll,
            MenuCommand::TerminalFind => Action::FindInTerminal,
            MenuCommand::TerminalClear => Action::ClearTerminal,
            MenuCommand::TerminalMaximize => Action::MaximizeTerminal,
            MenuCommand::TerminalDock => Action::ToggleTerminalPosition,
            MenuCommand::NewTerminal => Action::NewTerminal,
            MenuCommand::NewUntitled => Action::NewFile,
            MenuCommand::OpenFile => Action::OpenFile,
            MenuCommand::NewEditorTerminal => Action::NewEditorTerminal,
            MenuCommand::NewSshTerminal => Action::NewSshTerminal,
            MenuCommand::SplitTerminal(None) => Action::SplitTerminal,
            MenuCommand::SplitTerminal(Some(Axis::Row)) => Action::SplitTerminalRight,
            MenuCommand::SplitTerminal(Some(Axis::Column)) => Action::SplitTerminalDown,
            MenuCommand::MoveTerminalRight | MenuCommand::MoveTerminalDown => {
                Action::MoveTerminalToGroup
            }
            MenuCommand::MoveTerminalToDock(_) => Action::MoveTerminalToOtherDock,
            MenuCommand::MoveTerminalToEditor => Action::MoveTerminalToEditor,
            MenuCommand::MoveTerminalToPanel => Action::MoveTerminalToPanel,
            MenuCommand::RenameTerminal => Action::RenameTerminal,
            MenuCommand::CloseTerminal => Action::CloseTerminal,
            MenuCommand::DiffCopyToLeft => Action::DiffCopyToLeft,
            MenuCommand::DiffCopyToRight => Action::DiffCopyToRight,
            MenuCommand::GitRevertHunk => Action::GitRevertChange,
            MenuCommand::ToggleBlame => Action::GitBlame,
            MenuCommand::GitShowDiff => Action::ChangesShowDiff,
            MenuCommand::GitOpenFile => Action::ChangesOpenSource,
            MenuCommand::GitRollbackFile => Action::ChangesRollback,
            MenuCommand::GoToDefinition => Action::GoToDefinition,
            MenuCommand::GoToDefinitionBeside => Action::GoToDefinitionBeside,
            MenuCommand::LspNavigate(kind) => navigation_action(kind),
            MenuCommand::OpenLink => Action::OpenLink,
            MenuCommand::FindReferences => Action::FindReferences,
            MenuCommand::FindInFiles => Action::FindInFiles,
            MenuCommand::LspCodeActions => Action::LspCodeActions,
            MenuCommand::LspRename => Action::LspRename,
            MenuCommand::AddBookmark | MenuCommand::RemoveBookmark => Action::ToggleBookmark,
            MenuCommand::ListBookmarks => Action::ListBookmarks,
            MenuCommand::ToggleBreakpoint => Action::ToggleBreakpoint,
            MenuCommand::Format => Action::Format,
            MenuCommand::FormatSelection => Action::FormatSelection,
            MenuCommand::Fix => Action::Fix,
            MenuCommand::CompareWithClipboard | MenuCommand::CompareSelectionWithClipboard => {
                Action::CompareWithClipboard
            }
            MenuCommand::CompareWithSaved => Action::CompareWithSaved,
            MenuCommand::CompareWithBranch => Action::GitCompareWithBranch,
            MenuCommand::CompareWithPrevious => Action::GitCompareWithPrevious,
            MenuCommand::NewFile => Action::NewFile,
            MenuCommand::TreeCollapseAll => Action::CollapseAllFolders,
            MenuCommand::IndentUsingSpaces => Action::IndentUsingSpaces,
            MenuCommand::IndentUsingTabs => Action::IndentUsingTabs,
            MenuCommand::ConvertToSpaces => Action::ConvertIndentationToSpaces,
            MenuCommand::ConvertToTabs => Action::ConvertIndentationToTabs,
            MenuCommand::DetectIndentation => Action::DetectIndentation,
            // 块把手菜单不显示快捷键。
            MenuCommand::MarkdownBlock(_) => return None,
            _ => return None,
        })
    }

    /// 返回菜单右侧显示的快捷键：在此菜单弹出位置可用的单个按键。
    ///
    /// 两步组合键无法写入系统菜单，因此不返回。同一个键在这里先给了别的命令时也不返回：
    /// 搜索面板里 `⌥⌘C` 是「区分大小写」开关，写在「复制路径」旁边时按下它不会生效。
    pub fn shortcut(self, context: Context) -> Option<Stroke> {
        // 右键菜单中的「新建文件…」是在点中的目录里新建，与 `⌘N` 新建未命名文档不同，
        // 因此不显示快捷键。
        if self == MenuCommand::NewFile {
            return None;
        }
        // 终端里的复制、粘贴另有终端的命令和键。
        let action = match (self.action()?, context) {
            (Action::Copy, Context::Terminal) => Action::TerminalCopy,
            (Action::Paste, Context::Terminal) => Action::TerminalPaste,
            (action, _) => action,
        };
        let stroke = winc_keymap::single_stroke(action, context)?;
        match winc_keymap::lookup(&winc_keymap::current(), stroke, None, context) {
            winc_keymap::Lookup::Run(actions) if actions.first() == Some(&action) => Some(stroke),
            _ => None,
        }
    }
}

/// 右键点击时记录的预览链接文字、可复制的地址和解析出的本地文件路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkdownMenuLink {
    text: std::sync::Arc<str>,
    url: Option<String>,
    path: Option<PathBuf>,
}

impl MarkdownMenuLink {
    fn at(app: &App, x: f32, y: f32) -> Option<Self> {
        let index = app.markdown_link_at(x, y)?;
        let (_, raw_url, text, _) = app.hits.markdown_links.get(index)?;
        let text = text.clone()?;
        // 脚注的地址和 EPUB 的书内锚点由预览生成，只复制显示的文字。
        let footnote = raw_url
            .strip_prefix("#fn-")
            .or_else(|| raw_url.strip_prefix("#fnref-"))
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let book_anchor = raw_url.starts_with('#')
            && app
                .editor
                .active()
                .is_some_and(|doc| doc.unsupported == Some(winc_editor::Unsupported::Epub));
        let path = (!footnote && !book_anchor)
            .then(|| app.resolve_link_path(raw_url))
            .flatten();
        let url = raw_url
            .strip_prefix(winc_preview::markdown::syntax::WIKI)
            .unwrap_or(raw_url);
        Some(Self {
            text,
            url: (!footnote && !book_anchor).then(|| url.to_owned()),
            path,
        })
    }
}

impl App {
    /// 将链接地址（含维基链接和相对/本地路径）解析为目标文件路径；外链或页内锚点返回 `None`。
    pub(in crate::app) fn resolve_link_path(&self, url: &str) -> Option<PathBuf> {
        if let Some(name) = url.strip_prefix(winc_preview::markdown::syntax::WIKI) {
            return self.wiki_target(name);
        }
        let doc = self.editor.active()?.path.as_deref()?;
        crate::app::preview::markdown::local_target(doc, url)
    }
}

/// 当前弹出的菜单：作用的目标和菜单项。
///
/// 菜单项是否打勾、显示什么文字都根据该目标计算。
#[derive(Debug, Clone)]
pub struct ContextMenu {
    /// 文件打开方式的菜单快照。
    pub(in crate::app) providers: Option<Box<crate::app::plugins::file_pages::Providers>>,
    /// 菜单作用的目标。
    pub target: MenuTarget,
    /// 日志菜单打开时的仓库。
    pub log_root: Option<PathBuf>,
    /// 菜单项。
    pub entries: Vec<MenuEntry>,
    /// 项目菜单弹出时的最近目录。
    pub recent: Vec<PathBuf>,
    /// 弹出菜单时的分支列表：菜单项中的分支下标按此列表解释。
    ///
    /// 菜单打开期间 Git 状态可能刷新，最新的列表与菜单项不再对应。只有分支、日志的分支筛选和
    /// 「基于」菜单记录此列表，其余菜单为空。
    pub branches: Vec<winc_editor::git::Branch>,
    /// 弹出菜单时的储藏列表：菜单项中的储藏下标按此列表解释，记录规则同 `branches`。
    pub stashes: Vec<winc_editor::git::Stash>,
    /// 弹出菜单时的标签列表：菜单项中的标签下标按此列表解释，记录规则同 `branches`。
    pub tags: Vec<String>,
    /// 没有系统菜单时在窗口里画出来的菜单；用系统菜单时为 `None`。
    pub popup: Option<PopupMenu>,
}

/// 文件树工具栏「⋯」菜单里的命令对应的工具。
fn tree_tool_of(command: MenuCommand) -> Option<TreeTool> {
    Some(match command {
        MenuCommand::NewFile => TreeTool::NewFile,
        MenuCommand::NewFolder => TreeTool::NewFolder,
        MenuCommand::TreeRefresh => TreeTool::Refresh,
        MenuCommand::TreeCollapseAll => TreeTool::CollapseAll,
        MenuCommand::TreeLocate => TreeTool::Locate,
        _ => return None,
    })
}

impl App {
    /// 文件树工具栏「⋯」的菜单：列出收起的各个工具，以及「已打开的编辑器」「大纲」等视图开关。
    ///
    /// 有收起的工具时把视图开关收进「视图」子菜单，避免顶层菜单把不可勾选的操作项与可勾选的视图
    /// 开关混排在一起；工具全部展开时直接列出视图开关。
    fn tree_tools_menu(&self) -> Vec<MenuEntry> {
        let mut entries: Vec<MenuEntry> = winc_layout::folded_tools(self.hits.tree_tools.len())
            .iter()
            .map(|&tool| {
                let command = match tool {
                    TreeTool::NewFile => MenuCommand::NewFile,
                    TreeTool::NewFolder => MenuCommand::NewFolder,
                    TreeTool::Refresh => MenuCommand::TreeRefresh,
                    TreeTool::CollapseAll => MenuCommand::TreeCollapseAll,
                    TreeTool::Locate => MenuCommand::TreeLocate,
                };
                MenuEntry::Item(command, true)
            })
            .collect();
        let mut views = vec![MenuEntry::Item(MenuCommand::ToggleOpenEditors, true)];
        if self.config.outline_position.unwrap_or_default() == winc_config::OutlinePosition::Sidebar
        {
            views.push(MenuEntry::Item(MenuCommand::ToggleOutlineSection, true));
        }
        if entries.is_empty() {
            views
        } else {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Submenu(
                winc_i18n::t!("menu-view").to_owned(),
                views,
            ));
            entries
        }
    }

    /// 处理对项目名的点击：在项目名下方弹出最近项目菜单。
    pub(in crate::app) fn open_project_menu(&mut self) {
        self.git_discover();
        self.git_scan_repositories();
        let hit = self.hits.project;
        self.open_button_menu(MenuButton::Project, MenuTarget::Project, menu_below(hit));
    }

    /// 从按钮 `button` 上弹出 `target` 的菜单（在 `at` 处，见 [`App::open_context_menu`]）：系统
    /// 菜单开着期间按钮画成按下的样子，菜单关掉以后还原。
    pub(in crate::app) fn open_button_menu(
        &mut self,
        button: MenuButton,
        target: MenuTarget,
        at: (f32, f32),
    ) {
        self.overlays.menu_button = Some(button);
        self.open_context_menu(target, at);
        // 窗口内的菜单或 macOS 上延后弹出的系统菜单还开着，关掉时再放开按钮。
        if self.popup().is_none() && !self.overlays.has_native_menu() {
            self.overlays.menu_button = None;
        }
        self.request_redraw();
    }

    /// 三栏合并/审阅的左右只读栏菜单：只提供「复制」和该栏的「逐行追溯」。
    fn merge_side_menu(&self, id: DocumentId, part: usize) -> Vec<MenuEntry> {
        let mut menu = vec![MenuEntry::Item(
            MenuCommand::Copy,
            self.merge_side_has_selection(part / 2),
        )];
        let can_blame = self.merge_panes_for(id).is_some_and(|panes| {
            panes.kind == crate::app::git::merge::PanesKind::Review
                || panes.sides[part / 2].blame.is_some()
        });
        if can_blame {
            menu.extend([
                MenuEntry::Separator,
                MenuEntry::Item(MenuCommand::MergeBlame(part), true),
            ]);
        }
        menu
    }

    /// 返回预览/所见即所得 Markdown 菜单顶部的链接复制项与本地文件快捷项。
    fn markdown_link_menu_for(&self, link: Option<&MarkdownMenuLink>) -> Vec<MenuEntry> {
        let file_entries = link
            .and_then(|l| l.path.as_deref())
            .map(|path| self.local_file_link_menu(path))
            .unwrap_or_default();
        markdown_link_menu(link, file_entries)
    }

    /// 返回指向本地/工作区文件的链接右键菜单项。
    fn local_file_link_menu(&self, path: &Path) -> Vec<MenuEntry> {
        let remote = winc_backend::is_remote(path);
        let exists = if remote {
            self.known_folder(path).is_some()
        } else {
            winc_backend::fs::metadata(path).is_ok()
        };
        let in_workspace = self
            .editor
            .workspace
            .as_ref()
            .is_some_and(|ws| ws.folder_of(path).is_some());
        local_file_link_entries(exists, remote, in_workspace)
    }
}
