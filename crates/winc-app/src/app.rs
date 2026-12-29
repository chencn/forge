//! 应用主体：`App` 的状态、窗口和事件循环。
//!
//! 各项功能的方法按主题分在子模块里：子模块只读取和修改 `App` 的字段，不持有自己的长期状态；
//! `view/` 读取这些状态绘制一帧。事件从 `winit` 的事件循环进入，经 `keyboard`、`mouse` 转成
//! [`Action`](winc_keymap::Action)，或直接修改状态。

pub(crate) mod animation;
pub(crate) mod bar_buttons;
pub(crate) mod debug;
pub(crate) mod diff;
pub(crate) mod editor;
mod fields;
mod focus;
pub(crate) mod git;
pub(crate) mod hits;
mod hover;
mod input;
mod lifecycle;
pub(crate) mod lsp;
pub(crate) mod maven;
pub(crate) mod plugins;
pub(crate) mod preview;
mod release_notes;
pub(crate) mod remote;
pub(crate) mod scroll;
#[cfg(any(target_os = "macos", target_os = "linux", test))]
mod selected;
mod settings;
pub(crate) mod setup;
#[cfg(test)]
mod snapshot;
mod status;
pub(crate) mod terminal;
pub(crate) mod tickets;
pub(crate) mod vim;
pub(crate) mod workspace;

pub use animation::Clock;
use animation::{
    EXIT_FADE, FOLD_ANIMATION, PICKER_ANIMATION, POPUP_IN, POPUP_OUT, SIDEBAR_ANIMATION, TAB_SLIDE,
    TREE_ANIMATION,
};
pub(crate) use bar_buttons::BarButtonId;
pub(crate) use diff::{DIFF_TEXT_PAD, DiffParts, DiffTarget, HunkKind, diff_parts};
pub use editor::PromptKind;
pub use editor::conflict::{ConflictAction, OverwriteChoice};
pub use editor::editing::BraceKey;
pub use editor::folding::FoldMotion;
pub(crate) use editor::folding::fold_column;
pub use editor::format::{FormatState, ToolAnswer};
pub use editor::hint::NameHint;
pub(crate) use editor::scrollbar::{Reveal, ScrollArea, Scrollbars, ThumbLook};
pub use editor::sticky::StickyRow;
pub(crate) use editor::sticky::{place_sticky_rows, sticky_limit};
pub use focus::Focus;
pub(crate) use git::branch::picker::{GitAnchor, PickerPart};
pub(crate) use git::changes::{ChangeTarget, MARK_W, mark_x, ruler_rows};
pub(crate) use git::commit::{
    ActionStrip, COMMIT_ROW, CardState, CommitDrawer, CommitGroup, CommitLabels, CommitName,
    CommitOverflow, CommitParts, CommitRow, CommitRows, CommitScope, CommitSort, CommitTab,
    CommitTarget, DRAWER_TOP, HistoryLine, HistoryTarget, MESSAGE_LINE, MESSAGE_PAD, OtherGroup,
    OtherRow, OtherRows, PeekView, StashLine, SyncState, WorktreeLine,
};
pub use hover::{Hover, RailButton, ToolbarButton};
#[cfg(test)]
pub(crate) use input::context_menu::MenuLabel;
pub(crate) use input::context_menu::{
    CHECK_COLUMN, FontSample, FontSamples, GRID_COLS, ICON_COLUMN, MenuIcon, POPUP_PAD, PopupCell,
    PopupLevel, PopupMenu, PopupRow, ProjectAction, folder_level, grid_below, grid_from_below,
};
pub use input::context_menu::{ContextMenu, MenuButton, MenuCommand};
pub use input::palette::palette;
pub(crate) use lifecycle::alert::{AlertButton, AlertKey, AlertPart, AlertParts, InAppAlert};
#[cfg(windows)]
pub(crate) use lifecycle::appearance::windows_desktop_text_settings;
use lifecycle::appearance::{
    editor_font_weight, font_specs, forced_theme, terminal_font_weight, ui_font_weight,
    unusable_font,
};
pub(crate) use lifecycle::appearance::{font_set, new_font_system};
#[cfg(test)]
pub(crate) use lifecycle::backup::restore_at_launch;
pub(crate) use lifecycle::backup::{Prepared, prepare_restore, restore_launch, restore_prepared};
pub use lifecycle::closing::{CloseRequest, SaveChoice, SavePrompt};
pub(crate) use lifecycle::notice::NoticeHit;
pub use lifecycle::notice::{Notice, NoticeAction, NoticeButton, NoticeKey, NoticeKind};
pub use lifecycle::one_off::TabWait;
pub(crate) use lifecycle::title_bar::resize_cursor;
pub use lifecycle::title_bar::{WindowControl, WindowControls};
pub(crate) use lifecycle::wallpaper::Layer as WallpaperLayer;
use lifecycle::window::frame_interval;
pub(crate) use plugins::rulers;
pub(crate) use scroll::ScrollTarget;
pub(crate) use settings::about::UpdateAction;
pub(crate) use settings::shortcuts::KeyEdit;
pub(crate) use settings::{CommunityInlineReadme, exclude_text, rulers_text};
pub use settings::{DialogCache, SettingsState};
pub(crate) use status::install_extension_languages;
pub(crate) use status::language_picker::LanguageRow;
pub use status::motion::{StatusEntry, StatusKey, StatusMotion, StatusRow};
pub use status::status_bar::{StatusItem, indent_label};
pub(crate) use workspace::aux_tabs::AuxTab;
pub use workspace::file_drop::DropZone;
pub use workspace::files::{Pick, PlaceholderAction, TabBar, TabHit};
pub(crate) use workspace::global::ResultOverflow;
pub use workspace::global::{GlobalSearch, ResultRow};
pub use workspace::open_editors::OpenEditorTarget;
pub(crate) use workspace::outline::{
    OUTLINE_GAP, OUTLINE_TOP, has_children as outline_has_children,
};
pub use workspace::outline::{OutlineKind, OutlineState, OutlineTarget};
pub use workspace::picker::{
    PICKER_ICON_X, PICKER_MAX_ROWS, PICKER_PAD, PICKER_ROW, PICKER_TEXT_X, PlacesGhost,
};
pub use workspace::recent::RecentChange;
pub(crate) use workspace::recent::{Parent, Recent, parents, recent_host};
pub use workspace::session::StartAction;
pub use workspace::tab_drag::{TabDrag, TabSlide};
pub use workspace::tool_fold::ToolFold;
use workspace::tree::SidebarMotion;
pub(crate) use workspace::tree::tree_max_scroll;
pub use workspace::tree::{NameInput, TreeMotion};
pub use workspace::tree_drag::TreeDrag;
pub use workspace::tree_label::{LabelCause, LabelView, TreeLabels};

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
// 只在 macOS 的系统回调（⌘Q 前是否询问）中读写。
#[cfg(target_os = "macos")]
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::ModifiersState;
use winit::window::{CursorIcon, Theme, Window, WindowId};

use cpui_render::{
    Font, FontError, FontSet, FontSpec, FontStack, FontSystem, FontWeight, Metrics, Rect, Renderer,
};
use winc_core::text::{self, MAX_LINE_BYTES, MAX_LINE_CHARS};
use winc_core::{Lines, Selection};
use winc_editor::{COPY_LIMIT, Command, DocumentId, Editor, Entry, EntryKind, FileIndex, Search};

use winc_config::{Config, Session, State, ThemeChoice, resolve_font_list};

use crate::bench::{Bench, Next};
use crate::field::{TextField, Unit};
use crate::view;
use winc_layout::{
    Layout, PanelButton, RowAction, Scrollbar, SearchButton, Setting, SettingControl,
    SettingsLayout, SettingsPage, SettingsPart, SidebarView, THEME_CHOICES, TreeTool,
    editor_content_height, scroll_to_show,
};
use winc_theme::*;

/// 交给逐个执行的线程的一个任务（见 [`App::spawn_ordered_then`]）。
type OrderedTask = Box<dyn FnOnce() + Send>;

/// 后台线程和系统回调（面板、菜单、提示框）送回事件循环的事件。
#[derive(Debug)]
pub enum UserEvent {
    /// 已在后台解析待移动文档的路径。
    TabsResolved(crate::winc::WindowKey, Vec<crate::winc::MovingTab>),
    /// 语言服务器有事件等待本窗口处理。
    Lsp(u64),
    /// 后台完成服务器查找、项目估算或进程采样。
    LspTask(Box<lsp::Background>),
    /// 终端安装结束后，在原主机重新检查语言服务器。
    LspInstallChecked(lsp::Installed),

