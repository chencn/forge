//! 运行状态：最近打开的目录、每个目录上次的现场、退出时开着的目录和项目自带工具的选择。
//!
//! 状态由程序维护，保存为 `state.json`。读取时容错：格式错误时返回空状态，类型不符或越界的项
//! 被丢弃，其余仍然读取。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::json::Json;

/// 最近打开的目录的最大数量（个），全部列在「打开最近的项目」中。
pub const MAX_RECENT: usize = 150;

/// 最近打开的文件的最大数量（个），列在「打开最近的项目」的目录之后。
pub const MAX_RECENT_FILES: usize = 50;

/// 项目名菜单列出的最近目录数（个），与徽章颜色数相同：菜单中的目录颜色互不相同。
pub const RECENT_IN_MENU: usize = BADGE_COLORS;

/// 保存现场的目录数和退出时记下的其他窗口数的上限（个）。
pub const MAX_SESSIONS: usize = 10;

/// 项目徽章的颜色数量（种）。
pub const BADGE_COLORS: usize = 10;

/// 底部面板（终端、运行、Git 日志）默认的高度（逻辑像素）。
pub const DEFAULT_BOTTOM_PANEL_HEIGHT: f32 = 340.0;

/// 状态文件里底部面板高度迁移的版本：旧状态没有这个字段时，把低于当前默认高度的已保存
/// 高度一次性升到 [`DEFAULT_BOTTOM_PANEL_HEIGHT`]；之后的拖动结果照常保留。
const BOTTOM_HEIGHT_VERSION: f64 = 1.0;

/// 记住的提交信息的条数上限，与输入框的输入历史相同。
pub const MAX_COMMIT_MESSAGES: usize = 50;

use file_pages::{file_pages_off_json, read_file_pages_off};
use plugin_inputs::{PluginProjectInputs, plugin_inputs_json, read_plugin_inputs};
use plugin_updates::{PluginUpdates, plugin_updates_json, read_plugin_updates};
use plugins::{
    PluginApprovals, approved_plugins_json, plugin_sources_json, read_approved_plugins,
    read_plugin_sources, read_plugin_trees,
};

impl State {
    /// 把提交过的信息 `message` 记为最新的一条：相同的旧条目移到最前，超过上限时丢掉最旧的。
    pub fn remember_commit_message(&mut self, message: &str) {
        if message.is_empty() {
            return;
        }
        self.commit_messages.retain(|m| m != message);
        self.commit_messages.insert(0, message.to_owned());
        self.commit_messages.truncate(MAX_COMMIT_MESSAGES);
    }

    /// 把搜索词 `query` 记为最新的一条：相同的旧条目移到最前，超过上限时丢掉最旧的。
    pub fn remember_search(&mut self, query: &str) {
        if query.is_empty() {
            return;
        }
        self.search_history.retain(|q| q != query);
        self.search_history.insert(0, query.to_owned());
        self.search_history.truncate(MAX_COMMIT_MESSAGES);
    }

    /// 语言菜单开头列出的最近使用的语言数（种）：菜单开头的一小组，不必滚动即可看到。
    pub const RECENT_LANGUAGES: usize = 5;

    /// 把语言 `id` 记为最近选择的一种：已有的移到最前，超过上限时丢掉最旧的。
    pub fn remember_language(&mut self, id: &str) {
        self.recent_languages.retain(|known| known != id);
        self.recent_languages.insert(0, id.to_owned());
        self.recent_languages.truncate(Self::RECENT_LANGUAGES);
    }
}

/// 持久保存的语言服务器许可与项目级自动启动例外。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LspState {
    /// 用户允许自动启动的项目、可执行文件、参数和项目选项摘要（如有）的标识。
    pub approved: Vec<String>,
    /// 不再自动启动或询问的项目，不影响正在运行的服务器。
    pub ignored: Vec<PathBuf>,
    /// 用户明确停用的项目：停止现有服务器并禁止自动启动，直到用户重新启用。
    pub disabled: Vec<PathBuf>,
}

impl LspState {
    /// 不自动启动或询问的项目，包含已停用的项目。
    pub fn excluded_roots(&self) -> impl Iterator<Item = &Path> {
        self.ignored
            .iter()
            .chain(&self.disabled)
            .map(PathBuf::as_path)
    }

    /// 项目禁止自动启动及启用提示时返回真。
    #[must_use]
    pub fn excludes(&self, root: &Path) -> bool {
        self.excluded_roots().any(|path| path == root)
    }

    /// 项目被明确停用时返回真。
    #[must_use]
    pub fn is_disabled(&self, root: &Path) -> bool {
        self.disabled.iter().any(|path| path == root)
    }
}

/// 上次关闭设置时停留的分类页与滚动位置（逻辑像素）。
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsView {
    /// 分类页的稳定键名（见 `winc_layout::SettingsPage::key`）。
    pub page: String,
    /// 右侧内容区的滚动位置（逻辑像素）。
    pub scroll: f32,
    /// 左侧分类栏的滚动位置（逻辑像素）。
    pub nav_scroll: f32,
}

