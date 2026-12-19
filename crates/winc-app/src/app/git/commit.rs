//! Git 的提交视图（侧栏）：改动列表、勾选、回滚、储藏、提交信息、提交和修改上一次提交。
//!
//! 视图自上而下是标题行、分支行、说明条（合并、变基暂停时才有）、改动列表、储藏（有储藏时）、
//! 上一次提交（未推送时可撤销），最下面是提交卡片（提交信息 2 至 8 行，「修改上次提交」和「提交
//! ⌄」）。勾选式（默认）分「冲突」「更改」「未跟踪的文件」三组，提交勾选的文件；暂存区视图分
//! 「冲突」「暂存的更改」「更改」三组，提交暂存区的内容。冲突未解决时拒绝提交；选中文件时在预览
//! 标签中打开差异。
//! 绘制在 `view/git/commit.rs`，点击区域见 `commit_hits`。

mod actions;
mod compose;
mod generate;
mod ignore;
mod reformat;
mod strip;
pub(in crate::app) use actions::COMMITTED_SHOWN;
pub(crate) use actions::{PUSH_PREVIEW, PushIntent, PushSource, RollbackTo, SyncState};
pub(crate) use compose::{AUTHOR_COMMITS, OWN_MESSAGES};
pub use ignore::IgnoreKind;
mod history;
mod list;
pub(crate) use history::HISTORY_LIST_KEEP;
pub use history::HistoryTarget;
pub(crate) use history::{CardState, HistoryLine};
pub(crate) use list::CommitOverflow;
mod peek;
pub(crate) use peek::PeekView;
mod stash;
use stash::STASH_GAP;
pub(crate) use stash::StashLine;
pub(crate) use strip::ActionStrip;
mod drawer;
pub(crate) use drawer::*;
mod worktrees;
pub(crate) use worktrees::WorktreeLine;
mod changelists;
mod into;
mod last;
mod menu;
mod others;
mod parts;
mod picks;
pub(crate) use others::{OtherGroup, OtherRow};
mod message;
mod press;
mod staging;
mod state;

use picks::Skip;
use staging::StageJob;
use state::*;
pub(crate) use state::{CommitScope, stages_by_hunk};
pub(in crate::app::git) use state::{NaturalName, only_subdir};

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use cpui_render::Rect;
use winc_editor::DocumentId;
use winc_editor::git::{Entry, Git, Head, LastCommit, Operation, Status};
use winc_i18n::t;
use winit::event::KeyEvent;
use winit::keyboard::{Key, NamedKey};

use super::branch::branch_menu;
use super::unusable;
use crate::app::input::context_menu::{MenuButton, MenuCommand, MenuTarget, menu_below};
use crate::app::{AlertButton, App, Focus, GitAnchor, UserEvent};
use crate::field::TextField;
use crate::theme::{BUTTON_GAP, SIDEBAR_GAP, SIDEBAR_HEADER, SIDEBAR_LIST_GAP};

/// 列表一行的高度（逻辑像素），取侧栏列表统一的行高。
pub(crate) const COMMIT_ROW: f32 = 24.0;
/// 标题行上工具按钮的边长（逻辑像素），与 `BUTTON_SMALL` 同高。
const TOOL: f32 = 24.0;
/// 提交卡片底行的高度（逻辑像素）：提交按钮一行，与 `BUTTON_SMALL` 同高。
const FOOTER_H: f32 = 24.0;
/// 提交卡片里「修改上次提交」一行的高度（逻辑像素）：边长 12 的勾选框上下各留 3。
const AMEND_H: f32 = 18.0;
/// 「修改上次提交」一行离卡片上沿的距离（逻辑像素）：勾选框到上沿、左沿的距离同为 7。
const AMEND_TOP: f32 = 4.0;
/// 提交卡片里「修改上次提交」一行、按钮一行与卡片边缘的距离（逻辑像素）。
///
/// 取 6：按钮、勾选框的左边与信息文字的左边（`MESSAGE_PAD` 加行高里字形左右的空白，约 5.5）
/// 对齐，按钮也不贴着卡片的边。
const CARD_INSET: f32 = 6.0;
/// 提交信息与下面按钮一行之间的距离（逻辑像素）。
///
/// 取 6：文字最后一行到按钮的空隙约 11，按钮不贴着文字。
const FOOTER_GAP: f32 = 6.0;
/// 提交按钮文字两侧的留白（逻辑像素）。
///
/// 按钮 24 高，比对话框里 28 高的按钮（文字两侧留 14）小一号，留白随之取 10。
const BUTTON_PAD: f32 = 10.0;
/// 提交信息框最少显示的行数（行）。
///
/// 取 2：只有一行时底行的按钮比信息本身还高，看起来像一个按钮而不是写信息的地方。
const MESSAGE_MIN_LINES: usize = 2;
/// 说明条的高度（逻辑像素）；说明条在合并、变基暂停时显示于提交信息上方。
const BANNER_H: f32 = 28.0;
/// 视图底部「上一次提交」那一栏的高度（逻辑像素），上沿是一条分隔线。
///
/// 取 `BANNER_H`，两处单行栏等高。
const UNDO_H: f32 = 28.0;
/// Git 上下文一行的高度（逻辑像素），与行内的按钮同高（`BUTTON_SMALL`）。
const CONTEXT_ROW: f32 = 24.0;
/// 说明条右端「中止」按钮的宽度（逻辑像素）。
///
/// 40 为「中止」两个字加左右各 8 像素的留白。
const BANNER_ABORT_W: f32 = 40.0;
/// 拆分按钮右边下拉箭头那一段的宽度（逻辑像素），与 `TOGGLE_W` 同宽：两个字符宽的图标。
const BUTTON_MENU_W: f32 = 26.0;
/// 并排的「提交」「提交并推送…」和下拉箭头之间的间隔（逻辑像素）。
const PUSH_GAP: f32 = 4.0;

/// 「上一次提交」那一栏里「撤销」文字两侧的留白（逻辑像素），与悬停底色的圆角相当。
const UNDO_PAD: f32 = 6.0;
/// 提交卡片、说明条左右的边距（逻辑像素），和标题行的项目名、右端按钮对齐；卡片离视图底边
/// 也取该值。
const MARGIN: f32 = 8.0;
/// 提交信息中一行的高度（逻辑像素），取多行输入框统一的行高。
pub(crate) const MESSAGE_LINE: f32 = 20.0;
/// 提交信息框内文字行与上下边框之间的留白（逻辑像素），与行数无关。
///
/// 取 2：单行时框高 24，与搜索框同高。左右留白另加行高中字形上下的空白，使文字
/// 与边框的可见间距四边相等。
pub(crate) const MESSAGE_PAD: f32 = 2.0;
/// 提交信息框最多显示的行数（行），再多就在框内滚动。
///
/// 取 8：不再挤占下面列表的高度。
const MESSAGE_MAX_LINES: usize = 8;
/// 窗口很矮时，列表至少留下的高度（逻辑像素）。
///
/// 72 为三行列表（每行 24）的高度，仍能看出列表里有几项。
const LIST_MIN: f32 = 72.0;

/// 绘制时量好的几段文字的宽度（逻辑像素），供 [`App::commit_parts`] 排版：布局时不量文字。
///
/// 第一次绘制之前都是 0，按钮按最窄排；绘制时先量好再排版，同一帧里就用上了。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CommitLabels {
    /// 「修改上次提交」：勾选框连同后面的文字。
    pub amend: f32,
    /// 提交按钮上的文字，连同前面的对勾。
    pub button: f32,
    /// 「上一次提交」那一栏的「撤销」。
    pub undo: f32,
    /// 「提交并推送…」按钮上的文字。
    pub push: f32,
}

/// 改动列表里一行名字的过渡状态的键（见 `TreeLabels`）：滚动、展开收起前后不变。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CommitName {
    /// 一个目录：同一个目录可以同时出现在几组里，连同组区分。
    Dir(CommitGroup, PathBuf),
    /// 一个文件：所在的组和 `Status::entries` 里的路径。
    File(Option<CommitGroup>, PathBuf),
}

/// 改动列表里的一组。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommitGroup {
    /// 暂存区视图中为未暂存的更改（含未跟踪的文件），勾选式下为已跟踪文件的默认列表，默认勾选。
    Changes,
    /// 合并、拣选、变基时有冲突的文件。
    ///
    /// 冲突须先于其他改动处理，因此单独成组并排在最上方，不与普通改动混排。
    Conflicts,
    /// 未跟踪的文件，仅勾选式下有；默认不勾选，勾选后随提交加入仓库。
    Untracked,
    /// 暂存区中有内容的文件；只在暂存区视图中有。只暂存了一部分的文件同时列在「更改」一组。
    Staged,
    /// 用户自定义的本地变更列表（仅勾选式下有），以仓库内稳定编号标识。
    Custom(u32),
}