    /// 打开或另存为面板已关闭；取消时路径为 `None`。
    Picked(Pick, Option<PathBuf>),
    /// 插件请求的打开面板已关闭：选中的路径，取消时为空，面板不可用时为原因（没有桌面门户时
    /// 原因为 `None`）。
    PluginFiles(
        Box<crate::app::plugins::code::FilesAsk>,
        Result<Vec<PathBuf>, Option<String>>,
    ),
    /// 后台启动浏览器的结果以及打开网页时是否有未保存的修改。
    BrowserOpened(std::io::Result<()>, bool),
    /// 后台检查远端终端链接是否为目录的结果。
    TerminalLinkResolved(PathBuf, bool),
    /// 后台准备远端项目配置文件（`.winc/config.json`）的结果：成功时指示是否为新建，失败时为原因。
    ProjectConfigReady(PathBuf, Result<bool, String>),
    /// 全局搜索产生了新结果，或已搜索完成。
    Searched,
    /// 快速打开的文件索引已建好。
    Indexed,
    /// macOS 上按下 ⌘Q（或程序坞中的「退出」）。
    ///
    /// 系统侧的退出已被取消，由事件循环按关闭窗口的规则处理。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    QuitRequested,
    /// 菜单栏的「设置…」（或 ⌘,）被触发；设置已打开时关闭设置。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OpenSettings,
    /// macOS 内容视图在按键以外收到的文本提交。
    #[cfg(target_os = "macos")]
    NativeText(String),
    /// macOS 上在指针处查询释义（三指轻点）。
    #[cfg(target_os = "macos")]
    LookUp,
    /// 菜单栏的「更新日志」被触发。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OpenReleaseNotes,
    /// 菜单栏的「安装 winc 命令…」被触发。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    InstallShellCommand,
    /// macOS 上全屏过渡中红绿灯的位置发生变化（见 `crate::macos::TrafficLights`），
    /// 需要重新计算布局并重绘。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    TrafficLightsMoved,
    /// 窗口外观变化后重新摆放红绿灯。
    #[cfg(target_os = "macos")]
    RepositionTrafficLights,
    /// 询问是否将应用移到「应用程序」文件夹（见 `crate::macos::install`）；在窗口显示后处理，
    /// 提示框依附于窗口。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OfferMoveToApplications,
    /// 「移到「应用程序」文件夹」提示框中的选择：是否移动，以及是否勾选「不再询问」。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MoveToApplications(bool, bool),
    /// 选择面板无法打开：参数为对应的选择与原因（没有桌面门户时原因为 `None`）。
    ///
    /// 仅出现在通过桌面门户选择文件的平台上。
    #[cfg(all(unix, not(target_os = "macos")))]
    PickFailed(Pick, Option<String>),
    /// 后台已取回更新日志（整理好的 Markdown）；请求失败或内容格式不符时为 `None`。
    ReleaseNotes(Option<String>),
    /// 后台检查更新发现了新版本（参数为版本号），或状态栏上的更新提示需要收起（`None`）。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    UpdateFound(Option<String>),
    /// 定时检查更新的时刻已到；设置中开启自动检查时执行检查。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    UpdateTick,
    /// 应用内更新的状态发生变化。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    UpdateState(crate::winc::UpdateState),
    /// X11、Wayland 上系统的深浅色外观变了（见 `crate::color_scheme`），或 Windows 上系统设置
    /// 变化后读到了当前的外观。门户通知全部窗口，Windows 只通知收到消息的窗口。
    #[cfg_attr(
        not(any(windows, all(unix, not(target_os = "macos")))),
        allow(dead_code)
    )]
    SystemThemeChanged(Theme),
    /// 其他程序把文件拖进窗口的进展，由窗口自己的放下目标发出（见 `crate::windows::FileDrop`）。
    #[cfg(windows)]
    FileDrag(crate::windows::FileDrag),
    /// Windows 顶栏标签区空白处双击，开启 `editor.newFileOnDoubleClick` 时新建未命名文件。
    #[cfg(windows)]
    TitleBarNewFile,
    /// X11 输入法的消息已到达（见 `crate::x11::xim`）。
    #[cfg(all(unix, not(target_os = "macos")))]
    InputMethod,
    /// Linux 上桌面的窗口按钮排布变了，参数是新的排布（见 `crate::gnome`）。
    #[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
    WindowControlsChanged(WindowControls),
    /// 后台读取主题目录的开始时刻、主题列表和读取中遇到的问题。
    ThemesLoaded(Instant, Box<(Themes, Vec<String>)>),
    /// 后台已读取本机插件目录（含启动时刻与刷新序号）。
    PluginsLoaded(Instant, u64, Arc<plugins::PluginCatalog>),
    /// 本机插件目录需要重新读取。
    RefreshPlugins,
    /// 后台安装标识为首项的官方插件的结果，末项为失败时是否提示用户。
    OfficialPlugin(&'static str, plugins::OfficialOutcome, bool),
    /// 后台插件命令已结束。
    PluginCommandFinished(Box<plugins::background::PluginCommandFinished>),
    /// 后台插件命令运行途中有了待写入输出记录的行。
    PluginCommandOutput,
    /// 代码插件的进程有消息等待处理，值为插件标识。
    CodePlugin(String),
    /// 后台已启动代码插件的进程，或确认无法启动。
    CodePluginStarted(Box<plugins::code::CodeStarted>),
    /// 凭据线程已完成插件机密设置的读写。
    PluginSecrets(Box<plugins::secrets::SecretsDone>),
    /// 项目根目录的名称表已读出。
    PluginRootEntries(Box<plugins::RootEntries>),
    /// 大文件的主选区已读出。
    PluginLargeSelection(plugins::LargeSelection),
    /// 插件按钮的图标已栅格化。
    PluginIcons(plugins::IconResult),
    /// 后台已读取当前项目中的插件设置。
    ProjectPlugins(Box<plugins::ProjectPlugins>),
    /// 后台已读出用户或项目的片段文件。
    SnippetFiles(Box<plugins::SnippetFiles>),
    /// 窗口中的插件词法状态已改变。
    PluginSyntaxChanged,
    /// 用户已确认插件的权限。
    PluginApproved(Box<plugins::PluginApproval>),
    /// 后台已检查选中的安装来源。
    PluginPrepared(Box<Result<plugins::PluginFound, String>>),
    /// 用户已确认替换已安装的插件。
    PluginReplace(Box<plugins::InstallPlugin>),
    /// 用户已确认移除插件。
    PluginRemove(PathBuf),
    /// 后台已完成插件目录中的操作。
    PluginOperation(Box<Result<plugins::PluginOperation, String>>),
    /// 后台已完成加锁的插件目录操作（完成后释放对应插件的 FS 锁）。
    PluginFsOperation(String, Box<Result<plugins::PluginOperation, String>>),
    /// 安装前重新取得的索引，先应用撤销记录，再下载归档。
    PluginRegistryLoaded(u64, Box<plugins::CommunityOutcome>),
    /// 后台已完成插件 Git 仓库克隆和校验。
    PluginGitFinished(u64, Box<plugins::PluginGitOutcome>),
    /// 用户已同意从 Forge 官方获取插件列表。
    CommunityPluginsAllowed,
    /// 后台已完成插件安全风险清单的拉取与验签。
    RiskFeedLoaded,
    /// 后台已完成插件举报提交。
    PluginReportFinished(Result<(), String>),
    /// 用户在安全风险警告弹窗中选择继续执行原操作。
    PluginRiskConfirmed(Box<plugins::RiskProceed>),
    /// 用户确认安装指定的已弃用版本。
    InstallDeprecated(String, String),
    /// 后台已完成社区插件列表的获取和解析。
    CommunityPluginsLoaded(u64, Box<plugins::CommunityOutcome>),
    /// 后台已完成从 Git 安装的插件的更新检查。
    PluginUpdatesChecked(Box<plugins::PluginUpdateReport>),
    /// 「全部更新」中的一个插件已结束，开始下一个。
    PluginUpdateNext,
    /// 社区插件仓库的说明已取回，或要在阅读标签中显示插件的更新日志。
    PluginDoc(Box<plugins::PluginDocEvent>),
    /// 已读取导入主题的扩展清单或配色文件。
    ThemeImportReady,
    /// 字体菜单中的一批字体名已读出字形。
    FontSamplesRead,
    /// 右键菜单中选中一项，参数是 `AppKit` 菜单项的编号（`tag`）。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    MenuCommand(isize),
    /// 延后弹出的 macOS 系统菜单（右键菜单或目录菜单）已关闭，参数是弹出时分配的序号。
    #[cfg(target_os = "macos")]
    NativeMenuClosed(u64),
    /// 菜单栏的命令菜单中选中一项，参数是菜单项的编号（见 `App::run_command_menu`）。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    CommandMenu(isize),
    /// 删除确认框中确认了删除，参数是要删除的各个路径，以及是否不经废纸篓直接删除。
    Delete(Vec<PathBuf>, bool),
    /// 已确认移到回收站的用户主题文件。等待确认时主题列表可能已经重新排序。
    DeleteTheme(PathBuf),
    /// 「要保存修改吗」提示框中的一个按钮被点击。
    SaveChoice(SaveChoice),
    /// 状态栏路径的目录菜单中选中了一个文件。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    FolderItem(PathBuf),
    /// 文件树拖动后确认了「移动」：第一个参数中的各个路径移入第二个参数指定的目录；
    /// 勾选「不再询问」时第三个参数为 `true`。
    Move(Vec<PathBuf>, PathBuf, bool),
    /// 「要在哪里打开」提示框中做了选择：目录、是否在新窗口打开、是否勾选了「不再询问」。
    OpenFolderIn(PathBuf, bool, bool),
    /// 「要在哪里打开」提示框中选择了「添加到此项目」：该目录加入当前项目。
    AttachFolder(PathBuf),
    /// 「是否移入未命名文档」提示框中选择了「移入」：在此窗口打开目录，未命名文档随之移入。
    OpenFolderWithUntitled(PathBuf),
    /// 后台格式化已有结果。
    Formatted,
    /// 后台发送的 `.http` 请求已有结果。
    HttpDone,
    /// 提示框中回答了是否允许运行项目自带的格式化工具。
    ToolChoice(Box<ToolAnswer>),
    /// 确认框中同意运行参数所指的运行配置。
    RunApproved(Box<(terminal::run::RunEntry, Vec<Vec<terminal::run::RunEntry>>)>),
    /// 调试适配器有消息等待处理。
    Debug,
    /// 确认框中同意按参数所指的调试配置开始调试。
    DebugApproved(Box<debug::DebugEntry>),
    /// 后台生成了调试配置，尚未写入文件。
    DebugDrafted(debug::Drafted),
    /// 确认框中同意生成调试配置。
    DebugDraftApproved(Box<debug::Draft>),
    /// 后台把调试配置加到了配置文件，或没有成功。
    DebugDraftAdded(debug::Added),
    /// 提示框中回答了是否信任 Git 仓库（第一个参数）指纹为第二个参数的配置。
    GitTrust(PathBuf, u64, bool),
    /// 已取得用户 shell 的环境，格式化工具在其 `PATH` 中查找。
    FormatterReady,
    /// 后台已查完一批 WSL 或远端格式化工具。
    ToolsProbed,
    /// 后台查找定义有新进展。
    Definitions,
    /// 已打开目录中有文件被外部修改。
    FilesChanged,
    /// 后台读到一段标准输入（`winc -`）。
    StdinRead,
    /// 新启动的 `winc` 进程交来要打开的目录、文件及其激活令牌（见 [`crate::instance`]）。
    ///
    /// 由应用层决定切换到哪个窗口或新建窗口，并经通道答复是否接收；该事件不会分发到窗口。
    Launched(Box<crate::instance::Launch>, std::sync::mpsc::Sender<bool>),
    /// 系统交来要打开的文件和目录（拖到程序坞图标上、文件管理器中的「打开方式」、
    /// `forge://` 链接）。
    ///
    /// 处理方式同 [`UserEvent::Launched`]：由应用层决定在哪个窗口打开。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Opened(Vec<crate::cli::Target>),
    /// 程序坞菜单中选择了「新建窗口」。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    NewWindow,
    /// 提示框中选择切换到已打开参数所指目录的另一个窗口。
    FocusFolder(PathBuf),
    /// 保存磁盘上已被修改的文档时，提示框上选择了是否覆盖。
    Overwrite(DocumentId, OverwriteChoice),
    /// 插件命令准备保存时，用户已回应覆盖提示。
    PluginCommandOverwrite(DocumentId, OverwriteChoice),
    /// 用户已回答插件命令的运行确认，参数为是否运行。
    PluginCommandConfirmed(bool),
    /// 已在后台查找插件命令引用的最近目录。
    PluginNearest(Box<plugins::nearest::NearestFound>),
    /// 已在后台查找插件需要的程序。
    PluginRequires(Box<plugins::requires::RequiresFound>),
    /// 用户确认放弃未保存的修改，按指定编码重新打开文档。
    ReopenEncoding(DocumentId, winc_editor::Encoding),
    /// 用户确认放弃未保存的修改，改按十六进制查看文档。
    ShowHex(DocumentId),
    /// 后台完成了一张图片的解码，或一个 SVG 的绘制。
    ImageReady,
    /// 后台已处理一帧 GIF，唤醒事件循环以检查显示时刻。
    GifReady,
    /// 粘贴到文件树中的文件已在后台复制完成：复制好的新路径、失败的原因（没有失败时为 `None`），
    /// 以及这次复制。
    Pasted(Vec<PathBuf>, Option<String>, Arc<winc_editor::Copying>),
    /// 远端的各项已下载到本机：下载的结果，以及这次复制。
    Downloaded(
        winc_editor::paste::DownloadOutcome,
        Arc<winc_editor::Copying>,
    ),
    /// 拖进文件树的文件和目录已在后台复制完成：各个副本的路径、复制失败的说明，以及这次复制。
    Copied(Vec<PathBuf>, Vec<String>, Arc<winc_editor::Copying>),
    /// 文件树中选中的文件已在后台整理成提示词，待写入剪贴板。
    PromptCopied(Result<winc_editor::Prompt, workspace::PromptCopyError>),
    /// 窗口已关闭时点击了程序坞中的图标（macOS）：重新显示窗口。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Reopen,
    /// 后台的 `git status` 已返回结果。
    GitStatus,
    /// 后台已取得某个文件在 Git 中的版本，可以打开差异。
    GitContent,
    /// 后台比较完了「未提交的更改」标签中的一段。
    GitCombined,
    /// 后台已重新比较完一个差异标签。
    Rediffed,
    /// 后台已提取完大纲的符号。
    Outline,
    /// 后台的提交、回滚已完成，或已取得上一次提交的信息。
    GitCommit,
    /// 确认框中已确认的回滚：要回滚的文件和回滚的目标。
    GitRollback(Vec<PathBuf>, crate::app::git::commit::RollbackTo),
    /// 确认框中已确认的冲突批量解决：仓库根目录、冲突文件列表和采用的一侧。
    GitResolveConflicts(PathBuf, Vec<PathBuf>, winc_editor::git::ConflictSide),
    /// 确认框中已确认的恢复文件：仓库的根目录、版本和文件的路径。
    GitRestoreFile(PathBuf, String, PathBuf),
    /// 确认框中已确认的放弃勾上的更改：变更列表中的这些文件。
    GitDiscardChecked(Vec<PathBuf>),
    /// 确认框中确认中止进行中的合并、变基等操作。
    GitAbort,
    /// 确认框里选了跳过：跳过变基、拣选等操作停着的这个提交。
    GitSkip,
    /// 提示框中选择切换到参数中的分支；为 `true` 时先储藏未提交的更改，否则把更改带到新分支。
    GitSwitchBranch(winc_editor::git::Branch, bool),
    /// 确认框中确认强制推送当前分支。
    GitForcePush,
    /// 确认框中确认推送对话框的强制推送。
    GitForcePushDialog,
    /// 新增 TODO 的确认框：仍然提交（`true`）或取消。
    GitCommitTodo(bool),
    /// 暂存全部更改的确认框：暂存并提交（第一项为 `true`）或取消；第二项为勾选了「不再询问」。
    GitCommitStageAll(bool, bool),
    /// 没有冲突标记的冲突文件的确认框：按工作区里的版本提交这些文件，或取消（`None`）。
    GitCommitUnmarked(Option<Vec<PathBuf>>),
    /// 提示框中确认发布、推送或同步当前分支；为 `true` 时勾选了「不再询问」。
    GitPushConfirmed(crate::app::git::commit::PushIntent, bool),
    /// 推送的确认框里选了「查看提交」：打开 Git 日志。
    GitShowLog,
    /// Git 输出有了新的内容：开着的输出标签继续显示。
    GitOutput,
    /// 正在进行的克隆报告了新的进度。
    GitProgress,
    /// 提示框中确认提交已勾选的文件并推送；为 `true` 时提示框说明过要暂存全部更改。
    GitCommitAndPush(bool),
    /// 「提交并同步」的提示框确认了；参数同上。
    GitCommitAndSync(bool),
    /// 提示框中确认撤销上一次提交。
    GitUndoCommit,
    /// 后台已取得某个文件在 `HEAD` 中的内容（行号栏改动标记的基准）。
    GitBase,
    /// 后台的分支操作（获取、拉取、推送、签出等）已完成。
    GitOperated,
    /// 后台的 Git 操作发来了输入请求。
    GitQuestion,
    /// 后台到远端主机的连接已建立或已失败。
    RemoteConnected,
    /// 用户在错误的详情中选择了复制原文。
    CopyError(String),
    /// 远程选择面板在后台读好了一个目录。
    RemoteListed,
    /// 后台为 Vim 命令行的补全列出了远端的路径。
    VimPathsListed,
    /// 后台为目录菜单读好了一个远端目录。
    FolderListed,
    /// 后台为链接地址的补全读好了一个目录。
    LinkFolderListed,
    /// 后台启动好了对一个目录的监视，或者没能启动。
    WatcherStarted,
    /// 到远端主机的连接意外中断。
    RemoteClosed(winc_backend::Target),
    /// 后台把远端主机上的端口转发到了本机，或者没能转发。
    PortForwarded(Box<remote::ports::Forwarded>),
    /// 一台远端主机的集成脚本和 shell 列表已经准备完；各窗口都收到。
    RemoteShells,
    /// 后台的文件操作（新建、改名、移动、删除）已完成。
    FileWorked,
    /// 后台为一次格式化选好了工具。
    FormatPlanned,
    /// 后台为设置的格式化页算出了工具选择。
    ToolsPlanned,
    /// 连接远端主机的 `ssh` 发来了输入请求。
    RemoteQuestion,
    /// 后台到远端主机的连接到达了新的阶段。
    RemoteStage,
    /// 远端主机有无响应的状况变了：状态栏的连接按钮随之重绘。
    RemoteHealth,
    /// 后台已读取三栏合并的两侧。
    GitMergeSides,
    /// 后台已取得日志的一批提交、一个提交的详情或一个文件的差异。
    GitLog,
    /// 从图形界面启动时，已取得首次启动终端所需的登录环境。
    TerminalEnvironment,
    /// 终端的辅助进程发来了消息。
    Terminal,
    /// 确认框中确认关闭参数所指的终端（其中仍有程序在运行）：为真时关掉它所在的整个标签。
    TerminalClose(u16, bool),
    /// 确认框中确认重新启动参数所指的终端标签（伪终端已断开，其中的程序可能仍在运行）。
    TerminalRestart(u16),
    /// 提示框中回答了是否为终端加载第一个参数所指的 Python 环境。
    PythonEnvironment(PathBuf, bool),
    /// 需要授权的 `winc` 命令安装或卸载已结束。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    ShellCommandDone(crate::shell_command::Done),
    /// 本机可用 shell 的检测已完成。
    TerminalShells(Vec<terminal::shells::ShellChoice>),
    /// 退出或关闭窗口前的确认结果（终端中有程序在运行）：用户确认时为真，取消时为假。
    TerminalQuit(bool),
    /// 关闭前确认（`confirm_close`）的结果：用户确认时为真，取消时为假。
    CloseConfirmed(bool),
    /// 确认框中确认把文字粘贴到指定的终端标签（多行文字，且程序未开启括号粘贴）。
    TerminalPaste(u16, String),
    /// 要粘贴到远端终端标签的图片或文件已在后台传到那台主机：标签，那里的路径或失败的原因。
    TerminalUploaded(u16, Result<Vec<String>, String>),
    /// 要粘贴到本机终端标签的图片已在后台存为文件：标签，文件的路径或失败的原因。
    TerminalImageSaved(u16, Result<PathBuf, String>),
    /// 确认框中确认日志中对一个提交的操作（签出该提交、硬重置）。
    GitLogConfirmed(PathBuf, git::log::LogConfirmed),
    /// 确认框中确认移除参数所指的工作树；第二个参数是一并删除的分支（勾选「同时删除分支」时）。
    GitRemoveWorktree(PathBuf, Option<String>),
    /// 提示框中选定了打开工作树的方式：目录、是否在新窗口、是否记住。
    GitOpenWorktree(PathBuf, bool, bool),
    /// 拖放结束后询问拖入的目录怎样处理：目录，以及落在文件树上时的目标目录。
    FolderDropAsk(PathBuf, Option<PathBuf>),
    /// 对拖入目录的询问的答复：目录、文件树上的目标目录、是否加为附加目录（否则按落点处理）、
    /// 是否记住这个选择。
    FolderDropped(PathBuf, Option<PathBuf>, bool, bool),
    /// 确认清空最近列表。
    ClearRecent,
    /// 启动时在后台查出了已不存在的最近目录和文件。
    RecentChecked(RecentChange),
    /// 后台已计算完一个文档的逐行追溯。
    GitBlame,
    /// 后台已编译完一个 LaTeX 文档。
    Latex,
    /// 确认框中同意运行项目的 `latexmkrc`：要重新编译的文档，文件所在的目录和内容。
    LatexRc(Box<(DocumentId, PathBuf, String)>),
    /// 后台读好了运行配置。
    RunConfigsLoaded,
    /// 后台读好了远端目录的项目配置。
    ProjectConfigRead,
    /// 后台读好了当前目录的项目图标。
    ProjectIconRead,
    /// 后台保存了用户选择的项目图标；失败时为原因。
    ProjectIconSaved(Result<(), String>),
    /// 后台检查完刚打开的配置文档。
    ConfigChecked(DocumentId, Box<settings::diagnostics::Checked>),
    /// 后台重新读取了用户配置文件。
    ConfigReread(Box<settings::diagnostics::Reread>),
    /// 后台读好了恢复标签要用的备份和文件信息。
    TabsPrepared,
    /// 状态文件读写完毕：本窗口请求号、状态及成功时的共享许可序号。
    StateStored(u64, Box<State>, Option<u64>),
    /// 后台已检查或重读被其他程序修改的文件。
    Reread,
    /// 后台已重读文件树中被其他程序修改的目录。
    TreeScanned,
    /// 后台已保存一个大文件。
    Saved,
    /// 后台已读取一个刚打开的文件。
    Loaded,
    /// 远端文件的十六进制视图在后台取回了一块。
    HexFetched,
    /// 远端文件的十六进制视图在后台读完了要复制的字节。
    HexCopied,
    /// 后台已数好 Markdown 文档的字数。
    Counted,
    /// 后台已写入一批热退出备份。
    BackedUp,
    /// 跨文件替换已在后台写回全部未打开的文件。
    Replaced,
    /// 大文件的后台断行已完成。
    Wrapped,
    /// 当前文档与剪贴板、已保存的版本的比较已在后台完成。
    Compared,
    /// 文件树中两个文件的比较已在后台完成。
    FilesCompared,
    /// 后台已找出与当前文件相关的下一个文件。
    RelatedFound,
    /// 确认框上确认了全部替换；参数为弹出确认框时结果列表中的匹配总数。
    ReplaceAllConfirmed(usize),
}