/// 由程序维护的运行状态：最近目录、各目录的现场和项目工具选择。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct State {
    /// 启动时读取的语言服务器许可。
    pub lsp: LspState,
    /// 最近打开的目录，最新的在前，不重复。
    pub recent: Vec<PathBuf>,
    /// 最近打开的文件，最新的在前，不重复；所有窗口共用。
    pub recent_files: Vec<PathBuf>,
    /// 最近列表的附加状态。
    recent_details: recent::RecentDetails,
    /// 各文件上次的位置，最近用到的在前，每个文件一条，最多 [`MAX_PLACES`] 条；所有窗口共用，
    /// 与文件是否在打开的目录里无关。
    pub places: Vec<(PathBuf, FilePlace)>,
    /// 每个目录上次的现场，最近的在前，每个目录一条，最多 [`MAX_SESSIONS`] 条。
    pub sessions: Vec<Session>,
    /// 没有打开目录的窗口中的标签，下次启动时恢复，现场的 `folder` 为空。退出时取自当前窗口，运行中
    /// 窗口失去焦点时取自当前窗口，它打开了目录时取自最近用过的一个。
    pub standalone: Option<Session>,
    /// 上次退出时记下的目录；没有可恢复的目录时为 `None`。
    pub last: Option<PathBuf>,
    /// 上次退出时其他窗口/项目开着的目录（`last` 是最后激活的项目）。仍照常写入以保持状态
    /// 格式兼容，并供从这些目录打开文件时定位项目（见 `launch_home`）；启动时不自动恢复。
    ///
    /// 只在退出时写入。
    pub others: Vec<PathBuf>,
    /// 提交视图的改动列表是否按目录排成树显示。
    ///
    /// `false`（默认）时平铺，每个文件一行。所有窗口和仓库共用，下次启动沿用。
    pub commit_tree: bool,
    /// 提交视图中各组里文件的排序方式：`name` 按文件名，`status` 按更改的类型；为空（默认）时按
    /// 路径。所有窗口和仓库共用，下次启动沿用。
    pub commit_sort: String,
    /// 提交视图是否在当前仓库的更改之后列出打开的目录中其他仓库的更改。
    ///
    /// `None`（没有选过）时由提交视图的样式决定：勾选式列出，暂存区视图只显示当前仓库。所有
    /// 窗口共用，下次启动沿用。
    pub commit_all_repositories: Option<bool>,
    /// Git 日志左侧是否显示分支面板；`None`（没有选过）时显示。所有窗口共用，下次启动沿用。
    pub log_branches: Option<bool>,
    /// Git 日志是否显示提交详情栏，`None`（没有选过）时显示。所有窗口共用，下次启动沿用。
    pub log_details: Option<bool>,
    /// Git 日志详情里改动的文件是否按目录分组；`None`（没有选过）时同提交视图（`commit_tree`）。
    /// 所有窗口共用，下次启动沿用。
    pub log_files_tree: Option<bool>,
    /// 从 Git 日志打开的差异左侧文件栏是否按目录分组，规则同 `log_files_tree`。
    pub diff_files_tree: Option<bool>,
    /// 侧栏搜索的结果是否按目录排成树显示。
    ///
    /// `false`（默认）时平铺，每个文件一行。所有窗口共用，下次启动沿用。
    pub search_tree: bool,
    /// Git 日志列表右边显示的列（`author`、`date`、`hash`）；`None`（没有选过）时显示作者和
    /// 日期。所有窗口共用，下次启动沿用。
    pub log_columns: Option<Vec<String>>,
    /// 提交过的信息，最新的在前，最多 `MAX_COMMIT_MESSAGES` 条。提交信息框里按 `↑` 翻阅，
    /// 提交按钮的菜单里列出最近的几条；所有窗口和仓库共用，下次启动沿用。
    pub commit_messages: Vec<String>,
    /// 最近使用过的搜索词（最新的在前），查找条与全局搜索共用，重启后保留。
    pub search_history: Vec<String>,
    /// 搜索结果面板上次拖拽停靠的一侧：`Some(true)` 为右侧，`Some(false)` 为底部，未拖动过时为 `None`。
    pub search_panel_right: Option<bool>,
    /// 提交前检查这次新增的内容里有没有 TODO、FIXME，有时先确认。所有窗口和仓库共用。
    pub commit_check_todo: bool,
    /// 提交前用格式化工具整理要提交的文件。所有窗口和仓库共用。
    pub commit_reformat: bool,
    /// 提交前用修复工具修复要提交的文件中可自动修复的问题，先于格式化。所有窗口和仓库共用。
    pub commit_fix: bool,
    /// 提交时附加签署行（`Signed-off-by`）的仓库，元素是仓库的根目录。
    ///
    /// 在提交按钮的菜单中逐个仓库打开；所有窗口共用，下次启动沿用。
    pub sign_off_repos: Vec<PathBuf>,
    /// 各仓库收藏的 Git 分支：键为仓库根目录，值为 `(是否远程, 分支名)` 列表；所有窗口共用，
    /// 下次启动沿用。
    pub favorite_branches: BTreeMap<PathBuf, Vec<(bool, String)>>,
    /// 各仓库的自定义本地变更列表与勾选式提交下的勾选状态；键为仓库根目录，仅保存在本机。
    pub changelists: BTreeMap<PathBuf, RepoChangelists>,
    /// PDF 预览是否隐藏页面缩略图栏；默认显示。所有窗口共用，下次启动沿用。
    pub pdf_thumbnails_hidden: bool,
    /// 深色主题下 PDF 预览是否保持页面原色（白底原图，避免照片反色失真）；默认按深色主题重着色。
    /// 所有窗口共用，下次启动沿用。
    pub pdf_original_colors: bool,
    /// Markdown 预览左侧的标题列表是否钉住、一直展开；默认只在鼠标停留时展开。所有窗口共用，
    /// 下次启动沿用。
    pub markdown_toc_pinned: bool,
    /// Markdown 预览左侧钉住目录的自定义宽度（逻辑像素）；`None` 表示自动适配宽度。所有窗口共用，
    /// 下次启动沿用。
    pub markdown_toc_width: Option<f32>,
    /// Markdown 预览与实时编辑的代码块是否关闭自动换行、改为横向滚动；默认开启自动换行。
    /// 所有窗口共用，下次启动沿用。
    pub markdown_code_nowrap: bool,
    /// 用户最近选择的语言（语言的标识），最近的在前，至多 [`State::RECENT_LANGUAGES`] 种。
    pub recent_languages: Vec<String>,
    /// 侧栏宽度（逻辑像素）；`None` 表示没有调整过。所有视图、窗口和仓库共用，下次启动沿用。
    pub panel_width: Option<f32>,
    /// 插件面板的宽度（逻辑像素），`None` 表示没有调整过。所有窗口共用，下次启动沿用。
    pub plugin_panel_width: Option<f32>,
    /// 调整过的插件收缩栏高度（逻辑像素）。所有窗口和目录共用，下次启动沿用。
    pub section_heights: BTreeMap<SessionSection, f32>,
    /// 大纲和终端面板的大小。
    pub panel_sizes: PanelSizes,
    /// 各类能预览的文件打开时的显示方式：键为种类（`markdown`、`svg`、`table`），值为
    /// `"split"`（分栏）或 `"preview"`（只看预览），没有记录的种类显示源代码。记录用户最近一次
    /// 在标签栏右端为该类文件选择的方式，下次启动沿用。
    pub preview_modes: BTreeMap<String, String>,
    /// 上次关闭的窗口的大小和位置；没有记录时为 `None`。
    pub window: Option<WindowFrame>,
    /// 上次关闭的独立设置窗口的大小和位置；没有记录时为 `None`。
    pub settings_window: Option<WindowFrame>,
    /// 上次关闭设置时停留的分类页与滚动位置；没有记录时为 `None`。
    pub settings_view: Option<SettingsView>,
    /// 上次运行的程序的版本号（如 `0.1.626`）；没有记录时为 `None`。启动时与当前版本比较，
    /// 得知这是否为更新之后的第一次启动。
    pub version: Option<String>,
    /// 首次设置（第一次运行时开始页上的语言、外观、主题和模块）是否尚未完成：第一次运行时
    /// 置位，用户点击「完成」后清除；未完成时下次启动仍然显示。
    pub setup_pending: bool,
    /// 从磁盘映像等位置运行时不询问是否移到「应用程序」文件夹：用户曾选择不移动并勾选「不再
    /// 询问」。仅在 macOS 上使用。
    pub stay_outside_applications: bool,
    /// 最近列表前 [`BADGE_COLORS`] 个目录的徽章颜色（值在 `0..BADGE_COLORS` 之内），互不相同；
    /// 更早的目录按名字取色。
    ///
    /// 目录进入这一段时选一个其他目录未使用的颜色，之后保持不变，使项目名旁和最近项目菜单中
    /// 始终显示同一种颜色。从列表中移除而仍有现场的目录保留原来的颜色，开着时颜色不变。
    badges: Vec<(PathBuf, usize)>,
    /// 用户对项目自带格式化工具（位于 `node_modules/.bin` 等目录）的确认结果，最近的在前。
    ///
    /// 每项为（工具所在目录，是否运行该目录中的程序）；`false` 表示改用系统安装的程序。
    /// 最多 [`MAX_TOOL_CHOICES`] 项。
    tool_choices: Vec<(PathBuf, bool)>,
    /// 用户同意运行的来自项目的命令，最近的在前，最多 [`MAX_TOOL_CHOICES`] 项。
    ///
    /// 每项为（所在的目录，原文）：项目设置（`.winc/config.json`）中的命令记在项目的 `.winc`
    /// 目录下，`latexmkrc` 记在它所在的目录下。同意只对这份原文有效，改写后重新询问。
    approved_commands: Vec<(PathBuf, String)>,
    /// 用户批准的插件版本和权限：已安装的插件按标识保存，开发插件按目录保存。
    approved_plugins: PluginApprovals,
    /// 从 Git 安装的插件来源，按插件标识保存。
    plugin_sources: BTreeMap<String, PluginSource>,
    /// 从 Git 安装、位于仓库子目录的插件目录在已记录提交中的树对象号，按插件标识保存。
    plugin_trees: BTreeMap<String, String>,
    /// 从 Git 安装的插件的更新检查时间和结果。
    plugin_updates: PluginUpdates,
    /// 用户是否同意从 GitHub 加载社区插件列表。
    pub community_plugins_allowed: bool,
    /// 更新前用过其语言服务器或调试适配器、尚待自动安装的官方插件的标识，`None` 表示尚未确定。
    pub language_plugins: Option<Vec<String>>,
    /// 插件运行时输入的按项目记住值，最近使用的项目在前，最多 [`MAX_PLUGIN_INPUT_PROJECTS`] 项。
    plugin_inputs: Vec<PluginProjectInputs>,
    /// 各项目中单独保存的插件设置，最近修改的项目在前，数量上限同上。
    plugin_settings: Vec<PluginProjectInputs>,
    /// 用户关掉的插件文件页面，每项为插件标识、点号和页面标识。
    file_pages_off: std::collections::BTreeSet<String>,
    file_page_defaults: Vec<file_pages::DefaultPage>,
    preview_defaults: Vec<file_pages::DefaultPage>,
    /// 用户信任了配置的 Git 仓库（根目录）和当时配置的指纹，最近的在前，最多
    /// [`MAX_TOOL_CHOICES`] 项。
    ///
    /// 仓库的配置变了（指纹不同）要重新确认。
    trusted_repos: Vec<(PathBuf, u64)>,
    /// 用户为远端主机指定的密钥文件：（连接目标的文字，密钥文件的路径），按目标排序。
    ///
    /// 只记路径，不读取也不保存密钥的内容；路径原样交给 `ssh`。
    remote_keys: Vec<(String, String)>,
    /// Vim 模式的大写标记：名字、文件路径、行号与列号（都从 0 起），按名字排序。
    pub vim_marks: Vec<(char, PathBuf, usize, usize)>,
    /// Vim 模式命令行的历史，从旧到新，最多 `MAX_VIM_HISTORY` 条。
    pub vim_commands: Vec<String>,
    /// Vim 模式的查找历史，从旧到新，最多 `MAX_VIM_HISTORY` 条。
    pub vim_searches: Vec<String>,
    /// 是否已经提示过 Vim 模式接管了编辑区也在用的 `Ctrl` 键：只在第一次遇到时提示。
    pub vim_keys_noticed: bool,
}

