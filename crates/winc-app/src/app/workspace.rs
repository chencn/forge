//! 工作区：打开的目录与其中的文件。
//!
//! 这一组模块覆盖工作区的全部功能：目录的现场（`session`）、文件树与拖动（`tree`、
//! `TreeState::drag`）、工具栏收起（`tool_fold`）、两个文件的比较（`compare`）、
//! 监视磁盘变化（`watch`）、打开与保存（`loading`、`files`、`background_save`）、
//! 标签切换与拖动（`tab_drag`）、按最近使用切换标签页（`tab_switch`）、快速打开（`picker`）、
//! 最近打开的目录（`recent`）、全局搜索（`global`）、在文件中查找的对话框（`search_dialog`）、
//! 排除的条目（`exclude`）和拖入文件（`file_drop`）。

use super::*;

pub(super) mod background_save;
pub(super) mod compare;
mod copy_prompt;
pub(crate) use copy_prompt::PromptCopyError;
pub(crate) mod aux_tabs;
pub(super) mod copying;
pub(super) mod exclude;
pub(super) mod file_drop;
pub(super) mod file_work;
pub(super) mod files;
pub(super) mod folders;
pub(super) mod global;
pub(super) mod loading;
pub(super) mod open_editors;
pub(super) mod outline;
mod panel_sizes;
pub(crate) mod panes;
pub(crate) mod picker;
pub(super) mod places;
pub(crate) mod project;
pub(crate) mod project_icon;
pub(super) mod rail;
pub(super) mod recent;
pub(super) mod related;
pub(crate) mod search_dialog;
pub(super) mod session;
mod startup_view;
pub(super) mod tab_drag;
pub(crate) mod tab_names;
pub(crate) mod tab_switch;
pub(super) mod tab_windows;
pub(super) mod tool_fold;
pub(super) mod tree;
pub(super) mod tree_drag;
pub(super) mod tree_filter;
pub(super) mod tree_label;
pub(super) mod watch;

/// 侧栏的界面状态：宽度、是否显示、当前视图，以及显示隐藏和切换视图的过渡。
pub struct Sidebar {
    pub(in crate::app) width: f32,
    /// 侧栏是否应显示；动画进行中取动画的终点。
    pub(in crate::app) visible: bool,
    pub(in crate::app) motion: Option<SidebarMotion>,
    /// 侧栏当前显示文件树还是全局搜索。
    pub(crate) view: SidebarView,
    /// 切换侧栏视图时，视图切换器中选中的一段从上一个视图滑入：记录上一个视图和动画时钟。
    pub(crate) view_slide: Option<(SidebarView, crate::app::animation::Clock)>,
}

impl Default for Sidebar {
    fn default() -> Self {
        Self {
            width: DEFAULT_PANEL_WIDTH,
            visible: false,
            motion: None,
            view: SidebarView::Files,
            view_slide: None,
        }
    }
}

