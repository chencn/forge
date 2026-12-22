//! Git 日志标签的交互：打开标签、在后台分批读取提交、读取选中提交的详情（完整说明、改动的
//! 文件）、点击文件打开该提交的并排差异，以及键盘操作。
//!
//! 绘制由 `view/git/log.rs` 完成。日志是一种只读文档（`Document::log`），每个提交占一行，
//! 滚动使用文档的通用逻辑；左侧为提交列表（提交图、说明、作者、时间），右侧为选中提交的详情。

mod arrive;
mod branches;
pub(crate) mod columns;
mod compare;
mod details;
mod file_diff;
mod filter;
mod follow;
mod frame;
mod keys;
pub(crate) mod menus;
mod parts;
mod picked;
mod repository;
mod time;
mod tree;

use arrive::LOG_SEEK_LIMIT;
pub(in crate::app) use arrive::SeekGoal;
use file_diff::local_diff;
pub(in crate::app) use file_diff::{
    Prepared, commit_diff, commit_diffs, prepare_log_file, revision_text, worktree_text,
};
pub(crate) use frame::LogFrame;
pub(crate) use tree::FILES_TITLE;

pub(crate) use branches::{BRANCH_ROW, BranchRow, PanelFold, name_matches};
pub(crate) use columns::{
    AUTHOR_PAD, AVATAR_W, LogColumn, SUBJECT_MIN, author_fit, log_author_width,
};
pub(crate) use details::{FileFolds, LogFileRow, RowName, dirs_open, path_tree_rows};
pub(crate) use filter::{LogPill, since_label};
pub(crate) use parts::{
    DETAILS_FOOTER, LOG_FILE_ROW, LOG_FILTER_GAP, LOG_LIST_PAD, LogParts, details_top, log_parts,
};
pub(crate) use time::*;
pub(crate) use tree::LogDiffTree;

use crate::app::scroll::set_scroll_line;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use cpui_render::Rect;
use winc_editor::diff_view::{BlameSource, DiffSide, DiffView};
use winc_editor::encoding::decode_unknown;
use winc_editor::format::Cancel;
use winc_editor::git::log::{Arrival, CommitKey, Compare, Details, Part, Recount, Span};
use winc_editor::git::{BranchScope, Commit, CommitFile, Git, LogQuery, LogStream, Ref};
use winc_editor::{DocumentId, LARGE_FILE, looks_binary};
use winc_i18n::t;
use winit::keyboard::{Key, NamedKey};

use super::unusable;
use crate::app::input::context_menu::{MenuCommand, MenuTarget};
use crate::app::{App, Focus, UserEvent};
use crate::field::TextField;

/// 返回日志标签的标题。
pub(crate) fn log_title() -> &'static str {
    t!("git-log-title")
}
/// 继续读取下一批提交时，可见区域底部与已读取的最后一个提交之间的剩余行数（行）。
///
/// 取自调参：约为两屏的滚动距离，滚动到底之前下一批已读取完成。
const PREFETCH: usize = 100;
/// 日志后退历史中最多保留的提交数（个）。
///
/// 取自调参：更早的跳转极少再被回退到。
const LOG_HISTORY: usize = 100;
/// 显示「正在读取…」之前等待详情返回的时长。
///
/// 取自调参：详情通常在数十毫秒内返回，等待该时长可避免提示出现后立即被结果替换而闪烁。
const LOADING_DELAY: Duration = Duration::from_millis(300);

/// 作者一列宽度的依据：日志标签、重取次数、是否还是重取之前的提交、提交数和字号。
pub(crate) type AuthorFitKey = (DocumentId, u64, bool, usize, u32);

/// 日志标签中可点击的区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogTarget {
    /// 一个提交（`commits` 的下标）。
    Row(usize),
    /// 提交图中的圆点（`commits` 的下标）：点击与右键等同于该行，悬停时保持该提交所在连线高亮，
    /// 沿连线移动经过圆点时不闪烁。
    Dot(usize),
    /// 提交行中的作者头像：悬停时提示作者的名字和邮箱（列表较窄、只绘制头像时用于辨认作者），
    /// 点击头像等同于点击该行。
    Avatar(usize),
    /// 提交行中的某一个引用徽章（`commits` 的下标、`commit.labels()` 的下标）：单击选中该行，
    /// 双击直接签出该分支/标签，右键弹出该分支/标签专属菜单。
    RefBadge(usize, usize),
    /// 提交行中收起的「+N」引用徽章（`commits` 的下标）：点击打开该提交完整引用弹窗。
    RefsMore(usize),
    /// 详情中改动的一个文件（`files` 的下标），点击时打开该文件在该提交中的差异。
    File(usize),
    /// 详情中的父提交，点击时选中该提交。
    ///
    /// 参数为父提交的序号。
    Parent(usize),
    /// 详情中的子提交，点击时选中该提交。
    ///
    /// 参数为已加载子提交列表中的序号。
    Child(usize),
    /// 详情中的提交号，点击时复制完整的提交号。
    CopyOid,
    /// 提交详情中指向该提交的第几个引用（见 `Commit::labels`），点击复制名称。
    CopyRef(usize),
    /// 分支比较中另一方的名称，点击时换一个。
    CompareTarget,
    /// 分支比较中的「交换两方」。
    CompareSwap,
    /// 详情中折叠着的提交说明下面的「展开」。
    ToggleMessage,
    /// 详情中「所在分支」超出 3 行时的「等另外 N 个」/「收起」。
    ToggleBranches,
    /// 左侧竖栏：「刷新」。
    Refresh,
    /// 左侧竖栏：「获取」。
    Fetch,
    /// 左侧竖栏：「与本地工作区比较」（选中提交时可用）。
    CompareWorktree,
    /// 左侧竖栏：「拣选」（选中提交且空闲时可用）。
    CherryPick,
    /// 左侧竖栏：「定位到当前 HEAD」。
    LocateHead,
    /// 左侧竖栏：「全部展开分支树」。
    BranchesExpandAll,
    /// 左侧竖栏：「全部折叠分支树」。
    BranchesCollapseAll,
    /// 列表标题栏的提交筛选输入框。
    Search,
    /// 左侧标题栏的分支、标签搜索输入框。
    BranchSearch,
    /// 标题栏的「仓库」下拉（多仓库时显示），点击时弹出仓库切换菜单。
    Repo,
    /// 标题栏的「分支」下拉，点击时弹出分支菜单。
    Branch,
    /// 标题栏的「作者」下拉，点击时弹出作者菜单。
    Author,
    /// 标题栏的「日期」下拉，点击时弹出日期菜单。
    Date,
    /// 标题栏的「路径」下拉，点击时弹出路径菜单。
    Path,
    /// 详情里改动的文件一行右端的按钮：平铺与树之间切换。
    FilesLayout,
    /// 详情里改动的文件一行右端的「全部折叠」「全部展开」：有展开着的目录时全部折叠，否则
    /// 全部展开。
    FilesFoldAll,
    /// 详情里文件树的一个目录（[`App::log_file_layout`] 的下标）：点击收起或展开。
    FilesDir(usize),
    /// 显示、隐藏分支面板的按钮：面板开着时在左侧标题栏，关着时在列表标题栏最左边。
    BranchesToggle,
    /// 显示、隐藏提交详情栏的按钮：详情并排显示时在右侧标题栏，否则在列表标题栏最右边。
    DetailsToggle,
    /// 标题栏右边的「⋯」：选择显示哪几列。
    Columns,
    /// 作者一列的左边缘：左右拖动改宽度，双击恢复默认宽度。
    AuthorEdge,
    /// 独立分支列的左边缘：左右拖动改宽度，双击恢复默认宽度。
    RefsEdge,
    /// 分支面板的第几行（[`App::log_branch_rows`] 的下标）。
    BranchRow(usize),
    /// 分支面板第几行左侧的收藏星标按钮（切换收藏状态）。
    StarBranch(usize),
    /// 列表标题栏的「清除筛选」：只清除提交列表的筛选条件，不影响分支、标签搜索。
    ClearFilters,
    /// 列表与详情之间的分隔线：左右拖动改变详情一栏的宽度，双击恢复默认宽度。
    Divider,
    /// 分支面板的右边缘：左右拖动改变面板的宽度，双击恢复默认宽度。
    BranchesEdge,
    /// 提交图中第 `.0` 行的一段线，属于编号为 `.1` 的线（`GraphRow::line`）。
    ///
    /// 悬停时高亮该线并提示其连接的提交，点击时沿该线跳转到该提交（`App::log_line_target`）。
    Line(usize, u32),
    /// 列表最上方的「未提交的更改」，点击时打开提交视图。
    Uncommitted,
}

/// 详情一栏中绘制的、可选中复制的一行文字（说明的一行、作者、邮箱、时间）。
///
/// 绘制时记录，用于鼠标选择文字和复制。
#[derive(Debug, Clone)]
pub(crate) struct TextRun {
    /// 该行占用的整行矩形；选中的底色按其高度绘制。
    pub row: Rect,
    /// 第一个字符的左边界（逻辑像素）。
    pub x: f32,
    /// 绘制的文字。
    pub text: String,
    /// 每个字符的右边界（逻辑像素），与 `text` 的字符一一对应，用于按位置查找字符。
    pub edges: Vec<f32>,
    /// 绘制的文字被截短时（邮箱）的完整内容；整行选中复制时使用。
    pub full: Option<String>,
    /// 是否为上一行自动折行后的续行；复制时与上一行直接连接，不加换行符。
    pub soft: bool,
    /// 该行属于第几段原文，自上而下编号：说明的第一行为 0，正文各段从 1 起，作者、邮箱、时间固定
    /// 在其后（[`AUTHOR_BLOCK`]），正文取回、展开前后编号不变。
    pub block: usize,
    /// 该行第一个字在本段中是第几个字（从 0 起）。
    pub start: usize,
}

