//! 应用这一层：进程里的所有窗口。
//!
//! 每个窗口一个 [`App`]（打开的目录、文档、界面状态等），本层实现 `winit` 的
//! [`ApplicationHandler`]，按窗口把事件分下去：窗口事件按 [`WindowId`]，后台任务和系统回调
//! 送回的按发出它的窗口（[`WindowKey`]），属于整个应用的事件交给当前窗口。每处理完一个事件，
//! 本层统一办理跨窗口的事情：新建窗口、切到前台（[`Request`]）、同步设置、去掉关掉的窗口。

mod plugin_runs;
mod plugin_watch;
mod quit;
mod tab_windows;
pub use tab_windows::MovingTab;
mod settings;
pub use settings::{EditorRequest, LspSettingsAction};
mod theme_watch;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Instant;

use winit::application::ApplicationHandler;
use winit::event::{ElementState, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopClosed, EventLoopProxy};
use winit::window::{Window, WindowId};

use winc_config::State;
use winc_editor::Editor;

use crate::app::{App, UserEvent, font_set};
use crate::bench::Bench;
use crate::cli::Target;
use crate::instance::{AppLock, Listener};
use crate::theme::Themes;
use quit::Quitting;

/// 窗口在本进程里的编号：建 [`App`] 时就定下（那时系统窗口还没建，没有 [`WindowId`]），
/// 后台任务送回的事件靠它找回自己的窗口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowKey(u32);

/// 事件交给谁。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recipient {
    /// 发出它的那个窗口。
    Window(WindowKey),
    /// 当前窗口：菜单栏、⌘Q、程序坞这些属于整个应用的。
    Active,
}

/// 送回事件循环的事件和它的收件窗口。
#[derive(Debug)]
pub struct Envelope {
    /// 交给哪个窗口。
    pub to: Recipient,
    /// 事件本身。
    pub event: UserEvent,
}

/// 一个窗口用的事件循环代理：发出的事件都带着收件窗口，用法和 `EventLoopProxy` 一样。
#[derive(Debug, Clone)]
pub struct WindowProxy {
    to: Recipient,
    inner: EventLoopProxy<Envelope>,
}

impl WindowProxy {
    /// 把 `event` 送回事件循环，交给这个代理的收件窗口。
    ///
    /// 事件循环已经结束时原样还回来。
    ///
    /// # Errors
    ///
    /// 事件循环已经结束时返回 [`EventLoopClosed`]，里面是没送出去的事件。
    pub fn send_event(&self, event: UserEvent) -> Result<(), EventLoopClosed<UserEvent>> {
        let envelope = Envelope { to: self.to, event };
        self.inner
            .send_event(envelope)
            .map_err(|EventLoopClosed(envelope)| EventLoopClosed(envelope.event))
    }

    /// 同一个事件循环、交给当前窗口的代理：菜单栏、⌘Q、程序坞的回调用它。
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn active(&self) -> WindowProxy {
        WindowProxy {
            to: Recipient::Active,
            inner: self.inner.clone(),
        }
    }
}

/// 打开独立设置窗口时的目标位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTarget {
    /// 打开设置（如已打开则切到前台）。
    Default,
    /// 打开并切到指定分类页。
    Page(crate::layout::SettingsPage),
    /// 打开并定位到指定设置项。
    Setting(crate::layout::Setting),
    /// 打开并切到指定插件详情页。
    Plugin(usize),
    /// 打开「快捷键」页并直接开始编辑指定命令的快捷键。
    Shortcut(crate::keymap::RowId),
}

/// 窗口要本层代做的事：新建窗口、切换到其他窗口等窗口自身无法完成的操作，先记录下来，
/// 由 [`Winc`] 在处理完当前事件后执行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// 新建一个窗口；带目录时在里面打开它，目录已经开在某个窗口里时切到那个窗口。
    NewWindow(Option<PathBuf>),
    /// 新建一个窗口并在其中打开指定文件。
    NewWindowFile(PathBuf),
    /// 打开或聚焦全局单例的独立「设置」窗口。
    OpenSettings(SettingsTarget),
    /// 设置窗口撤销了某个（或全部）Git 仓库的信任，同步通知所有打开的编辑窗口立即生效。
    GitUntrust(Option<PathBuf>),
    /// 从独立设置窗口把语言服务器操作交给编辑窗口。
    LspFromSettings(WindowKey, Option<WindowKey>, LspSettingsAction),
    /// 从独立设置窗口把操作交给最近活跃的主编辑窗口（没有主编辑窗口时新建一个）。
    InEditor(EditorRequest),
    /// 「打开」面板选中了不在本窗口目录中的文件，按 [`Winc::window_for`] 另选窗口打开它。
    OpenOutside(PathBuf),
    /// 新建一个窗口，把窗口 `.0` 交出的文档 `.1` 放进去；不能新建窗口时交还窗口 `.0`。
    MoveToNewWindow(WindowKey, Handoff),
    /// 在来源窗口列出可接收所选文档的其他编辑器窗口。
    PickTabWindow(WindowKey, Vec<winc_editor::DocumentId>),
    /// 将来源窗口中仍然打开的文档移入目标窗口。
    MoveTabs(WindowKey, WindowKey, Vec<MovingTab>),
    /// 把窗口 `.0` 切到前台（它开着要打开的目录）；有激活令牌 `.1` 时凭它切换（Wayland）。
    Focus(WindowKey, Option<String>),
    /// 在当前系统窗口里打开一个项目会话并切到它；已经开着时只切到它。
    OpenProject(PathBuf),
    /// 窗口 `.0` 修改了最近列表（见 `App::change_recent`）：其他窗口做同样的修改。
    Recent(Option<WindowKey>, crate::app::RecentChange),
    /// 关闭项目切换器里选中的另一个项目窗口：把该窗口切到前台，按它自己的关闭流程关闭。
    CloseProject(WindowKey),
    /// 通知其他窗口更新语言服务器项目的自动启动例外。
    LspProjectsExcluded(Option<WindowKey>, Vec<PathBuf>),
    /// 窗口 `.0` 中的安装命令在目录 `.1` 所在的主机上运行结束：其他窗口刷新查找程序所用的
    /// `PATH`，并重新查找插件页的程序。
    ProgramsInstalled(Option<WindowKey>, PathBuf),
    /// 文件或目录从 `.0` 移到了 `.1`（在一个窗口剪切、到另一个窗口粘贴）：各窗口里打开的
    /// 文件、最近的文件、文件树跟着更新。
    Moved(PathBuf, PathBuf),
    /// 文件树中拖动的各项 `.1` 此刻经过窗口 `.0`，`.2` 为是否按着 `⌥` 复制：该窗口标出落点。
    /// `.0` 为 `None` 时不在任何其他窗口上，之前经过的窗口不再标出落点。
    DragOver(Option<WindowKey>, Vec<PathBuf>, bool),
    /// 在窗口 `.0` 上松开了文件树中拖动的各项 `.1`，`.2` 为是否按着 `⌥` 复制：由该窗口按落点
    /// 放下（见 [`App::drop_dragged_in`]）。
    DropOn(WindowKey, Vec<PathBuf>, bool),
}

/// 从一个窗口移到另一个窗口的文档（见 [`Request::MoveToNewWindow`]）。
///
/// 文档不能复制：各份请求共享同一批文档，由接收的窗口取走一次。两份相等当且仅当是同一批。
#[derive(Clone)]
pub struct Handoff(Rc<RefCell<Vec<winc_editor::Document>>>);

impl Handoff {
    /// 交出 `documents`。
    pub fn new(documents: Vec<winc_editor::Document>) -> Handoff {
        Handoff(Rc::new(RefCell::new(documents)))
    }

    /// 取走交出的文档；再取时为空。
    pub fn take(&self) -> Vec<winc_editor::Document> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

impl std::fmt::Debug for Handoff {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Handoff")
            .field(&self.0.borrow().len())
            .finish()
    }
}

impl PartialEq for Handoff {
    fn eq(&self, other: &Handoff) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Handoff {}

/// 应用内更新的状态，设置的「关于」页显示。
///
/// macOS 上由 Sparkle 更新（`macos/updates.rs`），其他平台以 AppImage 运行或由安装包安装时由
/// 应用自己更新（`updates.rs`），其他安装方式同样检查、只提醒；没有配置更新通道时总是
/// [`UpdateState::Off`]。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UpdateState {
    /// 当前版本不检查更新：没有配置更新通道、应用包中没有 Sparkle（例如 `cargo run`），或者
    /// 平台不支持。
    #[default]
    Off,
    /// 可以检查，这次运行还没有检查过。
    Idle,
    /// 正在检查。
    Checking,
    /// 上次检查时已是最新版本。
    Latest,
    /// 上次检查找到了新版本（版本号）。
    Found(String),
    /// 上次检查失败（各通道都连不上、appcast 签名不对……），带着知道的原因。
    Failed(Option<crate::web::Failure>),
    /// 正在下载找到的新版本（版本号，已下载的百分比 0 到 100）；macOS 上这一段交给 Sparkle，由它
    /// 显示进度。
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Downloading(String, u8),
    /// 新版本（版本号）已经装好（Windows 上为已下载，退出时安装），重新启动后生效。
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    Ready(String),
    /// 下载或安装失败（原因）；状态栏上仍提示有新版本，点击后重新下载。
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    InstallFailed(String),
}