/// 与磁盘的同步：目录的监视，以及文件在后台的读取、保存和改动。
pub(crate) struct DiskState {
    /// 已打开目录的文件监视器；目录内的文件被外部修改时发出通知。
    pub(in crate::app) watcher: Option<winc_editor::Watcher>,
    /// 各个附加目录的文件监视器。
    pub(in crate::app) extra_watchers: Vec<winc_editor::Watcher>,
    /// 工作区外已打开文件所在父目录的非递归监视器（仅用于同步对应文档的外部修改）。
    pub(in crate::app) doc_watchers: Vec<winc_editor::Watcher>,
    /// 正在后台读取备份、等着恢复标签的目录；读好的内容由 `App::poll_prepared_tabs` 取走。
    pub(in crate::app) restoring: Option<PathBuf>,
    pub(in crate::app) prepared: session::PreparedTabs,
    /// 正在后台启动监视的目录（路径、是否仅非递归监视），和启动的结果（失败时为 `None`），
    /// 见 `App::poll_watchers`。
    pub(in crate::app) starting: Vec<(PathBuf, bool)>,
    pub(in crate::app) started: watch::Started,
    /// 打开的目录属于一组目录，但这个窗口单独打开了它，没有恢复附加的目录。
    pub(in crate::app) solo: bool,
    /// 下一次打开这个目录时单独打开，不恢复它那一组附加的目录。
    pub(in crate::app) open_alone: Option<PathBuf>,
    /// 正在提示可打开的项目文件（见 `App::sync_project_offer`）。
    pub(in crate::app) project_offer: Option<PathBuf>,
    /// 侧栏项目徽章显示的仓库图标（`.winc/icon.*`）。
    pub(in crate::app) project_icon: project_icon::ProjectIconState,
    /// 已收到目录变化通知后，统一处理变化的时刻。
    pub(in crate::app) changes_due: Option<Instant>,
    /// 正在后台重读的、被其他程序修改的文件。
    pub(in crate::app) rereads: workspace::watch::Rereads,
    /// 正在后台保存的大文件。
    pub(in crate::app) saves: workspace::background_save::BackgroundSaves,
    /// 正在后台读取的、刚打开的文件。
    pub(in crate::app) loads: workspace::loading::Loads,
    /// 正在后台执行的文件操作。
    pub(in crate::app) file_work: workspace::file_work::FileWork,
    /// 正在后台比较的文件树中的两个文件（见 [`App::poll_file_compares`]）。
    pub(in crate::app) compares: workspace::compare::FileCompares,
    /// 正在后台查找的相关文件（见 [`App::poll_related_file`]）。
    pub(in crate::app) related: Option<workspace::related::RelatedSearch>,
    /// 逐个执行远端文件改动的线程的任务队列（见 [`App::spawn_ordered_then`]）；尚未创建时为
    /// `None`。
    pub(in crate::app) ordered: Option<mpsc::Sender<OrderedTask>>,
}

/// 本窗口最近关闭的标签和最近切换到的文件。
pub(crate) struct History {
    /// 最近切换到的文件，最近的在前。
    ///
    /// 快速打开（`⌘P`）未输入查询时先列出这些文件（当前文件除外），回车即可切回上一个文件。
    pub(in crate::app) files: Vec<PathBuf>,
    /// 尚未写入状态的文件及打开时间。
    pub(in crate::app) pending_recent: Vec<(PathBuf, u64)>,
    /// 最近关闭的文件标签，⇧⌘T 按关闭的相反顺序重新打开。
    pub(in crate::app) closed: Vec<(PathBuf, ClosedView)>,
}

/// 恢复文本光标（字符偏移）或文件原先使用的插件页面。
pub(in crate::app) enum ClosedView {
    Text(usize),
    Page(crate::app::plugins::file_pages::FilePage),
}

/// 侧栏及其中的面板：文件树、搜索、大纲，以及文件树中的重命名和拖入。
pub(crate) struct Panels {
    /// 文件树的界面状态。
    pub tree: workspace::tree::TreeState,
    /// 侧栏的界面状态。
    pub sidebar: workspace::Sidebar,
    /// 文件树中正在重命名的项及其输入框；没有时为 `None`。
    pub name_input: Option<NameInput>,
    /// 从文件管理器等来源拖动文件经过窗口时的放置位置；未在拖动时为 `None`。
    pub(in crate::app) file_hover: Option<DropZone>,
    /// 另一个窗口的文件树中拖动、此刻经过本窗口的各项，以及是否按着 `⌥` 复制；没有时为 `None`。
    ///
    /// 这些项只能放进文件树中的目录或终端，落点仍记在 `file_hover` 中。
    pub(in crate::app) dragged_in: Option<(Vec<PathBuf>, bool)>,
    /// 侧栏搜索面板的状态。
    pub global: GlobalSearch,
    /// 文件视图底部大纲的状态。
    pub outline: OutlineState,
    /// 文件视图顶部「已打开的编辑器」面板的状态。
    pub open_editors: open_editors::OpenEditorsState,
    /// 大纲下面的插件收缩栏。
    pub(crate) sections: crate::app::plugins::section_pages::Sections,
    /// 状态文件中的大小已经改变，等拖动结束后采用。
    pub(in crate::app) sizes_due: bool,
}