/// 正在进行的鼠标拖动。
#[derive(Debug, Clone, Copy, PartialEq)]
enum Drag {
    None,
    /// 拖选三栏合并只读一侧的文字。
    MergeSelectSide {
        side: usize,
        unit: crate::app::diff::SelectUnit,
        origin: (usize, usize),
    },
    /// 拖动设置卡片的标题行；`grab` 是按下处相对卡片左上角的位置。
    SettingsCard {
        grab: (f32, f32),
    },
    /// 拖动在文件中查找的对话框的标题行；`grab` 是按下处相对对话框左上角的位置。
    SearchDialog {
        grab: (f32, f32),
    },
    /// 拖动在文件中查找的对话框的边缘：拖动的边、按下的位置和按下时对话框的位置。
    SearchDialogEdge {
        edge: (i8, i8),
        from: (f32, f32),
        rect: Rect,
    },
    /// 拖选文字。
    ///
    /// `by_word` 表示双击后按词扩展；`origin` 是起点（按词时是起始词的范围）。
    Select {
        by_word: bool,
        origin: (usize, usize),
    },
    /// 无修饰键的单击拖选：按住 `⇧⌥`（IDEA 方案中也可以只按 `⌥`）时改为从按下处框选一列，松开后
    /// 回到普通拖选。
    ///
    /// `origin` 是按下处的字符偏移，`units` 是按下处的（行，显示列），`columns` 表示当前是否
    /// 处于列选择。
    SelectSwitch {
        origin: usize,
        units: (usize, usize),
        columns: bool,
    },
    /// 拖选整行：三击或点击行号栏后，按整行扩大选区；`line` 是按下的那一行。
    SelectLine {
        line: usize,
    },
    /// 列选择：`⇧⌥` 拖动或中键拖动；`anchor` 是按下处的（行，显示列）。
    Columns {
        anchor: (usize, usize),
    },
    /// `⇧⌥` 单击已框出列，或 IDEA 方案中 `⌥` 单击已添加光标，若继续拖动则转为从按下处 `anchor`
    /// 开始框选一列。
    ColumnClick {
        origin: (f32, f32),
        anchor: (usize, usize),
    },
    /// `⌥` 拖动：添加一个选区，按 `unit` 扩展，`origin` 是按下时选中的范围（字符偏移）。
    AddSelect {
        unit: diff::SelectUnit,
        origin: (usize, usize),
    },
    /// 在选中的文字上按下（见 `App::press_on_selection`）：`press` 是按下处的窗口坐标，`at` 是
    /// 没有拖动就松开时放置光标的位置（字符偏移），`moving` 表示已越过阈值、正在拖动文字。
    MoveText {
        press: (f32, f32),
        at: usize,
        moving: bool,
    },
    Splitter {
        start_x: f32,
        start_width: f32,
    },
    /// 拖动编辑区与右侧 Maven 工具窗口之间的分隔条：按下时的横坐标和工具窗口宽度。
    MavenDivider {
        start_x: f32,
        start_width: f32,
    },
    /// 在日志详情中拖选文字（`App::drag_log_text`）。
    LogText,
    /// 在十六进制视图中拖选字节（`App::drag_hex`）。
    Hex,
    /// 在 Markdown 预览中拖选文字（`App::drag_markdown`）。
    MarkdownText,
    /// 拖动 Markdown 预览中块的把手，调整块在原文中的先后（`App::drag_markdown_block`）。
    MarkdownBlock,
    /// 拖动预览中图片的把手调整大小（`App::drag_image_resize`）。
    ImageResize,
    /// 仅在按下时所在的页面节点内扩展选区。
    PageText {
        doc: DocumentId,
        code: Option<u64>,
    },
    /// 在插件页面的画布上按住按键，拖动可以离开画布。
    PageCanvas,
    /// 拖动插件页面动画的进度条。
    PageScrub {
        doc: DocumentId,
        rect: Rect,
    },
    /// 拖动插件页面中的滑钮，记录完整轨道和所选滑钮。
    PageSlider {
        doc: DocumentId,
        rect: Rect,
        high: bool,
    },
    /// 在表格中拖选单元格（`App::drag_table`）。
    TableCells,
    /// 拖动图片预览中的图片（`App::drag_picture`）；`at` 是上一次的鼠标位置（窗口坐标）。
    Picture {
        at: (f32, f32),
    },
    /// 在终端中拖选文字。
    TerminalSelect,
    /// 终端中的程序启用了鼠标上报：按住参数所示的按键拖动，松开时上报。
    TerminalMouse(winc_pty::input::Button),
    /// 拖动编辑区与终端面板之间的间距：按下时的坐标与面板当时的尺寸。
    ///
    /// 面板位于下方时为纵坐标和高度，位于右侧时为横坐标和宽度。
    TerminalDivider {
        /// 此次拖动所调整的停靠面板。
        dock: terminal::Dock,
        start: f32,
        size: f32,
    },
    /// 拖动编辑区与插件面板之间的间距：按下时的横坐标和面板当时的宽度（逻辑像素）。
    PluginPanelDivider {
        start: f32,
        size: f32,
    },
    /// 拖动 Git 面板的上沿：按下时的纵坐标、面板当时的高度（逻辑像素）。
    GitPanelDivider {
        start: f32,
        size: f32,
    },
    /// 按住辅助标签（或文件树下方大纲的标题行）准备拖到另一个辅助栏：按下时的位置；拖出一段
    /// 距离后 `moving` 为真，松开时放进鼠标下的辅助栏（见 [`App::aux_drop_at`]）。
    AuxTab {
        tab: AuxTab,
        from: (f32, f32),
        moving: bool,
    },
    /// 拖动大纲标题行的上沿：按下时的纵坐标、符号列表当时的高度（逻辑像素）。
    OutlineDivider {
        start: f32,
        size: f32,
    },
    /// 拖动文件树下方一个插件收缩栏的上沿：第几栏、按下时的纵坐标、页面当时的高度（逻辑像素）。
    SectionDivider {
        index: usize,
        start: f32,
        size: f32,
    },
    /// 拖动提交视图中提交历史、工作树或储藏区域的上沿分隔线：区域、按下时纵坐标、区域当时的高度
    /// （逻辑像素）。
    CommitDrawerDivider {
        drawer: git::commit::CommitDrawer,
        start: f32,
        size: f32,
    },
    /// 拖动分栏预览中间的分隔线：按下时的坐标（左右分栏为横坐标，上下分栏为纵坐标）、在前的
    /// 一边（左边或上边）当时的宽度或高度（逻辑像素）。
    SplitDivider {
        start: f32,
        first: f32,
    },
    /// 拖动 Markdown 钉住目录的右边缘：按下时的横坐标、目录当时的宽度（逻辑像素）。
    MarkdownTocDivider {
        start: f32,
        size: f32,
    },
    /// 拖动编辑区窗格之间的第 `index` 道分隔线。
    PaneDivider {
        index: usize,
    },
    /// 拖动拆分的终端标签中的第 `index` 条分隔线（见 `App::drag_terminal_split`）。
    TerminalSplit {
        index: usize,
    },
    /// 拖动终端分栏之间的第 `index` 条分隔线（见 `App::drag_terminal_group_split`）。
    TerminalGroupSplit {
        index: usize,
    },
    /// 拖动第 `group` 栏竖向终端列表的左边缘：按下时的横坐标、列表当时的宽度（逻辑像素）。
    TerminalListEdge {
        group: usize,
        start: f32,
        size: f32,
    },
    /// 拖动日志标签中列表与详情之间的分隔线：按下时的横坐标、详情栏当时的宽度。
    LogDivider {
        start_x: f32,
        start_width: f32,
    },
    /// 拖动日志标签中分支面板的右边缘：按下时的横坐标、面板当时的宽度。
    LogBranches {
        start_x: f32,
        start_width: f32,
    },
    /// 拖动差异左侧文件栏的右边缘：按下时的横坐标、文件栏当时的宽度。
    DiffFiles {
        start_x: f32,
        start_width: f32,
    },
    /// 拖动并排差异的连接带，记录拖动基准的横坐标和左侧文字区宽度（逻辑像素）。
    DiffSplit {
        start_x: f32,
        start_left: f32,
    },
    /// 拖动日志列表里作者一列的左边缘：按下时的横坐标、作者一列当时的宽度。
    LogColumn {
        start_x: f32,
        start_width: f32,
    },
    /// 拖动日志列表里独立分支列的左边缘：按下时的横坐标、独立分支列当时的宽度。
    LogRefsColumn {
        start_x: f32,
        start_width: f32,
    },
    /// 拖动调试面板子栏之间的分隔条（0 为调用栈与变量之间，1 为变量与输出之间）。
    DebugSplitter(usize),
    /// 拖动缩略图的滑块；指针在纵坐标 `from`（逻辑像素）时，滚动位置是 `scroll`。
    Minimap {
        from: f32,
        scroll: f64,
    },
    /// 拖动滚动条。
    ///
    /// `grab` 是按下点到滑块起点（顶边或左边）的距离（像素）。
    Scrollbar {
        bar: Scrollbar,
        grab: f32,
    },
    /// 在当前持有焦点的输入框中拖选文字。
    Field,
    /// 在差异右侧拖选：`unit` 为扩展单位（字、词或行），`origin` 为按下时选中的范围
    /// （右侧文档中的字符偏移）；`add` 为 `true` 时表示 `⌥` 拖动，只修改主选区并保留其余光标。
    DiffSelect {
        unit: diff::SelectUnit,
        origin: (usize, usize),
        add: bool,
    },
    /// 在差异右侧进行列选择（`⇧⌥` 拖动、中键拖动）；`anchor` 是按下处的（行，显示列）。
    DiffColumns {
        anchor: (usize, usize),
    },
    /// 同 [`Drag::ColumnClick`]，在差异右侧按下，继续拖动时转为 [`Drag::DiffColumns`]。
    DiffColumnClick {
        origin: (f32, f32),
        anchor: (usize, usize),
    },
    /// 在差异的只读一侧拖选；`unit`、`origin` 的含义同 [`Drag::DiffSelect`]，
    /// 位置按第 `side` 侧的文本计算。
    DiffSelectRead {
        side: usize,
        unit: diff::SelectUnit,
        origin: (usize, usize),
    },
}