/// 文件树里复制的远端文件（[`Shared::remote_copy`]）。
///
/// 复制时系统剪贴板里写入 `text`；粘贴时剪贴板里仍是这段文字才取 `paths`，被其他程序或别的
/// 复制替换后不再取，也就不会把替换后的内容当成这次复制的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteCopy {
    /// 复制的各项（虚拟路径）。
    pub paths: Vec<PathBuf>,
    /// 复制时写进系统剪贴板的文字：各项在远端主机上的路径，每行一个。粘贴到终端、聊天窗口时
    /// 得到的就是这些路径。
    pub text: String,
}

impl RemoteCopy {
    /// 剪贴板里读到的文字 `text` 是否还是复制时写入的那段（Windows 上换行可能读回为 `\r\n`）。
    pub fn holds(&self, text: &str) -> bool {
        text == self.text || text.replace("\r\n", "\n") == self.text
    }
}

/// 各窗口共用的一点状态：窗口通过它知道别的窗口开着什么、请本层做事、共用剪切的文件。
///
/// 只在界面线程上用。配置、主题、最近列表不在这里：每个窗口各存一个副本，由 [`Winc`]
/// 同步（见 [`Winc::sync_config`]）。
/// 项目切换器里一个已打开项目（即一个打开了目录的编辑窗口）的摘要。
///
/// 各窗口每处理完一个事件刷新一次；项目切换器按它列出「已打开」以及运行/未保存状态。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenProject {
    /// 窗口编号；点击列表项时用它把对应窗口切到前台。
    pub key: WindowKey,
    /// 该窗口打开的目录。
    pub root: PathBuf,
    /// 该窗口有未保存的文档。
    pub dirty: bool,
    /// 该窗口有存活的终端标签（运行配置也运行在终端标签里）。
    pub running: bool,
}

#[derive(Debug, Default)]
pub struct Shared {
    /// 本次运行中已经给出启用提示的项目和服务器。
    pub(crate) lsp_asked: RefCell<std::collections::HashSet<String>>,
    /// 各窗口共用的语言服务器进程：每个根目录和命令只启动一个进程。
    pub(crate) lsp: Rc<RefCell<crate::app::lsp::Hub>>,
    /// 各窗口共同使用的语言服务器许可。
    pub(crate) lsp_policy: crate::app::lsp::Policy,
    /// 各窗口共用的保存后命令运行记录。
    pub(crate) plugin_save_runs: RefCell<crate::app::plugins::save_commands::SaveRuns>,
    /// 各窗口打开的目录；每处理完一个事件刷新一次。
    roots: RefCell<Vec<(WindowKey, PathBuf)>>,
    /// 各窗口加入工作区的附加目录；与 `roots` 一同刷新。
    extra: RefCell<Vec<(WindowKey, PathBuf)>>,
    /// 各窗口打开的项目文件；每处理完一个事件刷新一次。
    projects: RefCell<Vec<PathBuf>>,
    /// 各窗口打开的目录及运行/未保存摘要，供顶栏项目切换器列出「已打开」；每处理完一个事件刷新一次。
    open_projects: RefCell<Vec<OpenProject>>,
    /// 各窗口已打开文档的路径（各窗口文档记录的写法，见 `Editor::document_path`）；每处理完
    /// 一个事件刷新一次。
    documents: RefCell<Vec<(WindowKey, PathBuf)>>,
    /// 窗口的个数（含关着、等着从程序坞叫回来的窗口）。
    count: Cell<usize>,
    /// 编辑会话的个数（含同一系统窗口后台的项目会话），供跨窗口移动判断。
    sessions: Cell<usize>,
    requests: RefCell<Vec<Request>>,
    /// 文件树里剪切的各项：剪贴板里还是这些文件时，粘贴到文件树是把它们移过去（之后清掉）。
    ///
    /// 在一个窗口里剪切、到另一个窗口里粘贴也是移动，所以各窗口共用。
    pub cut_files: RefCell<Vec<PathBuf>>,
    /// 文件树里复制或剪切的远端文件。系统剪贴板的文件列表只能放本机文件，这些文件记在这里，
    /// 系统剪贴板里写的是它们在远端主机上的路径（见 [`RemoteCopy`]）。
    ///
    /// 在一个窗口里复制、到另一个窗口里粘贴也要认得，所以各窗口共用。
    pub remote_copy: RefCell<Option<RemoteCopy>>,
    /// 剪贴板的写入序号（见 `Clipboard::share_writes`）：在一个窗口中复制的内容使其他窗口中
    /// 尚未完成的复制图片失效，所以各窗口共用。
    pub clipboard_writes: Arc<AtomicU64>,
    /// 最近一次连接时在后台读好的远端项目文件；界面线程上不读取远端文件（见
    /// `App::folder_target`）。
    ///
    /// 项目可能在新窗口中打开，新窗口同样要用，所以各窗口共用。
    pub(crate) remote_project: RefCell<Option<crate::app::workspace::project::ProjectFolders>>,
    /// 退出前是否需要询问用户：有窗口存在未保存的文档，或者终端中有程序在运行。
    ///
    /// `AppKit` 的 `⌘Q` 回调读取该值，决定直接退出还是回到事件
    /// 循环询问。
    pub ask_on_quit: Arc<AtomicBool>,
    /// 后台检查更新找到的新版本号；各窗口的状态栏都提示该版本号，点击提示后打开更新窗口。
    pub update: RefCell<Option<String>>,
    /// 应用内更新的状态。
    pub update_state: RefCell<UpdateState>,
    /// 最近生成的窗口背景图层：各窗口共用同一张，没有窗口使用时释放。
    pub wallpaper: RefCell<std::rc::Weak<crate::app::WallpaperLayer>>,
    /// 各窗口的系统窗口；窗口增减时刷新。查询光标下是哪个窗口时用。
    windows: RefCell<Vec<(WindowKey, Weak<Window>)>>,
    /// 进程是否以失败状态退出（见 [`Shared::fail_on_exit`]）。
    failed: Cell<bool>,
    /// 在窗口里打开另一个目录时新建项目会话并保留当前项目（多项目页签），
    /// 而不是替换当前窗口的目录。单独构造的离屏测试 App 不经过 `Winc`，保持原行为。
    pub(crate) open_folders_as_projects: Cell<bool>,
    /// 测试中代替系统的查询：光标下最上层的窗口；为 `None` 时照常查询（测试中没有系统窗口）。
    #[cfg(test)]
    pub cursor_window: Cell<Option<WindowKey>>,
}

/// 返回 `path` 解开符号链接后的路径。路径不存在时（例如 `winc 新目录/新文件.txt`）解开最近
/// 一个存在的上级目录，再拼上其余部分；都无法解开时原样返回。
pub(crate) fn real_path(path: &Path) -> PathBuf {
    let real = |path: &Path| winc_config::files::canonicalize(path).ok();
    let found = path
        .ancestors()
        .find_map(|up| Some(real(up)?.join(path.strip_prefix(up).ok()?)));
    found.unwrap_or_else(|| path.to_path_buf())
}

impl Shared {
    /// 首次从启动状态取得许可；之后所有窗口共用同一份内存状态。
    pub(crate) fn lsp_policy(&self, state: &State) -> &RefCell<winc_config::LspState> {
        self.lsp_policy.state(&state.lsp)
    }

    /// 记下事件循环结束后进程以失败状态退出，例如 `--wait` 没有可等的标签。
    pub fn fail_on_exit(&self) {
        self.failed.set(true);
    }

    /// 事件循环结束后进程是否以失败状态退出（见 [`Shared::fail_on_exit`]）。
    pub fn fails_on_exit(&self) -> bool {
        self.failed.get()
    }

    /// 除 `except` 以外开着目录 `folder` 的窗口。
    ///
    /// 窗口记着的是打开时给的路径；写法不同时按真实路径比较（经过符号链接打开的、macOS 上
    /// `/var` 和 `/private/var`），见 [`winc_editor::same_folder`]。
    pub fn window_with(&self, folder: &Path, except: Option<WindowKey>) -> Option<WindowKey> {
        let roots = self.roots.borrow();
        let real = winc_config::files::canonicalize(folder).ok();
        let same = |root: &Path| {
            root == folder
                || real.as_ref().is_some_and(|real| {
                    winc_config::files::canonicalize(root).is_ok_and(|r| r == *real)
                })
        };
        let found = roots
            .iter()
            .find(|(key, root)| Some(*key) != except && same(root));
        found.map(|(key, _)| *key)
    }

    /// 当前打开着目录的编辑窗口摘要（不含设置窗口和没有打开目录的开始页窗口）。
    pub fn open_projects(&self) -> Vec<OpenProject> {
        self.open_projects.borrow().clone()
    }

    /// 各窗口开着的目录，连同它们规范化后的路径（[`Self::window_with`] 认作同一个目录的写法），
    /// 以及打开的项目文件：现场以项目文件为键（见 `App::session_key`）。
    pub fn open_roots(&self) -> Vec<PathBuf> {
        let roots = self.roots.borrow();
        let real = |root: &PathBuf| winc_config::files::canonicalize(root).ok();
        let roots = roots
            .iter()
            .flat_map(|(_, root)| [Some(root.clone()), real(root)]);
        let projects = self.projects.borrow().clone();
        roots.flatten().chain(projects).collect()
    }