/// Vim 模式的两种历史各自记录的条数上限（条）。
///
/// 取自调参：与输入框的历史同一量级。
const MAX_VIM_HISTORY: usize = 100;

/// 最多记录的项目自带工具选择数量（个）。
///
/// 上限 50 取自调参，作用于工具选择和已信任仓库两项列表。
const MAX_TOOL_CHOICES: usize = 50;

/// 窗口没有最大化、全屏时的大小和位置，以及关闭时是否最大化。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WindowFrame {
    /// 窗口外框左上角的（横，纵）坐标（物理像素）；系统不告诉应用窗口的位置时为 `None`。
    pub position: Option<(f64, f64)>,
    /// 内容区的宽度（逻辑像素）。
    pub width: f64,
    /// 内容区的高度（逻辑像素）。
    pub height: f64,
    /// 记录时窗口所在显示器的缩放比例，用于在物理像素和逻辑像素之间换算。
    pub scale: f64,
    /// 关闭时是否最大化。
    pub maximized: bool,
}

/// 一个目录的现场：按顺序排列的标签、活动标签的下标，以及各文件的书签。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Session {
    /// 目录路径。
    pub folder: PathBuf,
    /// 打开着的标签，按标签栏中的顺序排列。
    pub tabs: Vec<Tab>,
    /// 活动标签在 `tabs` 中的下标（从 0 起）。
    pub active: Option<usize>,
    /// 各文件的书签（行号从 0 起），包括当前未打开的文件。
    pub bookmarks: Vec<(PathBuf, Vec<usize>)>,
    /// 各文件的断点（行号从 0 起），包括当前未打开的文件。
    pub breakpoints: Vec<(PathBuf, Vec<usize>)>,
    /// 各文件的大纲中收起的符号，包括当前未打开的文件；没有收起符号的文件不记录。
    ///
    /// 每个符号记为从最外层上级到自身的名字，以 `\u{1f}`（单元分隔符）连接。
    pub outline: Vec<(PathBuf, Vec<String>)>,
    /// 各文件中折叠的块（开头行，末尾行；行号从 0 起），包括当前未打开的文件。
    pub folds: Vec<(PathBuf, Vec<(usize, usize)>)>,
    /// 终端面板；终端里没有标签时为 `None`。
    pub terminal: Option<TerminalSession>,
    /// 选中的运行配置的名字。
    pub run: Option<String>,
    /// 选中的运行配置所属的附加目录；在打开的目录中时为 `None`。
    pub run_folder: Option<PathBuf>,
    /// 选中的运行配置的工作目录（相对所属目录）；在所属目录本身时为 `None`。
    ///
    /// 同一个目录里不同子目录常有同名脚本，只记名字认不出是哪一条。
    pub run_cwd: Option<String>,
    /// 用户为这组目录选择的 Python 解释器（可执行文件）；`None` 时按项目自动选择。
    pub python: Option<PathBuf>,
    /// 附加的目录，按添加的顺序。
    pub folders: Vec<PathBuf>,
    /// 用户给这组目录起的名字；没有起名时为 `None`。
    pub name: Option<String>,
    /// 这组目录所属的项目文件（见 [`crate::read_project`]）；不是从项目文件打开的为 `None`。
    pub project: Option<PathBuf>,
    /// 打开着的标签中用户设为只读的文件。
    pub readonly: Vec<PathBuf>,
    /// 打开着的标签中固定的文件。
    pub pinned: Vec<PathBuf>,
    /// 打开着的标签中用户选择了语言的文件，及所选语言的 id。
    pub languages: Vec<(PathBuf, String)>,
    /// 打开着的标签中用户经「通过编码重新打开」选择了编码的文件，及所选编码的名字。
    pub encodings: Vec<(PathBuf, String)>,
    /// 窗口是否把全部标签设为只读。
    pub readonly_all: bool,
    /// 侧栏是否收起；没有记录过的目录为 `false`，打开时显示文件树。
    pub sidebar_hidden: bool,
    /// 左侧文件树下方的大纲是否展开；没有记录过的目录为 `false`。
    pub outline_open: bool,
    /// 文件树下方展开着的插件收缩栏。
    pub sections: Vec<SessionSection>,
    /// 左侧文件树上方的「已打开的编辑器」面板是否显示；默认关闭。
    pub open_editors: bool,
    /// 开着这个目录的窗口关闭时的大小和位置；没有记录时用 [`State::window`]。
    pub window: Option<WindowFrame>,
    /// 编辑区拆分成的窗格；没有拆分时为 `None`。
    pub panes: Option<SessionPanes>,
    /// 用户对仓库列表的改动：手动添加、从列表中移除的仓库。
    pub repositories: SessionRepositories,
    /// 辅助栏；没有辅助标签时为 `None`。
    pub aux: Option<AuxSession>,
    /// `tabs` 中以插件的文件页面打开的标签。
    pub page_tabs: Vec<file_pages::PageTab>,
    /// 工作区外经 LSP 导航打开的文件及其借用的来源工作区根目录。
    pub lsp_origins: Vec<(PathBuf, PathBuf)>,
    /// 该目录中最近打开过的文件（含已关闭文件），按最近优先排列，供 `⌘E` / `⌘P` 跨重启使用。
    pub recent_files: Vec<PathBuf>,
}

/// 现场里的终端面板：各标签的工作目录（按标签栏中的顺序）、正在看的标签、面板开着没有。
///
/// 恢复标签、目录和最近的输出，里面的程序不恢复。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TerminalSession {
    /// 各标签的工作目录；空路径表示打开的目录。
    pub tabs: Vec<PathBuf>,
    /// 各标签上用户起的名字，和 `tabs` 一一对应；空的是没起，比 `tabs` 短时后面的都没起。
    pub names: Vec<String>,
    /// 各标签从菜单选的 shell 的启动命令，和 `tabs` 一一对应；空的是默认 shell，比 `tabs` 短时
    /// 后面的都是默认 shell。
    pub shells: Vec<String>,
    /// 各标签最近输出的保存文件名（见 [`terminal_outputs_dir`]），和 `tabs` 一一对应；空的是没有
    /// 保存，比 `tabs` 短时后面的都没有。
    pub outputs: Vec<String>,
    /// 正在看的标签在 `tabs` 中的下标（从 0 起）。
    pub active: usize,
    /// 面板是否展开。
    pub open: bool,
    /// 面板是否最大化（铺满编辑区）。
    pub maximized: bool,
    /// 另一侧面板的展开状态。
    pub other_open: bool,
    /// 另一侧面板的最大化状态。
    pub other_maximized: bool,
    /// 保存时默认面板是否在编辑区右边；只在另一侧面板有终端时记录。恢复时默认位置已经换了边，
    /// 按它对调两侧，各栏回到原来的一侧。
    pub right: Option<bool>,
    /// 终端各栏，按存储顺序；各栏的 shell 在 `tabs` 中依次接在一起。单个面板栏时为空。
    pub groups: Vec<TerminalGroup>,
}

/// 现场里的一个标签：已保存的文件，或未保存文档的备份。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tab {
    /// 已保存到磁盘的文件。
    File(PathBuf),
    /// 未保存过的新文件：内容保存在备份中，值为备份文件名。
    Untitled(String),
}

impl State {
    /// 读取指定文件中的状态；文件不存在、无法读取或格式不对时返回空状态。
    pub fn load_from(path: &Path) -> State {
        State::read(path).ok().flatten().unwrap_or_default()
    }