impl Drag {
    /// 是否为编辑区中的文本拖动：拖选、按行或列选择、添加选区、拖动文字。
    fn on_text(self) -> bool {
        matches!(
            self,
            Drag::Select { .. }
                | Drag::SelectSwitch { .. }
                | Drag::SelectLine { .. }
                | Drag::Columns { .. }
                | Drag::ColumnClick { .. }
                | Drag::AddSelect { .. }
                | Drag::MoveText { .. }
        )
    }
}

/// 一次鼠标按下的记录，用于识别连击。
#[derive(Debug, Clone, Copy)]
struct Click {
    /// 按下的时刻。
    at: Instant,
    /// 按下位置的横坐标（逻辑像素）。
    x: f32,
    /// 按下位置的纵坐标（逻辑像素）。
    y: f32,
    /// 连击次数：1 为单击，2 为双击选词，3 为三击选行。
    count: u8,
}

/// 光标闪烁的半周期，即显示与隐藏各持续的时间。
///
/// 取自调参：半周期为 530 ms 时闪烁清晰可辨，且不显得跳动。
const BLINK: Duration = Duration::from_millis(530);
/// 光标停止闪烁、保持显示之前的无输入时长。
///
/// 闪烁停止后不再定时重绘，窗口长时间无变化时不再按 `BLINK` 的间隔唤醒事件循环。
const BLINK_STOP: Duration = Duration::from_secs(10);
/// 两次按下判定为连击的最大间隔。
///
/// 400 ms 不得短于系统双击间隔的常见设置，否则正常的双击会被判定为两次单击。
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// 全局搜索进行中，界面主动收取一次结果的间隔。
///
/// 取自调参：结果每 100 ms 并入界面一次时，搜索期间的输入仍能及时响应。
const GLOBAL_POLL: Duration = Duration::from_millis(100);