impl CommitGroup {
    /// 内置组的默认标题；自定义列表请使用 [`CommitState::group_title`]。
    pub fn title(self) -> &'static str {
        match self {
            CommitGroup::Changes | CommitGroup::Custom(_) => t!("git-commit-group-changes"),
            CommitGroup::Conflicts => t!("git-commit-group-conflicts"),
            CommitGroup::Untracked => t!("git-commit-group-untracked"),
            CommitGroup::Staged => t!("git-commit-group-staged"),
        }
    }

    /// 无自定义列表上下文时判断 `entry` 是否属于内置组；有自定义列表时请用 [`CommitState::group_holds`]。
    pub fn holds(self, entry: &Entry, staging: bool) -> bool {
        let plain = !entry.conflicted();
        match self {
            CommitGroup::Conflicts => entry.conflicted(),
            CommitGroup::Staged => staging && plain && entry.staged.is_some(),
            CommitGroup::Changes if staging => plain && entry.unstaged.is_some(),
            CommitGroup::Changes => plain && !entry.untracked(),
            CommitGroup::Untracked => !staging && plain && entry.untracked(),
            CommitGroup::Custom(_) => false,
        }
    }
}

/// 列表里的一行。
///
/// 组下面按目录排成树：先是目录，再是文件，各自按名字排；只有一个子目录、没有文件的几级合成
/// 一行（「src/core」）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitRow {
    /// 组的标题行。
    Group(CommitGroup),
    /// 一个目录：所在的组、目录（相对仓库根目录）、显示的名字（合起来的几级）、缩进的层数
    /// （组下面第一层是 0）。
    Dir {
        group: CommitGroup,
        dir: PathBuf,
        label: String,
        depth: usize,
    },
    /// 一个文件：它在 `Status::entries` 里的下标、缩进的层数。
    File { index: usize, depth: usize },
}

impl CommitRow {
    /// 这一行在树里的层级：组是 0，组下面第一层（目录、文件）是 1，依此类推。
    ///
    /// 固定在列表顶部的行按它排：第 n 层固定在顶部往下第 n 行。
    pub fn level(&self) -> usize {
        match self {
            CommitRow::Group(_) => 0,
            CommitRow::Dir { depth, .. } | CommitRow::File { depth, .. } => depth + 1,
        }
    }

    /// 是不是能装别的行的（组、目录）。
    fn is_container(&self) -> bool {
        !matches!(self, CommitRow::File { .. })
    }
}

/// 排好的改动列表：各行，和每组、每个目录下面有哪些文件（画勾选框、点勾选框时用，不必每行
/// 把所有改动翻一遍）。
///
/// 按状态和收起、平铺的样子排一次，缓存到它们变了为止（见 [`App::commit_rows`]）；解引用成
/// 各行。
#[derive(Debug, Default)]
pub(crate) struct CommitRows {
    rows: Vec<CommitRow>,
    /// 各组、各目录下面的文件（`Status::entries` 的下标）：一组、一个目录（收起的也算）下面的
    /// 文件在这里连成一段，它里面的目录是其中的一小段。
    members: Vec<usize>,
    /// 各组标题行的行号和组，按行的顺序。
    heads: Vec<(usize, CommitGroup)>,
    /// 每个文件在各组里的行号，按 `Status::entries` 的下标排；所在的组或目录收起时不记录。
    file_rows: Vec<Vec<(CommitGroup, usize)>>,
    /// 每组的文件在 `members` 里的那一段，按组的显示顺序排列。
    groups: Vec<(CommitGroup, Range<usize>)>,
    /// 列表里每个目录行的文件在 `members` 里的那一段：键是 `(组, 相对仓库根目录的目录)`。
    dirs: HashMap<(CommitGroup, PathBuf), Range<usize>>,
    /// 组、目录行的勾选框（见 [`CommitRows::members_state`]）：（勾选的版本，按那一段在
    /// `members` 里的位置记下的结果）。
    states: RefCell<MemberStates>,
}

/// [`CommitRows::members_state`] 的缓存：勾选的版本，以及按那一段在 `members` 里的
/// （起点，长度）记下的勾选状态。
type MemberStates = (u64, HashMap<(usize, usize), Option<bool>>);

impl CommitRows {
    /// 列表里的全部文件：（所在的组，`Status::entries` 的下标），按组的顺序、组内按列表中的
    /// 顺序；收起的组和目录里的文件也在内。两组都有内容的文件出现两次。
    pub(crate) fn files(&self) -> impl Iterator<Item = (CommitGroup, usize)> + '_ {
        self.groups.iter().flat_map(move |(group, range)| {
            let group = *group;
            self.members[range.clone()]
                .iter()
                .map(move |&index| (group, index))
        })
    }

    /// 返回第 `row` 行所在的组：该行或它之前最近的组标题行；没有这一行时为 `None`。
    pub fn group_of(&self, row: usize) -> Option<CommitGroup> {
        if row >= self.rows.len() {
            return None;
        }
        let at = self.heads.partition_point(|&(head, _)| head <= row);
        at.checked_sub(1).map(|i| self.heads[i].1)
    }

    /// 组 `group` 里的文件（`Status::entries` 的下标）。
    pub fn group(&self, group: CommitGroup) -> &[usize] {
        self.groups
            .iter()
            .find(|(g, _)| *g == group)
            .map_or(&[], |(_, range)| &self.members[range.clone()])
    }

    /// 组 `group` 里目录 `dir`（相对仓库根目录）下面的文件；列表里没有这个目录行时为空。
    pub fn dir(&self, group: CommitGroup, dir: &Path) -> &[usize] {
        self.dirs
            .get(&(group, dir.to_path_buf()))
            .map_or(&[], |r| &self.members[r.clone()])
    }

    /// `members`（本表的 [`Self::group`]、[`Self::dir`] 给出的一段）的勾选状态，含义同
    /// [`CommitState::members_state`]；`checks` 是勾选的版本（[`CommitState::checks`]）。
    ///
    /// 组、目录下面可能有上万个文件，每帧都要画它们的勾选框：按位置记下结果，勾选变了、或者
    /// 重新排了各行（换成另一张表）时才重新算。
    pub fn members_state(
        &self,
        members: &[usize],
        checks: u64,
        compute: impl FnOnce() -> Option<bool>,
    ) -> Option<bool> {
        if members.is_empty() {
            return compute();
        }
        let offset = (members.as_ptr() as usize - self.members.as_ptr() as usize)
            / std::mem::size_of::<usize>();
        let mut states = self.states.borrow_mut();
        if states.0 != checks {
            *states = (checks, HashMap::new());
        }
        *states
            .1
            .entry((offset, members.len()))
            .or_insert_with(compute)
    }

    /// 排组 `group` 的标题行。
    fn push_group(&mut self, group: CommitGroup) {
        self.heads.push((self.rows.len(), group));
        self.rows.push(CommitRow::Group(group));
    }

    /// 排下一层已经排好序的文件 `files`（下标、相对路径）：每个一行，深 `depth` 层。
    fn push_files(&mut self, files: &[(usize, &Path)], group: CommitGroup, depth: usize) {
        self.members.extend(files.iter().map(|&(index, _)| index));
        for &(index, _) in files {
            if self.file_rows.len() <= index {
                self.file_rows.resize_with(index + 1, Vec::new);
            }
            self.file_rows[index].push((group, self.rows.len()));
            self.rows.push(CommitRow::File { index, depth });
        }
    }
}

impl Deref for CommitRows {
    type Target = [CommitRow];

    fn deref(&self) -> &[CommitRow] {
        &self.rows
    }
}

/// 列表滚动时固定在顶部的一行。
///
/// 已滚出视口的行所属的组和各级目录逐层固定在顶部，下一组或下一个目录到达时将其向上推出。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CommitSticky {
    /// 它在列表各行（[`App::commit_rows`]）里的下标。
    pub row: usize,
    /// 第几层，固定在列表顶部往下第几行。
    pub level: usize,
    /// 画在哪里（被推上去时比固定的位置高）。
    pub rect: Rect,
}

/// 固定在列表顶部的最大层数（层）。
///
/// 取 5：目录再深时固定的行已经占掉大半个列表。
const STICKY_MAX: usize = 5;

/// 组、目录展开或收起的动画。
///
/// 子行从父行下方逐渐显示或收回，其后的各行随之移动。
/// 刷新前后的状态 `old`、`new` 里改动的文件或者它们的状态（改了、新增、删除……）是否不同：只是
/// 文件内容变了（保存）时相同。
pub(crate) fn entries_changed(old: &Status, new: &Status) -> bool {
    old.entries.len() != new.entries.len()
        || (old.entries.iter().zip(&new.entries))
            .any(|(a, b)| a.path != b.path || a.shown() != b.shown())
}