    /// 开着包含 `path` 的目录（打开的目录或加入工作区的附加目录）的窗口；有几个时（嵌套的
    /// 目录）取最里面的一个。
    pub fn window_containing(&self, path: &Path) -> Option<WindowKey> {
        let (roots, extra) = (self.roots.borrow(), self.extra.borrow());
        // 写法不同时按真实路径比较。
        let real = real_path(path);
        let inside = roots.iter().chain(extra.iter()).filter(|(_, root)| {
            path.starts_with(root)
                || winc_config::files::canonicalize(root).is_ok_and(|r| real.starts_with(r))
        });
        let deepest = inside.max_by_key(|(_, root)| root.components().count());
        deepest.map(|(key, _)| *key)
    }

    /// 返回光标所在位置最上层的、`except` 以外的本进程窗口；光标下是其他应用的窗口、桌面，或
    /// 平台不支持查询时返回 `None`。
    ///
    /// 只在 macOS 和 Windows 上查询：X11 上光标下的顶层窗口是窗口管理器的外框，Wayland 不提供
    /// 光标的全局位置。耗时与窗口数成正比，每个窗口一次系统调用。
    pub fn window_at_cursor(&self, except: Option<WindowKey>) -> Option<WindowKey> {
        #[cfg(test)]
        if let Some(key) = self.cursor_window.get() {
            return (Some(key) != except).then_some(key);
        }
        #[cfg(target_os = "macos")]
        let topmost = crate::macos::topmost_at_cursor;
        #[cfg(windows)]
        let topmost = crate::windows::topmost_at_cursor;
        #[cfg(not(any(target_os = "macos", windows)))]
        let topmost = |_: &Window| false;
        let windows = self.windows.borrow();
        let found = windows.iter().find(|(key, window)| {
            Some(*key) != except && window.upgrade().is_some_and(|window| topmost(&window))
        });
        found.map(|(key, _)| *key)
    }

    /// 除 `except` 以外是否有窗口打开了 `path`；按各窗口文档记录的路径逐字比较，不访问磁盘。
    ///
    /// 耗时与各窗口打开的文档数成正比。
    pub fn opened_elsewhere(&self, path: &Path, except: Option<WindowKey>) -> bool {
        let documents = self.documents.borrow();
        documents
            .iter()
            .any(|(key, open)| Some(*key) != except && open == path)
    }

    /// 是否还有别的窗口。
    pub fn others(&self) -> bool {
        self.count.get() > 1
    }

    /// 是否还有别的编辑会话（含同一系统窗口后台的项目会话）。
    pub fn other_sessions(&self) -> bool {
        self.sessions.get() > 1
    }

    /// 记录请求 `request`，由 [`Winc`] 在处理完当前事件后执行。
    pub fn request(&self, request: Request) {
        self.requests.borrow_mut().push(request);
    }
}

/// 新建窗口使用的共享状态：配置和状态文件的位置、备份目录及主题列表。
///
/// 临时打开（`--wait`、`-`）和测量时没有，不能新建窗口。
#[derive(Debug, Clone)]
pub struct Template {
    /// 配置文件。
    pub config_path: Option<PathBuf>,
    /// 状态文件（最近目录、各目录的现场）。
    pub state_path: Option<PathBuf>,
    /// 未保存内容的备份目录。
    pub backup_root: Option<PathBuf>,
    /// 各窗口共享的主题列表。
    pub(crate) themes: Arc<Themes>,
}

/// 一个窗口和本层为它记下的东西。
struct Slot {
    /// 当前在前台的会话编号（也就是这个系统窗口的编号）。
    key: WindowKey,
    app: App,
    /// 上次看到的配置版本（[`App::config_rev`]）：变了就是这个会话改了设置，发给其他会话。
    config_rev: u64,
    /// 最近一次成为当前窗口时的序号（见 [`Winc::activate`]）；从未成为当前窗口时为 0。
    active_at: u64,
    /// 留在这个窗口后台继续运行的其他项目会话；它们共用这个系统窗口，轮换时接管窗口。
    parked: Vec<Parked>,
}

/// 留在同一个系统窗口后台的项目会话。
struct Parked {
    key: WindowKey,
    app: App,
    config_rev: u64,
    active_at: u64,
}

/// 整个应用：所有窗口，和当前是哪个（最近获得焦点或按下鼠标的）。
pub struct Winc {
    /// 事件循环的代理；测试中没有事件循环，为 `None`。
    proxy: Option<EventLoopProxy<Envelope>>,
    /// 所有窗口，以及本层为它们记下的东西。
    windows: Vec<Slot>,
    /// 最近一个获得焦点或按下鼠标的窗口；属于整个应用的事件交给它。
    active: Option<WindowKey>,
    /// 窗口成为当前窗口的次数，用作 [`Slot::active_at`] 的序号。
    activations: u64,
    /// 下一个窗口的编号（[`WindowKey`] 的序号，从 0 起递增）。
    next_key: u32,
    /// 各窗口共用的状态，每个 [`App`] 都持有同一个副本的引用。
    shared: Rc<Shared>,
    /// 新建窗口用的配置和文件位置；不能新建窗口时为 `None`。
    template: Option<Template>,
    /// 用户主题目录的监视；不能新建窗口或无法监视时为 `None`。
    theme_watcher: Option<theme_watch::ThemeWatcher>,
    /// 上一次读取主题目录时的问题，内容不变时不重复提示。
    theme_problems: Vec<String>,
    plugin_watcher: Option<plugin_watch::PluginWatch>,
    plugin_catalog: Option<Arc<crate::app::plugins::PluginCatalog>>,
    /// 正在进行的退出：当前在问的窗口和还没问的窗口；没有在退出时为 `None`。
    quitting: Option<Quitting>,
    /// 现场已经记下、窗口已经隐藏，进程只在等语言服务器退出（见 [`Winc::leave_screen`]）。
    left_screen: bool,
    /// 等之后启动的 `winc` 交来的目录和文件（见 `instance`）；持有锁时在整个应用的套接字上
    /// 等，否则只等本进程终端中的 `winc --wait`。不能新建窗口时没有。
    launches: Option<(Listener, Option<AppLock>)>,
    /// 文件树中拖动的各项此刻经过的其他窗口（见 [`Request::DragOver`]）；没有时为 `None`。
    dragged_over: Option<WindowKey>,
    /// 运行期间上一次记入状态文件的各窗口的目录，当前窗口的在最前（见 [`Winc::record_windows`]）。
    recorded_windows: Vec<PathBuf>,
}

impl Winc {
    /// 事件循环结束后进程是否以失败状态退出（见 [`Shared::fail_on_exit`]）。
    pub fn fails_on_exit(&self) -> bool {
        self.shared.fails_on_exit()
    }

    /// 创建还没有窗口的应用；`proxy` 是事件循环的代理（测试中为 `None`），`template` 是新建
    /// 窗口用的（没有时不能新建窗口）。
    pub fn new(proxy: Option<EventLoopProxy<Envelope>>, template: Option<Template>) -> Winc {
        Winc {
            proxy,
            windows: Vec::new(),
            active: None,
            activations: 0,
            next_key: 0,
            shared: {
                let shared = Rc::new(Shared::default());
                shared.open_folders_as_projects.set(true);
                shared
            },
            template,
            theme_watcher: None,
            theme_problems: Vec::new(),
            plugin_watcher: None,
            plugin_catalog: None,
            quitting: None,
            left_screen: false,
            launches: None,
            dragged_over: None,
            recorded_windows: Vec::new(),
        }
    }

    /// 开始等待之后启动的 `winc`（见 `instance`）。
    ///
    /// `lock` 是启动时已拿到的整个应用的锁（见 [`crate::instance::claim`]）。没有时，`shared`
    /// 为真则再尝试获取。持有锁时在整个应用的套接字上等，否则只在本进程自己的套接字上等本进程
    /// 终端中的 `winc --wait`。不能新建窗口（临时打开、测量）或没有事件循环时不等。
    pub fn listen_for_launches(&mut self, shared: bool, lock: Option<AppLock>) {
        let (Some(_), Some(proxy)) = (&self.template, self.proxy.clone()) else {
            return;
        };
        let open = move |launch, answer| {
            let event = UserEvent::Launched(Box::new(launch), answer);
            let _ = proxy.send_event(Envelope {
                to: Recipient::Active,
                event,
            });
        };
        let lock = lock.or_else(|| shared.then(AppLock::acquire).flatten());
        let listener = match lock {
            Some(_) => Listener::bind_app(open),
            None => Listener::bind_own(open),
        };
        self.launches = listener.map(|listener| {
            listener.advertise();
            (listener, lock)
        });
    }

    /// 为下一个窗口取一个编号和发事件用的代理；建好 [`App`] 以后用 [`Winc::add`] 加进来。
    ///
    /// 没有事件循环（测试中）时没有代理。
    pub fn reserve(&mut self) -> (WindowKey, Option<WindowProxy>) {
        let key = WindowKey(self.next_key);
        self.next_key += 1;
        let proxy = self.proxy.as_ref().map(|inner| WindowProxy {
            to: Recipient::Window(key),
            inner: inner.clone(),
        });
        (key, proxy)
    }