/// 「只显示匹配的行」的缓存键，各项依次为：文档、版本号、匹配的行数、已搜索到的位置、是否有查询。
type FilterKey = (DocumentId, u64, usize, usize, bool);

/// 同时固定的高亮的最大数量（个），等于高亮调色板的颜色数。
///
/// 超出时移除最早的一个并沿用其颜色，同一屏中的颜色互不相同。
pub(crate) const WORD_HIGHLIGHT_COUNT: usize = 6;

/// 固定高亮的一个查找内容：编辑区与差异两栏中，各处字面相同的文字铺上同一种颜色。
#[derive(PartialEq, Eq)]
pub(crate) struct WordHighlight {
    /// 要标注的文字。
    pub chars: Vec<char>,
    /// 是否只标注完整的词：由光标所在的词生成时为真，由选中的文字生成时为假。
    pub whole_word: bool,
}

/// 应用状态：编辑器、界面状态、绘制时记录的几何，以及窗口和事件循环的句柄。
///
/// 各功能的事件处理方法分布在 `app/` 的子模块中，均只读写本结构的字段。
pub struct App {
    /// 本帧绘制时记录的可点击范围与位置。
    pub hits: hits::Hits,
    // 编辑器、配置和历史
    /// 打开的文档、工作区、光标和选区。
    pub editor: Editor,
    pub(crate) snippet: Option<Box<editor::snippet::Session>>,
    /// 本窗口的语言服务器和文档同步状态。
    pub(crate) lsp: lsp::Manager,
    /// 终端面板（终端模块）。
    pub(crate) terminal: terminal::TerminalPanel,
    /// 当前目录的运行配置。
    pub(crate) run: terminal::run::RunConfigs,
    /// 调试会话和调试面板（调试模块）。
    pub(crate) debug: debug::Debugger,
    /// 右侧 Maven 工具窗口的状态与扫描结果。
    pub(crate) maven: maven::MavenState,
    /// 远端目录的项目配置（排除规则和格式化设置）。
    pub(crate) remote_projects: workspace::exclude::RemoteProjects,
    /// 当前生效的配置。
    pub config: Config,
    /// 本窗口的插件状态，模块关闭时为空。
    pub(crate) plugins: Option<Box<plugins::Plugins>>,
    /// 插件命令运行记录与机密缓存。
    pub(crate) plugin_runtime: plugins::PluginRuntime,
    /// 等插件读好之后换成文件页面的文本标签。
    pub(crate) page_waits: plugins::file_pages::PageWaits,
    /// 配置与状态文件的写回：文件的路径、配置文件当前的内容和配置的版本号。
    pub(crate) store: settings::Store,
    /// 最近打开的目录和各目录的现场。
    pub state: State,
    /// 未保存内容的备份，用于退出后恢复。
    pub backup: lifecycle::backup::BackupState,
    /// 临时打开（`--wait`、`-`）时需要等待的标签和标准输入的读取状态。
    pub(crate) one_off: lifecycle::one_off::OneOff,
    /// 测试和测量中请求打开终端的目录；此时不真正打开终端。
    pub opened_terminal: Option<PathBuf>,