impl TextRun {
    /// 返回横坐标 `x` 之后的第一个字符的序号（0 到字符数）；越过字符宽度的一半即算在其后。
    fn index_at(&self, x: f32) -> usize {
        let mut left = self.x;
        for (i, &right) in self.edges.iter().enumerate() {
            if x < (left + right) / 2.0 {
                return i;
            }
            left = right;
        }
        self.edges.len()
    }

    /// 返回本行第 `index` 个字符之前的位置。截短显示的行（邮箱）末尾按完整内容的末尾记录，栏宽
    /// 变化后整段仍然选中。
    pub(crate) fn point(&self, index: usize) -> TextPoint {
        let ch = match &self.full {
            Some(full) if index == self.edges.len() => full.chars().count(),
            _ => self.start + index,
        };
        TextPoint {
            block: self.block,
            ch,
        }
    }
}

/// 作者一段的编号（[`TextRun::block`]）；邮箱、时间依次加一、加二。取最大值附近，正文段数不会达到。
pub(crate) const AUTHOR_BLOCK: usize = usize::MAX - 2;

/// 详情中文字选区的一端：按原文记录，与折行无关，栏宽、字号变化或展开说明后仍指向同一处。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct TextPoint {
    /// 所在的段（[`TextRun::block`]）。
    pub block: usize,
    /// 段内位置：位于第几个字符之前（从 0 起）。
    pub ch: usize,
}

/// 日志中需要确认后才执行的提交操作。
///
/// 确认框由系统绘制，确认后经 `UserEvent` 返回。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogConfirmed {
    /// 签出提交本身，进入分离的 `HEAD`。
    ///
    /// 参数是完整的提交号。
    Detach(String),
    /// 将提交拣选到当前分支。
    CherryPick { oid: String, merge: bool },
    /// 签出一个标签指向的提交，进入分离的 `HEAD`；参数是标签名。
    CheckoutTag(String),
    /// 将当前分支硬重置到该提交。
    ResetHard(String),
    /// 删除一条储藏；执行时按提交号查找（[`winc_editor::git::Git::stash`]）。
    ///
    /// 使用 `Box`：储藏包含父提交、时间和说明，直接内联会增大发往事件循环的每个事件的大小。
    DropStash(Box<winc_editor::git::Stash>),
    /// 删除指定仓库中已确认的储藏提交。
    DropStashes(Box<(PathBuf, Vec<String>)>),
    /// 删除一个本地分支；第二项为真时连同未合并的提交一并删除；第三项为真时一并删除该分支
    /// 自己的上游远程分支（[`App::run_delete_branch`]）。
    DeleteBranch(String, bool, bool),
    /// 删除一个远程跟踪分支（`origin/dev`）；第二项是确认时勾选要一并删除的同名本地分支。
    DeleteRemoteBranch(String, Option<String>),
    /// 删除一个标签。
    DeleteTag(String, winc_editor::git::TagTarget),
    /// 移除一个远程仓库。
    RemoveRemote(String),
    /// 删除范围里的第一个提交，之后的提交重新应用（[`App::drop_commit`]）。
    DropCommit(Box<winc_editor::git::RebasePlan>),
}

impl LogConfirmed {
    /// 是否从日志中的一个提交发起，因而在日志标签所在的仓库里执行。
    pub(in crate::app) fn starts_in_log(&self) -> bool {
        matches!(
            self,
            LogConfirmed::Detach(_)
                | LogConfirmed::CherryPick { .. }
                | LogConfirmed::ResetHard(_)
                | LogConfirmed::DropCommit(_)
        )
    }
}

/// 一个提交上的本地分支；签出时优先签出该分支，不进入分离的 `HEAD`。
fn local_branch(commit: &Commit) -> Option<String> {
    commit.refs.iter().find_map(|r| match r {
        Ref::Head(name) | Ref::Branch(name) => Some(name.clone()),
        _ => None,
    })
}

/// 返回文件历史标签的标题。
pub(crate) fn history_title(path: &Path) -> String {
    t!("git-history-title", name = winc_editor::display_name(path))
}

/// 后台返回的结果。
enum Loaded {
    /// 「转到提交号、分支或标签」的解析结果：完整的提交号，以及它是否在不筛选的日志中。
    GoTo {
        revision: String,
        result: Result<(String, bool), String>,
    },
    /// 一批提交，以及用于继续读取的 `git log`（未出错时）。
    Commits {
        doc: DocumentId,
        /// 发出请求时日志的版本号（[`winc_editor::git::log::LogView`]）；不一致时丢弃。
        generation: u64,
        result: Result<Vec<Commit>, String>,
        stream: Option<LogStream>,
    },
    /// 从头读取时按提交号找到的提交（[`LogStream::take_pinned`]），先于第一批交回。
    Pinned {
        doc: DocumentId,
        generation: u64,
        commit: Box<Commit>,
    },
    /// 一个提交的详情。
    Details {
        doc: DocumentId,
        oid: String,
        message: Result<String, String>,
        files: Result<Vec<CommitFile>, String>,
        /// 改动的文件对照的版本（见 [`Details::base`]）。
        base: Option<String>,
    },
    /// 一个文件在某个版本里与工作区里的并排差异，打开为新标签。
    LocalDiff {
        title: String,
        view: Result<Box<DiffView>, String>,
    },
    /// 一个提交的补丁（[`Git::commit_patch`]），复制到剪贴板。
    Patch {
        oid: String,
        result: Result<String, String>,
    },
    /// 包含一个提交的分支（[`Git::containing_branches`]）。
    Branches {
        doc: DocumentId,
        oid: String,
        result: Result<Vec<String>, String>,
    },
    /// 比较两个版本时两者之间改动的文件。
    Compare {
        doc: DocumentId,
        from: String,
        to: String,
        files: Result<Vec<CommitFile>, String>,
    },
    /// 合并查看几个提交时，被几个所选提交改动的文件按真实差异重算的结果
    /// （[`Compare::take_recounts`]）：各组取回的文件合在一起。
    MergedLines {
        doc: DocumentId,
        /// 发起时的 `LogView::compare_request`。
        request: u64,
        result: Result<Vec<CommitFile>, String>,
    },
    /// 与输入的版本 `revision` 比较的结果：两侧已按先后排好，文件已取回。
    CompareRevision {
        doc: DocumentId,
        /// 发起时的 `LogView::compare_request`。
        request: u64,
        revision: String,
        result: Result<Compare, String>,
    },
    /// 一个文件在一次提交中的差异，打开为标签。
    Diff {
        /// 发起读取时的请求序号，与 `LogState::diff_request` 不同时结果已过时。
        request: u64,
        /// 文件所属的提交或比较。
        source: Arc<LogDiffSource>,
        /// 文件在 `source.files` 中的下标。
        file: usize,
        title: String,
        view: Result<Prepared, String>,
    },
}

/// 从日志打开的差异所属的提交或比较。
#[derive(PartialEq, Eq)]
pub(in crate::app) struct LogDiffSource {
    /// 所在仓库的根目录。
    root: PathBuf,
    /// 旧的一侧的提交；根提交没有父提交，为 `None`。
    old: Option<String>,
    /// 新的一侧的提交；与工作区比较时为空。
    new: String,
    /// 为真时新的一侧是本地工作区，打开文件时右侧为磁盘内容且可直接编辑。
    worktree: bool,
    /// 是否为恰有两个父提交的合并提交。
    ///
    /// 两个父提交都改过的文件打开成三栏审阅，其余文件仍是两栏差异。第二个父提交在后台按
    /// `{提交}^2` 解析：按路径筛选的日志里列表上的父提交是改写过的。
    merge: bool,
    /// 标题中显示的版本：提交号，或「旧…新」两个提交号。
    version: String,
    /// 提交说明的第一行；比较两个版本时为空。
    subject: String,
    /// 作者和时间；比较两个版本时为空。
    detail: String,
    /// 改动的文件。
    files: Vec<CommitFile>,
    /// 各文件对照的两个版本，与 `files` 一一对应；不相连的几个提交合并查看时各文件不同
    /// （[`Compare::spans`]），其他时候为空，各文件都是 `old` 和 `new`。
    spans: Vec<Span>,
}

impl LogDiffSource {
    /// 两侧的提交，文件栏按它区分是哪组文件。
    fn id(&self) -> String {
        if self.worktree {
            format!("{}..worktree", self.old.as_deref().unwrap_or_default())
        } else {
            format!("{}..{}", self.old.as_deref().unwrap_or_default(), self.new)
        }
    }

    /// 第 `file` 个文件对照的旧、新两个版本。
    fn revs(&self, file: usize) -> (Option<&str>, &str) {
        match self.spans.get(file) {
            Some((old, new)) => (old.as_deref(), new),
            None => (self.old.as_deref(), &self.new),
        }
    }