/// 刷新以后改动列表的过渡：离开的行（提交了、回滚了）原地淡出，新出现的行淡入，留下的行从原来
/// 的位置移到新位置；列表空了或者从空变成有时，空状态同时淡入、淡出。
///
/// 离开的行在新的状态里已经没有了，按刷新前的状态和各行绘制。
pub(crate) struct CommitShift {
    /// 刷新前的仓库状态。
    pub status: Status,
    /// 刷新前的各行。
    pub rows: Rc<CommitRows>,
    /// 刷新前列表滚动的距离（逻辑像素）。
    pub scroll: f32,
    pub clock: crate::app::animation::Clock,
}

#[derive(Debug, Clone)]
pub(crate) struct CommitMotion {
    /// 动画期间画的各行：展开时是展开以后的，收起时是收起之前的。
    pub rows: Rc<CommitRows>,
    /// 开始动画时的 [`App::commit_rows_version`]：`rows` 引用当时仓库状态中的下标。
    pub version: (u64, u64),
    /// 展开或收起的组、目录在 `rows` 里的下标。
    pub parent: usize,
    /// 露出或收回的行数。
    pub count: usize,
    /// 是展开；`false` 是收起。
    pub expanding: bool,
    /// 这一段动画的时钟。
    pub(in crate::app) clock: crate::app::Clock,
}

impl CommitMotion {
    /// 子行在 `rows` 里的范围 `[起, 止)`。
    pub fn block(&self) -> (usize, usize) {
        (self.parent + 1, self.parent + 1 + self.count)
    }

    /// 还没露出来的子行占的高度（逻辑像素）：下面的行往上收该距离。
    pub fn hidden(&self) -> f32 {
        let eased = self.clock.progress();
        let reveal = if self.expanding { eased } else { 1.0 - eased };
        (1.0 - reveal) * self.count as f32 * COMMIT_ROW
    }
}

/// 多仓库时某个仓库一节或其中一组的展开、收起动画。动画期间按行数较多的状态画；其他仓库的
/// 子行位置不动，只露出已露出的一段，下面的行随之移动；当前仓库一节则是改动列表的高度随之变化。
#[derive(Debug, Clone)]
pub(crate) struct FoldMotion {
    /// 动画期间画的各行：展开时是展开以后的，收起时是收起之前的。
    pub rows: Vec<OtherRow>,
    /// 展开或收起的标题行在 `rows` 里的下标。
    pub parent: usize,
    /// 露出或收回的行数；当前仓库一节为 0，收回的是它的改动列表。
    pub count: usize,
    /// 露出或收回的总高度（逻辑像素）。
    pub height: f32,
    /// 是展开；`false` 是收起。
    pub expanding: bool,
    /// 这一段动画的时钟。
    pub(in crate::app) clock: crate::app::Clock,
}

impl FoldMotion {
    /// 已露出的比例：0 是完全收起，1 是完全展开。
    pub fn reveal(&self) -> f32 {
        let eased = self.clock.progress();
        if self.expanding { eased } else { 1.0 - eased }
    }

    /// 还没露出来的高度（逻辑像素）。
    pub fn hidden(&self) -> f32 {
        (1.0 - self.reveal()) * self.height
    }
}

/// 提交视图头部的两个页签（仿 Forge GitViewTabs）：提交工作区改动、或只看贮藏。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommitTab {
    Commit,
    Stash,
}

/// 提交视图里可以点的地方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitTarget {
    /// 头部页签「提交」。
    TabCommit,
    /// 头部页签「贮藏」。
    TabStash,
    /// 标题行的「Git 日志」：打开日志标签。
    Log,
    /// 标题行的「刷新」：重新读取状态和分支，读取期间图标旋转。
    Refresh,
    /// 标题行的「全部折叠」：折叠所有展开的仓库、分组和目录。
    CollapseAll,
    /// 标题行的「⋯」：弹出同步、储藏、远程仓库和显示方式的菜单。
    More,
    /// 与提交按钮并排的「提交并推送…」：确认后提交并推送。
    CommitPush,
    /// 暂存区视图中文件行行尾的「＋」（第二项为真）或「−」：暂存或取消暂存第几个文件。
    StageFile(usize, bool),
    /// 暂存区视图中组标题行尾的「＋」或「−」：暂存这一组的全部文件，「已暂存的更改」一组是
    /// 全部取消暂存。
    GroupStage(CommitGroup),
    /// 暂存区视图中目录行尾的「＋」（第二项为真）或「−」：暂存或取消暂存这个目录下的全部
    /// 文件；第一项同 [`CommitTarget::Dir`]。
    DirStage(usize, bool),
    /// 另一个仓库的标题行（它在仓库列表中的下标）：切换到该仓库。
    OtherRepository(usize),
    /// 另一个仓库中的文件（仓库的下标，文件在其状态各项中的下标）：切换过去并选中该文件。
    OtherFile(usize, usize),
    /// 另一个仓库标题行上的分支：切换到该仓库并展开它的分支选择面板。
    OtherBranch(usize),
    /// 打开的目录不是仓库时的「初始化仓库」。
    InitRepository,
    /// 打开的目录不是仓库时的「克隆仓库…」。
    CloneRepository,
    /// 勾选式下另一个仓库标题行的勾选框：勾上或取消该仓库的全部文件。
    OtherGroupCheck(usize),
    /// 勾选式下另一个仓库中文件的勾选框（仓库的下标，文件的下标）。
    OtherCheck(usize, usize),
    /// 暂存区视图中另一个仓库已暂存的文件（仓库的下标，文件的下标）：切换过去并选中该文件。
    OtherStagedFile(usize, usize),
    /// 暂存区视图中另一个仓库文件行行尾的「＋」（第三项为真）或「−」：暂存或取消暂存该文件。
    OtherStage(usize, usize, bool),
    /// 另一个仓库里的一组的标题行（仓库的下标，组）：折叠或展开这一组；暂存区视图中悬停时行尾
    /// 显示暂存、取消暂存整组的按钮。
    OtherGroup(usize, others::OtherGroup),
    /// 其他仓库更改树的目录行，在 `commit_other_rows` 中的下标。
    OtherDir(usize),
    /// 勾选式下另一个仓库里一组标题的勾选框：勾上或取消这一组的全部文件。
    OtherGroupFiles(usize, others::OtherGroup),
    /// 另一个仓库标题行左端的折叠箭头：折叠或展开这个仓库的一节。
    OtherFold(usize),
    /// 多仓库时当前仓库的标题行：点击不做任何操作。
    CurrentRepository,
    /// 多仓库时当前仓库标题行左端的折叠箭头：折叠或展开它的一节。
    CurrentFold,
    /// 多仓库时当前仓库标题行上的分支：展开分支选择面板。
    CurrentBranch,
    /// 多仓库时「没有更改的仓库」一组的标题行：展开或收起这一组。
    QuietRepositories,
    /// 勾选式下当前仓库标题行的勾选框：勾上或取消当前仓库的全部文件。
    CurrentCheck,
    /// 暂存区视图中另一个仓库分组行行尾的「＋」（第二项为真）或「−」：暂存或取消暂存整组。
    OtherGroupStage(usize, bool),
    /// 组标题行：收起或展开。
    Group(CommitGroup),
    /// 组标题的勾选框：整组勾上或取消。
    GroupCheck(CommitGroup),
    /// 组标题上的回滚按钮：回滚这一组的全部文件，暂存区视图中回滚到暂存区。
    GroupRevert(CommitGroup),
    /// 提交历史一组中的位置。
    History(HistoryTarget),
    /// 储藏一组的标题：收起或展开。
    Stashes,
    /// 删除储藏组中的全部条目。
    StashDropAll,
    /// 第几条储藏（`GitState::stashes` 的下标）那一行：在预览标签里看它的改动。
    Stash(usize),
    /// 正在查看的储藏下面列出的一个文件（`PeekView::files` 的下标）：在预览标签里看它。
    StashFile(usize),
    /// 悬停储藏那一行时右端的「应用」。
    StashApply(usize),
    /// 悬停储藏那一行时右端的「⋯」：应用、应用并删除、删除。
    StashMenu(usize),
    /// 储藏太多时最后一行的「还有 N 条」：弹出全部储藏的菜单。
    StashMore,
    /// 工作树一组的标题：收起或展开。
    Worktrees,
    /// 悬停工作树一组的标题时右端的「新建工作树」。
    WorktreeNew,
    /// 第几个工作树（[`App::worktree_places`] 的下标）那一行：打开该工作树。
    WorktreeRow(usize),
    /// 悬停工作树一行时右端的「⋯」，参数同 [`CommitTarget::WorktreeRow`]。
    WorktreeMenu(usize),
    /// 工作树太多时最后一行的「另有 N 个工作树」：展开工作树选择器。
    WorktreeMore,
    /// 目录那一行：收起或展开。
    ///
    /// 参数是它在绘制时的行号（[`App::commit_rows`] 的下标）。
    Dir(usize),
    /// 目录的勾选框：目录下的文件全部勾上或取消。
    ///
    /// 参数同 [`CommitTarget::Dir`]。
    DirCheck(usize),
    /// 文件的勾选框，参数是 `Status::entries` 的下标。
    Check(usize),
    /// 文件那一行：选中并预览差异；双击打开文件。
    File(usize),
    /// 悬停文件行时右端的「打开文件」按钮，参数同 [`CommitTarget::File`]。
    OpenFile(usize),
    /// 悬停文件行时右端的「回滚」按钮，参数同 [`CommitTarget::File`]。
    RevertFile(usize),
    /// 悬停目录行时右端的「回滚」：回滚该目录下的全部文件；参数同 [`CommitTarget::Dir`]。
    DirRevert(usize),
    /// 另一个仓库中文件行右端的「打开文件」（仓库的下标，文件在其状态各项中的下标）。
    OtherOpen(usize, usize),
    /// 另一个仓库中文件行右端的「回滚」，参数同 [`CommitTarget::OtherOpen`]。
    OtherRevert(usize, usize),
    /// 另一个仓库里一组的标题行右端的「回滚」：回滚这一组的全部文件。
    OtherGroupRevert(usize, others::OtherGroup),
    /// 其他仓库更改树的目录行右端的「回滚」，参数同 [`CommitTarget::OtherDir`]。
    OtherDirRevert(usize),
    /// 其他仓库更改树的目录行右端的「＋」（第二项为真）或「−」：暂存或取消暂存目录下的全部
    /// 文件；第一项同 [`CommitTarget::OtherDir`]。
    OtherDirStage(usize, bool),
    /// Git 上下文一行的仓库按钮（打开的目录中有多个仓库时才有）：展开仓库选择器。
    Location,
    /// Git 上下文的分支行：展开分支选择器。
    Branch,
    /// 分支行右端的同步控件：同步、发布或获取，见 [`App::git_sync`]。
    Sync,
    /// 提交卡片底行的「生成提交信息」：用设置的模型生成；生成期间再次点击即取消。
    Generate,
    /// 拆分按钮左边的「提交」。
    Commit,
    /// 拆分按钮右边的下拉箭头：弹「提交并推送」；卡片太窄、放不下勾选框时还有「修改上一次
    /// 提交」。
    CommitMenu,
    /// 提交卡片底行左边的「修改上次提交」勾选框和文字。
    Amend,
    /// 没有更改时空状态下面的按钮：推送、拉取或发布，见 [`App::git_sync`]。
    NextStep,
    /// 「上一次提交」那一栏的「撤销」。
    Undo,
    /// 「上一次提交」那一栏的「⋯」。
    LastCommit,
    /// 合并、变基暂停时说明条右端的「中止」按钮。
    Abort,
    /// 固定在列表顶部的组或目录：列表先滚到它真正那一行停在固定的位置（画面不动），再收起或
    /// 展开。
    ///
    /// 参数是它在各行里的下标和固定在第几层。
    Sticky(usize, usize),
}