    /// 接上各会话共用的状态。
    fn link_session(&mut self, key: WindowKey, app: &mut App) {
        if let Some(source) = self.active_key().and_then(|key| self.session_app(key)) {
            app.config_notice(source.user_config_problems());
        }
        if app.plugins_enabled()
            && let Some(catalog) = &self.plugin_catalog
        {
            app.receive_plugins(Some(Arc::clone(catalog)));
        }
        app.link.key = Some(key);
        app.link.shared = Rc::clone(&self.shared);
        self.shared.lsp_policy(&app.state);
        app.ask_on_quit = Arc::clone(&self.shared.ask_on_quit);
        (app.clipboard).share_writes(Arc::clone(&self.shared.clipboard_writes));
    }

    /// 加入编号为 `key` 的窗口，接上共用的状态；第一个窗口同时是当前窗口。
    pub fn add(&mut self, key: WindowKey, mut app: App) {
        self.link_session(key, &mut app);
        self.active.get_or_insert(key);
        let config_rev = app.store.config_rev;
        self.windows.push(Slot {
            key,
            app,
            config_rev,
            active_at: 0,
            parked: Vec::new(),
        });
        self.refresh_shared();
    }

    /// 编号为 `key` 的窗口。
    fn by_key(&mut self, key: WindowKey) -> Option<&mut App> {
        for slot in &mut self.windows {
            if slot.key == key {
                return Some(&mut slot.app);
            }
            if let Some(parked) = slot.parked.iter_mut().find(|p| p.key == key) {
                return Some(&mut parked.app);
            }
        }
        None
    }

    /// 编号为 `key` 的会话（只读），前台和后台的都算。
    fn session_app(&self, key: WindowKey) -> Option<&App> {
        for slot in &self.windows {
            if slot.key == key {
                return Some(&slot.app);
            }
            if let Some(parked) = slot.parked.iter().find(|p| p.key == key) {
                return Some(&parked.app);
            }
        }
        None
    }

    /// 编号为 `key` 的会话所在的系统窗口槽位，以及它是否正在前台。
    fn slot_of(&self, key: WindowKey) -> Option<(usize, bool)> {
        for (i, slot) in self.windows.iter().enumerate() {
            if slot.key == key {
                return Some((i, true));
            }
            if slot.parked.iter().any(|p| p.key == key) {
                return Some((i, false));
            }
        }
        None
    }

    /// 系统窗口为 `id` 的窗口的编号（当前在前台的会话）。
    fn key_of(&self, id: WindowId) -> Option<WindowKey> {
        let found = self
            .windows
            .iter()
            .find(|slot| slot.app.window_id() == Some(id));
        found.map(|slot| slot.key)
    }

    /// 事件 `to` 指的会话：后台会话也照常收到自己的后台结果。
    fn recipient(&mut self, to: Recipient) -> Option<&mut App> {
        let key = match to {
            Recipient::Window(key) => key,
            Recipient::Active => self.active_key()?,
        };
        self.by_key(key)
    }

    /// 把 `key` 设为当前会话；如果它在后台，就让同一个系统窗口切换到它。
    fn activate(&mut self, key: WindowKey) {
        if let Some((i, false)) = self.slot_of(key) {
            let Some(pos) = self.windows[i].parked.iter().position(|p| p.key == key) else {
                return;
            };
            let incoming = self.windows[i].parked.remove(pos);
            let old_key = self.windows[i].key;
            let old_config = self.windows[i].config_rev;
            let old_active_at = self.windows[i].active_at;
            let new_config = incoming.config_rev;
            let new_active_at = incoming.active_at;
            let mut old_app = std::mem::replace(&mut self.windows[i].app, incoming.app);
            old_app.lend_window_to(&mut self.windows[i].app);
            self.windows[i].key = key;
            self.windows[i].config_rev = new_config;
            self.windows[i].active_at = new_active_at;
            self.windows[i].parked.push(Parked {
                key: old_key,
                app: old_app,
                config_rev: old_config,
                active_at: old_active_at,
            });
        } else if self.slot_of(key).is_none() {
            return;
        }
        self.shared.lsp.borrow_mut().focus(Some(key));
        self.active = Some(key);
        self.activations += 1;
        if let Some((i, true)) = self.slot_of(key) {
            self.windows[i].active_at = self.activations;
        }
    }

    /// 当前会话；已经关掉时取第一个窗口。
    fn active_key(&self) -> Option<WindowKey> {
        let alive = |key: &WindowKey| self.slot_of(*key).is_some();
        self.active
            .filter(alive)
            .or(self.windows.first().map(|slot| slot.key))
    }

    /// 最近活跃的主编辑会话（排除独立设置窗口）；`visible_only` 为真时仅匹配未隐藏会话。
    pub(super) fn recent_editor_key(&self, visible_only: bool) -> Option<WindowKey> {
        let active = self.active_key();
        let recent = self
            .windows
            .iter()
            .flat_map(|slot| {
                std::iter::once((slot.key, &slot.app, slot.active_at))
                    .chain(slot.parked.iter().map(|p| (p.key, &p.app, p.active_at)))
            })
            .filter(|(_, app, _)| {
                !app.is_settings_window() && (!visible_only || !app.window.hidden)
            })
            .max_by_key(|(key, _, active_at)| (Some(*key) == active, *active_at));
        recent.map(|(key, _, _)| key)
    }

    /// 最近活跃的主编辑窗口（含隐藏窗口）。
    pub(super) fn active_editor_key(&self) -> Option<WindowKey> {
        self.recent_editor_key(false)
    }

    /// 处理完一个事件后的收尾：同步设置、移除已关闭的窗口、`--wait` 等待结束时开始退出、推进
    /// 退出流程，最后刷新共用的状态。没有要本层做的事时记下开着的窗口（见
    /// [`Self::record_windows`]）。
    ///
    /// 返回窗口要本层做的事，和是否该结束事件循环。
    fn settle(&mut self) -> (Vec<Request>, bool) {
        self.deliver_lsp();
        self.sync_config();
        self.drop_closed();
        for slot in &mut self.windows {
            slot.app.finish_waiting();
            for parked in &mut slot.parked {
                parked.app.finish_waiting();
            }
        }
        let exit = self.advance_quit();
        self.refresh_shared();
        // 菜单栏的命令菜单随当前窗口的键位、语言和模块开关变化，菜单项的快捷键让出当前窗口
        // 中组合键即将按下的按键。
        #[cfg(target_os = "macos")]
        match self.active_key().and_then(|key| self.by_key(key)) {
            Some(app) => {
                app.sync_command_menus();
                app.sync_chord_menu_keys();
            }
            None => App::clear_chord_menu_keys(),
        }
        let mut requests = std::mem::take(&mut *self.shared.requests.borrow_mut());
        // 移动、拖动不用事件循环，在这里就告诉各窗口；发起移动的窗口已经更新过，再做一次没有
        // 变化。放下之后切到放下的窗口：移动前的确认、之后的操作都在那里进行。
        let mut dropped = None;
        requests.retain(|request| match request {
            Request::LspProjectsExcluded(from, roots) => {
                for slot in &mut self.windows {
                    for (key, app) in std::iter::once((slot.key, &mut slot.app))
                        .chain(slot.parked.iter_mut().map(|p| (p.key, &mut p.app)))
                    {
                        if Some(key) != *from {
                            app.receive_lsp_project_exclusions(roots);
                        }
                    }
                }
                false
            }
            Request::ProgramsInstalled(from, folder) => {
                for slot in &mut self.windows {
                    for (key, app) in std::iter::once((slot.key, &mut slot.app))
                        .chain(slot.parked.iter_mut().map(|p| (p.key, &mut p.app)))
                    {
                        if Some(key) != *from {
                            app.receive_programs_installed(folder);
                        }
                    }
                }
                false
            }
            Request::Recent(from, change) => {
                for slot in &mut self.windows {
                    for (key, app) in std::iter::once((slot.key, &mut slot.app))
                        .chain(slot.parked.iter_mut().map(|p| (p.key, &mut p.app)))
                    {
                        if Some(key) != *from {
                            app.receive_recent_change(change);
                        }
                    }
                }
                false
            }
            Request::Moved(from, to) => {
                for slot in &mut self.windows {
                    slot.app.moved_elsewhere(from, to);
                    for parked in &mut slot.parked {
                        parked.app.moved_elsewhere(from, to);
                    }
                }
                false
            }
            Request::DragOver(to, paths, copy) => {
                self.drag_over(*to, paths, *copy);
                false
            }
            Request::DropOn(to, paths, copy) => {
                self.drag_over(None, &[], false);
                if let Some(app) = self.by_key(*to) {
                    app.drop_dragged_in(paths.clone(), *copy);
                    dropped = Some(*to);
                }
                false
            }
            _ => true,
        });
        requests.extend(dropped.map(|key| Request::Focus(key, None)));
        // 启动时恢复的窗口经请求建立：请求都做完后再记，不会只记下一部分窗口。
        if requests.is_empty() && !exit {
            self.record_windows();
        }
        (requests, exit)
    }