    /// 第 `file` 个文件的标题和差异上方写的版本：提交号，或「旧…新」两个提交号。
    fn version(&self, file: usize) -> String {
        match self.spans.get(file) {
            Some((Some(old), new)) => format!("{}…{}", short(old), short(new)),
            Some((None, new)) => short(new).to_owned(),
            None => self.version.clone(),
        }
    }
}

/// 提交完整引用弹窗中的可点击目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefPopoverHit {
    /// 引用行（`commit.labels()` 中的下标）：双击签出，右键弹出专属菜单。
    Row(usize),
    /// 引用行右侧的复制按钮（`commit.labels()` 中的下标）。
    Copy(usize),
}

/// 点击提交行「+N」徽章后打开的完整引用弹窗状态。
#[derive(Debug, Clone)]
pub(crate) struct LogRefsPopover {
    /// 所属提交的完整提交号。
    pub oid: String,
    /// 锚点矩形（「+N」徽章在窗口中的位置，逻辑像素）。
    pub anchor: Rect,
    /// 弹窗自身在窗口中的矩形（绘制时更新）。
    pub rect: Rect,
    /// 弹窗内可点击区域（绘制时更新）。
    pub hits: Vec<(Rect, RefPopoverHit)>,
    /// 纵向滚动偏移（逻辑像素）。
    pub scroll: f32,
    /// 最大纵向滚动偏移（逻辑像素，绘制时更新）。
    pub max_scroll: f32,
}

/// 日志标签的状态：与后台之间的通道和点击区域；标签的数据存放在 `Document::log` 中。
pub(crate) struct LogState {
    results: (Sender<Loaded>, Receiver<Loaded>),
    /// 列表标题栏的筛选输入框（按说明或提交号查找）。
    ///
    /// 所有日志标签共用一个输入框，切换标签时换为该标签的筛选文字。
    pub filter: TextField,
    /// 左侧标题栏的分支、标签搜索输入框。
    ///
    /// 只过滤分支面板里的树，不改提交列表的筛选条件；所有日志标签共用。
    pub branch_filter: TextField,
    /// 作者菜单中列出的作者，弹出菜单时从已读取的提交中收集；菜单项按下标对应。
    pub authors: Vec<String>,
    /// `authors` 是哪个日志标签的：按作者筛选时只沿用同一个标签上次的名单。
    pub(super) authors_of: Option<DocumentId>,
    /// 路径菜单中列出的路径（相对仓库根目录），弹出菜单时收集；菜单项按下标对应。
    pub paths: Vec<String>,
    /// 打开文件差异的标签；依次查看多个文件时只占用一个标签。
    preview: Option<DocumentId>,
    /// 当前预览对应的提交及文件列表，独立于日志中后来选中的提交。
    tree: Option<LogDiffTree>,
    /// 只接收最后一次打开文件的后台结果。
    diff_request: u64,
    /// 键盘焦点位于详情文件列表时选中的文件下标（`Tab` 进入，`←` / `Esc` 退出）。
    ///
    /// 焦点位于提交列表时为 `None`。
    pub file: Option<usize>,
    /// 展开了完整说明的提交；其余提交的长说明折叠。
    pub expanded: Option<String>,
    /// 展开了全部「所在分支」的提交；其余提交最多显示 3 行。
    pub branches_expanded: Option<String>,
    /// 双击（或文件历史中选中）时改动文件尚未读取完成的提交；读取完成后打开其第一个文件。
    open_first: Option<String>,
    /// 要选中但尚未读取到的提交：日志标签与目标（逐行追溯、父提交或提交图连线触发）。
    seek: Option<(DocumentId, arrive::SeekTarget)>,
    /// 悬停行中延伸到列表右边界仍显示不全的说明；悬停片刻后提示完整说明。
    ///
    /// 绘制时更新。
    pub clipped: Option<usize>,
    /// 详情中目录显示不全或已重命名的文件（文件列表的下标）；悬停时提示完整路径。
    ///
    /// 绘制时更新。
    pub long_files: Vec<usize>,
    /// 提交行中名称被截短的引用徽章（行号、`commit.labels()` 下标）；悬停时提示完整名称。
    ///
    /// 绘制时更新。
    pub truncated_badges: Vec<(usize, usize)>,
    /// 点击「+N」打开的提交完整引用弹窗。
    pub refs_popover: Option<LogRefsPopover>,
    /// 最近一次排好的文件各行（见 [`App::cached_file_rows`]）：详情和差异的文件栏每帧都要，
    /// 提交改动的文件很多时重排一次要几毫秒。
    rows_cache: std::cell::RefCell<details::FileRowsCache>,
    /// 详情里收起的目录。
    pub(super) details_folds: details::FileFolds,
    /// 详情里的目录正在展开、收起时的一帧；各行见 [`App::log_file_layout`]。
    pub(crate) details_fold: Option<PanelFold<Rc<[LogFileRow]>>>,
    /// 差异文件栏展开、收起的过渡：（开始时露出的比例，时钟）。
    pub(in crate::app) files_motion: Option<(f32, crate::app::Clock)>,
    /// 差异文件栏里的目录正在展开、收起时的一帧。
    pub(crate) panel_fold: Option<PanelFold<Rc<[LogFileRow]>>>,
    /// 详情里文件、目录名字的过渡：放不下的名字随鼠标展开、收回。
    pub(crate) details_names: crate::app::TreeLabels<RowName>,
    /// 差异文件栏里文件、目录名字的过渡。
    pub(crate) panel_names: crate::app::TreeLabels<RowName>,
    /// 分支面板里分支、标签、目录名字的过渡。
    pub(crate) branch_names: crate::app::TreeLabels<RowName>,
    /// 拖动分隔线后详情一栏的宽度（逻辑像素）；`None` 表示默认宽度，随窗口宽度变化。
    pub details_w: Option<f32>,
    /// 拖动右边缘后分支面板的宽度（逻辑像素）；`None` 是默认宽度 [`parts::BRANCHES_W`]。
    pub branches_w: Option<f32>,
    /// 拖动左边缘后作者一列的宽度（逻辑像素）；`None` 是按作者名字算出的宽度（`author_fit`）。
    pub author_w: Option<f32>,
    /// 按已读取的提交中最宽的作者名字算出的作者一列宽度，和算它时的依据（见
    /// [`AuthorFitKey`]）；绘制时更新。
    pub author_fit: Option<(AuthorFitKey, f32)>,
    /// 列表当前放得下的作者一列最大宽度（逻辑像素）；绘制时更新。拖宽过的作者一列超出它时按它
    /// 绘制，列表变宽后恢复。
    pub author_room: f32,
    /// 拖动左边缘后独立分支列的宽度（逻辑像素）；`None` 表示默认宽度。
    pub refs_w: Option<f32>,
    /// 列表当前放得下的独立分支列最大宽度（逻辑像素）；绘制时更新。
    pub refs_room: f32,
    /// 时间一列的宽度，和算它时的字号、界面语言；绘制时更新。
    pub date_fit: Option<((u32, winc_i18n::Revision), f32)>,
    /// 分支面板里名字截短了的行（[`App::log_branch_rows`] 的下标）；悬停时提示全名。
    ///
    /// 绘制时更新。
    pub long_branches: Vec<usize>,
    /// 从日志打开的差异左侧的文件栏。
    pub files: tree::FilesPanel,
    /// 分支面板滚动的距离（逻辑像素）。
    pub branches_scroll: f32,
    /// 分支面板的最大滚动距离（逻辑像素），绘制时按行数计算。
    pub branches_max: f32,
    /// 最左侧竖向工具栏滚动的距离（逻辑像素）。
    pub rail_scroll: f32,
    /// 最左侧竖向工具栏的最大滚动距离（逻辑像素），绘制时按按钮总高计算。
    pub rail_max: f32,
    /// 分支面板里正在展开、收起的组或目录。
    pub(crate) branch_fold: Option<PanelFold>,
    /// 标题栏各个筛选下拉的宽度过渡：换了筛选条件、文字变长变短时宽度缓动，旧文字淡出、新文字
    /// 淡入，与状态栏右侧各项相同。
    pub(crate) pills: crate::app::StatusMotion<LogPill>,
    /// 分支面板各行的缓存（见 [`App::log_branch_rows`]）：引用版本号、搜索（`needle` 处理过）
    /// 与共享的排好各行，每帧零拷贝命中。
    pub(super) branch_rows: std::cell::RefCell<branches::BranchRowsCache>,
    /// 分支面板打开、关闭的过渡：开始时露出的比例与时钟。
    pub(in crate::app) branches_motion: Option<(f32, crate::app::Clock)>,
    /// 提交详情栏打开、关闭的过渡：开始时露出的比例与时钟。
    pub(in crate::app) details_motion: Option<(f32, crate::app::Clock)>,
    /// 显示「正在读取…」的时刻；选中提交的详情（或比较的文件）正在后台读取时设置。
    ///
    /// 详情通常在数十毫秒内返回，立即显示提示再替换为文件列表会产生一次闪烁。
    pub waiting: Option<Instant>,
    /// 显示「正在读取提交…」「正在刷新…」的时刻；从头读取提交列表时设置。
    ///
    /// 在此之前不显示提示，避免刚发出的请求先显示提示随即被结果替换。
    pub list_waiting: Option<Instant>,
    /// 点击了「刷新」的日志标签；第一批提交返回时提示已刷新，没有新提交时列表不变，需要提示。
    pub refreshing: Option<DocumentId>,
    /// 跳转前选中的提交（沿提交图的线或点击父提交跳转后，「后退」回到这些提交），新的在后。
    pub back: Vec<String>,
    /// 后退后可以再前进到的提交，新的在后；发生新的跳转时清空。
    pub forward: Vec<String>,
    /// 详情中可选中复制的文字（绘制时更新）。
    ///
    /// 选中的提交变化或点击其他区域时清空。
    pub runs: Vec<TextRun>,
    /// 详情中的文字选区（按下的一端，拖动到的一端）。
    pub text_sel: Option<(TextPoint, TextPoint)>,
    /// 详情一栏当前绘制的提交（`view::log::shown_oid`）及切换到另一个提交时内容淡入的时钟。
    pub shown: Option<String>,
    /// 详情内容淡入的时钟；不在淡入途中时为 `None`。
    pub fade: Option<crate::app::animation::Clock>,
    /// 详情一栏的最大滚动距离（逻辑像素），绘制时按内容高度计算。
    pub details_max: f32,
    /// 正在后台读取详情的提交（选中的与预取的），同一提交不重复读取。
    fetching: HashSet<String>,
    /// 正在后台查找包含它的分支的提交。
    branches_fetching: HashSet<String>,
    /// 没查出包含它的分支的提交（超时、出错）：详情里不画「所在分支」。
    pub(crate) branches_failed: HashSet<String>,
    /// 选中停下以后才去查所在分支：日志标签和开始查的时刻（见 [`App::log_tick`]）。
    branches_due: Option<(DocumentId, Instant)>,
    /// 各日志标签打开的 `git log`（[`Git::log_stream`]）及打开时的重新读取次数。
    ///
    /// 下一批从该流继续读取。
    ///
    /// 读取期间由后台任务持有，返回后再放回此处；重新读取、读取完毕或关闭标签时移除，
    /// `git` 进程随之结束。
    streams: HashMap<DocumentId, (u64, LogStream)>,
    /// 各日志标签当前的 `git log`（读取中的或保留在 `streams` 中的）的取消句柄。
    ///
    /// 条件变了而后台仍在读取作废的一批时取消，不必等它读完这一批（按说明筛选时可能要走完整段
    /// 历史）才按新的条件读取。
    reading: HashMap<DocumentId, Cancel>,
    /// 换了仓库、还没读到它的分支：日志等读到以后按当前分支读取。
    waiting_branches: bool,
    /// 详情栏中已折行的提交说明，绘制时填入（见 [`Wrapped`]）。
    pub(crate) wrapped: std::cell::RefCell<Option<std::rc::Rc<Wrapped>>>,
    /// 选中提交在已读取的提交中的子提交，绘制详情时填入（见 [`Children`]）。
    pub(super) children: std::cell::RefCell<Option<Children>>,
}