/// 提交视图各组里文件的排序方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CommitSort {
    /// 按路径：同一个目录的文件排在一起。
    #[default]
    Path,
    /// 按文件名，不看所在的目录。
    Name,
    /// 按更改的类型（状态字母），同一类型内按路径。
    Status,
}

impl CommitSort {
    /// 全部排序方式，顺序就是菜单里的顺序。
    pub const ALL: [CommitSort; 3] = [CommitSort::Path, CommitSort::Name, CommitSort::Status];

    /// 记在状态文件里的写法；按路径是默认，记作空串。
    pub fn key(self) -> &'static str {
        match self {
            CommitSort::Path => "",
            CommitSort::Name => "name",
            CommitSort::Status => "status",
        }
    }

    /// 从状态文件里的写法读出；认不出的按路径。
    pub fn from_key(key: &str) -> CommitSort {
        let known = CommitSort::ALL.into_iter().find(|sort| sort.key() == key);
        known.unwrap_or_default()
    }
}

/// 提交视图的几何。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct CommitParts {
    /// 标题行（左边是项目和分支的上下文栏，右端是工具按钮）。
    pub header: Rect,
    /// 标题行右端的「Git 日志」「刷新」「全部折叠」「⋯」四个按钮。
    pub tools: [(Rect, CommitTarget); 4],
    /// 合并、变基等操作暂停时改动列表上方的说明条及其右端的「中止」按钮。
    ///
    /// 没有进行中的操作时为 `None`。
    pub banner: Option<(Rect, Rect)>,
    /// 视图底部的提交卡片：提交信息和底行的勾选框、按钮都在里面。
    ///
    /// 不显示（见 [`App::commit_compose_shown`]）时为 `None`，下面几项都是空矩形。
    pub card: Option<Rect>,
    /// 提交信息区的外框，在卡片的上部。
    pub message: Rect,
    /// 框高过渡结束后提交信息区的外框；文字按它排版，过渡途中只绘制在 `message` 之内。
    pub message_settled: Rect,
    /// 卡片底行左边的「修改上次提交」勾选框和文字；卡片太窄时收进按钮的菜单，为 `None`。
    pub amend: Option<Rect>,
    /// 拆分按钮左边的「提交」。
    pub commit: Rect,
    /// 拆分按钮右边的下拉箭头。
    pub commit_menu: Rect,
    /// 下拉箭头左侧的「生成提交信息」；未开启「AI 生成提交信息」或底行空间不足时为 `None`。
    pub generate: Option<Rect>,
    /// 与提交按钮并排的「提交并推送…」按钮；底行放不下、或者这时不能推送时为 `None`，推送在
    /// 下拉菜单中。
    pub push: Option<Rect>,
    /// 位置选择面板对着的区域：标题行里内容的范围；只有一个位置时没有。
    pub location: Option<Rect>,
    /// 分支行。
    pub branch: Rect,
    /// 「上一次提交」那一栏（整个侧栏宽，在视图底部或提交卡片上面）及其右端的「撤销」「⋯」两个
    /// 按钮。
    ///
    /// 上一次提交不能撤销（已经推送、不在分支上、有进行中的操作）时为 `None`。
    pub undo: Option<(Rect, Rect, Rect)>,
    /// 储藏一组（整个侧栏宽，上沿一条分隔线），在改动列表下面；没有储藏时为 `None`。
    pub stashes: Option<Rect>,
    /// 工作树一组，在改动列表和储藏之间；当前仓库只有一个工作树时为 `None`。
    pub worktrees: Option<Rect>,
    /// 提交历史一组，在改动列表和工作树之间；仓库没有提交时为 `None`。
    pub history: Option<Rect>,
    /// 改动列表。
    pub list: Rect,
}

/// 后台交回来的结果。
enum Outcome {
    /// 提交完成：新提交的提交号，或者失败的原因。
    ///
    /// 第二项是提交的信息，第三项是在哪个仓库里提交的。
    Committed(Result<String, String>, String, PathBuf),
    /// 取到了上一次提交的信息（打开「修改上一次提交」时）。
    LastMessage(String),
    /// 取到了 `HEAD` 指向的提交（`HEAD` 变了以后），第二项是在哪个仓库里取的。
    Last(Option<LastCommit>, PathBuf),
    /// 撤销上一次提交完成：成功或失败的原因、撤销的提交、在哪个仓库里撤销的。
    Undone(Result<(), String>, LastCommit, PathBuf),
    /// 回滚完成：回滚的文件数，或者失败的原因；在哪个仓库里回滚的；其中只放弃了勾上的改动的
    /// 文件，成功后取消勾选。
    RolledBack(Result<usize, String>, PathBuf, Vec<PathBuf>),
    /// 取回了一条储藏或一个提交改动的文件：请求序号（`peek_request`）、提交号、名字。
    PeekFiles(u64, String, String, peek::PeekFiles),
    /// 写入暂存区的一步操作完成，或者失败的原因；在哪个仓库里进行的。
    Staged(Result<(), String>, PathBuf),
    /// 提交前检查完了新增的内容：其中 TODO、FIXME 的处数，在哪个仓库里检查的。
    TodoChecked(usize, PathBuf),
    /// 提交前的修复和格式化做完了：改动了几个文件、几个没能整理，做了哪几步，在哪个仓库里进行的。
    Reformatted(usize, usize, Vec<winc_editor::format::Task>, PathBuf),
    /// 写入其他仓库暂存区的一步操作完成，或者失败的原因。
    OtherStaged(Result<(), String>),
    /// 读到了文件在暂存区中的内容：仓库、文件、发出读取时暂存区的版本、内容（不是文本时为
    /// `None`）。
    IndexText(PathBuf, PathBuf, u64, Option<String>),
    /// 生成的编号和结果。失败时带有原因，以及是否提示证书设置。
    Generated(u64, Result<String, (String, bool)>),
    /// 提交历史读取完成。
    History(history::HistoryOutcome),
    /// 准备好了储藏或提交里一个文件的差异：请求序号、标签的标题，或者失败的原因。
    PeekDiff(
        u64,
        String,
        Result<Box<winc_editor::diff_view::DiffView>, String>,
    ),
}