    /// 读取指定文件中的状态；文件不存在或没有内容时返回 `Ok(None)`。
    ///
    /// 与 [`State::load_from`] 不同，读不出来与没有文件分开报告：调用方据此决定是否保留内存中的
    /// 状态、是否可以写回。
    ///
    /// # Errors
    ///
    /// 读取失败时返回对应的 `std::io::Error`；内容不是 UTF-8 文本，或顶层不是 JSON 对象时返回
    /// [`std::io::ErrorKind::InvalidData`]。
    pub fn read(path: &Path) -> std::io::Result<Option<State>> {
        use std::io::{Error, ErrorKind};
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let text =
            std::str::from_utf8(&bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
        if text.trim().is_empty() {
            return Ok(None);
        }
        State::try_parse(text)
            .map(Some)
            .ok_or_else(|| Error::from(ErrorKind::InvalidData))
    }

    /// 解析状态文件内容；格式错误或顶层不是对象时返回空状态。
    ///
    /// 类型不符或越界的项被丢弃，其余仍然读取。
    pub fn parse(text: &str) -> State {
        State::try_parse(text).unwrap_or_default()
    }

    /// 解析状态文件内容；格式错误或顶层不是对象时返回 `None`。
    fn try_parse(text: &str) -> Option<State> {
        let root = Json::parse(text)?;
        let root = root.as_object()?;

        let paths = |value: Option<&Json>| -> Vec<PathBuf> {
            value
                .and_then(Json::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Json::as_str)
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                        .collect()
                })
                .unwrap_or_default()
        };

        let mut recent = Vec::new();
        for path in paths(root.get("recent")) {
            if !recent.contains(&path) && recent.len() < MAX_RECENT {
                recent.push(path);
            }
        }
        let mut recent_files = Vec::new();
        for path in paths(root.get("recentFiles")) {
            if !recent_files.contains(&path) && recent_files.len() < MAX_RECENT_FILES {
                recent_files.push(path);
            }
        }