    /// 各窗口处理语言服务器交给它们的事件。
    ///
    /// 一个窗口的处理可能产生交给其他窗口的事件（例如释放一个 URI），重复到没有新事件为止，
    /// 次数不超过窗口数加 1。
    fn deliver_lsp(&mut self) {
        let sessions: usize = self.windows.iter().map(|slot| 1 + slot.parked.len()).sum();
        for _ in 0..=sessions {
            let mut delivered = false;
            for slot in &mut self.windows {
                if self.shared.lsp.borrow().has_mail(Some(slot.key)) {
                    slot.app.receive_lsp();
                    delivered = true;
                }
                for parked in &mut slot.parked {
                    if self.shared.lsp.borrow().has_mail(Some(parked.key)) {
                        parked.app.receive_lsp();
                        delivered = true;
                    }
                }
            }
            if !delivered {
                return;
            }
        }
    }

    /// 文件树中拖动的各项 `paths` 此刻经过的窗口变为 `to`（`copy` 为是否按着 `⌥`）：之前经过的
    /// 窗口不再标出落点，`to` 按光标此刻的位置标出。
    fn drag_over(&mut self, to: Option<WindowKey>, paths: &[PathBuf], copy: bool) {
        if let Some(left) = self.dragged_over.filter(|key| Some(*key) != to)
            && let Some(app) = self.by_key(left)
        {
            app.drag_left();
        }
        self.dragged_over = to;
        if let Some(app) = to.and_then(|key| self.by_key(key)) {
            app.drag_over(paths, copy);
        }
    }

    /// 某个窗口改了设置（[`App::config_rev`] 变了）：把它的配置发给其他窗口。
    fn sync_config(&mut self) {
        let changed = self.windows.iter().find_map(|slot| {
            if slot.app.store.config_rev != slot.config_rev {
                return Some(slot.key);
            }
            slot.parked
                .iter()
                .find(|p| p.app.store.config_rev != p.config_rev)
                .map(|p| p.key)
        });
        let Some(from) = changed else {
            return;
        };
        let Some(source) = self.session_app(from) else {
            return;
        };
        let config = source.config.clone();
        // 一并同步配置文件的内容：该窗口写入失败时，未写入的项在之后任一窗口写回时仍算作修改。
        let saved = source.store.saved_config.clone();
        for slot in &mut self.windows {
            if slot.key != from {
                slot.app.store.saved_config = saved.clone();
                slot.app.adopt_config(config.clone());
            }
            slot.config_rev = slot.app.store.config_rev;
            for parked in &mut slot.parked {
                if parked.key != from {
                    parked.app.store.saved_config = saved.clone();
                    parked.app.adopt_config(config.clone());
                }
                parked.config_rev = parked.app.store.config_rev;
            }
        }
        self.sync_plugin_watch();
    }

    /// 关掉（隐藏）的窗口在还有别的窗口时去掉：macOS 上只有最后一个窗口关掉时留着，点程序坞
    /// 时带着开始页回来。
    ///
    /// 关掉之前目录的现场、未保存内容的备份都已记下，语言服务器的关闭握手由各窗口共用的
    /// [`Shared::lsp`] 完成。
    fn drop_closed(&mut self) {
        // 独立设置窗口关闭后总是直接移除，不留在隐藏槽位里。
        self.windows
            .retain(|slot| !(slot.app.is_settings_window() && slot.app.window.hidden));
        if self
            .windows
            .iter()
            .filter(|slot| !slot.app.is_settings_window())
            .all(|slot| slot.app.window.hidden)
        {
            return;
        }
        self.windows.retain(|slot| !slot.app.window.hidden);
    }

    /// 刷新共用的状态里各窗口的目录、已打开文档的路径和窗口个数。
    ///
    /// 每个事件之后都调用（包括鼠标移动），目录没变时不重建列表。
    fn refresh_shared(&mut self) {
        let editors = self
            .windows
            .iter()
            .filter(|slot| !slot.app.is_settings_window())
            .count();
        self.shared.count.set(editors);
        let sessions = self
            .windows
            .iter()
            .map(|slot| {
                usize::from(!slot.app.is_settings_window())
                    + slot
                        .parked
                        .iter()
                        .filter(|p| !p.app.is_settings_window())
                        .count()
            })
            .sum();
        self.shared.sessions.set(sessions);
        let windows: Vec<(WindowKey, Weak<Window>)> = self
            .windows
            .iter()
            .filter_map(|slot| Some((slot.key, Arc::downgrade(slot.app.system_window()?))))
            .collect();
        let same = {
            let known = self.shared.windows.borrow();
            known.len() == windows.len()
                && known
                    .iter()
                    .zip(&windows)
                    .all(|((k, a), (key, b))| k == key && a.as_ptr() == b.as_ptr())
        };
        if !same {
            *self.shared.windows.borrow_mut() = windows;
        }
        let sessions = || {
            self.windows.iter().flat_map(|slot| {
                std::iter::once((slot.key, &slot.app))
                    .chain(slot.parked.iter().map(|p| (p.key, &p.app)))
            })
        };
        let roots: Vec<(WindowKey, PathBuf)> = sessions()
            .filter_map(|(key, app)| Some((key, app.editor.root()?.to_path_buf())))
            .collect();
        if *self.shared.roots.borrow() != roots {
            *self.shared.roots.borrow_mut() = roots;
        }
        let extra: Vec<(WindowKey, PathBuf)> = sessions()
            .flat_map(|(key, app)| {
                let workspace = app.editor.workspace.as_ref();
                let folders = workspace.map_or(&[][..], |w| w.extra_folders());
                folders.iter().map(move |folder| (key, folder.clone()))
            })
            .collect();
        if *self.shared.extra.borrow() != extra {
            *self.shared.extra.borrow_mut() = extra;
        }
        let projects: Vec<PathBuf> = sessions()
            .filter_map(|(_, app)| Some(app.editor.workspace.as_ref()?.project()?.to_path_buf()))
            .collect();
        if *self.shared.projects.borrow() != projects {
            *self.shared.projects.borrow_mut() = projects;
        }
        let documents: Vec<(WindowKey, PathBuf)> = sessions()
            .flat_map(|(key, app)| {
                app.editor
                    .documents
                    .iter()
                    .filter_map(move |doc| Some((key, doc.path.clone()?)))
            })
            .collect();
        // 顶栏项目切换器的「已打开」摘要：每个打开着目录的编辑会话一项，带上运行/未保存状态。
        let open_projects: Vec<OpenProject> = sessions()
            .filter_map(|(key, app)| {
                if app.is_settings_window() || app.window.hidden {
                    return None;
                }
                let root = app.editor.root()?;
                let dirty = app.editor.documents.iter().any(|d| d.is_dirty());
                let running = app.terminal.all_tabs().any(|tab| tab.ended.is_none());
                Some(OpenProject {
                    key,
                    root: root.to_path_buf(),
                    dirty,
                    running,
                })
            })
            .collect();
        if *self.shared.documents.borrow() != documents {
            *self.shared.documents.borrow_mut() = documents;
        }
        if *self.shared.open_projects.borrow() != open_projects {
            *self.shared.open_projects.borrow_mut() = open_projects;
            for slot in &mut self.windows {
                slot.app.refresh_project_picker();
                for parked in &mut slot.parked {
                    parked.app.refresh_project_picker();
                }
            }
        }
    }

    /// 在处理完事件后执行窗口记录的请求；返回 `true` 时结束事件循环。
    ///
    /// 执行请求期间（如在新建窗口中打开目录）产生的请求进入下一轮处理。
    fn after_event(&mut self, event_loop: &ActiveEventLoop) {
        loop {
            let (requests, exit) = self.settle();
            if exit {
                event_loop.exit();
                return;
            }
            if requests.is_empty() {
                return;
            }
            for request in requests {
                match request {
                    Request::NewWindow(folder) => {
                        self.new_window(event_loop, folder, None, true);
                    }
                    Request::OpenProject(folder) => {
                        if let Some(key) = self.new_project_session(Some(event_loop), &folder, None)
                        {
                            self.activate(key);
                            if let Some(app) = self.by_key(key) {
                                app.raise();
                            }
                        }
                    }
                    Request::NewWindowFile(file) => {
                        if let Some(key) = self.new_window(event_loop, None, None, true)
                            && let Some(app) = self.by_key(key)
                        {
                            app.open_path(&file);
                        }
                    }
                    Request::OpenSettings(target) => {
                        self.open_settings_window(event_loop, target);
                    }
                    Request::GitUntrust(target) => {
                        for slot in &mut self.windows {
                            if !slot.app.is_settings_window() {
                                slot.app.apply_git_untrust(target.as_deref());
                            }
                            for parked in &mut slot.parked {
                                if !parked.app.is_settings_window() {
                                    parked.app.apply_git_untrust(target.as_deref());
                                }
                            }
                        }
                    }
                    Request::LspFromSettings(settings, editor, action) => {
                        self.lsp_from_settings(Some(event_loop), settings, editor, action);
                    }
                    Request::InEditor(request) => self.in_editor(event_loop, request),
                    Request::OpenOutside(file) => {
                        self.open_targets(event_loop, &[Target::path(file)], (&[], &[]), None);
                    }
                    Request::MoveToNewWindow(from, documents) => {
                        // 不能新建窗口（临时打开）时放回原来的窗口，文档不会丢。
                        let key = self.new_window(event_loop, None, None, true);
                        if let Some(app) = self.by_key(key.unwrap_or(from)) {
                            app.adopt_documents(documents.take());
                        }
                    }
                    Request::PickTabWindow(from, ids) => self.pick_tab_window(from, ids),
                    Request::MoveTabs(from, to, tabs) => self.move_tabs(from, to, tabs),
                    Request::Focus(key, token) => {
                        // 先切到目标会话：它在后台时把同一个系统窗口交给它，再设置令牌、提到前台。
                        self.activate(key);
                        if let Some(app) = self.by_key(key) {
                            if token.is_some() {
                                app.set_activation(token);
                            }
                            app.raise();
                        }
                    }
                    Request::CloseProject(key) => {
                        match self.slot_of(key) {
                            Some((i, true)) => {
                                if let Some(app) = self.by_key(key) {
                                    app.close_project_session();
                                }
                                // 当前项目关掉后切到同一窗口里最近用过的另一个打开着的项目。
                                let next = self.windows[i]
                                    .parked
                                    .iter()
                                    .filter(|p| p.app.editor.root().is_some())
                                    .max_by_key(|p| p.active_at)
                                    .map(|p| p.key);
                                if let Some(next) = next {
                                    self.activate(next);
                                    if let Some((i, true)) = self.slot_of(next) {
                                        self.windows[i].parked.retain(|p| p.key != key);
                                    }
                                }
                            }
                            Some((i, false)) => {
                                if let Some(pos) =
                                    self.windows[i].parked.iter().position(|p| p.key == key)
                                {
                                    let mut parked = self.windows[i].parked.remove(pos);
                                    parked.app.close_project_session();
                                }
                            }
                            None => {}
                        }
                    }
                    // 已在 `settle` 里处理。
                    Request::Recent(..)
                    | Request::LspProjectsExcluded(..)
                    | Request::ProgramsInstalled(..)
                    | Request::Moved(..)
                    | Request::DragOver(..)
                    | Request::DropOn(..) => {}
                }
            }
        }
    }