    // 外观
    /// 主题选择、共享主题列表与背景图状态。
    pub(crate) appearance: lifecycle::appearance::AppearanceState,
    /// 当前主题的颜色。
    pub palette: Arc<Palette>,
    /// 界面字体和等宽字体的字体、字号。
    pub fonts: ViewFonts,
    /// 各字体的行高、基线等尺寸和字符格的宽度（逻辑像素），随字体设置和缩放比例更新。
    pub(crate) metrics: lifecycle::TextMetrics,

    // 焦点、鼠标和键盘
    /// 键盘焦点所在的区域。
    pub focus: Focus,
    /// 鼠标与修饰键的状态：位置、悬停与拖动的目标、按下时所在的控件。
    pub(crate) pointer: input::Pointer,
    /// 触摸手势、两段组合键与连按修饰键的状态。
    pub(crate) input: input::InputState,
    /// 系统窗口及其状态。
    pub window: lifecycle::window::WindowState,

    // 光标和输入法
    /// 光标闪烁的状态。
    pub blink: animation::Blink,
    /// 输入法的状态。
    pub ime: input::keyboard::ImeState,

    // 布局，以及绘制时记录、点击时使用的几何
    /// 上一帧的布局：各区域的位置与大小，点击时据此确定点击目标。
    pub layout: Layout,
    /// 标签栏的标签和滚动状态。
    pub tabs: TabBar,
    /// 按最近使用切换标签页的列表和记录。
    pub(crate) tab_switch: workspace::tab_switch::TabSwitch,
    /// 编辑区的各个窗格在界面上的位置和状态。
    pub(crate) panes: workspace::panes::PaneUi,
    /// 差异视图的界面状态。
    pub diff: diff::DiffState,
    /// 状态栏的界面状态。
    pub status: status::StatusState,
    /// 编辑区跨帧复用的缓存和待采用的计算结果。
    pub(crate) caches: editor::EditorCaches,
    /// 各类预览的状态：图片、表格、分栏、Markdown 与 PDF。
    pub(crate) preview: preview::PreviewState,
    /// 界面各处出现、消失与折叠的过渡动画。
    pub(crate) motion: animation::Motions,
    /// 更新日志的状态：待显示的更新提示、所在的标签和要显示的版本范围。
    pub(crate) release_notes: release_notes::ReleaseNotes,
    /// 状态栏键路径的缓存与扫描记录。
    pub key_path: status::breadcrumb::KeyPath,
    /// 侧栏及其中的面板：文件树、搜索、大纲，以及文件树中的重命名和拖入。
    pub(crate) panels: workspace::Panels,
    /// 滚动的状态：滚轮与触控板的输入、平滑滚动的过渡、惯性滚动和滚动条的显示。
    pub(crate) scroll: scroll::ScrollState,

    // 侧栏和文件树
    /// 跳转：位置历史、后台的定义查找和名字旁的提示。
    pub(crate) jumps: editor::Jumps,
    /// 覆盖在界面之上的浮层：右键菜单、快速打开、对话框、提示框和悬停提示。
    pub(crate) overlays: input::Overlays,
    /// 编辑区水平滚动条的内容宽度（逻辑像素），绘制时更新；没有水平滚动条时为 0。
    pub text_content_w: f32,
    /// 启动时新建的未命名文件；是否仍可替换见 [`App::startup_file_index`]。
    startup_file: Option<winc_editor::DocumentId>,

    // 编辑区
    /// 剪贴板。
    pub(crate) clipboard: editor::clipboard::Clipboard,
    /// Vim 模式的状态；Vim 模式关闭时为 `None`。
    pub(crate) vim: Option<Box<vim::VimState>>,