/// 一个提交在已读取的提交中的子提交；日志重新读取、读到新的一批或改选提交后重新计算。
pub(super) struct Children {
    /// 日志的读取次数（见 `LogView::generation`）。
    generation: u64,
    /// 已读取的提交数。
    loaded: usize,
    /// 父提交的完整提交号。
    parent: String,
    /// 子提交的完整提交号，按日志中的顺序。
    oids: Rc<[String]>,
}

/// 详情栏中已折行的提交说明：各行在原文中的字节范围。
///
/// 测量宽度需要逐段进行，说明较长时每帧重新折行开销较大，
/// 因此按说明、宽度和字号缓存，滚动和悬停时复用。
pub(crate) struct Wrapped {
    /// 缓存键：说明、宽度、正文字号与小字字号（后三者取 `f32::to_bits`）。
    pub key: (String, u32, u32, u32),
    /// 第一行（去除首尾空白）折成的各行。
    pub subject: Vec<std::ops::Range<usize>>,
    /// 其余部分（去除首尾空白）每一段折成的各行。
    pub body: Vec<Vec<std::ops::Range<usize>>>,
}

impl LogState {
    /// 在日志标签 `id` 关闭后结束其打开的 `git log`，并放弃在该标签中查找的提交。
    ///
    /// 后台正在读取的流返回时文档已不存在，随结果一起丢弃。
    pub(super) fn forget(&mut self, id: DocumentId) {
        self.streams.remove(&id);
        if let Some(cancel) = self.reading.remove(&id) {
            cancel.cancel();
        }
        if self.seek.as_ref().is_some_and(|(doc, _)| *doc == id) {
            self.seek = None;
        }
        if self.preview == Some(id) {
            self.preview = None;
            self.tree = None;
            self.diff_request += 1;
        }
    }
}

impl Default for LogState {
    fn default() -> Self {
        LogState {
            results: channel(),
            filter: TextField::default(),
            branch_filter: TextField::default(),
            authors: Vec::new(),
            authors_of: None,
            paths: Vec::new(),
            preview: None,
            tree: None,
            diff_request: 0,
            file: None,
            expanded: None,
            branches_expanded: None,
            open_first: None,
            seek: None,
            clipped: None,
            long_files: Vec::new(),
            truncated_badges: Vec::new(),
            refs_popover: None,
            rows_cache: Default::default(),
            details_folds: Default::default(),
            details_fold: None,
            panel_fold: None,
            files_motion: None,
            details_names: Default::default(),
            panel_names: Default::default(),
            branch_names: Default::default(),
            details_w: None,
            branches_w: None,
            author_w: None,
            author_fit: None,
            author_room: 0.0,
            refs_w: None,
            refs_room: 0.0,
            date_fit: None,
            long_branches: Vec::new(),
            files: tree::FilesPanel::default(),
            branches_scroll: 0.0,
            branches_max: 0.0,
            rail_scroll: 0.0,
            rail_max: 0.0,
            branch_fold: None,
            branches_motion: None,
            details_motion: None,
            branch_rows: Default::default(),
            pills: Default::default(),
            waiting: None,
            list_waiting: None,
            refreshing: None,
            back: Vec::new(),
            forward: Vec::new(),
            runs: Vec::new(),
            text_sel: None,
            shown: None,
            fade: None,
            details_max: 0.0,
            fetching: HashSet::new(),
            branches_fetching: HashSet::new(),
            branches_failed: HashSet::new(),
            branches_due: None,
            streams: HashMap::new(),
            reading: HashMap::new(),
            waiting_branches: false,
            wrapped: Default::default(),
            children: Default::default(),
        }
    }
}

impl App {
    /// 打开日志（命令「Git：显示日志」）：在 Git 面板或编辑区的标签中，见
    /// [`App::open_log_document`]；已打开时切换到它。
    pub(in crate::app) fn git_show_log(&mut self) {
        self.show_repository_log(false);
    }

    /// 「显示日志」的开关版：日志正显示着时再点一次收起它，否则照常打开/切到日志。
    ///
    /// - 底部面板模式：面板已打开且其中有日志时收起面板；
    /// - 编辑区标签模式：当前标签正是日志时关闭它（回到之前的标签）。
    pub(in crate::app) fn git_toggle_log(&mut self) {
        if self.git.panel.docked {
            if self.git.panel.open && !self.git.panel.docs.is_empty() {
                self.hide_git_panel();
                return;
            }
            self.git_show_log();
            return;
        }
        if let Some(index) = self.editor.active {
            if self
                .editor
                .documents
                .get(index)
                .is_some_and(|d| d.log.is_some())
            {
                self.close_tab(index);
                return;
            }
        }
        self.git_show_log();
    }

    /// 从文件树打开指定仓库的日志。刚切换仓库或分支仍在读取时，等读到分支再按当前分支打开。
    pub(in crate::app) fn git_show_log_for(&mut self, root: PathBuf) {
        let changed = self.git.root.as_ref() != Some(&root);
        self.git_set_root(Some(root));
        self.show_repository_log(changed);
    }