/// 排好的各行的缓存键：排它时的（`GitState::generation`、`CommitState::layout`）。
type RowsKey = (u64, u64);

/// 提交视图底部随内容出现、消失的一块（提交卡片、上一次提交）：上一帧的状态和过渡。
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Slide {
    /// 上一帧是否显示；还没读到仓库状态时为 `None`。
    shown: Option<bool>,
    /// 起始露出比例（0–1）与时钟；不在过渡中时为 `None`。
    pub(crate) motion: Option<(f32, crate::app::animation::Clock)>,
}

impl Slide {
    /// 露出的比例：0 表示完全收起，1 表示完全露出；`present` 是本帧该不该显示，过渡途中跟着时钟。
    pub(crate) fn share(&self, present: bool) -> f32 {
        let target = f32::from(u8::from(present));
        (self.motion).map_or(target, |(from, clock)| clock.between(from, target))
    }

    /// 本帧该不该显示（`present`，`None` 表示还没读到仓库状态）是否和上一帧不同。
    fn changes(&self, present: Option<bool>) -> bool {
        matches!((self.shown, present), (Some(last), Some(now)) if last != now)
    }

    /// 与上一帧比较，变了时从当时露出的比例往另一端过渡：中途反向时不跳。`present` 为 `None`
    /// 时只记下；`clock` 为 `None` 时直接到终态。
    fn track(&mut self, present: Option<bool>, clock: Option<crate::app::animation::Clock>) {
        if !self.changes(present) {
            self.shown = present;
            return;
        }
        let before = f32::from(u8::from(self.shown == Some(true)));
        let from = (self.motion).map_or(before, |(from, c)| c.between(from, before));
        self.shown = present;
        self.motion = clock.map(|clock| (from, clock));
    }
}

/// 提交视图的状态。
pub(crate) struct CommitState {
    /// 提交信息，可以多行。
    pub message: TextField,
    /// 提交信息折行以后有几行（绘制前按框的宽度量出来），框的高度跟着它长。
    pub message_lines: usize,
    /// 行数变化后框高过渡的起始高度（逻辑像素）与时钟；不在过渡中时为 `None`。
    pub message_motion: Option<(f32, crate::app::animation::Clock)>,
    /// 提交按钮宽度变化（文字变了，例如按住 ⌥ 换成「提交并推送」）时过渡的起始宽度（逻辑像素，
    /// 连同下拉箭头）与时钟；不在过渡中时为 `None`。
    pub button_motion: Option<(f32, crate::app::animation::Clock)>,
    /// 提交卡片滑进、滑出（见 [`App::track_commit_bars`]）。
    pub(crate) card: Slide,
    /// 「上一次提交」那一栏拉开、收起。
    pub(crate) undo: Slide,
    /// 最近一帧画的上一次提交：栏收起途中（已经推送、撤销）仍然显示它。
    undo_drawn: Option<LastCommit>,
    /// 是否修改上一次提交。
    pub amend: bool,
    /// 提交以后并入的历史提交（「修正到此提交」「压缩到此提交」）。
    pub(crate) into: Option<super::rewrite::Autosquash>,
    /// 打开「修改上一次提交」之前由用户填写的提交信息，关闭该模式时恢复。
    draft: Option<String>,
    /// 各位置写了一半的提交信息：切换仓库、工作树时不丢。
    drafts: HashMap<PathBuf, String>,
    /// 是否显示暂存区：为真时各项的状态取自暂存区，列表分出「暂存的更改」一组；为假（默认）
    /// 时是勾选式，勾选记在下面几项中，提交时才写入暂存区。
    staging: bool,
    /// 勾选式下的勾选，提交时才写入暂存区。
    picks: picks::Checks,
    /// 各仓库的自定义本地变更列表与持久化勾选状态（键为仓库根目录）。
    pub(in crate::app::git) changelists: HashMap<PathBuf, winc_config::RepoChangelists>,
    /// 各仓库上次状态中已见的已跟踪非冲突文件（相对路径），用于把新出现的改动自动归入活动列表。
    seen_tracked: HashMap<PathBuf, HashSet<PathBuf>>,
    /// 本次勾选式提交正在提交的路径列表，提交成功后据此清理对应记录而不影响其他未勾选列表。
    committed_paths: Vec<PathBuf>,
    /// 变更列表中正在拖动的文件（仅勾选式且存在自定义列表时启用）。
    pub(crate) drag: Option<changelists::CommitDrag>,
    /// 勾选式下在其他仓库中勾上的文件：提交时连同当前仓库勾上的文件，各自提交到所在的仓库。
    /// 其他仓库的文件默认都不勾。
    other_checked: HashSet<PathBuf>,
    /// 其他仓库中勾上的文件里取消勾选的各处改动（换仓库时由当前仓库带过来）：这些文件只提交
    /// 其余的改动。
    other_skipped: HashMap<PathBuf, Vec<Skip>>,
    /// 其他仓库在换仓库那一刻的 `HEAD`：它们的 `HEAD` 变了以后，带过来的按处取消勾选的记录
    /// 作废（与当前仓库的 [`CommitState::head_is`] 相同）。
    other_heads: HashMap<PathBuf, Option<String>>,
    /// 「提交并同步」要先确认强制推送时，一并提交了、确认以后要推送的其他仓库。
    force_others: Vec<PathBuf>,
    /// 这次提交一并写入的其他仓库的根目录：提交成功后据此清掉它们的勾选，「提交并推送」
    /// 「提交并同步」时一并推送。
    committed_with: Vec<PathBuf>,
    /// 这次提交时其他仓库中勾上、暂存了而没有一并提交的文件数（修改上一次提交、该仓库有合并
    /// 或变基进行中）：提交成功后说明。
    others_left: usize,
    /// 刚在多仓库的列表里换到当前仓库，它在其他仓库里的勾选还没有改记成当前仓库的勾选（见
    /// [`App::carry_checks_in`]）。
    pub(in crate::app::git) carry_in: bool,
    /// 多仓库时折叠着的其他仓库（组为 `None`）和其中折叠着的组，按仓库的根目录记。
    other_folds: HashSet<(PathBuf, Option<others::OtherGroup>)>,
    /// 其他仓库更改树中收起的目录：仓库、分组、相对目录。
    other_collapsed_dirs: HashSet<(PathBuf, others::OtherGroup, PathBuf)>,
    /// 「没有更改的仓库」一组是否展开；未选过时为 `None`，见 [`App::quiet_repositories_open`]。
    pub(crate) quiet_open: Option<bool>,
    /// 其他仓库各行的缓存（见 [`App::commit_other_rows`]）。
    other_rows: std::cell::RefCell<Option<(others::OtherRowsKey, Vec<others::OtherRow>)>>,
    /// 上一次见到的 `HEAD`：变化（切换分支、在别处提交）时按处的勾选作废，记下的行号不再对应。
    head: Option<String>,
    /// 等待写入暂存区的操作，按顺序逐个执行（见 [`App::pump_staging`]）。
    staging_queue: VecDeque<StageJob>,
    /// 是否有写入暂存区的操作正在后台执行。
    staging_running: bool,
    /// 提交信息框的输入历史已经放进了状态文件里提交过的信息（见 [`App::seed_message_history`]）。
    history_seeded: bool,
    /// 提交前的 TODO 检查已经通过或确认过，放行下一次提交。
    todo_passed: bool,
    /// 提交前的格式化已经做过，放行下一次提交。
    reformat_passed: bool,
    /// 等待写入其他仓库暂存区的操作：仓库的根目录、暂存还是取消暂存、各个文件。
    other_stage_queue: VecDeque<(PathBuf, bool, Vec<PathBuf>)>,
    /// 是否有写入其他仓库暂存区的操作正在后台执行。
    other_stage_running: bool,
    /// 暂存区写完之后随后提交：按下提交时暂存的操作尚未完成。
    commit_queued: bool,
    /// 下一次提交不运行钩子；提交成功后关闭。
    pub(crate) no_verify: bool,
    /// 正在读取的状态开始于最近一次暂存的操作之前：读到后不采用。
    status_outdated: bool,
    /// 打开着差异的文件在暂存区中的内容。
    index: HashMap<PathBuf, IndexText>,
    /// 暂存区每被界面改动一次加 1：此前发出的读取结果不再采用。
    index_version: u64,
    /// 这次合并（拣选、还原）的提交信息草稿已经填进去过了：用户清空以后不再填。
    pub(super) prefilled: bool,
    /// 当前仓库的提交信息模板（`commit.template`）。
    template: compose::Template,
    /// 收起的组。
    collapsed: HashSet<CommitGroup>,
    /// 平铺显示（不按目录排成树）：每个文件一行，名字后面淡色写所在目录。默认平铺；用标题行的
    /// 切换按钮改成树形。
    flat: bool,
    /// 各组里文件的排序方式；排成树时是每个目录里文件的顺序。
    sort: CommitSort,
    /// 是否把只有一个子目录、没有文件的各级目录合成一行（「src/core」），跟随设置
    /// `compactFolders`。
    compact: bool,
    /// 每一组里收起的目录（相对仓库根目录）。
    collapsed_dirs: HashMap<CommitGroup, HashSet<PathBuf>>,
    /// 收起、平铺的样子每变一次加 1。
    ///
    /// 这些字段只经下面的方法改，和 `GitState::generation` 一起作为排好的各行（`rows`）的
    /// 缓存键。
    layout: u64,
    /// 排好的各行和它的缓存键，见 [`App::commit_rows`]。
    rows: RefCell<Option<(RowsKey, Rc<CommitRows>)>>,
    /// 列表滚动的距离（逻辑像素）。
    pub scroll: f32,
    /// 正在展开或收起的组、目录的动画。
    pub(crate) motion: Option<CommitMotion>,
    /// 正在展开或收起的仓库一节、其他仓库的组的动画。
    pub(crate) fold_motion: Option<FoldMotion>,
    /// 刷新以后各行的过渡；不在过渡中时为 `None`。
    pub(crate) shift: Option<CommitShift>,
    /// 鼠标停着的那一行名字放不下时，这一行写全名（每帧绘制前算，见
    /// `view::commit::commit_overflow`）。
    pub(crate) overflow: Option<CommitOverflow>,
    /// 各行名字随鼠标展开、收回的过渡，和文件树的名字一样。
    pub(crate) names: crate::app::TreeLabels<CommitName>,
    /// 选中的文件；多选时是当前行（键盘从这里移动，预览的是它）。
    pub selected: Option<PathBuf>,
    /// 多选时选中的文件及优先显示选中状态的组。为空时只有 `selected` 算选中。
    marked: HashMap<PathBuf, Option<CommitGroup>>,
    /// 选中的另一个仓库中的文件（仓库的根目录，文件）：预览该文件的差异，不切换当前仓库；与
    /// `selected` 只有一个有值。
    pub(crate) other_selected: Option<(PathBuf, PathBuf)>,
    /// 按 ⇧ 扩展选区的起点。
    anchor: Option<PathBuf>,
    /// 当前行的文件和组，列表重新排列时仍能找到同一行。
    cursor: Option<(PathBuf, CommitGroup)>,
    /// 预览差异的标签；选中别的文件时在该标签里换内容。
    pub(super) preview: Option<DocumentId>,
    /// 是否正在提交或回滚。
    pub busy: bool,
    /// 最近一次成功提交的短提交号及其提示的截止时刻。
    ///
    /// 截止前按钮显示「✓ 已提交 abc1234」。
    pub committed: Option<(String, Instant)>,
    /// 最近一次点标题行「刷新」的时刻：读取结束、图标至少转满一圈之前图标一直转（见
    /// [`App::commit_refreshing`]）。
    pub(crate) refreshed: Option<Instant>,
    /// 绘制时量好的文字宽度，见 [`CommitLabels`]。
    pub(crate) labels: CommitLabels,
    /// 储藏一组的展开状态和高度的过渡，默认收起。
    pub(crate) stashes: Drawer,
    /// 提交视图头部选中的页签。
    pub(crate) tab: CommitTab,
    /// 工作树一组的展开状态和高度的过渡，默认展开。
    pub(crate) worktrees: Drawer,
    /// 提交历史一组。
    pub(crate) history: history::History,
    /// 上一帧绘制时是否已读到仓库的状态：读到之后底部各组的高度变化才过渡。
    pub(crate) sections_known: bool,
    /// 在预览标签 `peek_preview` 里查看的一条储藏或一个提交。
    pub(crate) peek: Option<PeekView>,
    /// `peek` 下面的文件是否已收起：再次点击同一行时在收起与展开之间切换。
    pub(crate) peek_folded: bool,
    /// 储藏和提交历史的预览标签：和改动列表的预览标签分开，那个标签跟着工作区里的文件刷新。
    pub(crate) peek_preview: Option<DocumentId>,
    /// 最近一次查看储藏、提交或其中文件的请求序号；结果到达时不是最近的请求即丢弃。
    pub(crate) peek_request: u64,
    /// 正在询问新增的 TODO 要不要仍然提交：这次提交在等回答。
    todo_asked: bool,
    /// 这次提交暂存全部更改的进度。
    stage_all: StageAll,
    /// 用模型生成提交信息的进度。
    pub(crate) generating: generate::Generating,
    /// 提交成功以后继续推送（「提交并推送」）。
    push_after: bool,
    /// 与 `push_after` 一起：推送改为同步，先拉取上游的新提交再推送（「提交并同步」）。
    sync_after: bool,
    /// `HEAD` 指向的提交，「上一次提交」那一行用。
    pub last: Option<LastCommit>,
    /// `last` 是按哪个 `HEAD` 取的（外层为 `None` 表示还没取过）；`HEAD` 变了重新取。
    last_for: Option<Option<String>>,
    /// 绘制 `commit_hits` 时的状态版本（`GitState::generation`）；之后状态变了，记下的行号就
    /// 对不上了，点击不处理，等下一帧。
    pub(crate) hits_generation: u64,
    results: (Sender<Outcome>, Receiver<Outcome>),
}