    // 查找条和跳转条
    /// 编辑区顶部的输入条：查找条与跳转条。
    pub(crate) bars: editor::InputBars,
    /// 阅读时固定的词或短选区及其颜色编号，按标记时间从早到晚排列。
    pub(crate) word_highlights: Vec<(usize, WordHighlight)>,
    /// 在文件中查找的对话框。
    pub(crate) search_dialog: workspace::search_dialog::SearchDialog,

    // 快速打开
    /// 与磁盘的同步：目录的监视，以及文件在后台的读取、保存和改动。
    pub(crate) disk: workspace::DiskState,
    /// 本窗口最近关闭的标签、最近切换到的文件和最近使用的命令。
    pub(crate) history: workspace::History,
    /// 「首次设置」中快捷键一页的状态。
    pub(crate) setup: setup::SetupKeys,

    /// 设置浮层：当前页、分类和各输入框。
    pub settings: SettingsState,

    /// 保存时格式化和修复的状态。
    pub format: FormatState,
    /// `.http` 请求文件中正在发送的请求和各文档的请求行。
    pub(crate) http: editor::http::HttpState,
    /// 远端文件的十六进制视图在后台读取的要复制的字节。
    pub(crate) hex_copy: editor::hex::HexCopy,
    /// Git 模块：仓库状态、文件树装饰，以及提交、日志、追溯、分支、合并各视图的状态。
    ///
    /// 模块关闭时为空。
    pub git: git::GitState,
    /// 远程模块：正在进行的连接。
    pub remote: remote::RemoteState,

    // 右键菜单、关闭和退出
    /// 删除文件使用的函数：正常运行时移到废纸篓，测试中替换为直接删除，避免写入用户的废纸篓。
    pub trash: fn(&Path) -> std::io::Result<()>,
    /// 关闭与退出流程的状态。
    pub closing: lifecycle::closing::Closing,
    /// 退出前是否需要询问用户（各窗口共用同一个值，见 [`crate::winc::Shared::ask_on_quit`]）。
    pub(crate) ask_on_quit: Arc<AtomicBool>,

    // 状态栏消息和悬停提示
    /// 文件已从磁盘删除、自动保存因此未写入且已提示过用户的文档；失去焦点时不再重复提示。
    deleted_told: HashSet<DocumentId>,
    /// 自动保存的时机：焦点是否离开编辑区，停止输入后何时保存。
    auto_save_watch: workspace::files::AutoSaveWatch,
    /// 右上角的提示栈。
    pub notices: lifecycle::notice::Notices,

    // 窗口和事件循环
    /// 帧的绘制与呈现：渲染器、下一帧的安排和测量。
    pub(crate) frame: lifecycle::FrameState,
    /// 本窗口与应用层的联系：事件代理、窗口编号和各窗口共用的状态。
    pub(crate) link: lifecycle::AppLink,
    /// 创建窗口时使用一次的参数：位置、是否全屏、共用的字形缓存和激活令牌。
    pub(crate) opening: lifecycle::Opening,
}

impl App {
    /// 请求在下一帧重绘本窗口。
    ///
    /// 文件树的可见行变化后都会请求重绘：其中尚未读取的目录在此交给后台（[`App::fetch_tree`]）。
    pub(crate) fn request_redraw(&mut self) {
        self.frame.incremental.damage = lifecycle::damage::FrameDamage::Full;
        self.frame.dirty = true;
        self.fetch_tree();
    }

    /// 在后台线程上执行 `job`，完成后发送事件 `done` 唤醒界面线程处理结果（[`App::finished`]）。
    ///
    /// 测试中没有事件循环：在当前线程上执行 `job`，之后直接调用 [`App::finished`] 处理结果。
    ///
    /// 打开的目录在远端主机上时改用单独的线程（[`App::spawn_blocking_then`]）：这时的任务大多
    /// 要等待网络，耗时没有上限，放进线程池会占住池中的线程，各窗口的本机任务只能排队。
    fn spawn_then(&mut self, done: UserEvent, job: impl FnOnce() + Send + 'static) {
        if self.editor.root().is_some_and(winc_backend::is_remote) {
            return self.spawn_blocking_then(done, job);
        }
        match self.link.proxy.clone() {
            Some(proxy) => winc_editor::background::spawn(move || {
                job();
                let _ = proxy.send_event(done);
            }),
            None => {
                winc_backend::remote::allow_blocking(job);
                self.finished(done);
            }
        }
    }

    /// 在单独创建的线程上执行 `job`，完成后发送事件 `done`；其余行为同 [`App::spawn_then`]。
    ///
    /// 用于运行子进程并等待其结束、耗时没有上限的任务
    /// （[`winc_editor::background::spawn_blocking`]）。
    ///
    /// 测试中没有事件循环：在当前线程上执行 `job`，之后直接调用 [`App::finished`] 处理结果。
    fn spawn_blocking_then(&mut self, done: UserEvent, job: impl FnOnce() + Send + 'static) {
        match self.link.proxy.clone() {
            Some(proxy) => winc_editor::background::spawn_blocking(move || {
                job();
                let _ = proxy.send_event(done);
            }),
            None => {
                winc_backend::remote::allow_blocking(job);
                self.finished(done);
            }
        }
    }

    /// 在本窗口改动远端文件的线程上执行 `job`，完成后发送事件 `done`；其余行为同
    /// [`App::spawn_then`]。
    ///
    /// 这个线程按提交的顺序逐个执行：保存与改名、移动、删除不会交错，先发起的保存一定在随后
    /// 的改名之前写完。线程在第一次使用时创建，窗口关闭时结束。
    fn spawn_ordered_then(&mut self, done: UserEvent, job: impl FnOnce() + Send + 'static) {
        let Some(proxy) = self.link.proxy.clone() else {
            winc_backend::remote::allow_blocking(job);
            self.finished(done);
            return;
        };
        let task: OrderedTask = Box::new(move || {
            job();
            let _ = proxy.send_event(done);
        });
        let task = match &self.disk.ordered {
            Some(queue) => match queue.send(task) {
                Ok(()) => return,
                // 线程已经结束：重新创建。
                Err(mpsc::SendError(task)) => task,
            },
            None => task,
        };
        let (queue, tasks) = mpsc::channel::<OrderedTask>();
        let worker = std::thread::Builder::new()
            .name("winc-remote".into())
            .spawn(move || tasks.into_iter().for_each(|task| task()));
        // 线程无法创建时退回单独的线程：任务仍然执行，只是不再保证先后。
        self.disk.ordered = None;
        if worker.is_err() {
            winc_editor::background::spawn_blocking(task);
        } else if let Err(mpsc::SendError(task)) = queue.send(task) {
            winc_editor::background::spawn_blocking(task);
        } else {
            self.disk.ordered = Some(queue);
        }
    }

    /// 处理后台任务完成事件 `done`（见 [`App::spawn_then`]）对应的结果。
    ///
    /// 事件循环与测试中就地运行的任务都经由此处，事件与结果处理函数的对应关系只在此处定义。
    fn finished(&mut self, done: UserEvent) {
        match done {
            UserEvent::GitStatus => self.poll_git(),
            UserEvent::GitContent => self.poll_git_content(),
            UserEvent::GitCombined => self.poll_combined(),
            UserEvent::GitCommit => self.poll_commit(),
            UserEvent::GitBase => self.poll_bases(),
            UserEvent::GitOperated => self.poll_branch_ops(),
            UserEvent::RemoteConnected => self.poll_remote(),
            UserEvent::TerminalEnvironment => self.relayout(),
            UserEvent::RemoteListed => self.poll_remote_listings(),
            UserEvent::VimPathsListed => self.poll_vim_paths(),
            UserEvent::FolderListed => self.poll_folder_levels(),
            UserEvent::LinkFolderListed => self.poll_link_folders(),
            UserEvent::WatcherStarted => self.poll_watchers(),
            UserEvent::FormatPlanned => self.poll_formatting(),
            UserEvent::ToolsPlanned => self.poll_tool_plans(),
            UserEvent::ThemeImportReady => self.finish_theme_import(),
            UserEvent::FontSamplesRead => self.request_redraw(),
            UserEvent::FileWorked => self.poll_file_work(),
            UserEvent::GitMergeSides => self.poll_merge_sides(),
            UserEvent::GitLog => self.poll_log(),
            UserEvent::GitBlame => self.poll_blame(),
            UserEvent::Latex => self.poll_latex(),
            UserEvent::Reread => self.poll_rereads(),
            UserEvent::TreeScanned => self.poll_tree_scans(),
            UserEvent::RunConfigsLoaded => self.poll_run_configs(),
            UserEvent::ProjectConfigRead => self.poll_remote_projects(),
            UserEvent::ProjectIconRead => self.poll_project_icon(),
            UserEvent::TabsPrepared => self.poll_prepared_tabs(),
            UserEvent::TabsResolved(to, tabs) => {
                if let Some(from) = self.link.key {
                    self.link
                        .shared
                        .request(crate::winc::Request::MoveTabs(from, to, tabs));
                }
            }
            UserEvent::Saved => self.poll_saves(),
            UserEvent::Loaded => self.poll_loads(),
            UserEvent::HexCopied => self.poll_hex_copy(),
            UserEvent::Counted => self.poll_words(),
            UserEvent::BackedUp => self.collect_backups(false),
            UserEvent::Replaced => self.poll_replace_all(),
            UserEvent::Wrapped => self.poll_wraps(),
            UserEvent::Compared => self.poll_compares(),
            UserEvent::FilesCompared => self.poll_file_compares(),
            UserEvent::RelatedFound => self.poll_related_file(),
            other => debug_assert!(false, "{other:?} 不是后台任务做完的事件"),
        }
    }