    /// 新启动的 `winc` 把 `targets` 交给了整个应用，按 [`Self::open_targets`] 打开。
    ///
    /// 正在退出时不收，新进程自己打开。
    fn launched(
        &mut self,
        event_loop: &ActiveEventLoop,
        launch: crate::instance::Launch,
        answer: std::sync::mpsc::Sender<bool>,
    ) {
        // 安装器要求退出（`--quit-for-update`）：收下请求并让各窗口跳过终端确认退出。
        // 已经处于退出流程时也答复成功，让控制进程尽快结束。
        if launch.quit_for_update {
            let _ = answer.send(true);
            #[cfg(not(target_os = "macos"))]
            crate::updates::cancel_for_installer();
            if self.quitting.is_some() {
                return;
            }
            let key = self
                .active_editor_key()
                .or_else(|| self.active_key())
                .or_else(|| self.windows.first().map(|slot| slot.key));
            if let Some(app) = key.and_then(|key| self.by_key(key)) {
                app.request_quit_for_update();
            }
            return;
        }
        // 答复发不出去：新进程等不及，已经自己打开了。
        if self.quitting.is_some() || answer.send(true).is_err() {
            let _ = answer.send(false);
            return;
        }
        if !launch.folders.is_empty() {
            self.add_folders(event_loop, &launch.folders, launch.token);
            return;
        }
        // 不带目标再次启动：切到当前窗口，和 macOS 上点击程序坞图标一样；没有窗口时才新建。
        let empty = launch.targets.is_empty() && launch.diffs.is_empty();
        if empty {
            if let Some(app) = self.active_key().and_then(|key| self.by_key(key)) {
                app.raise();
            } else {
                self.new_window(event_loop, None, launch.token, true);
            }
            return;
        }
        let crate::instance::Launch {
            targets,
            diffs,
            merges,
            token,
            wait,
            ..
        } = launch;
        let key = self.open_targets(event_loop, &targets, (&diffs, &merges), token);
        // 对方在等这些标签关闭：通道交给打开它们的窗口，没有窗口时随即丢弃。
        if let Some(app) = key.filter(|_| wait).and_then(|key| self.by_key(key)) {
            app.wait_for_tabs(&targets, answer);
        }
    }

    /// 把 `--add` 的目录 `folders` 加到当前窗口（最近使用的本机窗口，见 [`Self::local_window`]）。
    ///
    /// 当前窗口开着目录时都加为附加目录；没有开目录时用第一个目录打开项目、其余加入其中，当前
    /// 窗口不是空白窗口时为此新建窗口。远端窗口不接收本机目录。
    fn add_folders(
        &mut self,
        event_loop: &ActiveEventLoop,
        folders: &[PathBuf],
        mut token: Option<String>,
    ) {
        // 新进程已检查过，这里只防住不合规的消息。
        let mut folders = folders.iter().filter(|path| {
            path.is_absolute() && !winc_backend::is_remote(path) && winc_backend::fs::is_dir(path)
        });
        let current = self.local_window();
        let app = |key| {
            self.windows
                .iter()
                .find(|slot| slot.key == key)
                .map(|slot| &slot.app)
        };
        let key = match current {
            Some(key) if app(key).is_some_and(|app| app.editor.root().is_some()) => Some(key),
            _ => {
                let Some(root) = folders.next() else {
                    return;
                };
                match current.filter(|&key| app(key).is_some_and(App::is_blank)) {
                    Some(key) => {
                        if let Some(app) = self.by_key(key) {
                            app.open_folder_now(root);
                        }
                        Some(key)
                    }
                    None => self.new_window(event_loop, Some(root.clone()), token.take(), true),
                }
            }
        };
        let Some(key) = key else {
            return;
        };
        self.activate(key);
        if let Some(app) = self.by_key(key) {
            app.set_activation(token);
            for folder in folders {
                app.add_folder(folder);
            }
            app.raise();
        }
    }

    /// 系统交来了要打开的 `targets`（拖到程序坞的图标上、文件管理器里的「打开方式」、`forge://`
    /// 链接），和之后启动的 `winc` 交来的一样按 [`Self::open_targets`] 打开。
    ///
    /// 正在退出时不理会。
    fn opened(&mut self, event_loop: &ActiveEventLoop, targets: &[Target]) {
        if self.quitting.is_some() {
            return;
        }
        let targets = targets.iter().map(|target| Target {
            path: crate::instance::absolute(&target.path),
            ..target.clone()
        });
        self.open_targets(event_loop, &targets.collect::<Vec<_>>(), (&[], &[]), None);
    }

    /// 把 `targets` 和要比较的文件 `diffs` 开在合适的窗口里（窗口见 [`Self::window_for`]，要比较
    /// 的文件按右侧的文件选窗口），开始三路合并 `merges`（结果文件已在 `targets` 中），并把该窗口
    /// 切到前台。
    ///
    /// `token` 是新启动的 winc 交来的激活令牌（见 [`App::set_activation`]）。返回打开它们的窗口；
    /// 打开远端项目时返回 `None`。
    fn open_targets(
        &mut self,
        event_loop: &ActiveEventLoop,
        targets: &[Target],
        (diffs, merges): (&[crate::cli::Diff], &[crate::cli::Merge]),
        mut token: Option<String>,
    ) -> Option<WindowKey> {
        if let Some(open) = crate::cli::remote_open(targets) {
            self.open_remote(event_loop, open, token);
            return None;
        }
        let rights = diffs.iter().map(|diff| Target::path(diff.right.clone()));
        let chosen: Vec<Target> = targets.iter().cloned().chain(rights).collect();
        let key = match self.window_for(&chosen) {
            Ok(key) => key,
            Err(Some(folder)) => {
                self.new_project_session(Some(event_loop), &folder, token.take())?
            }
            Err(None) => {
                self.new_window(event_loop, None, token.take(), true);
                self.active_key()?
            }
        };
        self.activate(key);
        if let Some(app) = self.by_key(key) {
            app.set_activation(token);
            app.open_files(targets);
            app.open_diffs(diffs);
            app.start_merges(merges);
        }
        Some(key)
    }

    /// 打开 `ssh://` 参数指定的远端项目 `open`：开着该目录的窗口、停在开始页上的空窗口或新建的
    /// 窗口在后台连接并打开它（见 [`App::open_remote`]）。远端的路径在界面线程上不查询。
    ///
    /// `token` 同 [`Self::open_targets`]。
    fn open_remote(
        &mut self,
        event_loop: &ActiveEventLoop,
        open: crate::cli::RemoteOpen,
        mut token: Option<String>,
    ) {
        let found = self.shared.window_with(&open.folder, None);
        let key = match found.or_else(|| self.blank_window()) {
            Some(key) => key,
            None => {
                self.new_window(event_loop, None, token.take(), true);
                let Some(key) = self.active_key() else {
                    return;
                };
                key
            }
        };
        self.activate(key);
        if let Some(app) = self.by_key(key) {
            app.set_activation(token);
            app.open_remote(open);
        }
    }