impl CommitState {
    /// 放弃「提交以后推送」和暂存全部的进度：这次提交没有开始，或没有成功。
    ///
    /// 推送的意图只属于发起它的那一次提交；留到之后，下一次普通的提交会不经确认就推送。
    pub(super) fn drop_push_intent(&mut self) {
        self.push_after = false;
        self.sync_after = false;
        self.stage_all = StageAll::Unasked;
    }

    /// 是否有一次提交在进行或在等待：后台正在提交或检查、在等暂存写完，或在等用户回答。
    pub(super) fn pending(&self) -> bool {
        let asking = self.todo_asked || self.stage_all == StageAll::Asking;
        self.busy || self.commit_queued || asking
    }

    /// 是否这次提交成功以后继续推送；只有在真实仓库里提交的测试用到，这些测试只在 Unix 上编译。
    #[cfg(all(test, unix))]
    pub(crate) fn pushes_after(&self) -> bool {
        self.push_after
    }

    /// 是否显示暂存区（见 [`CommitState::staging`] 字段）。
    pub(crate) fn staging(&self) -> bool {
        self.staging
    }

    /// 切换到暂存区视图（`on` 为真）或勾选式；两种方式的记录互不相通，切换时勾选回到默认。
    pub(crate) fn set_staging(&mut self, on: bool) {
        if self.staging != on {
            self.staging = on;
            self.reset_checks();
            self.index.clear();
            self.layout += 1;
        }
    }

    /// 清除勾选式下的全部勾选，回到默认（提交完成以后）。
    pub(super) fn reset_checks(&mut self) {
        self.picks.reset();
    }

    /// 勾选的版本：勾选每变一次加 1（见 [`picks::Checks::version`]）。
    pub(crate) fn checks(&self) -> u64 {
        self.picks.version()
    }

    /// 清掉选中的文件和多选（换目录时）。
    pub(crate) fn clear_selection(&mut self) {
        self.selected = None;
        self.other_selected = None;
        self.marked.clear();
        self.anchor = None;
        self.cursor = None;
    }
}

impl Default for CommitState {
    fn default() -> Self {
        CommitState {
            message: TextField::multiline(),
            message_lines: 1,
            message_motion: None,
            button_motion: None,
            card: Slide::default(),
            undo: Slide::default(),
            undo_drawn: None,
            amend: false,
            into: None,
            draft: None,
            drafts: HashMap::new(),
            staging: false,
            picks: picks::Checks::default(),
            changelists: HashMap::new(),
            seen_tracked: HashMap::new(),
            committed_paths: Vec::new(),
            drag: None,
            other_checked: HashSet::new(),
            other_skipped: HashMap::new(),
            other_heads: HashMap::new(),
            force_others: Vec::new(),
            committed_with: Vec::new(),
            others_left: 0,
            carry_in: false,
            other_folds: HashSet::new(),
            other_collapsed_dirs: HashSet::new(),
            quiet_open: None,
            other_rows: Default::default(),
            head: None,
            staging_queue: VecDeque::new(),
            staging_running: false,
            history_seeded: false,
            todo_passed: false,
            reformat_passed: false,
            other_stage_queue: VecDeque::new(),
            other_stage_running: false,
            commit_queued: false,
            no_verify: false,
            status_outdated: false,
            index: HashMap::new(),
            index_version: 0,
            prefilled: false,
            template: compose::Template::default(),
            collapsed: HashSet::new(),
            flat: true,
            sort: CommitSort::Path,
            compact: true,
            collapsed_dirs: HashMap::new(),
            layout: 0,
            rows: RefCell::new(None),
            scroll: 0.0,
            motion: None,
            fold_motion: None,
            overflow: None,
            names: Default::default(),
            shift: None,
            selected: None,
            marked: HashMap::new(),
            other_selected: None,
            anchor: None,
            cursor: None,
            preview: None,
            busy: false,
            committed: None,
            refreshed: None,
            labels: CommitLabels::default(),
            stashes: Drawer::new(false),
            tab: CommitTab::Commit,
            worktrees: Drawer::new(true),
            history: Default::default(),
            sections_known: false,
            peek: None,
            peek_folded: false,
            peek_preview: None,
            peek_request: 0,
            todo_asked: false,
            stage_all: StageAll::default(),
            generating: Default::default(),
            push_after: false,
            sync_after: false,
            last: None,
            last_for: None,
            hits_generation: 0,
            results: channel(),
        }
    }
}