    /// 返回本窗口的系统窗口编号；窗口尚未创建时为 `None`。
    pub(crate) fn window_id(&self) -> Option<winit::window::WindowId> {
        self.window.handle.as_ref().map(|w| w.id())
    }

    /// 返回系统窗口；还没有创建（测试中）时返回 `None`。
    pub(crate) fn system_window(&self) -> Option<&Arc<winit::window::Window>> {
        self.window.handle.as_ref()
    }

    /// 返回鼠标位置（逻辑像素）。
    pub(crate) fn mouse(&self) -> (f32, f32) {
        self.pointer.mouse
    }

    /// 是否正在用鼠标拖动（拖选文字、拖动分隔条等）。
    pub(crate) fn dragging(&self) -> bool {
        self.pointer.drag != Drag::None
    }

    /// 是否按下主修饰键：macOS 上为 ⌘，其他系统上为 Ctrl（用于单击多选、比较、打开链接）。
    pub(crate) fn command_held(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.pointer.modifiers.super_key()
        } else {
            self.pointer.modifiers.control_key()
        }
    }

    /// 是否按住了「临时在新窗口打开」的修饰键（`⌘`/`Ctrl` 或 `⌥`/`Alt`）。
    pub(crate) fn new_window_held(&self) -> bool {
        self.command_held() || self.pointer.modifiers.alt_key()
    }

    /// 设置悬停目标。
    ///
    /// 目标是带提示的按钮时记录悬停开始的时刻，悬停足够久后才显示提示。
    pub(super) fn set_hover(&mut self, hover: Hover) {
        // 窗口内的提示框或菜单覆盖在上方时，下方的部件均不视为悬停（`hover_at` 同样如此）。
        let hover = if self.modal_open() {
            Hover::None
        } else {
            hover
        };
        if hover == self.pointer.hover {
            return;
        }

        // 鼠标进入标题指示条时开始计时，满 `TOC_HOVER_DELAY` 后由 `tick` 展开标题列表；
        // 在指示条与列表之间移动不重新计时。
        let toc = |h: Hover| {
            matches!(
                h,
                Hover::MarkdownToc(_) | Hover::Scrollbar(Scrollbar::MarkdownToc)
            )
        };
        if toc(hover) != toc(self.pointer.hover) {
            // 鼠标离开时收起已展开的列表。
            if self.preview.markdown.toc_shown {
                self.preview.markdown.toc_close = self.clock(animation::TOC_FADE);
            }
            self.preview.markdown.toc_rest = toc(hover).then(Instant::now);
            self.preview.markdown.toc_shown = false;
            let glow = self.clock(animation::TOC_GLOW);
            self.preview.markdown.toc_glow = glow.map(|clock| (toc(hover), clock));
        }
        if self.move_history_card(self.pointer.hover, hover) {
            self.pointer.hover = hover;
            self.request_redraw();
            return;
        }
        if hover != self.pointer.hover {
            self.leave_tooltip();
        }
        self.pointer.hover = hover;
        if let Hover::InlineBlame(line) = hover {
            self.request_inline_blame_message(line);
        }
        let dismissed =
            self.overlays.tooltip.lsp_dismissed && matches!(hover, Hover::LspDiagnostic(_));
        let recent_row = matches!(hover, Hover::PickerRow(_)) && self.overlays.picker.folders();
        // 行尾追溯卡片只由鼠标移动开始计时（见 `App::restart_blame_hover`）：标注随光标移到静止的
        // 指针下时不弹出，并记录起始坐标过滤点击后的微抖。
        let inline_blame = matches!(hover, Hover::InlineBlame(_));
        let dismissed = dismissed || inline_blame;
        self.overlays.tooltip.blame_anchor = inline_blame.then_some(self.mouse());
        let tipped = hover.has_tooltip() || recent_row || self.page_tip().is_some();
        self.overlays.tooltip.since = (tipped && !dismissed).then(Instant::now);
        self.overlays.tooltip.pointer_x = self.mouse().0;
        self.overlays.tooltip.shown = false;
        self.request_redraw();
    }

    /// 立即取消待显示和已显示的悬停提示（点击鼠标、弹出菜单等交互时调用）。
    pub(in crate::app) fn dismiss_tooltip(&mut self) {
        self.overlays.tooltip.since = None;
        self.overlays.tooltip.shown = false;
        self.overlays.tooltip.leaving = None;
    }

    /// 结束所有进行中的拖动。
    ///
    /// 按住鼠标时切换到其他应用不会收到松开事件；若不结束拖动，切回后即使未按键，
    /// 移动鼠标时分隔条、选区、滚动条和标签仍会跟随移动。
    fn drop_drags(&mut self) {
        if let Some(alert) = &mut self.overlays.alert {
            alert.armed = None;
        }
        self.cancel_tree_drag();
        self.cancel_commit_drag();
        self.cancel_tab_drag();
        self.cancel_terminal_tab_drag();
        self.cancel_markdown_block_drag();
        self.end_lsp_tip_drag();
        self.end_pointer_drag();
        self.pointer.deferred_press = None;
        self.pointer.close_pressed = None;
        self.pointer.control_pressed = None;
        self.pointer.settings_plugin_pressed = None;
        self.pointer.expand_tab = None;
        self.end_pane_hold_after_press();
    }

    fn reset_blink(&mut self) {
        self.clear_ime_empty_wait();
        self.blink.epoch = Instant::now();
        self.blink.visible = true;
    }

    /// 在每帧绘制之前推进搜索：继续搜索一个时间片（上一帧之后按键时查过的这一帧不再续查）；
    /// 等待中的跳转已有结果时执行跳转，并按搜索结果过滤行。
    pub(in crate::app) fn advance_search(&mut self) {
        self.bars.search.begin_frame();
        self.preview.table_search.begin_frame();
        self.search_frame();
        self.preview.table_search.end_frame();
        self.bars.search.end_frame();
    }

    /// 当前标签在这一帧的查找，见 [`Self::advance_search`]。
    fn search_frame(&mut self) {
        // 查找条关闭时也可能有等待中的跳转：⌘G、F3 在大文件中一个时间片内没有搜到下一处；
        // Vim 层的查找在查找条关闭时同样高亮匹配。
        let searching =
            self.bars.find.open || self.bars.find.pending_jump.is_some() || self.vim_highlights();
        if searching && let Some((id, _)) = self.update_diff_find() {
            self.advance_find_jump(id);
            self.apply_line_filter();
            self.follow_find_viewport();
            return;
        }
        // 表格中的查找按单元格推进，与文本查找互不干扰。
        if self.table_find_subject()
            && (self.bars.find.open || self.preview.table_search.has_pending())
        {
            self.advance_table_search();
            return;
        }
        // 焦点在预览上时查找预览的文字。
        let preview = searching && self.markdown_focused() && self.markdown_find_doc().is_some();
        let doc = if preview {
            self.preview.markdown.find_doc.as_ref()
        } else {
            self.editor.active()
        };
        match doc {
            Some(doc) if searching => {
                self.bars.search.update(doc);

                self.advance_find_jump(doc.id);
            }
            // 标签全部关闭时，等待中的跳转作废；否则会一直按「尚未搜完」处理，每帧都继续绘制。
            None => self.bars.find.pending_jump = None,
            Some(_) => {}
        }
        self.apply_line_filter();
        if searching {
            self.follow_find_viewport();
        }
    }
}