    /// 选出打开 `targets` 的窗口；返回 `Err(目录)` 时由调用方新建窗口，在其中打开该目录。
    ///
    /// - 有目录：开着它的窗口；没有时用停在开始页上的空窗口，在其中打开目录。
    /// - 只有本机的文件：开着其所在目录的窗口，其次是本机窗口（见 [`Self::local_window`]），
    ///   不打开文件所在的目录。设置了 `editor.openFilesInNewWindow` 时其次只考虑没有打开目录的
    ///   本机窗口。没有这样的窗口时返回 `Err(None)`。
    /// - 只有远端主机上的文件：开着其所在目录的窗口，其次是当前窗口。
    /// - 没有目标：当前窗口。
    fn window_for(&mut self, targets: &[Target]) -> Result<WindowKey, Option<PathBuf>> {
        use crate::app::workspace::project::{is_project, project_folders};
        // 项目文件与目录一样独占窗口，按其第一个目录查找窗口。
        let opens_folder = |path: &Path| winc_backend::fs::is_dir(path) || is_project(path);
        let folder = targets
            .iter()
            .find(|t| opens_folder(&t.path))
            .map(|t| t.path.clone());
        let file = targets
            .iter()
            .find(|t| !opens_folder(&t.path))
            .map(|t| t.path.clone());
        let root = |folder: &Path| match project_folders(folder) {
            Ok(project) if is_project(folder) => project.root,
            _ => folder.to_path_buf(),
        };
        // 本机的文件在远端主机的窗口中打开时，标题和文件树都指向远端，保存却写到本机。
        let local = file
            .as_deref()
            .filter(|file| !winc_backend::is_remote(file));
        if let (None, Some(file)) = (&folder, local) {
            let inside = self.shared.window_containing(file);
            let apart = self
                .windows
                .first()
                .is_some_and(|slot| slot.app.config.open_files_in_new_window == Some(true));
            let fallback = || match apart {
                true => self.recent_local(|app| app.editor.root().is_none()),
                false => self.local_window(),
            };
            return inside.or_else(fallback).ok_or(None);
        }
        let key = match (&folder, &file) {
            (Some(folder), _) => self.shared.window_with(&root(folder), None),
            (None, Some(file)) => {
                (self.shared.window_containing(file)).or(self.active_editor_key())
            }
            (None, None) => self.active_editor_key(),
        };
        if let Some(key) = key {
            return Ok(key);
        }
        let Some(key) = self.blank_window() else {
            return Err(folder);
        };
        if let (Some(folder), Some(app)) = (&folder, self.by_key(key)) {
            app.open_folder_now(folder);
        }
        Ok(key)
    }

    /// 本机的窗口（不是 [`App::is_remote_window`]），当前窗口优先，其次是最近成为当前窗口的；
    /// 没有时返回 `None`。
    fn local_window(&self) -> Option<WindowKey> {
        self.recent_local(|_| true)
    }

    /// 满足 `keep` 的本机窗口，当前窗口优先，其次是最近成为当前窗口的。没有时返回 `None`。
    fn recent_local(&self, keep: impl Fn(&App) -> bool) -> Option<WindowKey> {
        let active = self.active_key();
        let local = (self.windows.iter()).filter(|slot| {
            !slot.app.is_settings_window() && !slot.app.is_remote_window() && keep(&slot.app)
        });
        let recent = local.max_by_key(|slot| (Some(slot.key) == active, slot.active_at));
        recent.map(|slot| slot.key)
    }

    /// 什么都没开（见 [`App::is_blank`]）的窗口，当前窗口优先；没有时返回 `None`。
    fn blank_window(&self) -> Option<WindowKey> {
        let active = self.active_key();
        let blank = |slot: &&Slot| !slot.app.is_settings_window() && slot.app.is_blank();
        let blanks = self.windows.iter().filter(blank);
        blanks
            .min_by_key(|slot| Some(slot.key) != active)
            .map(|slot| slot.key)
    }

    /// 在当前系统窗口里新建一个项目会话并接到同一个窗口上；项目已经开着时返回已有的会话。
    fn new_project_session(
        &mut self,
        event_loop: Option<&ActiveEventLoop>,
        folder: &Path,
        token: Option<String>,
    ) -> Option<WindowKey> {
        let folder = winc_editor::given_path(folder);
        let dedupe = if crate::app::workspace::project::is_project(&folder) {
            crate::app::workspace::project::project_folders(&folder)
                .map(|project| project.root)
                .unwrap_or_else(|_| folder.clone())
        } else {
            folder.clone()
        };
        if let Some(key) = self.shared.window_with(&dedupe, None) {
            return Some(key);
        }
        let Some(template) = self.template.clone() else {
            if let Some(app) = self.active_key().and_then(|key| self.by_key(key)) {
                app.flash(winc_i18n::t!("cmd-one-off-no-new-window"));
            }
            return None;
        };
        let source = self.active_key();
        let (config, fonts) = source
            .and_then(|key| self.session_app(key))
            .map(|app| (app.config.clone(), Some(app.fonts())))
            .unwrap_or_default();
        let fonts = match fonts.map_or_else(|| crate::app::new_font_system(&font_set(&config)), Ok)
        {
            Ok(fonts) => fonts,
            Err(e) => {
                eprintln!("winc: 无法初始化渲染：{e}");
                return None;
            }
        };
        let mut editor = Editor::default();
        editor.tab_width = config.tab_width.unwrap_or(editor.tab_width);
        editor.set_indent_defaults(config.insert_spaces, config.tab_width);
        let (key, proxy) = self.reserve();
        let mut app = App::new(editor, proxy, Bench::off(), config, fonts, template.themes);
        app.watch_git_output();
        app.store.config_path = template.config_path;
        winc_config::state_writer::flush();
        app.state = (template.state_path.as_deref())
            .map(State::load_from)
            .unwrap_or_default();
        app.vim_restore_history();
        app.git.commit.set_flat(!app.git_commit_tree_on());
        let sort = crate::app::CommitSort::from_key(&app.state.commit_sort);
        app.git.commit.set_sort(sort);
        app.restore_panel_width();
        app.editor.diff_unified = app.config.diff_inline == Some(true);
        (app.editor).set_align_columns(app.config.align_columns != Some(false));
        (app.editor).set_render_controls(app.render_control_characters());
        app.editor.diff_collapse = app.config.diff_collapse_unchanged != Some(false);
        app.editor.diff_indent_heuristic = app.config.diff_indent_heuristic != Some(false);
        app.apply_preview_state();
        app.store.state_path = template.state_path;
        app.backup.root = template.backup_root;
        self.link_session(key, &mut app);

        let slot_idx = source
            .and_then(|active| self.slot_of(active).map(|(i, _)| i))
            .filter(|&i| !self.windows[i].app.is_settings_window())
            .or_else(|| {
                self.windows
                    .iter()
                    .position(|slot| !slot.app.is_settings_window())
            });
        let Some(slot_idx) = slot_idx else {
            // 理论上总有一个主窗口；没有时退回普通的新窗口。
            self.active.get_or_insert(key);
            let config_rev = app.store.config_rev;
            self.windows.push(Slot {
                key,
                app,
                config_rev,
                active_at: 0,
                parked: Vec::new(),
            });
            self.activate(key);
            let app = self.by_key(key)?;
            app.open_folder_now(&folder);
            app.set_activation(token);
            if let Some(event_loop) = event_loop {
                app.resumed(event_loop);
            }
            self.refresh_shared();
            return Some(key);
        };

        let new_config = app.store.config_rev;
        let old_key = self.windows[slot_idx].key;
        let old_config = self.windows[slot_idx].config_rev;
        let old_active_at = self.windows[slot_idx].active_at;
        let mut old_app = std::mem::replace(&mut self.windows[slot_idx].app, app);
        old_app.lend_window_to(&mut self.windows[slot_idx].app);
        self.windows[slot_idx].key = key;
        self.windows[slot_idx].config_rev = new_config;
        self.windows[slot_idx].parked.push(Parked {
            key: old_key,
            app: old_app,
            config_rev: old_config,
            active_at: old_active_at,
        });
        self.activations += 1;
        self.windows[slot_idx].active_at = self.activations;
        self.shared.lsp.borrow_mut().focus(Some(key));
        self.active = Some(key);

        let app = &mut self.windows[slot_idx].app;
        app.open_folder_now(&folder);
        app.set_activation(token);
        app.finish_session_attach();
        self.refresh_shared();
        Some(key)
    }