        let mut earlier = Vec::new();
        let badges = root
            .get("badges")
            .and_then(Json::as_object)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|(path, color)| {
                        let color = color.as_number().filter(|n| n.fract() == 0.0)?;
                        Some((PathBuf::from(path), color as usize))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let tool_choices = root
            .get("toolChoices")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(|item| {
                let item = item.as_object()?;
                let folder = item.get("folder")?.as_str().filter(|f| !f.is_empty())?;
                Some((PathBuf::from(folder), item.get("run")?.as_bool()?))
            })
            .take(MAX_TOOL_CHOICES)
            .collect();

        let approved_commands = root
            .get("approvedCommands")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(|item| {
                let item = item.as_object()?;
                let folder = item.get("folder")?.as_str().filter(|f| !f.is_empty())?;
                let command = item.get("command")?.as_str()?;
                Some((PathBuf::from(folder), command.to_owned()))
            })
            .take(MAX_TOOL_CHOICES)
            .collect();

        let approved_plugins = read_approved_plugins(root);
        let plugin_sources = read_plugin_sources(root);
        let plugin_trees = read_plugin_trees(root, &plugin_sources);
        let plugin_updates = read_plugin_updates(root);
        let plugin_inputs = read_plugin_inputs(root, "pluginInputs");
        let plugin_settings = read_plugin_inputs(root, "pluginSettings");

        // 指纹是 64 位，存成十六进制字符串：JSON 的数字按 f64 读，精度不够，装不下。
        let trusted_repos = root
            .get("trustedRepos")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(|item| {
                let item = item.as_object()?;
                let folder = item.get("folder")?.as_str().filter(|f| !f.is_empty())?;
                let fingerprint =
                    u64::from_str_radix(item.get("fingerprint")?.as_str()?, 16).ok()?;
                Some((PathBuf::from(folder), fingerprint))
            })
            .take(MAX_TOOL_CHOICES)
            .collect();

        let remote_keys = root
            .get("remoteKeys")
            .and_then(Json::as_object)
            .map(|items| {
                (items.iter())
                    .filter_map(|(target, key)| Some((target.clone(), key.as_str()?.to_owned())))
                    .filter(|(_, key)| !key.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let vim_marks = vim_marks(root);
        let vim_commands = vim_history(root, "vimCommands");
        let vim_searches = vim_history(root, "vimSearches");

        let mut state = State {
            recent,
            recent_files,
            badges,
            tool_choices,
            approved_commands,
            approved_plugins,
            plugin_sources,
            plugin_trees,
            plugin_updates,
            community_plugins_allowed: root
                .get("communityPluginsAllowed")
                .and_then(Json::as_bool)
                .unwrap_or(false),
            language_plugins: root
                .get("languagePlugins")
                .and_then(Json::as_array)
                .map(|ids| (ids.iter().filter_map(Json::as_str).map(str::to_owned)).collect()),
            plugin_inputs,
            plugin_settings,
            file_pages_off: read_file_pages_off(root),
            file_page_defaults: file_pages::defaults(root, "filePageDefaults"),
            preview_defaults: file_pages::defaults(root, "previewDefaults"),
            trusted_repos,
            remote_keys,
            vim_marks,
            vim_commands,
            vim_searches,
            ..State::default()
        };
        state.lsp.approved = root
            .get("lspApproved")
            .and_then(Json::as_array)
            .unwrap_or_default()
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
        let project_paths = |key| {
            root.get(key)
                .and_then(Json::as_array)
                .unwrap_or_default()
                .iter()
                .filter_map(Json::as_str)
                .map(PathBuf::from)
                .collect()
        };
        state.lsp.ignored = project_paths("lspIgnored");
        state.lsp.disabled = project_paths("lspDisabled");
        // 目录的现场：没有记目录的不认。
        let folder_session = |value: &Json, earlier: &mut Vec<_>| {
            let folder = value.get("folder")?.as_str().filter(|f| !f.is_empty())?;
            read_session(value, PathBuf::from(folder), earlier)
        };
        state.standalone = root
            .get("standalone")
            .and_then(|value| read_session(value, PathBuf::new(), &mut earlier))
            .filter(|session| !session.tabs.is_empty());
        let sessions = root.get("sessions").and_then(Json::as_array);
        for s in (sessions.unwrap_or_default().iter())
            .filter_map(|value| folder_session(value, &mut earlier))
        {
            if !state.sessions.iter().any(|old| old.folder == s.folder)
                && state.sessions.len() < MAX_SESSIONS
            {
                state.sessions.push(s);
            }
        }
        state.last = root
            .get("last")
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        // 是否按树显示提交；`commitTree` 未写时按平铺处理。
        state.commit_tree = root
            .get("commitTree")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        state.commit_sort = root
            .get("commitSort")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned();
        state.commit_all_repositories = root.get("commitAllRepositories").and_then(Json::as_bool);
        state.log_branches = root.get("logBranches").and_then(Json::as_bool);
        state.log_details = root.get("logDetails").and_then(Json::as_bool);
        state.log_files_tree = root.get("logFilesTree").and_then(Json::as_bool);
        state.diff_files_tree = root.get("diffFilesTree").and_then(Json::as_bool);
        state.search_tree = (root.get("searchTree").and_then(Json::as_bool)).unwrap_or(false);
        state.log_columns = (root.get("logColumns").and_then(Json::as_array)).map(|columns| {
            let names = columns.iter().filter_map(Json::as_str);
            names.map(str::to_owned).collect()
        });
        state.commit_messages = (root.get("commitMessages").and_then(Json::as_array))
            .unwrap_or_default()
            .iter()
            .filter_map(Json::as_str)
            .filter(|m| !m.is_empty())
            .take(MAX_COMMIT_MESSAGES)
            .map(str::to_owned)
            .collect();
        state.search_history = (root.get("searchHistory").and_then(Json::as_array))
            .unwrap_or_default()
            .iter()
            .filter_map(Json::as_str)
            .filter(|q| !q.is_empty())
            .take(MAX_COMMIT_MESSAGES)
            .map(str::to_owned)
            .collect();
        state.search_panel_right = root.get("searchPanelRight").and_then(Json::as_bool);
        state.commit_check_todo = root.get("commitCheckTodo").and_then(Json::as_bool) == Some(true);
        state.commit_reformat = root.get("commitReformat").and_then(Json::as_bool) == Some(true);
        state.commit_fix = root.get("commitFix").and_then(Json::as_bool) == Some(true);
        state.pdf_thumbnails_hidden = root
            .get("pdfThumbnailsHidden")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        state.pdf_original_colors =
            root.get("pdfOriginalColors").and_then(Json::as_bool) == Some(true);
        state.markdown_toc_pinned =
            root.get("markdownTocPinned").and_then(Json::as_bool) == Some(true);
        state.markdown_toc_width = widths::read(root, "markdownTocWidth");
        state.markdown_code_nowrap =
            root.get("markdownCodeNowrap").and_then(Json::as_bool) == Some(true);
        state.vim_keys_noticed = root.get("vimKeysNoticed").and_then(Json::as_bool) == Some(true);
        state.recent_languages = (root.get("recentLanguages").and_then(Json::as_array))
            .unwrap_or_default()
            .iter()
            .filter_map(Json::as_str)
            .take(Self::RECENT_LANGUAGES)
            .map(str::to_owned)
            .collect();
        state.stay_outside_applications = root
            .get("stayOutsideApplications")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        state.panel_width = widths::read(root, "panelWidth");
        state.plugin_panel_width = widths::read(root, "pluginPanelWidth");
        state.section_heights = sections::read_heights(root.get("sectionHeights"));
        state.panel_sizes = PanelSizes::read(root);
        state.window = root
            .get("window")
            .and_then(Json::as_object)
            .and_then(window_frame);
        state.settings_window = root
            .get("settingsWindow")
            .and_then(Json::as_object)
            .and_then(window_frame);
        state.settings_view = root
            .get("settingsView")
            .and_then(Json::as_object)
            .and_then(settings_view);
        state.setup_pending = root.get("setupPending").and_then(Json::as_bool) == Some(true);
        state.version = root
            .get("version")
            .and_then(Json::as_str)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        state.preview_modes = preview_modes(root.get("previewMode"));
        for path in paths(root.get("otherWindows")) {
            if !state.others.contains(&path) && state.others.len() < MAX_SESSIONS {
                state.others.push(path);
            }
        }
        for path in paths(root.get("signOffRepos")) {
            if !state.sign_off_repos.contains(&path) {
                state.sign_off_repos.push(path);
            }
        }
        state.favorite_branches = favorite_branches(root.get("favoriteBranches"));
        state.changelists = changelists::read_changelists(root.get("changelists"));

        // 旧格式只记单个 `session`，即上次退出时的目录。
        if let Some(old) =
            (root.get("session")).and_then(|value| folder_session(value, &mut earlier))
            && state.sessions.is_empty()
        {
            state.last = Some(old.folder.clone());
            state.sessions.push(old);
        }

        // 低于当前默认值的终端/运行面板高度一次性调整为默认高度，并用版本字段记录已经调整，
        // 之后不再覆盖用户手动拖动的高度。
        if root
            .get("bottomPanelHeightVersion")
            .and_then(Json::as_number)
            .unwrap_or(0.0)
            < BOTTOM_HEIGHT_VERSION
        {
            if state.panel_sizes.terminal_height > 0.0
                && state.panel_sizes.terminal_height < DEFAULT_BOTTOM_PANEL_HEIGHT
            {
                state.panel_sizes.terminal_height = DEFAULT_BOTTOM_PANEL_HEIGHT;
            }
        }
        // 早先记在现场里的阅读位置排在后面：已有记录的文件以新的为准。
        state.places = read_file_places(root.get("places"));
        for (path, view) in earlier {
            let known = state.places.iter().any(|(file, _)| *file == path);
            if !known && state.places.len() < MAX_PLACES {
                let view = Some(view);
                state.places.push((path, FilePlace { text: None, view }));
            }
        }
        state.read_recent_details(root);
        // 旧文件和手工修改过的文件里，颜色可能缺失、重复或越界；读入后统一理顺。
        state.assign_badges();
        Some(state)
    }

    /// 返回上次退出时开着的目录的现场，启动时据此恢复；没有时返回 `None`。
    pub fn last_session(&self) -> Option<&Session> {
        self.session_for(self.last.as_deref()?)
    }

    /// 返回各现场中终端最近输出的保存文件名，不在其中的文件已经没有用处。
    pub fn terminal_outputs(&self) -> impl Iterator<Item = &str> {
        (self.sessions.iter().chain(&self.standalone))
            .filter_map(|session| session.terminal.as_ref())
            .flat_map(|terminal| terminal.outputs.iter().map(String::as_str))
            .filter(|name| !name.is_empty())
    }

    /// 返回目录 `folder` 上次的现场；没有记录时返回 `None`。
    pub fn session_for(&self, folder: &Path) -> Option<&Session> {
        self.sessions.iter().find(|s| s.folder == folder)
    }

    /// 记录一个目录的现场并移到最前面。
    ///
    /// 同目录的旧记录被替换，超出 [`MAX_SESSIONS`] 的从末尾移除。
    pub fn set_session(&mut self, session: Session) {
        self.sessions.retain(|s| s.folder != session.folder);
        self.sessions.insert(0, session);
        self.sessions.truncate(MAX_SESSIONS);
    }

    /// 把 Vim 模式的大写标记与两种历史加入状态文件的字段 `fields`，为空的不加。
    fn vim_fields(&self, fields: &mut Vec<(&'static str, Json)>) {
        if !self.vim_marks.is_empty() {
            fields.push(("vimMarks", vim_marks_json(&self.vim_marks)));
        }
        for (key, history) in [
            ("vimCommands", &self.vim_commands),
            ("vimSearches", &self.vim_searches),
        ] {
            if !history.is_empty() {
                let entries = history.iter().map(|entry| Json::String(entry.clone()));
                fields.push((key, Json::Array(entries.collect())));
            }
        }
    }

    /// 序列化为 `state.json` 的内容，末尾带一个换行符。
    ///
    /// `last` 没有值，`previewMode` 为空，`recentFiles`、`otherWindows`、`signOffRepos`、
    /// `toolChoices`、`approvedCommands`、`trustedRepos`、`vimMarks`、`vimCommands`、`vimSearches`
    /// 为空，`commitTree`、`commitAllRepositories`、`pdfThumbnailsHidden`、
    /// `stayOutsideApplications` 为假时省略对应的键。
    pub fn to_json(&self) -> String {
        let path = |p: &PathBuf| Json::String(p.to_string_lossy().into_owned());
        let mut fields = vec![(
            "recent",
            Json::Array(self.recent.iter().map(path).collect()),
        )];

        if !self.lsp.approved.is_empty() {
            fields.push((
                "lspApproved",
                Json::Array(
                    self.lsp
                        .approved
                        .iter()
                        .cloned()
                        .map(Json::String)
                        .collect(),
                ),
            ));
        }
        for (key, roots) in [
            ("lspIgnored", &self.lsp.ignored),
            ("lspDisabled", &self.lsp.disabled),
        ] {
            if !roots.is_empty() {
                fields.push((key, Json::Array(roots.iter().map(path).collect())));
            }
        }
        if !self.recent_files.is_empty() {
            let files = self.recent_files.iter().map(path).collect();
            fields.push(("recentFiles", Json::Array(files)));
        }
        self.write_recent_details(&mut fields);
        if !self.places.is_empty() {
            fields.push(("places", write_file_places(&self.places)));
        }
        if let Some(last) = &self.last {
            fields.push(("last", path(last)));
        }
        if !self.others.is_empty() {
            fields.push((
                "otherWindows",
                Json::Array(self.others.iter().map(path).collect()),
            ));
        }

        if self.commit_tree {
            fields.push(("commitTree", Json::Bool(true)));
        }
        if !self.commit_sort.is_empty() {
            fields.push(("commitSort", Json::String(self.commit_sort.clone())));
        }
        if !self.sign_off_repos.is_empty() {
            fields.push((
                "signOffRepos",
                Json::Array(self.sign_off_repos.iter().map(path).collect()),
            ));
        }
        if !self.favorite_branches.is_empty() {
            let repos: BTreeMap<String, Json> = (self.favorite_branches.iter())
                .filter(|(_, items)| !items.is_empty())
                .map(|(repo, items)| {
                    let entries = items
                        .iter()
                        .map(|(remote, name)| {
                            let prefix = if *remote { "remote:" } else { "local:" };
                            Json::String(format!("{prefix}{name}"))
                        })
                        .collect();
                    (repo.to_string_lossy().into_owned(), Json::Array(entries))
                })
                .collect();
            if !repos.is_empty() {
                fields.push(("favoriteBranches", Json::Object(repos)));
            }
        }
        if let Some(json) = changelists::changelists_json(&self.changelists) {
            fields.push(("changelists", json));
        }
        if let Some(all) = self.commit_all_repositories {
            fields.push(("commitAllRepositories", Json::Bool(all)));
        }
        if let Some(shown) = self.log_branches {
            fields.push(("logBranches", Json::Bool(shown)));
        }
        if let Some(shown) = self.log_details {
            fields.push(("logDetails", Json::Bool(shown)));
        }
        if let Some(tree) = self.log_files_tree {
            fields.push(("logFilesTree", Json::Bool(tree)));
        }
        if let Some(tree) = self.diff_files_tree {
            fields.push(("diffFilesTree", Json::Bool(tree)));
        }
        if self.search_tree {
            fields.push(("searchTree", Json::Bool(true)));
        }
        if let Some(columns) = &self.log_columns {
            let names = columns.iter().map(|c| Json::String(c.clone()));
            fields.push(("logColumns", Json::Array(names.collect())));
        }
        if !self.commit_messages.is_empty() {
            let messages = self.commit_messages.iter().map(|m| Json::String(m.clone()));
            fields.push(("commitMessages", Json::Array(messages.collect())));
        }
        if !self.search_history.is_empty() {
            let queries = self.search_history.iter().map(|q| Json::String(q.clone()));
            fields.push(("searchHistory", Json::Array(queries.collect())));
        }
        if let Some(right) = self.search_panel_right {
            fields.push(("searchPanelRight", Json::Bool(right)));
        }
        if self.commit_check_todo {
            fields.push(("commitCheckTodo", Json::Bool(true)));
        }
        if self.commit_reformat {
            fields.push(("commitReformat", Json::Bool(true)));
        }
        if self.commit_fix {
            fields.push(("commitFix", Json::Bool(true)));
        }
        if self.pdf_thumbnails_hidden {
            fields.push(("pdfThumbnailsHidden", Json::Bool(true)));
        }
        if self.pdf_original_colors {
            fields.push(("pdfOriginalColors", Json::Bool(true)));
        }
        if self.markdown_toc_pinned {
            fields.push(("markdownTocPinned", Json::Bool(true)));
        }
        fields.extend(widths::json("markdownTocWidth", self.markdown_toc_width));
        if self.markdown_code_nowrap {
            fields.push(("markdownCodeNowrap", Json::Bool(true)));
        }
        if self.vim_keys_noticed {
            fields.push(("vimKeysNoticed", Json::Bool(true)));
        }
        if !self.recent_languages.is_empty() {
            let recent = self.recent_languages.iter().cloned().map(Json::String);
            fields.push(("recentLanguages", Json::Array(recent.collect())));
        }
        if self.stay_outside_applications {
            fields.push(("stayOutsideApplications", Json::Bool(true)));
        }
        fields.extend(widths::json("panelWidth", self.panel_width));
        fields.extend(widths::json("pluginPanelWidth", self.plugin_panel_width));
        if !self.section_heights.is_empty() {
            let heights = sections::heights_json(&self.section_heights);
            fields.push(("sectionHeights", heights));
        }
        fields.extend((self.panel_sizes.json()).map(|sizes| ("panelSizes", sizes)));
        if !self.preview_modes.is_empty() {
            let modes = self.preview_modes.iter();
            let modes = modes.map(|(kind, mode)| (kind.clone(), Json::String(mode.clone())));
            fields.push(("previewMode", Json::Object(modes.collect())));
        }
        if let Some(version) = &self.version {
            fields.push(("version", Json::String(version.clone())));
        }
        if self.setup_pending {
            fields.push(("setupPending", Json::Bool(true)));
        }
        if let Some(frame) = &self.window {
            fields.push(("window", window_json(frame)));
        }
        if let Some(frame) = &self.settings_window {
            fields.push(("settingsWindow", window_json(frame)));
        }
        if let Some(view) = &self.settings_view {
            fields.push(("settingsView", settings_view_json(view)));
        }

        let badges = self.badges.iter().map(|(folder, color)| {
            let folder = folder.to_string_lossy().into_owned();
            (folder, Json::Number(*color as f64))
        });
        fields.push(("badges", Json::object(badges)));

        fields.push((
            "bottomPanelHeightVersion",
            Json::Number(BOTTOM_HEIGHT_VERSION),
        ));
        let sessions = self.sessions.iter().map(session::session_json);
        fields.push(("sessions", Json::Array(sessions.collect())));
        if let Some(standalone) = &self.standalone {
            fields.push(("standalone", session::session_json(standalone)));
        }

        if !self.remote_keys.is_empty() {
            let keys = (self.remote_keys.iter())
                .map(|(target, key)| (target.clone(), Json::String(key.clone())));
            fields.push(("remoteKeys", Json::object(keys)));
        }
        if !self.tool_choices.is_empty() {
            let choices = self.tool_choices.iter().map(|(folder, run)| {
                Json::object(vec![("folder", path(folder)), ("run", Json::Bool(*run))])
            });
            fields.push(("toolChoices", Json::Array(choices.collect())));
        }
        if !self.approved_commands.is_empty() {
            let commands = self.approved_commands.iter().map(|(folder, command)| {
                Json::object(vec![
                    ("folder", path(folder)),
                    ("command", Json::String(command.clone())),
                ])
            });
            fields.push(("approvedCommands", Json::Array(commands.collect())));
        }
        fields.extend(approved_plugins_json(&self.approved_plugins));
        if let Some(sources) = plugin_sources_json(&self.plugin_sources, &self.plugin_trees) {
            fields.push(("pluginSources", sources));
        }
        if let Some(updates) = plugin_updates_json(&self.plugin_updates) {
            fields.push(("pluginUpdates", updates));
        }
        if self.community_plugins_allowed {
            fields.push(("communityPluginsAllowed", Json::Bool(true)));
        }
        if let Some(ids) = &self.language_plugins {
            let ids = ids.iter().cloned().map(Json::String).collect();
            fields.push(("languagePlugins", Json::Array(ids)));
        }
        if let Some(inputs) = plugin_inputs_json(&self.plugin_inputs) {
            fields.push(("pluginInputs", inputs));
        }
        if let Some(settings) = plugin_inputs_json(&self.plugin_settings) {
            fields.push(("pluginSettings", settings));
        }
        fields.extend(
            file_pages::defaults_json(&self.preview_defaults).map(|v| ("previewDefaults", v)),
        );
        fields.extend(
            file_pages::defaults_json(&self.file_page_defaults).map(|v| ("filePageDefaults", v)),
        );
        fields.extend(file_pages_off_json(&self.file_pages_off).map(|off| ("filePagesOff", off)));
        if !self.trusted_repos.is_empty() {
            let repos = self.trusted_repos.iter().map(|(folder, fingerprint)| {
                Json::object(vec![
                    ("folder", path(folder)),
                    ("fingerprint", Json::String(format!("{fingerprint:016x}"))),
                ])
            });
            fields.push(("trustedRepos", Json::Array(repos.collect())));
        }
        self.vim_fields(&mut fields);

        let mut out = Json::object(fields).write(0);
        out.push('\n');
        out
    }

    /// 原子地写入 `path`：先写临时文件再改名。
    ///
    /// 与 [`Config::save_to`](crate::Config::save_to) 相同，不提供不带路径的写法，避免测试写入
    /// 真实文件。
    ///
    /// # Errors
    ///
    /// 目录创建失败、没有写权限或磁盘错误时返回对应的 `std::io::Error`。
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        crate::files::write_atomic(path, &self.to_json())
    }

    /// 读出 `path` 中现在的状态，用 `change` 修改后写回，返回修改后的状态和写入的结果。
    ///
    /// 每次写都重新读一遍再改，避免多个 winc 进程共用状态文件时旧副本覆盖其他进程写入的内容；
    /// 读改写期间锁住旁边的 `<文件>.lock`（建议锁），锁文件打不开时仍然读改写。
    ///
    /// `current` 是调用方内存中的状态，文件读不出来时在它之上修改：读取失败时不写回；内容损坏时
    /// 把文件留存为同名、扩展名为 `damaged` 的文件，再写入修改后的 `current`。修改没有改变内容时
    /// 不写文件。
    ///
    /// # Errors
    ///
    /// 读取或写回失败时返回对应的 `std::io::Error`。
    pub fn update(
        path: &Path,
        current: &State,
        change: impl FnOnce(&mut State),
    ) -> (State, std::io::Result<()>) {
        let lock = path.parent().and_then(|dir| {
            std::fs::create_dir_all(dir).ok()?;
            let file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(path.with_extension("lock"))
                .ok()?;
            file.lock().ok()?;
            Some(file)
        });
        let mut stored = None;
        let mut state = match State::read(path) {
            Ok(Some(state)) => {
                stored = Some(state.to_json());
                state
            }
            Ok(None) => State::default(),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => {
                let _ = std::fs::rename(path, path.with_extension("damaged"));
                current.clone()
            }
            Err(error) => {
                let mut state = current.clone();
                change(&mut state);
                return (state, Err(error));
            }
        };
        change(&mut state);
        let text = state.to_json();
        let result = match stored {
            Some(stored) if stored == text => Ok(()),
            _ => crate::files::write_atomic(path, &text),
        };
        drop(lock);
        (state, result)
    }

    /// 记录打开了一个目录：移到最前面，超出 [`MAX_RECENT`] 的从末尾移除。
    ///
    /// 首次进入最近列表的目录会被分配一个徽章颜色。
    pub fn remember(&mut self, folder: &Path) {
        // 置顶的目录留在原处，其余的排在置顶的目录之后。
        if !self.recent_pinned(folder) {
            self.recent.retain(|p| p != folder);
            self.recent
                .insert(self.pinned_count(), folder.to_path_buf());
        }
        self.recent.truncate(MAX_RECENT);
        self.prune_recent_details();
        self.assign_badges();
    }

    /// 从最近列表中移除文件 `file`（文件已不存在，或用户选择移除）。
    pub fn forget_file(&mut self, file: &Path) {
        self.recent_files.retain(|p| p != file);
        self.prune_recent_details();
    }

    /// 从最近列表中移除已经不存在的目录 `folder`。
    ///
    /// 同时丢弃该目录的现场；该目录是上次退出时的目录时，清空 `last`。其徽章颜色被释放，
    /// 供之后的目录使用。
    pub fn forget(&mut self, folder: &Path) {
        self.recent.retain(|p| p != folder);
        self.sessions.retain(|s| s.folder != folder);
        if self.last.as_deref() == Some(folder) {
            self.last = None;
        }
        self.prune_recent_details();
        self.assign_badges();
    }

    /// 返回用户为连接目标 `target` 指定的密钥文件；没有指定时返回 `None`。
    pub fn remote_key(&self, target: &str) -> Option<&str> {
        (self.remote_keys.iter())
            .find(|(known, _)| known == target)
            .map(|(_, key)| key.as_str())
    }

    /// 记下连接目标 `target` 使用的密钥文件 `key`；`key` 为空时去掉这条记录。
    pub fn set_remote_key(&mut self, target: &str, key: &str) {
        self.remote_keys.retain(|(known, _)| known != target);
        if !key.is_empty() {
            self.remote_keys.push((target.to_owned(), key.to_owned()));
            self.remote_keys.sort();
        }
    }

    /// 返回 `folder` 中项目自带格式化工具的上次选择：运行该目录中的程序（`true`），
    /// 或使用系统安装的程序（`false`）；没有记录时返回 `None`。
    pub fn tool_choice(&self, folder: &Path) -> Option<bool> {
        self.tool_choices
            .iter()
            .find(|(p, _)| p == folder)
            .map(|&(_, run)| run)
    }

    /// 记录对 `folder` 中项目自带工具的选择并移到最前面，超出 `MAX_TOOL_CHOICES` 的从末尾移除。
    pub fn set_tool_choice(&mut self, folder: &Path, run: bool) {
        self.tool_choices.retain(|(p, _)| p != folder);
        self.tool_choices.insert(0, (folder.to_path_buf(), run));
        self.tool_choices.truncate(MAX_TOOL_CHOICES);
    }

    /// 是否用户同意过运行 `folder`（项目的 `.winc` 目录）的项目设置中的命令 `command`。
    ///
    /// 按命令的原文比较：项目设置改写命令后不再算同意过。
    pub fn command_approved(&self, folder: &Path, command: &str) -> bool {
        (self.approved_commands.iter()).any(|(p, c)| p == folder && c == command)
    }

    /// 返回用户同意过运行的全部命令：（所在的目录，命令的原文），供后台线程核对。
    pub fn approved_commands(&self) -> &[(PathBuf, String)] {
        &self.approved_commands
    }

    /// 记录用户同意运行 `folder` 的项目设置中的命令 `command`，移到最前面，超出
    /// `MAX_TOOL_CHOICES` 的从末尾移除。
    pub fn approve_command(&mut self, folder: &Path, command: &str) {
        self.approved_commands
            .retain(|(p, c)| !(p == folder && c == command));
        self.approved_commands
            .insert(0, (folder.to_path_buf(), command.to_owned()));
        self.approved_commands.truncate(MAX_TOOL_CHOICES);
    }

    /// 记录用户同意运行 `folder` 名下内容为 `command` 的那一项，取代它此前同意过的内容：
    /// 用于一个键只对应一项的情形（运行配置按名字各记一项）。
    pub fn approve_command_only(&mut self, folder: &Path, command: &str) {
        self.approved_commands.retain(|(path, _)| path != folder);
        self.approve_command(folder, command);
    }

    /// 返回用户信任 Git 仓库 `root` 的配置时记下的指纹；没有信任过时返回 `None`。
    pub fn trusted_repo(&self, root: &Path) -> Option<u64> {
        self.trusted_repos
            .iter()
            .find(|(p, _)| p == root)
            .map(|&(_, fingerprint)| fingerprint)
    }

    /// 返回所有已信任的 Git 仓库（路径与配置指纹），最近信任的在前。
    pub fn trusted_repos(&self) -> &[(PathBuf, u64)] {
        &self.trusted_repos
    }

    /// 撤销对 Git 仓库 `root` 的信任。
    pub fn untrust_repo(&mut self, root: &Path) {
        self.trusted_repos.retain(|(p, _)| p != root);
    }

    /// 清除全部已信任的 Git 仓库。
    pub fn clear_trusted_repos(&mut self) {
        self.trusted_repos.clear();
    }

    /// 记下用户信任了指纹为 `fingerprint` 的 Git 仓库 `root` 配置，移到最前面。
    pub fn trust_repo(&mut self, root: &Path, fingerprint: u64) {
        self.trusted_repos.retain(|(p, _)| p != root);
        self.trusted_repos
            .insert(0, (root.to_path_buf(), fingerprint));
        self.trusted_repos.truncate(MAX_TOOL_CHOICES);
    }

    /// 返回目录 `folder` 的徽章颜色（值在 `0..BADGE_COLORS` 之内）；不在最近列表的前
    /// [`BADGE_COLORS`] 个中时按名字计算一个。
    pub fn badge_color(&self, folder: &Path) -> usize {
        self.badges
            .iter()
            .find(|(p, _)| p == folder)
            .map_or_else(|| preferred_color(folder), |&(_, color)| color)
    }

    /// 使最近列表前 [`BADGE_COLORS`] 个目录各有一个互不相同的颜色。
    ///
    /// 已有的颜色保持不变，新来的目录从按名字算出的颜色起向后取第一个未占用的颜色。
    fn assign_badges(&mut self) {
        // 先保留已有的颜色，再给新来的目录分配：新来的目录排在列表最前面，先分配会占用其他
        // 目录已有的颜色。
        let mut taken = [false; BADGE_COLORS];
        let mut colors: Vec<Option<usize>> = self
            .recent
            .iter()
            .take(BADGE_COLORS)
            .map(|folder| {
                let color = self
                    .badges
                    .iter()
                    .find(|(p, _)| p == folder)
                    .map(|&(_, color)| color)
                    .filter(|&color| color < BADGE_COLORS && !taken[color])?;
                taken[color] = true;
                Some(color)
            })
            .collect();

        for (folder, color) in self.recent.iter().zip(&mut colors) {
            if color.is_none() {
                let start = preferred_color(folder);
                let free = (0..BADGE_COLORS)
                    .map(|i| (start + i) % BADGE_COLORS)
                    .find(|&c| !taken[c])
                    .unwrap_or(start);
                taken[free] = true;
                *color = Some(free);
            }
        }

        self.badges.retain(|(path, color)| {
            *color < BADGE_COLORS
                && !self.recent.contains(path)
                && self.sessions.iter().any(|session| session.folder == *path)
        });
        self.badges.extend(
            self.recent
                .iter()
                .cloned()
                .zip(colors.into_iter().flatten()),
        );
    }
}

/// 返回按目录名计算的颜色：32 位 FNV-1a 哈希对 `BADGE_COLORS` 取余。
///
/// 选用 FNV-1a 是因为其结果在各平台、各版本间一致，标准库的哈希不保证这一点。
fn preferred_color(folder: &Path) -> usize {
    let name = folder.file_name().unwrap_or(folder.as_os_str());
    let hash = name
        .as_encoded_bytes()
        .iter()
        .fold(0x811c_9dc5_u32, |h, &b| {
            (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
        });
    hash as usize % BADGE_COLORS
}

/// 返回状态文件的路径；无法确定用户目录时返回 `None`。
///
/// 各平台按自己的约定：
///
/// - macOS：`~/Library/Application Support/app.forge.desktop/state.json`
/// - Linux：`$XDG_STATE_HOME/app.forge.desktop/state.json`，未设置时为 `~/.local/state/app.forge.desktop/state.json`
/// - Windows：`%LOCALAPPDATA%\app.forge.desktop\state.json`（不随账户漫游：内容都是本机路径）
///
/// 便携版放在便携数据目录中（见 [`crate::files::portable_dir`]）。
pub fn state_path() -> Option<PathBuf> {
    let dir = crate::files::portable_dir().or_else(user_state_dir)?;
    Some(dir.join("state.json"))
}

/// 返回保存终端最近输出的目录：状态文件 `state` 旁的 `terminals`。
pub fn terminal_outputs_dir(state: &Path) -> Option<PathBuf> {
    Some(state.parent()?.join("terminals"))
}

/// 返回用户目录中存放状态文件的目录，不考虑便携版；无法确定用户目录时返回 `None`。
pub(crate) fn user_state_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);

    if cfg!(target_os = "macos") {
        crate::files::user_config_dir()
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(home)
            .map(|dir| dir.join(crate::files::APP_DIR))
    } else {
        crate::files::xdg_dir("XDG_STATE_HOME")
            .or_else(|| home().map(|home| home.join(".local").join("state")))
            .map(|dir| dir.join(crate::files::APP_DIR))
    }
}

/// 从状态文件的根对象读出 `key` 下 Vim 模式的历史：非空的字符串，只留最新的
/// [`MAX_VIM_HISTORY`] 条。
fn vim_history(root: &std::collections::BTreeMap<String, Json>, key: &str) -> Vec<String> {
    let entries = root.get(key).and_then(Json::as_array).unwrap_or_default();
    let mut history: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry.as_str().filter(|text| !text.is_empty()))
        .map(str::to_owned)
        .collect();
    history.split_off(history.len().saturating_sub(MAX_VIM_HISTORY))
}

/// 返回 Vim 模式的大写标记在状态文件中的写法。
fn vim_marks_json(marks: &[(char, PathBuf, usize, usize)]) -> Json {
    let items = marks.iter().map(|(name, path, line, col)| {
        Json::object(vec![
            ("name", Json::String(name.to_string())),
            ("path", Json::String(path.to_string_lossy().into_owned())),
            ("line", Json::Number(*line as f64)),
            ("col", Json::Number(*col as f64)),
        ])
    });
    Json::Array(items.collect())
}

/// 从状态文件的根对象读出 Vim 模式的大写标记：按名字排序，同名的只留一个。
fn vim_marks(
    root: &std::collections::BTreeMap<String, Json>,
) -> Vec<(char, PathBuf, usize, usize)> {
    let mut marks: Vec<(char, PathBuf, usize, usize)> = root
        .get("vimMarks")
        .and_then(Json::as_array)
        .unwrap_or_default()
        .iter()
        .filter_map(|item| {
            let item = item.as_object()?;
            let mut name = item.get("name")?.as_str()?.chars();
            let name = name
                .next()
                .filter(|c| c.is_ascii_uppercase() && name.next().is_none())?;
            let path = item.get("path")?.as_str().filter(|p| !p.is_empty())?;
            let number = |key: &str| Some(item.get(key)?.as_number()?.max(0.0) as usize);
            Some((name, PathBuf::from(path), number("line")?, number("col")?))
        })
        .collect();
    marks.sort();
    marks.dedup_by_key(|mark| mark.0);
    marks
}

/// 返回写进 `state.json` 的窗口大小和位置，格式见 [`window_frame`]。
fn window_json(frame: &WindowFrame) -> Json {
    let mut window = vec![
        ("width", Json::Number(frame.width)),
        ("height", Json::Number(frame.height)),
        ("scale", Json::Number(frame.scale)),
        ("maximized", Json::Bool(frame.maximized)),
    ];
    if let Some((x, y)) = frame.position {
        window.push(("x", Json::Number(x)));
        window.push(("y", Json::Number(y)));
    }
    Json::object(window)
}

/// 读取上次关闭设置时停留的分类页与滚动位置；缺少页名或数值非法时忽略该项。
fn settings_view(object: &BTreeMap<String, Json>) -> Option<SettingsView> {
    let page = object
        .get("page")
        .and_then(Json::as_str)
        .filter(|page| !page.is_empty())?
        .to_owned();
    let finite = |key| {
        object
            .get(key)
            .and_then(Json::as_number)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map_or(0.0, |v| v as f32)
    };
    Some(SettingsView {
        page,
        scroll: finite("scroll"),
        nav_scroll: finite("navScroll"),
    })
}

fn settings_view_json(view: &SettingsView) -> Json {
    let finite = |v: f32| {
        if v.is_finite() && v > 0.0 {
            f64::from(v)
        } else {
            0.0
        }
    };
    Json::object(vec![
        ("page", Json::String(view.page.clone())),
        ("scroll", Json::Number(finite(view.scroll))),
        ("navScroll", Json::Number(finite(view.nav_scroll))),
    ])
}

/// 读取 `favoriteBranches`：每个仓库根目录对应一个字符串数组（`"local:<name>"` 或 `"remote:<name>"`）。
fn favorite_branches(json: Option<&Json>) -> BTreeMap<PathBuf, Vec<(bool, String)>> {
    let Some(Json::Object(repos)) = json else {
        return BTreeMap::new();
    };
    repos
        .iter()
        .filter_map(|(repo, value)| {
            let items = value.as_array()?;
            let mut entries = Vec::new();
            for item in items {
                let Some(text) = item.as_str() else {
                    continue;
                };
                let parsed = if let Some(name) = text.strip_prefix("remote:") {
                    Some((true, name))
                } else {
                    text.strip_prefix("local:").map(|name| (false, name))
                };
                if let Some((remote, name)) = parsed
                    && !name.is_empty()
                {
                    let key = (remote, name.to_owned());
                    if !entries.contains(&key) {
                        entries.push(key);
                    }
                }
            }
            (!repo.is_empty() && !entries.is_empty()).then(|| (PathBuf::from(repo), entries))
        })
        .collect()
}

/// 读取 `previewMode`：对象按种类取各自的方式，字符串用于全部种类。
fn preview_modes(json: Option<&Json>) -> BTreeMap<String, String> {
    const KINDS: [&str; 5] = ["markdown", "svg", "table", "latex", "mermaid"];
    let valid = |mode: &&str| matches!(*mode, "split" | "preview");
    match json {
        Some(Json::Object(modes)) => (modes.iter())
            .filter(|(kind, _)| KINDS.contains(&kind.as_str()))
            .filter_map(|(kind, mode)| {
                Some((kind.clone(), mode.as_str().filter(valid)?.to_owned()))
            })
            .collect(),
        Some(Json::String(mode)) if valid(&mode.as_str()) => {
            KINDS.map(|kind| (kind.to_owned(), mode.clone())).into()
        }
        _ => BTreeMap::new(),
    }
}

fn window_frame(json: &std::collections::BTreeMap<String, Json>) -> Option<WindowFrame> {
    let number = |key: &str| json.get(key).and_then(Json::as_number);
    let (width, height, scale) = (number("width")?, number("height")?, number("scale")?);
    (width > 0.0 && height > 0.0 && scale > 0.0).then_some(WindowFrame {
        position: number("x").zip(number("y")),
        width,
        height,
        scale,
        maximized: json
            .get("maximized")
            .and_then(Json::as_bool)
            .unwrap_or(false),
    })
}

mod aux_layout;
mod changelists;
mod chosen;
mod file_pages;
mod panes;
mod places;
mod plugin_inputs;
mod plugin_updates;
mod plugins;
mod recent;
mod rename;
mod repositories;
mod sections;
mod session;
mod sizes;
mod terminal;
mod widths;
pub mod writer;
pub use aux_layout::{AuxKind, AuxPanel, AuxSearch, AuxSession};
pub use changelists::{Changelist, ChangelistNameError, RepoChangelists};
pub use file_pages::PageTab;
pub use panes::{PaneNode, SessionPane, SessionPanes};
use panes::{panes_json, read_panes};
pub use places::{FilePlace, MAX_PLACES};
use places::{read_file_places, write_file_places};
pub use plugin_inputs::MAX_PLUGIN_INPUT_PROJECTS;
pub use plugin_updates::PluginUpdate;
pub use plugins::{ApprovalKey, PluginSource, RegistrySource, RegistryStatus};
pub use repositories::SessionRepositories;
use repositories::repositories_json;
pub use sections::SessionSection;
use session::read_session;
pub use sizes::PanelSizes;
use terminal::terminal_groups_json;
pub use terminal::{TerminalEditor, TerminalGroup};

#[cfg(test)]
mod tests;