impl App {
    /// 当前能用的侧栏视图：文件、搜索，Git 模块开着且目录在仓库里时再加提交。
    pub(crate) fn sidebar_views(&self) -> Vec<crate::layout::SidebarView> {
        let mut views = crate::layout::BASE_VIEWS.to_vec();
        if self.git.root.is_some() {
            views.push(crate::layout::SidebarView::Commit);
        }
        views
    }

    /// 顶栏里各视图切换图标的位置。
    ///
    /// 「提交」一段出现、消失途中按比例变窄，消失途中也还在。
    pub(crate) fn sidebar_tabs(&self) -> Vec<(Rect, crate::layout::SidebarView)> {
        use crate::layout::SidebarView;
        let mut views = self.sidebar_views();
        if !views.contains(&SidebarView::Commit) && self.view_tab_share(SidebarView::Commit) > 0.0 {
            views.push(SidebarView::Commit);
        }
        let views: Vec<_> = views
            .into_iter()
            .map(|v| (v, self.view_tab_share(v)))
            .collect();
        crate::layout::view_tabs(self.layout.sidebar_button, self.layout.sidebar, &views)
    }

    /// 视图 `view` 那一段的显示比例：「提交」一段出现、消失途中小于 1。
    pub(crate) fn view_tab_share(&self, view: crate::layout::SidebarView) -> f32 {
        match view {
            crate::layout::SidebarView::Commit => self
                .motion
                .module_fx
                .commit_tab
                .share(self.git.root.is_some()),
            _ => 1.0,
        }
    }

    /// 侧栏视图切换中 `view` 一段图标的不透明度，0 到 1；只有「提交」一段会出现、消失。
    pub(crate) fn view_tab_opacity(&self, view: crate::layout::SidebarView) -> f32 {
        match view {
            crate::layout::SidebarView::Commit => self
                .motion
                .module_fx
                .commit_tab
                .opacity(self.git.root.is_some()),
            _ => 1.0,
        }
    }

    /// 「提交」视图图标角上的改动文件数；没有改动、还没读到状态时为 `None`。
    pub(crate) fn commit_count_text(&self) -> Option<String> {
        let n = self.git.status.as_ref()?.entries.len();
        match n {
            0 => None,
            1..=99 => Some(n.to_string()),
            _ => Some("99+".to_owned()),
        }
    }

    /// 提交视图是否正在显示。
    pub(crate) fn commit_shown(&self) -> bool {
        self.panels.sidebar.view == crate::layout::SidebarView::Commit
            && self.layout.sidebar.right() > 0.0
    }

    /// 是否显示提交卡片：有改动、有进行中的合并或变基、开着「修改上一次提交」或正在提交时显示。
    ///
    /// 没有可提交的东西时不显示：卡片里只会是一个灰掉的按钮，空状态下面改为写下一步（推送、
    /// 拉取或发布）。
    pub(crate) fn commit_compose_shown(&self) -> bool {
        let Some(status) = self.git.status.as_ref() else {
            return false;
        };
        // 多仓库时其他仓库有更改即显示：其中勾选的文件随当前仓库一并提交。
        !status.entries.is_empty()
            || status.operation.is_some()
            || self.git.commit.amend
            || self.git.commit.busy
            || (self.commit_shows_others() && self.others_changed())
    }

    /// 提交按钮现在是不是「提交并推送」：按住 ⌥ 时是（和项目菜单里 ⌥ 换出备选项一样），合并、变基
    /// 停着时、修改上一次提交时、正在提交时不是：前两种推送没有意义或要强制推送。旁边已经并排
    /// 放着「提交并推送…」时也不是：两个按钮不写同一件事。
    pub(crate) fn commit_pushes(&self) -> bool {
        self.pointer.modifiers.alt_key()
            && self.commit_parts().push.is_none()
            && !self.git.commit.busy
            && !self.git.commit.amend
            && self.git.commit.into.is_none()
            && (self.git.status.as_ref()).is_some_and(|s| s.operation.is_none())
    }

    /// 提交卡片露出的比例：0 表示完全收在视图底部下面，1 表示完全露出；滑进、滑出途中跟着时钟。
    pub(crate) fn commit_card_share(&self) -> f32 {
        self.git.commit.card.share(self.commit_compose_shown())
    }

    /// 栏里写的上一次提交：能撤销时是它，收起途中是最近一帧画的那个。
    pub(crate) fn commit_undo_shown(&self) -> Option<&LastCommit> {
        (self.commit_undoable()).or(self.git.commit.undo_drawn.as_ref())
    }

    /// 每帧绘制前调用：与上一帧比较是否显示提交卡片（见 [`App::commit_compose_shown`]）和
    /// 「上一次提交」（见 [`App::commit_undoable`]）。
    ///
    /// 卡片出现时从视图底部滑上来，消失时（提交完、改动都没了）滑下去；上一次提交在提交以后拉开，
    /// 推送、撤销以后收起。上面的改动列表和储藏跟着移动。刚读到仓库状态（启动、换仓库）时和提交
    /// 视图不在屏幕上时直接到终态：它们原本就在那里，切到提交视图时也不补放动画。
    pub(in crate::app) fn track_commit_bars(&mut self) {
        let known = self.git.status.is_some();
        let card = known.then(|| self.commit_compose_shown());
        let undoable = self.commit_undoable();
        let undo = known.then_some(undoable.is_some());
        if let Some(last) = undoable
            && self.git.commit.undo_drawn.as_ref() != Some(last)
        {
            self.git.commit.undo_drawn = Some(last.clone());
        }
        let changing = self.git.commit.card.changes(card) || self.git.commit.undo.changes(undo);
        let clock = if changing && self.commit_shown() {
            self.clock(crate::app::animation::TREE_ANIMATION)
        } else {
            None
        };
        self.git.commit.card.track(card, clock);
        self.git.commit.undo.track(undo, clock);
    }

    /// 能不能修改上一次提交：已经有提交，没有进行中的合并、变基。
    pub(crate) fn commit_amendable(&self) -> bool {
        self.git
            .status
            .as_ref()
            .is_some_and(|s| s.operation.is_none() && s.oid.is_some())
    }

    /// 打开提交视图时焦点落在哪：显示提交卡片时在提交信息里，否则在改动列表上。
    pub(crate) fn commit_view_focus(&self) -> Focus {
        if self.commit_compose_shown() {
            Focus::CommitMessage
        } else {
            Focus::CommitList
        }
    }

    /// 提交卡片收起以后（提交完、改动都没了）把焦点从提交信息移到改动列表上，否则键入的字会
    /// 进到看不见的输入框。
    pub(in crate::app) fn settle_commit_focus(&mut self) {
        if self.focus == Focus::CommitMessage && !self.commit_compose_shown() {
            self.set_focus(Focus::CommitList);
        }
    }

    /// 标题行的「刷新」是否在转：读取还没结束，或者点下去以后还没转满一圈。
    ///
    /// 读取通常几十毫秒就结束，只按读取的时长转，图标还没动就停了，看不出点过。
    pub(crate) fn commit_refreshing(&self) -> bool {
        self.git.commit.refreshed.is_some_and(|at| {
            self.git.running.is_some()
                || at.elapsed().as_secs_f32() < 1.0 / crate::theme::SPIN_SPEED
        })
    }

    /// 提交按钮要写明的范围；分支就写在上方的分支行里。
    ///
    /// 修改提交、合并或变基暂停时按钮另有说法，没有可以提交的内容时也不写范围，都返回 `None`。
    pub(crate) fn commit_scope(&self) -> Option<CommitScope> {
        let status = self.git.status.as_ref()?;
        if self.git.commit.amend || status.operation.is_some() {
            return None;
        }
        if !self.git.commit.staging {
            let count =
                self.git.commit.picked_entries(status).count() + self.other_committed_count();
            return (count > 0).then_some(CommitScope::Staged(count));
        }
        // 其他仓库暂存的内容一并提交；此时当前仓库只提交已暂存的部分。
        let others = self.other_staged_count();
        match CommitScope::of(status) {
            CommitScope::Staged(count) => Some(CommitScope::Staged(count + others)),
            _ if others > 0 => Some(CommitScope::Staged(others)),
            scope => Some(scope).filter(|scope| *scope != CommitScope::Nothing),
        }
    }