    fn show_repository_log(&mut self, switched: bool) {
        if self.git.root.is_none() {
            self.flash(t!("git-not-a-repository"));
            return;
        }
        let wait_for_branches = self.git.branches.is_empty()
            && self.git.running.is_some()
            && (switched || self.git.status.is_none() || self.git.refs_wanted);
        let (id, new) = self.open_log_document(log_title());
        if new {
            // 默认显示全部分支并自动定位到当前分支 HEAD；关闭「日志默认显示全部分支」时只显示当前分支。
            let (root, branches) = (self.git.root.clone(), self.default_log_branches());
            if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
                view.restart(root, branches);
            }
            if wait_for_branches {
                self.git.log.waiting_branches = true;
                self.git.log.list_waiting = Some(Instant::now() + LOADING_DELAY);
            } else {
                self.seek_log_head(id);
                self.load_log(id);
            }
        }
        self.sync_log_filter();
        self.set_focus(self.log_focus());
        self.relayout();
        self.leave_unshown_panel();
        self.request_redraw();
    }

    /// 打开日志标签并选中提交 `oid`（由逐行追溯的点击触发）。
    ///
    /// 该提交尚未读取时（被筛选掉或位于后续批次），清除筛选并从头读取，逐批读取直至读到该提交
    /// 后选中（见 `LogState::seek`）。
    pub(in crate::app) fn git_show_log_at(&mut self, oid: &str) {
        self.show_log_commit(oid, false);
    }

    /// 打开日志标签并选中提交 `oid`（完整的提交号）：已列出时直接选中，否则清除筛选条件从头
    /// 读取，读取到后选中。
    ///
    /// `pin` 为真时把该提交固定在列表最前面（见 `LogQuery::pin`），用于任何分支都走不到、
    /// 因而不在日志中的提交。
    fn show_log_commit(&mut self, oid: &str, pin: bool) {
        if self.git.root.is_none() {
            return;
        }
        let (id, new) = self.open_log_document(log_title());
        self.set_focus(self.log_focus());
        self.clear_log_compare();
        let row = (self.log_document(id))
            .and_then(|d| d.log.as_deref())
            .filter(|view| !view.stale)
            .and_then(|v| v.commits.iter().position(|c| c.oid == oid));
        match row {
            Some(row) if !new => self.select_log_row(row),
            _ => {
                let root = self.git.root.clone();
                if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
                    view.root = root;
                    view.query = LogQuery {
                        pin: pin.then(|| oid.to_owned()),
                        ..LogQuery::default()
                    };
                    view.selected = None;
                    view.reset();
                    view.details = Some(Details {
                        oid: oid.to_owned(),
                        ..Details::default()
                    });
                }
                self.git.log.filter.set_text("");
                self.git.log.seek = Some((id, arrive::SeekTarget::Commit(oid.to_owned())));
                if let Some(doc) = self.log_document_mut(id) {
                    set_scroll_line(doc, 0.0);
                }
                self.load_log(id);
            }
        }
        self.relayout();
        self.request_redraw();
    }

    /// 在当前日志中一键定位并选中当前 `HEAD` 提交；不在已加载列表中时自动解析并查找。
    pub(super) fn locate_log_head(&mut self) {
        if let Some(row) = self.log_view().and_then(|v| v.head_row()) {
            self.select_log_row(row);
        } else {
            self.go_to_log_revision("HEAD".to_owned());
        }
    }

    /// 打开「转到提交号、分支或标签」对话框。
    pub(in crate::app) fn open_go_to_revision(&mut self) {
        if self.git.root.is_none() {
            self.flash(t!("git-not-a-repository"));
            return;
        }
        use crate::app::git::form::FormKind;
        self.show_form_dialog(
            FormKind::GoToRevision,
            TextField::default(),
            crate::layout::DialogPart::Branch,
        );
    }

    /// 在日志中转到 `revision`（提交号、分支名或标签名）：在后台解析成提交，之后选中它（见
    /// [`Self::show_log_commit`]）；任何分支都走不到的提交固定在最前面。无法解析时提示原因。
    pub(in crate::app) fn go_to_log_revision(&mut self, revision: String) {
        let Some(root) = self.active_log_root().map(Path::to_path_buf) else {
            return;
        };
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let cancel = Cancel::default();
                let oid = git.resolve_revision(&root, &revision, &cancel)?;
                let listed = git.in_log(&root, &oid, &cancel).unwrap_or(false);
                Ok((oid, listed))
            });
            let _ = sender.send(Loaded::GoTo { revision, result });
        });
    }

    /// 是否显示着日志：面板模式下 Git 面板显示着，编辑区模式下当前标签是日志。
    pub(crate) fn log_active(&self) -> bool {
        match self.git.panel.docked {
            true => self.git_panel_shown(),
            false => self.log_doc().is_some(),
        }
    }

    /// 在后台读取文档 `id` 的下一批提交。
    ///
    /// 正在读取或已全部读取时不做任何操作。
    pub(crate) fn load_log(&mut self, id: DocumentId) {
        let Some(root) = self.log_root(id) else {
            return;
        };
        let Some(view) = self
            .git
            .panel
            .doc_mut(&mut self.editor, id)
            .and_then(|d| d.log.as_deref_mut())
        else {
            return;
        };
        if view.complete
            || view.is_loading()
            || (self.git.log.waiting_branches && view.query.path.is_none())
        {
            return;
        }
        // 从头读取（刚打开、刷新、修改筛选）时，`LOADING_DELAY` 内不显示「正在读取」「正在刷新」。
        if view.stale || view.commits.is_empty() {
            self.git.log.list_waiting = Some(Instant::now() + LOADING_DELAY);
        }
        // 后台仍有重新读取之前发出的请求在运行时暂不发出，待其返回后再读取（同一时刻只运行一个）。
        // 该请求已经作废，取消它使其尽快返回。
        let Some(request) = view.begin() else {
            if let Some(cancel) = self.git.log.reading.get(&id) {
                cancel.cancel();
            }
            return;
        };
        let query = view.query.clone();
        let sender = self.git.log.results.0.clone();
        // 从上一批的流继续读取；从头读取（`skip` 为 0）或已重新读取时新建流，旧的流随之结束。
        let held = self
            .git
            .log
            .streams
            .remove(&id)
            .filter(|(generation, _)| request.skip > 0 && *generation == request.generation)
            .map(|(_, stream)| stream);
        // 继续读取的流沿用它的取消句柄，新建的流换用新的。
        let cancel = match (&held, self.git.log.reading.get(&id)) {
            (Some(_), Some(cancel)) => cancel.clone(),
            _ => {
                let cancel = Cancel::default();
                self.git.log.reading.insert(id, cancel.clone());
                cancel
            }
        };
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let read = |git: Git| {
                let mut stream = match held {
                    Some(stream) => stream,
                    None => {
                        let mut stream = git.log_stream_cancellable(&root, &query, &cancel)?;
                        let pinned = stream.take_pinned();
                        match (request.skip, pinned) {
                            // 按提交号找到的提交先交回：按说明筛选的 `git log` 可能要走完整段历史
                            // 才凑满第一批。
                            (0, Some(commit)) => {
                                let _ = sender.send(Loaded::Pinned {
                                    doc: id,
                                    generation: request.generation,
                                    commit: Box::new(commit),
                                });
                            }
                            (0, None) => {}
                            // 继续读取的流通常总会保留，缺失时新建流并跳过已读取的部分，其中
                            // 第一个是按提交号找到的提交。
                            (skip, pinned) => {
                                stream.next(skip - usize::from(pinned.is_some()))?;
                            }
                        }
                        stream
                    }
                };
                Ok((stream.next(request.max)?, stream))
            };
            let (result, stream) = match tool.map_err(|e| unusable(&e)).and_then(read) {
                Ok((commits, stream)) => (Ok(commits), Some(stream)),
                Err(e) => (Err(e), None),
            };
            let _ = sender.send(Loaded::Commits {
                doc: id,
                generation: request.generation,
                result,
                stream,
            });
        });
    }

    /// 从头重新读取文档 `id` 的日志（`HEAD` 变化或点击「刷新」时）。
    pub(crate) fn reload_log(&mut self, id: DocumentId) {
        if self
            .git
            .log
            .seek
            .as_ref()
            .is_some_and(|(doc, _)| *doc == id)
        {
            self.git.log.seek = None;
        }
        let selected = self
            .log_doc()
            .filter(|doc| doc.id == id)
            .and_then(|doc| doc.log.as_deref())
            .and_then(|view| view.selected_oid().map(str::to_owned));
        if let Some(view) = self.log_document_mut(id).and_then(|d| d.log.as_deref_mut()) {
            view.reset();
            if let Some(oid) = selected {
                // Rebuild enough history to find the selected commit before falling back to HEAD.
                self.git.log.seek = Some((id, arrive::SeekTarget::Commit(oid)));
            }
            self.load_log(id);
        }
    }

    /// 刷新当前日志标签并重读仓库状态（提交、分支、工作树与未提交的更改），不访问远程仓库。
    pub(in crate::app) fn refresh_log(&mut self) {
        if let Some(id) = self.log_doc().map(|d| d.id) {
            self.git.log.refreshing = Some(id);
            self.reload_log(id);
        }
        // 列表上方的未提交更改、分支筛选与侧栏工作树来自仓库状态，因此同时刷新仓库状态。
        self.git_refresh();
    }

    /// 在当前仓库的 `HEAD` 或分支变化后重新读取它已打开的日志标签。
    pub(super) fn reload_logs(&mut self) {
        let root = self.git.root.clone();
        let ids: Vec<DocumentId> = self
            .log_documents()
            .filter(|d| d.log.as_deref().is_some_and(|v| v.root == root))
            .map(|d| d.id)
            .collect();
        for id in ids {
            self.reload_log(id);
        }
    }

    /// 绘制时可见区域接近已读取的最后一个提交时，继续读取下一批。
    pub(crate) fn log_near_end(&mut self, id: DocumentId, last_visible: usize) {
        let near = self
            .log_document(id)
            .and_then(|d| d.log.as_deref())
            .is_some_and(|v| !v.complete && !v.stale && last_visible + PREFETCH >= v.commits.len());
        if near {
            self.load_log(id);
        }
    }

    /// 返回日志列表最上方「未提交的更改」一行显示的改动数；不显示该行时为 0。
    ///
    /// 工作区有改动时在 `HEAD` 上方增加一行，使未提交的改动在历史中有明确的位置；
    /// 筛选或查看文件历史时不显示。
    pub(crate) fn log_uncommitted(&self, view: &winc_editor::git::log::LogView) -> usize {
        if view.query.filtered() || view.query.path.is_some() {
            return 0;
        }
        self.git.status.as_ref().map_or(0, |s| s.entries.len())
    }

    /// 返回当前日志标签中第一个提交的上沿到列表顶部的距离（不含滚动）。
    ///
    /// 距离为 [`LOG_LIST_PAD`]，显示「未提交的更改」一行时再加一行的高度。
    pub(crate) fn log_list_top(&self) -> f32 {
        let extra = self
            .log_doc()
            .and_then(|d| d.log.as_deref())
            .is_some_and(|v| self.log_uncommitted(v) > 0);
        LOG_LIST_PAD + if extra { self.fonts.line_height } else { 0.0 }
    }

    /// 选中当前日志标签中的第 `row` 个提交，使其在列表中可见，并在后台读取其详情。
    pub(crate) fn select_log_row(&mut self, row: usize) {
        let visible = ((self.log_parts().list.h - self.log_list_top()) / self.fonts.line_height)
            .floor()
            .max(1.0) as f64;
        let Some(doc) = self.git.panel.shown_mut(&mut self.editor) else {
            return;
        };
        let id = doc.id;
        let Some(view) = doc.log.as_deref_mut() else {
            return;
        };
        let Some(commit) = view.commits.get(row) else {
            return;
        };
        let (oid, parent) = (commit.oid.clone(), commit.parents.first().cloned());
        self.git.log.file = None;
        view.selected = Some(row);
        view.anchor = None;
        view.marked.clear();
        // 已选中的文字属于上一个提交的详情，因此清除。
        self.git.log.text_sel = None;
        let same = view.details.as_ref().is_some_and(|d| d.oid == oid);
        if !same {
            view.details_scroll = 0.0;
        }
        if view
            .details
            .as_ref()
            .is_none_or(|d| d.oid != oid || d.files.is_none())
        {
            let key = CommitKey {
                repository: None,
                oid: oid.clone(),
            };
            match view.cached(&key) {
                Some(cached) => view.details = Some(cached.clone()),
                None => {
                    if let Some(old) = view.details.take().filter(|d| d.files.is_some()) {
                        view.previous = Some(old);
                    }
                    view.details = Some(Details {
                        oid: oid.clone(),
                        ..Details::default()
                    });
                    self.git.log.waiting = Some(Instant::now() + LOADING_DELAY);
                    self.fetch_log_details(id, oid, parent);
                }
            }
        }
        self.prefetch_log_neighbours(id, row);
        self.schedule_log_branches(id);
        // 使选中行可见：位于屏幕外时滚动到距顶部三行处，紧邻边缘时滚动一行。
        let row = row as f64;
        if let Some(doc) = self.log_doc_mut() {
            if row < doc.scroll_line {
                set_scroll_line(doc, row);
            } else if row + 1.0 > doc.scroll_line + visible {
                set_scroll_line(doc, row + 1.0 - visible);
            }
        }
        self.clamp_log_scroll();
        self.request_redraw();
    }

    /// 预取第 `row` 个提交前后各两个提交的详情（缓存中没有且未在读取的）。
    ///
    /// 键盘上下移动到这些提交时详情即可立即显示，不会先出现空白。
    fn prefetch_log_neighbours(&mut self, id: DocumentId, row: usize) {
        let Some(view) = self.log_document(id).and_then(|d| d.log.as_deref()) else {
            return;
        };
        let wanted: Vec<(String, Option<String>)> = [row.checked_sub(1), Some(row + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| view.commits.get(i))
            .filter(|c| view.cached(&c.key()).is_none() && !self.git.log.fetching.contains(&c.oid))
            .map(|c| (c.oid.clone(), c.parents.first().cloned()))
            .collect();
        for (oid, parent) in wanted {
            self.fetch_log_details(id, oid, parent);
        }
    }

    fn fetch_log_details(&mut self, id: DocumentId, oid: String, parent: Option<String>) {
        let Some(root) = self.log_root(id) else {
            return;
        };
        if !self.git.log.fetching.insert(oid.clone()) {
            return;
        }
        // 按路径筛选时列表上的父提交是改写过的：改动的文件要和真正的第一个父提交比。
        let view = self.log_document(id).and_then(|d| d.log.as_deref());
        let rewritten = view.is_some_and(|v| v.query.rewrites_parents());
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let cancel = Cancel::default();
            let (message, files, base) = match tool {
                Ok(git) => {
                    let base = match rewritten {
                        true => git
                            .resolve_revision(&root, &format!("{oid}^1"), &cancel)
                            .ok(),
                        false => parent,
                    };
                    (
                        git.commit_message(&root, &oid, &cancel),
                        git.commit_files(&root, base.as_deref(), &oid, &cancel),
                        base,
                    )
                }
                Err(e) => (Err(unusable(&e)), Err(String::new()), None),
            };
            let _ = sender.send(Loaded::Details {
                doc: id,
                oid,
                message,
                files,
                base,
            });
        });
    }

    /// 处理对日志标签中 `target` 的点击。
    pub(in crate::app) fn press_log(&mut self, target: LogTarget) {
        // 点在日志的其他部分：筛选、分支搜索输入框失去焦点，按键回到日志。
        if !matches!(target, LogTarget::Search | LogTarget::BranchSearch)
            && matches!(self.focus, Focus::LogFilter | Focus::LogBranchSearch)
        {
            self.set_focus(self.log_focus());
        }
        match target {
            LogTarget::Uncommitted => self.show_commit(),
            LogTarget::Row(row)
            | LogTarget::Dot(row)
            | LogTarget::Avatar(row)
            | LogTarget::RefBadge(row, _) => {
                self.git.log.refs_popover = None;
                self.cancel_log_seek();
                self.set_focus(self.log_focus());
                // `⌘` 单击切换提交是否选中；`Shift` 单击选中它与选中的提交之间的一段。
                let selected = self.log_doc().and_then(|d| d.log.as_deref()?.selected);
                match selected {
                    Some(_) if self.command_held() => self.toggle_log_row(row),
                    Some(_) if self.pointer.modifiers.shift_key() => {
                        self.clear_log_compare();
                        self.extend_log_selection(row);
                    }
                    _ => {
                        self.clear_log_compare();
                        self.browse_log_row(row);
                    }
                }
            }
            LogTarget::RefsMore(row) => {
                self.cancel_log_seek();
                self.set_focus(self.log_focus());
                self.clear_log_compare();
                self.browse_log_row(row);
                self.toggle_log_refs_popover(row);
            }
            LogTarget::File(i) => self.open_log_file(i),
            // 拖动由 `mouse.rs` 开始处理。
            LogTarget::Divider | LogTarget::BranchesEdge => {}
            LogTarget::Line(row, line) => {
                self.set_focus(self.log_focus());
                match self.log_line_target(row, line) {
                    Some(target) => {
                        self.clear_log_compare();
                        self.jump_log_row(target);
                    }
                    None => self.seek_log(SeekGoal::Line { row, line }, LOG_SEEK_LIMIT),
                }
            }
            LogTarget::Parent(i) => {
                let target = self.log_doc().and_then(|d| {
                    let view = d.log.as_deref()?;
                    let parent = view.commits.get(view.selected?)?.parents.get(i)?.clone();
                    let row = view.commits.iter().position(|c| c.oid == parent);
                    Some((parent, row))
                });
                match target {
                    Some((_, Some(row))) => self.jump_log_row(row),
                    Some((parent, None)) => self.seek_log(SeekGoal::Parent(parent), LOG_SEEK_LIMIT),
                    None => {}
                }
            }
            LogTarget::Child(i) => self.press_log_child(i),
            LogTarget::CompareTarget => self.open_compare_target_picker(),
            LogTarget::CompareSwap => self.swap_compared_branches(),
            LogTarget::ToggleMessage => {
                let oid = (self.log_view())
                    .and_then(|view| view.selected_oid())
                    .map(str::to_owned);
                let expanded = &mut self.git.log.expanded;
                *expanded = oid.filter(|oid| expanded.as_ref() != Some(oid));
                self.request_redraw();
            }
            LogTarget::ToggleBranches => {
                let oid = (self.log_view())
                    .and_then(|view| view.selected_oid())
                    .map(str::to_owned);
                let expanded = &mut self.git.log.branches_expanded;
                *expanded = oid.filter(|oid| expanded.as_ref() != Some(oid));
                self.request_redraw();
            }
            LogTarget::CopyOid => {
                let oid = self
                    .log_doc()
                    .and_then(|d| d.log.as_deref()?.selected_oid().map(str::to_owned));
                if let Some(oid) = oid {
                    self.flash(t!("git-log-copied-oid", commit = short(&oid)));
                    self.set_clipboard(oid, false);
                }
            }
            LogTarget::CopyRef(i) => {
                let name = self.log_doc().and_then(|d| {
                    let view = d.log.as_deref()?;
                    let commit = view.commits.get(view.selected?)?;
                    commit.labels().get(i)?.0.name().map(str::to_owned)
                });
                if let Some(name) = name {
                    self.flash(t!("git-log-copied-ref", name = name.as_str()));
                    self.set_clipboard(name, false);
                }
            }
            LogTarget::Refresh => self.refresh_log(),
            LogTarget::Search => {
                self.set_focus(Focus::LogFilter);
                let (x, y) = self.pointer.mouse;
                self.click_field(x, y);
            }
            LogTarget::BranchSearch => {
                self.set_focus(Focus::LogBranchSearch);
                let (x, y) = self.pointer.mouse;
                self.click_field(x, y);
            }
            LogTarget::Branch => self.open_branch_picker(crate::app::GitAnchor::Log),
            LogTarget::Author => {
                let Some(rect) = self
                    .hits
                    .log
                    .iter()
                    .find(|(_, t)| *t == target)
                    .map(|(r, _)| *r)
                else {
                    return;
                };
                self.git.log.authors = self.log_authors();
                self.git.log.authors_of = self.log_doc().map(|d| d.id);
                self.open_context_menu(MenuTarget::LogAuthor, (rect.x, rect.bottom() + 4.0));
            }
            LogTarget::FilesLayout => self.toggle_log_details_layout(),
            LogTarget::FilesFoldAll => self.fold_all_log_details(),
            LogTarget::FilesDir(row) => {
                let rows = self.log_file_layout();
                if let Some(LogFileRow::Dir { dir, .. }) = rows.get(row) {
                    self.toggle_log_details_dir(row, dir);
                }
            }
            LogTarget::Fetch => {
                if !self.git.remotes.is_empty() && self.git.branch.running.is_none() {
                    self.run_branch_command(MenuCommand::GitFetch);
                }
            }
            LogTarget::CompareWorktree => {
                if let Some(oid) = self
                    .log_view()
                    .and_then(|v| v.selected_oid())
                    .map(str::to_owned)
                {
                    self.compare_log_with_worktree(oid);
                }
            }
            LogTarget::CherryPick => {
                if self.git.branch.running.is_none()
                    && let Some(oid) = self
                        .log_view()
                        .filter(|v| v.selected != v.head_row())
                        .and_then(|v| v.selected_oid())
                        .map(str::to_owned)
                {
                    self.run_log_commit_command(MenuCommand::LogCherryPick, &oid, true);
                }
            }
            LogTarget::LocateHead => self.locate_log_head(),
            LogTarget::BranchesExpandAll => {
                if self.state.log_branches.unwrap_or(true) {
                    self.fold_all_log_branches(true);
                }
            }
            LogTarget::BranchesCollapseAll => {
                if self.state.log_branches.unwrap_or(true) {
                    self.fold_all_log_branches(false);
                }
            }
            LogTarget::BranchesToggle => self.toggle_log_branches(),
            LogTarget::DetailsToggle => self.toggle_log_details(),
            // 拖动由 `mouse.rs` 开始处理。
            LogTarget::AuthorEdge | LogTarget::RefsEdge => {}
            LogTarget::Columns => {
                let hit = self.hits.log.iter().find(|(_, t)| *t == target);
                if let Some(&(rect, _)) = hit {
                    let at = (rect.right() + 4.0, rect.y);
                    self.open_context_menu(MenuTarget::LogColumns, at);
                }
            }
            LogTarget::BranchRow(i) => self.press_log_branch_row(i),
            LogTarget::StarBranch(i) => {
                if let Some(index) = self.log_branch_index(i) {
                    self.toggle_favorite_branch(index);
                }
            }
            LogTarget::Repo | LogTarget::Date | LogTarget::Path => {
                let hit = self.hits.log.iter().find(|(_, t)| *t == target);
                let Some(rect) = hit.map(|(r, _)| *r) else {
                    return;
                };
                let menu = match target {
                    LogTarget::Repo => MenuTarget::LogRepo,
                    LogTarget::Date => MenuTarget::LogDate,
                    _ => {
                        self.git.log.paths = self.log_path_choices();
                        MenuTarget::LogPath
                    }
                };
                self.open_context_menu(menu, (rect.x, rect.bottom() + 4.0));
            }
            LogTarget::ClearFilters => {
                self.git.log.filter.set_text("");
                self.change_log_query(|q| {
                    q.text.clear();
                    q.branches.clear();
                    q.branch_scope = BranchScope::All;
                    q.authors.clear();
                    q.pin = None;
                    q.since_days = None;
                    q.paths.clear();
                    q.first_parent = false;
                });
            }
        }
        self.request_redraw();
    }

    /// 打开选中提交中第 `i` 个改动文件的差异：左侧为第一个父提交中的版本，右侧为该提交中的版本。
    fn open_log_file(&mut self, i: usize) {
        if let Some(log) = self.log_doc().filter(|d| d.log.is_some()) {
            self.open_log_file_of(log.id, i);
        }
    }

    /// 打开日志标签 `log` 中选中提交（或比较）的第 `i` 个改动文件的差异。
    fn open_log_file_of(&mut self, log: DocumentId, i: usize) {
        let Some(root) = self.log_root(log) else {
            return;
        };
        // 比较两个提交时左侧为较早一侧、右侧为较晚一侧；否则左侧为第一个父提交（根提交没有父提交）。
        let Some(source) = self.log_document(log).and_then(|d| {
            let view = d.log.as_deref()?;
            if let Some(compare) = &view.compare {
                let version = if compare.worktree {
                    format!("{}…{}", short(&compare.from), t!("git-diff-side-worktree"))
                } else {
                    format!("{}…{}", short(&compare.from), short(&compare.to))
                };
                return Some(LogDiffSource {
                    root: root.clone(),
                    old: Some(compare.from.clone()),
                    new: compare.to.clone(),
                    worktree: compare.worktree,
                    merge: false,
                    version,
                    subject: String::new(),
                    detail: String::new(),
                    files: compare.files.clone()?,
                    spans: compare.spans.clone(),
                });
            }
            let commit = view.commits.get(view.selected?)?;
            // 和详情里的文件同一个对照版本（按路径筛选时是真正的父提交）。
            let details = view.details.as_ref().filter(|d| d.oid == commit.oid)?;
            // 恰有两个父提交的合并：两个父提交都改过的文件打开成三栏审阅。
            Some(LogDiffSource {
                root: root.clone(),
                old: details.base.clone(),
                new: commit.oid.clone(),
                worktree: false,
                merge: commit.parents.len() == 2,
                version: short(&commit.oid).to_owned(),
                subject: commit.subject.clone(),
                detail: format!("{} · {}", commit.author, commit.local),
                files: details.files.clone()?,
                spans: Vec::new(),
            })
        }) else {
            return;
        };
        self.diff.land = None;
        self.load_log_diff(Arc::new(source), i);
    }

    fn load_log_diff(&mut self, source: Arc<LogDiffSource>, i: usize) {
        let Some(file) = source.files.get(i) else {
            return;
        };
        let name = winc_editor::display_name(&file.path);
        let title = format!("{name} · {}", source.version(i));
        self.git.log.diff_request += 1;
        let request = self.git.log.diff_request;
        let sender = self.git.log.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let view = match tool {
                Ok(git) => prepare_log_file(&git, &source, i, indent_heuristic),
                Err(e) => Err(unusable(&e)),
            };
            let _ = sender.send(Loaded::Diff {
                request,
                source,
                file: i,
                title,
                view,
            });
        });
    }

    /// 标签 `id` 是否为从仍打开着的日志打开的差异。
    pub(in crate::app) fn steps_log_files(&self, id: DocumentId) -> bool {
        self.git.log.preview == Some(id)
            && (self.git.log.tree.as_ref()).is_some_and(|tree| self.log_open_in(&tree.source.root))
    }

    /// 返回按文件树显示顺序排列时，同一提交中的下一个（`forward`）或上一个文件。
    ///
    /// 返回（下标，在显示顺序中的位置（从 0 起），文件名，文件总数）；当前标签不是从日志打开的
    /// 差异，或没有更多文件时返回 `None`。
    pub(in crate::app) fn next_log_file(
        &self,
        forward: bool,
    ) -> Option<(usize, usize, String, usize)> {
        // 当前标签是从日志打开的差异。
        let id = self.editor.active()?.id;
        let tree = self
            .git
            .log
            .tree
            .as_ref()
            .filter(|_| self.steps_log_files(id))?;
        let files = &tree.source.files;
        let (next, at) = self.log_diff_neighbor(forward)?;
        let name = winc_editor::display_name(&files.get(next)?.path).into_owned();
        Some((next, at, name, files.len()))
    }

    /// 在同一个差异标签里打开同一提交的上一个或下一个文件。
    pub(in crate::app) fn step_log_file(&mut self, forward: bool) -> bool {
        let Some((next, at, name, total)) = self.next_log_file(forward) else {
            return false;
        };
        self.open_log_diff_file(next);
        let (index, name) = (at + 1, name.as_str());
        self.flash(if forward {
            t!("git-next-file", name = name, index = index, total = total)
        } else {
            t!(
                "git-previous-file",
                name = name,
                index = index,
                total = total
            )
        });
        true
    }

    /// 返回当前日志标签的几何。
    pub(crate) fn log_parts(&self) -> LogParts {
        log_parts(
            self.log_area(),
            (self.git.log.details_w, self.log_details_shown()),
            (self.git.log.branches_w, self.log_branches_shown()),
        )
    }

    /// 等待详情超过 `LOADING_DELAY` 仍未返回时重绘，显示「正在读取…」；选中停下
    /// [`branches::BRANCHES_DELAY`] 以后去查所在分支。
    ///
    /// 返回下一次唤醒的时刻。
    pub(in crate::app) fn log_tick(&mut self, now: Instant) -> Option<Instant> {
        let (mut wake, mut due) = (None, false);
        match self.git.log.branches_due {
            Some((_, at)) if now < at => wake = Some(at),
            Some((id, _)) => {
                self.git.log.branches_due = None;
                self.fetch_log_branches(id);
            }
            None => {}
        }
        for slot in [&mut self.git.log.waiting, &mut self.git.log.list_waiting] {
            match *slot {
                Some(at) if now < at => wake = Some(wake.map_or(at, |w: Instant| w.min(at))),
                Some(_) => {
                    *slot = None;
                    due = true;
                }
                None => {}
            }
        }
        if due {
            self.request_redraw();
        }
        wake
    }

    /// 详情一栏是否暂不显示「正在读取…」「正在比较…」（刚开始读取，结果通常很快返回）。
    pub(crate) fn log_quiet(&self) -> bool {
        self.git.log.waiting.is_some_and(|at| Instant::now() < at)
    }

    /// 提交列表是否暂不显示「正在读取提交…」，标题栏是否暂不显示「正在刷新…」。
    pub(crate) fn log_list_quiet(&self) -> bool {
        self.git
            .log
            .list_waiting
            .is_some_and(|at| Instant::now() < at)
    }

    /// 是否正在拖动列表与详情之间的分隔线。
    pub(crate) fn log_dividing(&self) -> bool {
        matches!(self.pointer.drag, crate::app::Drag::LogDivider { .. })
    }

    /// 是否正在拖动分支面板的右边缘。
    pub(crate) fn log_branches_resizing(&self) -> bool {
        matches!(self.pointer.drag, crate::app::Drag::LogBranches { .. })
    }

    /// 是否正在拖动差异文件栏的右边缘。
    pub(crate) fn log_files_resizing(&self) -> bool {
        matches!(self.pointer.drag, crate::app::Drag::DiffFiles { .. })
    }

    /// 双击提交行上的第 `label_index` 个引用徽章时直接签出该分支或标签。
    pub(in crate::app) fn checkout_log_ref(&mut self, row: usize, label_index: usize) {
        let reference = self
            .log_view()
            .and_then(|v| v.commits.get(row))
            .and_then(|c| c.labels().get(label_index).map(|(r, _)| (*r).clone()));
        if let Some(reference) = reference {
            self.checkout_ref(&reference);
        }
    }

    /// 双击详情栏中第 `label_index` 个引用徽章时直接签出该分支或标签。
    pub(in crate::app) fn checkout_selected_log_ref(&mut self, label_index: usize) {
        let reference = self
            .log_view()
            .and_then(|v| v.commits.get(v.selected?))
            .and_then(|c| c.labels().get(label_index).map(|(r, _)| (*r).clone()));
        if let Some(reference) = reference {
            self.checkout_ref(&reference);
        }
    }

    /// 签出提交引用：本地或远程分支复用分支签出逻辑，当前分支不操作，标签先确认进入分离 `HEAD`。
    pub(in crate::app) fn checkout_ref(&mut self, reference: &Ref) {
        let same = self.active_log_root() == self.git.root.as_deref();
        match reference {
            Ref::Head(_) | Ref::Detached => {}
            Ref::Branch(name) | Ref::Remote(name) => {
                let is_remote = matches!(reference, Ref::Remote(_));
                if same
                    && let Some(branch) = self
                        .git
                        .branches
                        .iter()
                        .find(|b| b.remote == is_remote && b.name == *name)
                        .cloned()
                {
                    self.run_branch_op(crate::app::git::branch::BranchOp::Checkout, branch);
                    return;
                }
                self.follow_log_root();
                let target = name.clone();
                self.git_operate(
                    t!("git-op-checkout", name = target.as_str()),
                    move |git, root| {
                        let args: &[&str] = if is_remote {
                            &["switch", "--track", "--end-of-options", &target]
                        } else {
                            &["switch", "--end-of-options", &target]
                        };
                        git.operate(root, args)
                    },
                );
            }
            Ref::Tag(name) => {
                self.confirm_log(LogConfirmed::CheckoutTag(name.clone()));
            }
        }
    }

    /// 打开或关闭第 `row` 行「+N」徽章对应的完整引用弹窗。
    pub(in crate::app) fn toggle_log_refs_popover(&mut self, row: usize) {
        let Some(oid) = self
            .log_view()
            .and_then(|v| v.commits.get(row))
            .map(|c| c.oid.clone())
        else {
            return;
        };
        if self
            .git
            .log
            .refs_popover
            .as_ref()
            .is_some_and(|p| p.oid == oid)
        {
            self.git.log.refs_popover = None;
            self.request_redraw();
            return;
        }
        self.open_log_refs_popover(oid, row);
    }

    /// 打开指定提交 `oid` 的完整引用弹窗（锚定在该提交行或引用徽章处）。
    pub(in crate::app) fn open_log_refs_popover_for_oid(&mut self, oid: &str) {
        let Some(row) = self
            .log_view()
            .and_then(|v| v.commits.iter().position(|c| c.oid == oid))
        else {
            return;
        };
        self.open_log_refs_popover(oid.to_owned(), row);
    }

    fn open_log_refs_popover(&mut self, oid: String, row: usize) {
        let anchor = self
            .log_refs_anchor(row)
            .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
        self.git.log.refs_popover = Some(LogRefsPopover {
            oid,
            anchor,
            rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            hits: Vec::new(),
            scroll: 0.0,
            max_scroll: 0.0,
        });
        self.request_redraw();
    }

    /// 查找第 `row` 行当前最适合作为完整引用弹窗锚点的矩形（优先 `+N`、其次首个徽章、最后整行）。
    pub(crate) fn log_refs_anchor(&self, row: usize) -> Option<Rect> {
        self.hits
            .log
            .iter()
            .find(|(_, t)| *t == LogTarget::RefsMore(row))
            .or_else(|| {
                self.hits
                    .log
                    .iter()
                    .find(|(_, t)| matches!(t, LogTarget::RefBadge(r, _) if *r == row))
            })
            .or_else(|| {
                self.hits
                    .log
                    .iter()
                    .find(|(_, t)| *t == LogTarget::Row(row))
            })
            .map(|(r, _)| *r)
    }

    /// 关闭完整引用弹窗；原本打开时返回 `true`。
    pub(in crate::app) fn close_log_refs_popover(&mut self) -> bool {
        if self.git.log.refs_popover.take().is_some() {
            self.request_redraw();
            return true;
        }
        false
    }

    /// 处理完整引用弹窗上的鼠标左键点击；返回是否已消费此次点击。
    pub(in crate::app) fn click_log_refs_popover(&mut self, x: f32, y: f32, double: bool) -> bool {
        let Some(popover) = self.git.log.refs_popover.clone() else {
            return false;
        };
        if popover.anchor.contains(x, y) {
            self.git.log.refs_popover = None;
            self.request_redraw();
            return true;
        }
        if !popover.rect.contains(x, y) {
            self.git.log.refs_popover = None;
            self.request_redraw();
            return false;
        }
        let hit = popover
            .hits
            .iter()
            .find(|(rect, _)| rect.contains(x, y))
            .map(|(_, target)| *target);
        let Some(hit) = hit else {
            return true;
        };
        let reference = self
            .log_view()
            .and_then(|v| v.commits.iter().find(|c| c.oid == popover.oid))
            .and_then(|c| {
                let idx = match hit {
                    RefPopoverHit::Row(i) | RefPopoverHit::Copy(i) => i,
                };
                c.labels().get(idx).map(|(r, _)| (*r).clone())
            });
        let Some(reference) = reference else {
            return true;
        };
        match hit {
            RefPopoverHit::Copy(_) => {
                if let Some(name) = reference.name() {
                    self.flash(t!("git-log-copied-ref", name = name));
                    self.set_clipboard(name.to_owned(), false);
                }
            }
            RefPopoverHit::Row(_) if double => {
                self.git.log.refs_popover = None;
                self.checkout_ref(&reference);
            }
            RefPopoverHit::Row(_) => {}
        }
        self.request_redraw();
        true
    }

    /// 滚轮滚动完整引用弹窗；光标在弹窗内时消费该滚动并返回 `true`。
    pub(in crate::app) fn scroll_log_refs_popover(&mut self, x: f32, y: f32, delta_y: f32) -> bool {
        let Some(popover) = &mut self.git.log.refs_popover else {
            return false;
        };
        if !popover.rect.contains(x, y) {
            return false;
        }
        if popover.max_scroll > 0.0 {
            popover.scroll = (popover.scroll - delta_y).clamp(0.0, popover.max_scroll);
            self.request_redraw();
        }
        true
    }
}

/// 返回提交号的前 7 位；不是提交号（分支名、标签名）时原样返回，名字里有汉字也不会被截断在
/// 一个字的中间。
pub(crate) fn short(oid: &str) -> &str {
    if oid.len() > 7 && oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        &oid[..7]
    } else {
        oid
    }
}