    /// 新建一个窗口；带 `folder` 时在里面打开它。
    ///
    /// 目录已经开在某个窗口里时切到那个窗口；关着的窗口（macOS 上关掉了最后一个窗口）先拿来用。
    /// 当前窗口处于全屏时，新窗口同样进入全屏。`cascade` 为真时新窗口相对当前窗口往右下错开，
    /// 否则用目录记下的大小和位置。`token` 同 [`Self::open_targets`]。
    fn new_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        folder: Option<PathBuf>,
        token: Option<String>,
        cascade: bool,
    ) -> Option<WindowKey> {
        let folder = folder.map(|f| winc_editor::given_path(&f));
        // 最近列表里可能记的是项目文件：判重按项目文件指向的根目录比较，打开时仍把原路径交给窗口，
        // 以便按项目读取附加目录等配置。
        let dedupe = folder.as_ref().map(|f| {
            if crate::app::workspace::project::is_project(f) {
                crate::app::workspace::project::project_folders(f)
                    .map(|project| project.root)
                    .unwrap_or_else(|_| f.clone())
            } else {
                f.clone()
            }
        });
        if let Some(key) = dedupe
            .as_ref()
            .and_then(|f| self.shared.window_with(f, None))
        {
            self.activate(key);
            if let Some(app) = self.by_key(key) {
                app.set_activation(token);
                app.raise();
            }
            return Some(key);
        }
        let Some(template) = self.template.clone() else {
            if let Some(app) = self.active_key().and_then(|key| self.by_key(key)) {
                app.flash(winc_i18n::t!("cmd-one-off-no-new-window"));
            }
            return None;
        };
        // 当前窗口处于全屏时，新窗口同样进入全屏。
        let fullscreen = (self.windows.iter())
            .find(|slot| Some(slot.key) == self.active_key())
            .is_some_and(|slot| slot.app.is_fullscreen());
        // 关着的窗口在开始页上，拿来用，不再建一个。
        let hidden = self
            .windows
            .iter()
            .find(|s| s.app.window.hidden)
            .map(|s| s.key);
        if let Some(key) = hidden {
            if let Some(app) = self.by_key(key) {
                match &folder {
                    Some(folder) => app.open_folder_now(folder),
                    None => app.show_startup_view(),
                }
                app.set_activation(token);
                app.raise();
                if fullscreen {
                    app.enter_fullscreen();
                }
            }
            self.activate(key);
            self.refresh_shared();
            return Some(key);
        }

        // 配置用当前窗口的（和配置文件一样，各窗口之间已同步），最近列表重新读。
        let from = self.active_key().and_then(|key| {
            let slot = self.windows.iter().find(|s| s.key == key)?;
            let app = &slot.app;
            let from = app.cascade_from().filter(|_| cascade);
            Some((app.config.clone(), from, Some(app.fonts())))
        });
        let (config, cascade, fonts) = from.unwrap_or_default();
        // 同一进程中新开的窗口复用来源窗口的字体和字形缓存，两者配置相同，无需重新加载。
        let fonts = match fonts.map_or_else(|| crate::app::new_font_system(&font_set(&config)), Ok)
        {
            Ok(fonts) => fonts,
            Err(e) => {
                eprintln!("winc: 无法初始化渲染：{e}");
                return None;
            }
        };
        let mut editor = Editor::default();
        editor.tab_width = config.tab_width.unwrap_or(editor.tab_width);
        editor.set_indent_defaults(config.insert_spaces, config.tab_width);
        let (key, proxy) = self.reserve();
        let mut app = App::new(editor, proxy, Bench::off(), config, fonts, template.themes);
        app.watch_git_output();
        app.store.config_path = template.config_path;
        // 新窗口从文件读状态：先等其他窗口提交的修改写完。
        winc_config::state_writer::flush();
        app.state = (template.state_path.as_deref())
            .map(State::load_from)
            .unwrap_or_default();
        app.vim_restore_history();
        app.git.commit.set_flat(!app.git_commit_tree_on());
        let sort = crate::app::CommitSort::from_key(&app.state.commit_sort);
        app.git.commit.set_sort(sort);
        app.restore_panel_width();
        app.editor.diff_unified = app.config.diff_inline == Some(true);
        (app.editor).set_align_columns(app.config.align_columns != Some(false));
        (app.editor).set_render_controls(app.render_control_characters());
        app.editor.diff_collapse = app.config.diff_collapse_unchanged != Some(false);
        app.editor.diff_indent_heuristic = app.config.diff_indent_heuristic != Some(false);
        app.apply_preview_state();
        app.store.state_path = template.state_path;
        app.backup.root = template.backup_root;
        app.opening.cascade = cascade;
        app.opening.fullscreen = fullscreen;
        self.add(key, app);
        self.activate(key);
        let app = self.by_key(key)?;
        match &folder {
            Some(folder) => app.open_folder_now(folder),
            None => app.show_startup_view(),
        }
        app.set_activation(token);
        app.resumed(event_loop);
        self.refresh_shared();
        Some(key)
    }

    /// 各窗口下一次要醒来的时刻里最早的一个。
    fn next_wake(&mut self) -> Option<Instant> {
        let lsp = self.shared.lsp.borrow_mut().stop_idle(Instant::now());
        self.deliver_lsp();
        let mut wakes = Vec::new();
        for slot in &mut self.windows {
            if let Some(wake) = slot.app.tick() {
                wakes.push(wake);
            }
            for parked in &mut slot.parked {
                if let Some(wake) = parked.app.tick() {
                    wakes.push(wake);
                }
            }
        }
        wakes.into_iter().chain(lsp).min()
    }
}

impl ApplicationHandler<Envelope> for Winc {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        for slot in &mut self.windows {
            slot.app.resumed(event_loop);
        }
        self.sync_plugin_watch();
        self.after_event(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, envelope: Envelope) {
        match envelope.event {
            UserEvent::Launched(launch, answer) => self.launched(event_loop, *launch, answer),
            UserEvent::Opened(targets) => self.opened(event_loop, &targets),
            // 程序坞菜单在别的应用位于前台时也能用，新建后还要把窗口切到前台。
            UserEvent::NewWindow => {
                let key = self.new_window(event_loop, None, None, true);
                if let Some(app) = key.and_then(|key| self.by_key(key)) {
                    app.raise();
                }
            }
            UserEvent::UpdateFound(version) => {
                *self.shared.update.borrow_mut() = version;
                for slot in &mut self.windows {
                    slot.app.request_redraw();
                    for parked in &mut slot.parked {
                        parked.app.request_redraw();
                    }
                }
            }
            UserEvent::UpdateState(state) => {
                *self.shared.update_state.borrow_mut() = state;
                for slot in &mut self.windows {
                    slot.app.request_redraw();
                    for parked in &mut slot.parked {
                        parked.app.request_redraw();
                    }
                }
            }
            // Windows 的每个窗口都会收到系统广播，门户则只发一次。
            UserEvent::SystemThemeChanged(theme) if cfg!(windows) => {
                if let Some(app) = self.recipient(envelope.to) {
                    app.system_theme_changed(theme);
                }
            }
            UserEvent::SystemThemeChanged(theme) => {
                for slot in &mut self.windows {
                    slot.app.system_theme_changed(theme);
                    for parked in &mut slot.parked {
                        parked.app.system_theme_changed(theme);
                    }
                }
            }
            UserEvent::WindowControlsChanged(controls) => {
                for slot in &mut self.windows {
                    slot.app.set_window_controls(controls.clone());
                }
            }
            // 语言服务器由各窗口共用：取出事件后在收尾时交给各窗口。
            UserEvent::Lsp(wake) => self.shared.lsp.borrow_mut().drain(Some(wake)),
            UserEvent::LspInstallChecked(result) => self.lsp_install_checked(envelope.to, &result),
            UserEvent::PluginCommandFinished(done) => {
                self.plugin_command_finished(event_loop, envelope.to, done);
            }
            UserEvent::PluginsLoaded(started, catalog) => self.apply_plugins(started, catalog),
            UserEvent::RefreshPlugins => self.refresh_plugin_watch(),
            UserEvent::ThemesLoaded(started, loaded) => {
                let (themes, problems) = *loaded;
                self.apply_theme_reload(started, themes, problems);
            }
            // 连接由各窗口共用，每个窗口都处理。
            UserEvent::RemoteShells => {
                for slot in &mut self.windows {
                    slot.app.user_event(event_loop, UserEvent::RemoteShells);
                    for parked in &mut slot.parked {
                        parked.app.user_event(event_loop, UserEvent::RemoteShells);
                    }
                }
            }
            // 设置是各窗口同步的，看哪个窗口都一样。
            UserEvent::UpdateTick => {
                let on = self
                    .windows
                    .first()
                    .is_some_and(|slot| slot.app.config.update_auto_check != Some(false));
                #[cfg(target_os = "macos")]
                if on {
                    crate::macos::check_for_updates(false);
                }
                #[cfg(not(target_os = "macos"))]
                if on {
                    crate::updates::check();
                }
            }
            event => {
                // 发出事件的窗口已经关掉了：后台任务的结果没有窗口接收，直接丢弃。
                if let Some(app) = self.recipient(envelope.to) {
                    app.user_event(event_loop, event);
                }
            }
        }
        self.after_event(event_loop);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(key) = self.key_of(id) else {
            return;
        };
        // 右键菜单可以在没有焦点的窗口上弹出，菜单项选中的结果交给当前窗口：按下鼠标的窗口
        // 也算当前窗口，菜单的结果才回到弹出它的那个窗口。
        if matches!(
            event,
            WindowEvent::Focused(true)
                | WindowEvent::MouseInput {
                    state: ElementState::Pressed,
                    ..
                }
        ) {
            self.activate(key);
        }
        // 光标同一时刻只位于一个窗口上：某个窗口在光标处位于最上层并收到移动时，其余仍认为光标
        // 在内的窗口按光标离开处理。被遮挡的窗口不一定再收到移动或离开事件。
        if matches!(event, WindowEvent::CursorMoved { .. })
            && self.by_key(key).is_some_and(|app| app.under_cursor())
        {
            for slot in &mut self.windows {
                if slot.key != key && slot.app.cursor_inside() {
                    slot.app.cursor_left();
                }
            }
        }
        if let Some(app) = self.by_key(key) {
            app.window_event(event_loop, id, event);
        }
        self.after_event(event_loop);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let wake = self.next_wake();
        let ask = self.windows.iter().any(|slot| {
            slot.app.asks_before_quit() || slot.parked.iter().any(|p| p.app.asks_before_quit())
        });
        self.shared.ask_on_quit.store(ask, Ordering::Relaxed);
        event_loop.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // 隐藏窗口时已经记过现场的不再写入：其间启动的新进程可能已经更新状态文件。
        if !self.left_screen {
            self.record_exit();
        }
        winc_backend::remote::stop_port_forwards();
    }
}

#[cfg(test)]
mod tests;