    /// 可以撤销的上一次提交：`HEAD` 在分支上，指向的提交还没推送到上游（没有上游，或者本地
    /// 领先上游），没有进行中的合并、变基，也没在提交或修改上一次提交。
    pub(crate) fn commit_undoable(&self) -> Option<&LastCommit> {
        let status = self.git.status.as_ref()?;
        let last = self.git.commit.last.as_ref()?;
        if self.git.commit.busy || self.git.commit.amend || status.operation.is_some() {
            return None;
        }
        if status.oid.as_deref() != Some(last.oid.as_str()) {
            return None;
        }
        let Some(Head::Branch(_)) = &status.head else {
            return None;
        };
        let branch = self.git.branches.iter().find(|b| b.current && !b.remote)?;
        // 上游已不存在的分支推送过，分不清这个提交发布了没有，按发布过算。
        ((branch.upstream.is_none() && !branch.gone) || status.ahead > 0).then_some(last)
    }

    /// 返回说明条及其上方间隔的总高度；没有暂停的合并、变基等操作时为 0。
    fn commit_banner_height(&self) -> f32 {
        let operation = self.git.status.as_ref().and_then(|s| s.operation);
        if operation.is_some() {
            BANNER_H + SIDEBAR_GAP
        } else {
            0.0
        }
    }

    /// 返回提交信息框按行数应有的高度（逻辑像素）：[`MESSAGE_MIN_LINES`] 行起，最多
    /// [`MESSAGE_MAX_LINES`] 行；窗口较矮时缩小，为列表留出 [`LIST_MIN`]，但不少于一行。
    fn commit_message_target(&self, panel_h: f32) -> f32 {
        let lines = (self.git.commit.message_lines).clamp(MESSAGE_MIN_LINES, MESSAGE_MAX_LINES);
        let want = lines as f32 * MESSAGE_LINE + 2.0 * MESSAGE_PAD;
        let fixed = SIDEBAR_HEADER
            + CONTEXT_ROW
            + self.commit_banner_height()
            + 2.0 * SIDEBAR_LIST_GAP
            + FOOTER_GAP
            + FOOTER_H
            + CARD_INSET
            + MARGIN;
        let min = MESSAGE_LINE + 2.0 * MESSAGE_PAD;
        want.min(panel_h - fixed - LIST_MIN).max(min)
    }

    /// 记下提交信息折行后的行数 `lines`；行数变化时框高从当前高度过渡到新高度。
    pub(crate) fn set_commit_message_lines(&mut self, lines: usize) {
        if lines == self.git.commit.message_lines {
            return;
        }
        let from = self.commit_parts().message.h;
        self.git.commit.message_lines = lines;
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.git.commit.message_motion = clock.map(|c| (from, c));
    }

    /// 记下绘制时量好的文字宽度（见 [`CommitLabels`]）。提交按钮因此变宽、变窄时宽度随之过渡。
    ///
    /// 第一次量出宽度时直接到位，不做过渡。
    pub(crate) fn set_commit_labels(&mut self, labels: CommitLabels) {
        if labels == self.git.commit.labels {
            return;
        }
        let first = self.git.commit.labels == CommitLabels::default();
        let before = self.commit_parts();
        self.git.commit.labels = labels;
        if first {
            return;
        }
        let after = self.commit_parts();
        let from = before.commit.w;
        if (from - after.commit.w).abs() >= 0.5 {
            let clock = self.clock(crate::app::animation::TREE_ANIMATION);
            self.git.commit.button_motion = clock.map(|c| (from, c));
        }
    }

    /// 鼠标没在拖东西、侧栏也没在开合：可以在悬停的行上展开写不下的名字。
    pub(crate) fn idle_pointer(&self) -> bool {
        self.panels.sidebar.motion.is_none() && matches!(self.pointer.drag, crate::app::Drag::None)
    }

    /// 仓库状态刷新了，`old` 是刷新前的状态，`rows` 是刷新前的各行（提交视图不在屏幕上时为
    /// `None`）：改动的文件变了时开始 [`CommitShift`]。
    ///
    /// 只是内容变了（保存文件）时文件和各自的状态都不变，不做过渡，列表仍然响应点击。组、目录
    /// 正在展开或收起时也不做，两种动画不叠在一起。
    pub(in crate::app) fn begin_commit_shift(
        &mut self,
        old: Option<Status>,
        rows: Option<Rc<CommitRows>>,
    ) {
        let (Some(old), Some(rows)) = (old, rows) else {
            return;
        };
        let Some(new) = self.git.status.as_ref() else {
            return;
        };
        if !entries_changed(&old, new) || self.git.commit.motion.is_some() {
            return;
        }
        let scroll = self.git.commit.scroll;
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.git.commit.shift = clock.map(|clock| CommitShift {
            status: old,
            rows,
            scroll,
            clock,
        });
    }

    /// 窗口坐标的 `y` 是否落在写全名的那一改动行上：鼠标在这一行上时不唤出列表的滚动条，
    /// 和文件树相同。
    pub(crate) fn over_commit_overflow_row(&self, y: f32) -> bool {
        self.commit_shown()
            && self
                .active_commit_overflow()
                .is_some_and(|o| (o.y..o.y + COMMIT_ROW).contains(&y))
    }

    /// 窗口坐标 (`x`, `y`) 是否在改动行伸出侧栏的那一段名字上。
    pub(in crate::app) fn in_commit_overflow(&self, x: f32, y: f32) -> bool {
        self.commit_shown()
            && self
                .active_commit_overflow()
                .and_then(|o| o.spill)
                .is_some_and(|r| r.contains(x, y))
    }

    /// 返回提交列表的最大滚动距离；内容超出视口时末尾留出一行空白，表示已到列表末尾。
    pub(crate) fn commit_max_scroll(&self) -> f32 {
        let rows = (self.commit_block_len() + self.commit_other_rows().len()) as f32;
        let list = self.commit_parts().list.h;
        if rows * COMMIT_ROW <= list {
            return 0.0;
        }
        ((rows + 1.0) * COMMIT_ROW - list).max(0.0)
    }

    /// 显示提交侧栏，必要时展开侧栏。
    fn show_commit_sidebar(&mut self) {
        self.set_sidebar(true);
        self.set_sidebar_view(crate::layout::SidebarView::Commit);
    }

    /// 打开提交视图，提交卡片可见时聚焦提交信息。
    pub(in crate::app) fn show_commit(&mut self) {
        self.show_commit_sidebar();
        // 没有仓库时仍显示初始化和克隆的入口。
        if self.git.root.is_some() {
            self.git_refresh();
            self.set_focus(self.commit_view_focus());
        }
        self.request_redraw();
    }
}

/// 上下文一行中仓库按钮和同步控件的宽度：切换仓库、分支或同步状态变化后从原来的宽度过渡到
/// 新的宽度，两者之间的分支按钮随之移动。
#[derive(Debug, Default)]
pub(crate) struct ContextRow {
    /// 上一次要求的宽度（仓库按钮，同步控件；逻辑像素）；还没有绘制过时为 `None`。
    target: Option<(f32, f32)>,
    /// 过渡的起始宽度和时钟；不在过渡中时为 `None`。
    pub(crate) motion: Option<((f32, f32), crate::app::animation::Clock)>,
}

impl ContextRow {
    /// 返回此刻显示的宽度：过渡中在起始宽度与 `target` 之间。
    fn shown(&self, target: (f32, f32)) -> (f32, f32) {
        match self.motion {
            Some((from, clock)) => (
                clock.between(from.0, target.0),
                clock.between(from.1, target.1),
            ),
            None => target,
        }
    }
}

impl App {
    /// 记下上下文一行这一帧要求的宽度 `target`（仓库按钮，同步控件），返回此刻显示的宽度。
    ///
    /// 与上一帧要求的不同时开始过渡；第一次绘制、提交视图不显示时不过渡。
    pub(crate) fn track_context_row(&mut self, target: (f32, f32)) -> (f32, f32) {
        let row = &self.git.context_row;
        let Some(before) = row.target.filter(|before| *before != target) else {
            self.git.context_row.target = Some(target);
            return self.git.context_row.shown(target);
        };
        let from = row.shown(before);
        let clock = self.clock(crate::app::animation::TREE_ANIMATION);
        self.git.context_row = ContextRow {
            target: Some(target),
            motion: clock.map(|clock| (from, clock)),
        };
        self.git.context_row.shown(target)
    }
}
