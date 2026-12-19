//! 分支选择器：从提交视图的分支行就地展开，或者从状态栏的分支名往上展开，两处是同一个面板。
//!
//! 搜索框下面是一排拉取、推送、获取（按住 ⌥ 时拉取换成拉取并变基），其下依次是最近使用、本地分支和
//! 可以展开的远程分支，分支名按 `/` 分层，只展开当前分支所在的目录。同一个分支只列一次：本地分支一
//! 屏放得下时不单列最近使用；已有本地分支的远程分支只在搜索时列出。输入框既能搜索也能新建：搜索时目
//! 录全部展开，没有同名分支时最后一行是「新建分支」。回车切换到选中的分支，有未提交的更改时用提示框
//! 询问带过去还是储藏；右键或行尾的「⋯」打开分支的操作菜单。
//! 表单的起点选择器沿用分支树和搜索，只将选中的引用填入表单。

use std::collections::{BTreeMap, HashSet};

use cpui_render::Rect;
use winc_editor::git::{Branch, BranchScope, Status};
use winc_i18n::t;

use super::{TagOp, local_name};
use crate::app::animation::TREE_ANIMATION;
use crate::app::input::context_menu::{MenuCommand, MenuTarget, menu_below};
use crate::app::input::palette::{matched, needle, rate};
use crate::app::{AlertButton, App, Clock, Focus, PICKER_ROW, UserEvent};
use crate::layout::{MENU_PICKER_BAR, MENU_PICKER_PAD};

/// 最近使用的分支最多列出几个（个）：加上标题不超过选择面板一半的行数，本地分支仍在首屏。
const RECENT_BRANCHES: usize = 5;
/// [`rate`] 给字符分散命中的最低得分：低于它的是连续命中。
const SCATTERED: u32 = 1000;

/// 分支、位置选择器从哪里展开。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitAnchor {
    /// 提交视图的分支行下方。
    Branch,
    /// 提交视图的位置行下方。
    Location,
    /// 状态栏的分支名上方：侧栏收起、看着文件视图时也能切换分支和同步。
    Status,
    /// 窗口最上方工具栏的分支按钮下方。
    Toolbar,
    /// Git 日志的分支筛选按钮下方。
    Log,
    /// 新建分支或工作树表单的「基于」字段。
    FormBase,
    /// 与分支比较时居于窗口上方中央的分支或标签选择器。
    Compare,
}

/// 选择面板里除了各行以外可以点的地方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerPart {
    /// 第几行行尾的「⋯」。
    More(usize),
    /// 第几行分支左侧的收藏星标按钮。
    StarRow(usize),
    /// 搜索框下面的「拉取」；按住 ⌥ 时是拉取并变基。
    Pull,
    /// 搜索框下面的「推送」。
    Push,
    /// 搜索框下面的「获取」。
    Fetch,
    /// 底栏的「新建分支」。
    NewBranch,
    /// 底栏的「新建工作树」。
    NewWorktree,
    /// 最近目录列表第几行行尾的「✕」：从最近列表中移除该目录。
    ForgetFolder(usize),
    /// 连接远端主机的面板中第几行行尾的「✕」：从最近的记录中移除这个目录或主机。
    ForgetRemote(usize),
    /// 位置浮窗标题行的「在辅助栏中显示」：列出的条目放进辅助栏（见 `App::pin_places`）。
    DockPlaces,
    /// 命令面板某一行右侧的配置快捷键按钮（`hits` 中的下标）。
    ConfigureShortcut(usize),
}

/// 选择面板最小、最大的宽度（逻辑像素）：平时和 Git 上下文的行一样宽，两边对齐。最小宽度放得下
/// 较长的分支名和后面的时间；最大宽度与窗口内绘制的菜单相同，名字和右端的文字不至于隔得太远。
const GIT_PICKER_WIDTH: (f32, f32) = (260.0, 420.0);
/// 选择面板最多同时显示的行数（行）：分支常常成组展开，比文件列表多留一些行。
const GIT_PICKER_ROWS: usize = 16;
/// 选择面板和触发它的按钮之间的间距（逻辑像素）。
const GIT_PICKER_GAP: f32 = 4.0;
/// 选择面板底栏的高度（逻辑像素）：上面留 4，`BUTTON_SMALL` 高的按钮，下面留 6，和顶部的搜索行
/// 对称。
const GIT_PICKER_FOOT: f32 = 34.0;
/// 分支选择器搜索框下面的操作，自上而下各占一行。
pub const GIT_PICKER_ACTION_LIST: [PickerPart; 5] = [
    PickerPart::Pull,
    PickerPart::Push,
    PickerPart::Fetch,
    PickerPart::NewBranch,
    PickerPart::NewWorktree,
];
/// 分支选择器中操作一段的高度（逻辑像素）：上面留 `GIT_PICKER_ACTIONS_TOP`，各项一行，下面是
/// 一条分隔线和它上下的留白。
pub const GIT_PICKER_ACTIONS: f32 = GIT_PICKER_ACTIONS_TOP
    + GIT_PICKER_ACTION_LIST.len() as f32 * PICKER_ROW
    + GIT_PICKER_ACTIONS_END;
/// 操作一段上方的留白（逻辑像素）。
pub const GIT_PICKER_ACTIONS_TOP: f32 = 4.0;
/// 操作一段下方分隔线占的高度（逻辑像素）：线在正中，上下各留 2；加上各行底色上下各缩的 1，
/// 线到两边底色的距离相等。
pub const GIT_PICKER_ACTIONS_END: f32 = 5.0;
/// 从状态栏展开时面板的宽度（逻辑像素）：和默认宽度的侧栏里从分支行展开时一样宽（侧栏 300
/// 减去两边各 8 的边距）。
const STATUS_PICKER_W: f32 = crate::theme::DEFAULT_PANEL_WIDTH - 16.0;

/// 分支选择器的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BranchRow {
    /// 清除日志的分支筛选。
    All,
    /// 日志仅筛选本地分支。
    LocalAll,
    /// 日志仅筛选远程分支。
    RemoteAll,
    /// 日志的分支筛选：查看当前仓库收藏的全部分支（仅存在收藏分支时显示）。
    FavoriteAll,
    /// 表单打开时的默认起点，供分离的 HEAD 或尚未列出的当前分支使用。
    CurrentHead(String),
    /// 可以收起的「收藏分支」一组，有收藏分支时排在最上方，默认展开。
    Favorites {
        /// 这一组的分支数。
        count: usize,
        /// 是否展开。
        open: bool,
    },
    /// 可以收起的「最近」或「本地」一组，默认展开。
    Locals {
        /// 是否是「最近」一组。
        recent: bool,
        /// 这一组的分支数。
        count: usize,
        /// 是否展开。
        open: bool,
    },
    /// 可以展开的「远程分支」一组。
    Remotes {
        /// 这一组的分支数。
        count: usize,
        /// 是否展开。
        open: bool,
    },
    /// 分支名按 `/` 分出的一层目录。
    Folder {
        /// 是否在远程分支一组。
        remote: bool,
        /// 从分支名开头到这一层的路径。
        path: String,
        /// 显示的名字：只有一个子目录的目录与子目录合成一行。
        label: String,
        /// 缩进的层数。
        depth: usize,
        /// 目录下的分支数。
        count: usize,
        /// 是否展开。
        open: bool,
    },
    /// 可以展开的「标签」一组，排在分支之后。
    Tags {
        /// 这一组的标签数。
        count: usize,
        /// 是否展开。
        open: bool,
    },
    /// 一个标签：[`GitState::tags`](crate::app::git::GitState::tags) 的下标。
    Tag(usize),
    /// 一个分支。
    Branch {
        /// [`GitState::branches`](crate::app::git::GitState::branches) 的下标。
        index: usize,
        /// 缩进的层数。
        depth: usize,
        /// 显示的名字：去掉上级目录。
        label: String,
    },
    /// 新建名字是查询文字的分支。
    Create(String),
}

impl BranchRow {
    /// 两行是否是同一项：展开状态变化、列表刷新以后据此留住选中项。
    ///
    /// 分支的下标按各自所在的列表解释：`self` 是 `old` 的，`other` 是 `new` 的。
    fn same(&self, other: &BranchRow, old: &[Branch], new: &[Branch]) -> bool {
        match (self, other) {
            (BranchRow::All, BranchRow::All)
            | (BranchRow::LocalAll, BranchRow::LocalAll)
            | (BranchRow::RemoteAll, BranchRow::RemoteAll)
            | (BranchRow::FavoriteAll, BranchRow::FavoriteAll) => true,
            (BranchRow::Remotes { .. }, BranchRow::Remotes { .. }) => true,
            (BranchRow::CurrentHead(_), BranchRow::CurrentHead(_)) => true,
            (BranchRow::Favorites { .. }, BranchRow::Favorites { .. }) => true,
            (BranchRow::Locals { recent: a, .. }, BranchRow::Locals { recent: b, .. }) => a == b,
            (BranchRow::Tags { .. }, BranchRow::Tags { .. }) => true,
            // 标签只在列表末尾增减，名字不随刷新移动到别的下标的情况不多；下标相同即视为同一项。
            (BranchRow::Tag(index), BranchRow::Tag(i)) => index == i,
            (
                BranchRow::Folder { remote, path, .. },
                BranchRow::Folder {
                    remote: r, path: p, ..
                },
            ) => remote == r && path == p,
            (
                BranchRow::Branch { index, depth, .. },
                BranchRow::Branch {
                    index: i, depth: d, ..
                },
            ) => depth == d && old.get(*index).map(|b| &b.name) == new.get(*i).map(|b| &b.name),
            _ => false,
        }
    }

    /// 若该行是可折叠的分组或目录，返回其在 `branch_folders` 中的键与当前是否展开。
    pub(crate) fn fold_key(&self) -> Option<((bool, String), bool)> {
        match self {
            BranchRow::Favorites { open, .. } => Some((favorites_key(), *open)),
            BranchRow::Locals { recent, open, .. } => Some((locals_key(*recent), *open)),
            BranchRow::Remotes { open, .. } => Some(((true, String::new()), *open)),
            BranchRow::Tags { open, .. } => Some(((false, String::new()), *open)),
            BranchRow::Folder {
                remote, path, open, ..
            } => Some(((*remote, path.clone()), *open)),
            _ => None,
        }
    }
}

/// 返回判断分支是否命中查询 `query`（[`needle`] 处理过）的函数；没有查询时全部命中。
///
/// 有连续命中的分支时不计字符分散命中的，否则短查询会带出大量无关分支。
fn branch_hit<'a>(branches: &[Branch], query: &'a [char]) -> impl Fn(&Branch) -> bool + 'a {
    let searching = !query.is_empty();
    let score = move |branch: &Branch| rate(query, &branch.name);
    let contiguous = searching
        && branches
            .iter()
            .any(|b| score(b).is_some_and(|s| s < SCATTERED));
    move |branch| !searching || score(branch).is_some_and(|s| !contiguous || s < SCATTERED)
}

/// 去掉「最近」一组（标题和其中的分支）：日志里按分支筛选时用不上捷径，同一个分支列两遍、
/// 筛选着的分支亮两处，反而看不清（日志左侧的分支面板和日志的分支筛选）。
pub fn without_recent(rows: Vec<BranchRow>) -> Vec<BranchRow> {
    let mut recent = false;
    let kept = rows.into_iter().filter(|row| {
        match row {
            BranchRow::Locals { recent: r, .. } => recent = *r,
            BranchRow::Favorites { .. } | BranchRow::Remotes { .. } | BranchRow::Tags { .. } => {
                recent = false
            }
            _ => {}
        }
        !recent
    });
    kept.collect()
}

/// 「收藏」一组在 [`BranchList::toggled`] 中的记法：默认展开，收起后记入。
pub(crate) fn favorites_key() -> (bool, String) {
    (true, "\0favorites".to_owned())
}

/// 「最近」（`recent` 为真）或「本地」一组在 [`BranchList::toggled`] 中的记法：记作本地的一项，
/// 路径以分支名中不会出现的空字符开头，不与目录的路径相同。
pub fn locals_key(recent: bool) -> (bool, String) {
    let name = if recent { "\0recent" } else { "\0local" };
    (false, name.to_owned())
}

/// 排列分支选择器时用到的内容。
pub struct BranchList<'a> {
    /// 全部分支。
    pub branches: &'a [Branch],
    /// 最近切换到过的分支名，最近的在前。
    pub recent: &'a [String],
    /// 当前仓库收藏的分支 `(是否远程, 分支名)`，在对应分组内置顶显示。
    pub favorites: &'a [(bool, String)],
    /// [`needle`] 处理过的查询。
    pub query: &'a [char],
    /// 原样的查询文字，新建分支时用作名字。
    pub text: &'a str,
    /// 改变过默认展开状态的目录：（是否远程，目录路径）；远程分支一组的路径是空的。标签一组
    /// 记作本地、路径为空的一项：本地分支的目录路径不会为空。
    pub toggled: &'a HashSet<(bool, String)>,
    /// 各个标签的名字，最近创建的在前。
    pub tags: &'a [String],
}

/// 排出分支选择器的各行。
pub fn branch_rows(list: &BranchList<'_>) -> Vec<BranchRow> {
    branch_rows_for_base(list, None)
}

/// 排列分支行，提供表单起点时默认展开包含该分支的分组和目录。
fn branch_rows_for_base(list: &BranchList<'_>, base: Option<usize>) -> Vec<BranchRow> {
    let (branches, query) = (list.branches, list.query);
    let searching = !query.is_empty();
    let hit = branch_hit(branches, query);
    let mut rows = Vec::new();
    // 本地分支一屏放得下时都看得见，单列最近使用只是重复。
    let many = branches.iter().filter(|b| !b.remote).count() > GIT_PICKER_ROWS;
    let latest = if many && !searching {
        quick_branches(branches, list.recent)
    } else {
        Vec::new()
    };
    // 「最近」「本地」两组默认展开，点标题行收起；搜索时都展开。
    let shown = |recent: bool| searching || !list.toggled.contains(&locals_key(recent));
    if !latest.is_empty() {
        let open = shown(true);
        rows.push(BranchRow::Locals {
            recent: true,
            count: latest.len(),
            open,
        });
        let latest = latest.iter().filter(|_| open);
        rows.extend(latest.map(|&index| BranchRow::Branch {
            index,
            depth: 0,
            label: branches[index].name.clone(),
        }));
    }
    let is_fav = |remote: bool, name: &str| {
        list.favorites
            .iter()
            .any(|(r, n)| *r == remote && n == name)
    };
    // 「收藏」分组：排在「最近」下方、「本地」上方（默认展开），即使收起「本地」「远程」也能一眼看到。
    let local_favs: Vec<(usize, &str)> = branches
        .iter()
        .enumerate()
        .filter(|(_, b)| !b.remote && hit(b) && is_fav(false, &b.name))
        .map(|(i, b)| (i, b.name.as_str()))
        .collect();
    let all_remotes: Vec<(usize, &str)> = branches
        .iter()
        .enumerate()
        .filter(|(_, b)| b.remote)
        .map(|(i, b)| (i, b.name.as_str()))
        .collect();
    let remote_favs: Vec<(usize, &str)> = strip_single_remote(all_remotes)
        .into_iter()
        .filter(|&(i, _)| {
            let b = &branches[i];
            hit(b) && is_fav(true, &b.name)
        })
        .collect();
    let fav_count = local_favs.len() + remote_favs.len();
    if fav_count > 0 {
        let open = searching || !list.toggled.contains(&favorites_key());
        rows.push(BranchRow::Favorites {
            count: fav_count,
            open,
        });
        if open {
            for mut group in [local_favs, remote_favs] {
                group.sort_by(|a, b| a.1.cmp(b.1));
                rows.extend(group.into_iter().map(|(index, label)| BranchRow::Branch {
                    index,
                    depth: 0,
                    label: label.to_owned(),
                }));
            }
        }
    }
    let items = |remote: bool| -> Vec<(usize, &str)> {
        branches
            .iter()
            .enumerate()
            .filter(|(_, b)| b.remote == remote && hit(b))
            .map(|(i, b)| (i, b.name.as_str()))
            .collect()
    };
    let push_favorites =
        |items: &mut Vec<(usize, &str)>, remote: bool, out: &mut Vec<BranchRow>| {
            let mut pinned = Vec::new();
            items.retain(|&(i, display)| {
                if is_fav(remote, &branches[i].name) {
                    pinned.push((i, display));
                    false
                } else {
                    true
                }
            });
            pinned.sort_by(|a, b| a.1.cmp(b.1));
            out.extend(pinned.into_iter().map(|(index, label)| BranchRow::Branch {
                index,
                depth: 0,
                label: label.to_owned(),
            }));
        };
    let tree = |remote| Tree {
        remote,
        searching,
        toggled: list.toggled,
        base,
    };
    // 各组都列全：「最近」「收藏」只是捷径，其中的分支在「本地」「远程」里仍然有；「远程」不因为
    // 已有本地分支而少列，否则看起来像远程上没有这个分支。
    let mut local = items(false);
    if !local.is_empty() {
        let count = local.len();
        let open = shown(false);
        rows.push(BranchRow::Locals {
            recent: false,
            count,
            open,
        });
        if open {
            if let Some(pos) = local.iter().position(|&(i, _)| branches[i].current) {
                let (index, name) = local.remove(pos);
                rows.push(BranchRow::Branch {
                    index,
                    depth: 0,
                    label: name.to_owned(),
                });
            }
            push_favorites(&mut local, false, &mut rows);
            tree(false).push(local, "", 0, &mut rows);
        }
    }
    let remote = items(true);
    if !remote.is_empty() {
        let flipped = list.toggled.contains(&(true, String::new()));
        let open = searching || (base.is_some_and(|i| branches[i].remote) != flipped);
        rows.push(BranchRow::Remotes {
            count: remote.len(),
            open,
        });
        if open {
            // 和本地分支同一层：这一行只是分组标题，名字的列上下对齐。
            let mut remote = strip_single_remote(remote);
            push_favorites(&mut remote, true, &mut rows);
            tree(true).push(remote, "", 0, &mut rows);
        }
    }
    // 标签一组平时收起：标签可以很多，展开或搜索时才列出。
    let tags: Vec<usize> = (list.tags.iter().enumerate())
        .filter(|(_, tag)| !searching || rate(query, tag).is_some_and(|s| s < SCATTERED))
        .map(|(index, _)| index)
        .collect();
    if !tags.is_empty() {
        let open = searching || list.toggled.contains(&(false, String::new()));
        rows.push(BranchRow::Tags {
            count: tags.len(),
            open,
        });
        if open {
            rows.extend(tags.into_iter().map(BranchRow::Tag));
        }
    }
    let name = list.text.trim();
    let exists = branches.iter().any(|b| !b.remote && b.name == name);
    if searching && !exists {
        rows.push(BranchRow::Create(
            name.split_whitespace().collect::<Vec<_>>().join("-"),
        ));
    }
    rows
}

/// 只有一个远程时去掉分支名里的远程名：少一层没有信息量的目录。
fn strip_single_remote(items: Vec<(usize, &str)>) -> Vec<(usize, &str)> {
    let first = items
        .first()
        .and_then(|(_, n)| n.split_once('/'))
        .map(|(r, _)| r);
    let single = first.is_some_and(|remote| {
        (items.iter()).all(|(_, n)| n.split_once('/').is_some_and(|(r, _)| r == remote))
    });
    if !single {
        return items;
    }
    items
        .into_iter()
        .map(|(i, name)| (i, name.split_once('/').map_or(name, |(_, n)| n)))
        .collect()
}

/// 「最近使用」里的本地分支：默认分支（`main`，没有时 `master`）排最前，之后是最近切换到过的；
/// 不含当前分支。
fn quick_branches(branches: &[Branch], recent: &[String]) -> Vec<usize> {
    let default = ["main", "master"]
        .into_iter()
        .find(|name| branches.iter().any(|b| !b.remote && b.name == *name));
    let names = default.into_iter().chain(recent.iter().map(String::as_str));
    let mut out = Vec::new();
    for name in names {
        let found = branches
            .iter()
            .position(|b| !b.remote && !b.current && b.name == name);
        if let Some(index) = found
            && !out.contains(&index)
        {
            out.push(index);
        }
    }
    out.truncate(RECENT_BRANCHES);
    out
}

/// 排一组分支的树时不变的条件。
struct Tree<'a> {
    remote: bool,
    searching: bool,
    toggled: &'a HashSet<(bool, String)>,
    /// 表单起点在分支列表中的下标，用于决定默认展开的目录。
    base: Option<usize>,
}

impl Tree<'_> {
    /// 把 `items`（下标、去掉 `prefix` 的分支名）排成一层：目录在前、分支在后，同层按名称排序。
    fn push(
        &self,
        items: Vec<(usize, &str)>,
        prefix: &str,
        depth: usize,
        rows: &mut Vec<BranchRow>,
    ) {
        let mut folders: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
        let mut leaves = Vec::new();
        for (index, name) in items {
            match name.split_once('/') {
                Some((folder, rest)) => folders.entry(folder).or_default().push((index, rest)),
                None => leaves.push((index, name)),
            }
        }
        leaves.sort_by(|a, b| a.1.cmp(b.1));
        for (folder, mut sub) in folders {
            // 只有一个子目录、没有分支：和子目录合成一行。
            let mut label = folder.to_owned();
            while let Some(next) = only_folder(&sub) {
                label.push('/');
                label.push_str(next);
                for (_, rest) in &mut sub {
                    *rest = &rest[next.len() + 1..];
                }
            }
            let path = format!("{prefix}{label}");
            let inside = self
                .base
                .is_some_and(|base| sub.iter().any(|&(index, _)| index == base));
            let flipped = self.toggled.contains(&(self.remote, path.clone()));
            let open = self.searching || inside != flipped;
            rows.push(BranchRow::Folder {
                remote: self.remote,
                path: path.clone(),
                label,
                depth,
                count: sub.len(),
                open,
            });
            if open {
                self.push(sub, &format!("{path}/"), depth + 1, rows);
            }
        }
        for (index, name) in leaves {
            rows.push(BranchRow::Branch {
                index,
                depth,
                label: name.to_owned(),
            });
        }
    }
}

/// 这些分支都在同一个子目录里时返回它的名字。
fn only_folder<'a>(items: &[(usize, &'a str)]) -> Option<&'a str> {
    let (first, _) = items.first()?.1.split_once('/')?;
    items
        .iter()
        .all(|(_, name)| {
            name.split_once('/')
                .is_some_and(|(folder, _)| folder == first)
        })
        .then_some(first)
}

/// 已跟踪文件上未提交的更改数：切换分支时只有它们需要考虑，未跟踪的文件不受影响。
fn tracked_changes(status: &Status) -> usize {
    status.entries.iter().filter(|e| !e.untracked()).count()
}

/// 目录、组展开或收起之前的状态。
#[derive(Debug, Clone)]
pub(crate) struct FoldBefore {
    /// 分支选择器的各行。
    pub branches: Vec<BranchRow>,
    /// 展开或收起的那一行的下标。
    pub parent: usize,
    /// 面板的高度（逻辑像素）。
    height: f32,
    /// 滚动量（逻辑像素）。
    scroll: f32,
}

/// 选择面板里目录、组展开或收起的动画，实现方式与改动列表的 `CommitMotion` 相同：子行从父行下方
/// 逐渐显示或收回，其后的各行随之移动，面板的高度和滚动量同时过渡到新的位置。
#[derive(Debug, Clone)]
pub(crate) struct PickerFold {
    /// 之前的状态：收起时画它的各行（收回的行还在），展开时画现在的各行。
    pub before: FoldBefore,
    /// 露出或收回的行数。
    pub count: usize,
    /// 是展开；`false` 是收起。
    pub expanding: bool,
    /// 这一段动画的时钟。
    pub(in crate::app) clock: Clock,
}

impl PickerFold {
    /// 还没露出来的子行占的高度（逻辑像素）：下面的行往上收该距离。
    pub fn hidden(&self) -> f32 {
        let eased = self.clock.progress();
        let reveal = if self.expanding { eased } else { 1.0 - eased };
        (1.0 - reveal) * self.count as f32 * PICKER_ROW
    }

    /// 展开的箭头转过的比例：0 朝右，1 朝下。
    pub fn turned(&self) -> f32 {
        1.0 - self.hidden() / (self.count as f32 * PICKER_ROW)
    }

    /// 现在的第 `row` 行在动画期间所画各行里的下标：收起时收回的行还在，下面的行要往后数。
    pub fn drawn_index(&self, row: usize) -> usize {
        if !self.expanding && row > self.before.parent {
            row + self.count
        } else {
            row
        }
    }
}

impl App {
    /// 记下选中的行展开或收起之前的状态，改完以后交给 [`App::start_picker_fold`]。
    pub(in crate::app) fn picker_fold_before(&self) -> FoldBefore {
        FoldBefore {
            branches: self.overlays.picker.branch_rows.clone().unwrap_or_default(),
            parent: self.overlays.picker.selected,
            height: self.layout.picker.h,
            scroll: self.picker_drawn_scroll(),
        }
    }

    /// 选中的行刚展开或收起：调整滚动量，开始动画。
    ///
    /// 展开时让新露出的行尽量都看得见，展开的那一行不滚出去；收起以后不留空白。打开了「减弱动态
    /// 效果」时直接到位。
    pub(in crate::app) fn start_picker_fold(&mut self, before: FoldBefore) {
        self.overlays.picker.fold = None;
        self.relayout();
        let rows = self.overlays.picker.hits.len();
        let was = before.branches.len();
        let (expanding, count) = (rows > was, rows.abs_diff(was));
        let span = crate::app::workspace::picker::picker_span(self);
        let mut scroll = self.overlays.picker.scroll;
        if expanding {
            let bottom = (before.parent + 1 + count) as f32 * PICKER_ROW;
            let top = before.parent as f32 * PICKER_ROW;
            scroll = scroll.max(bottom - span).min(top);
        }
        let most = (rows as f32 * PICKER_ROW - span).max(0.0);
        self.overlays.picker.scroll = scroll.clamp(0.0, most);
        if count > 0 {
            self.overlays.picker.fold = self.clock(TREE_ANIMATION).map(|clock| PickerFold {
                before,
                count,
                expanding,
                clock,
            });
        }
        self.relayout();
        self.request_redraw();
    }

    /// 绘制用的滚动量：展开、收起的动画期间从原来的位置过渡到新的位置。
    pub(crate) fn picker_drawn_scroll(&self) -> f32 {
        (self.overlays.picker.fold.as_ref()).map_or(self.overlays.picker.scroll, |fold| {
            fold.clock
                .between(fold.before.scroll, self.overlays.picker.scroll)
        })
    }

    /// 把面板摆到触发它的按钮下方，左右和提交视图的行对齐。放不下全部行时滚动。
    pub(in crate::app) fn place_git_picker(&mut self) {
        if !self.overlays.picker.open || !self.picker_is_git() {
            return;
        }
        let window = self.layout.window;
        let most = (window.w - 16.0).max(0.0);
        let chrome = MENU_PICKER_BAR + MENU_PICKER_PAD + self.git_picker_footer();
        let wanted = self.overlays.picker.hits.len().clamp(1, GIT_PICKER_ROWS);
        let chrome = chrome
            + if self.picker_has_actions() {
                GIT_PICKER_ACTIONS
            } else {
                0.0
            };
        let list = |room: f32| {
            let fit = ((room - chrome) / PICKER_ROW).floor() as usize;
            wanted.min(fit.max(1)) as f32 * PICKER_ROW
        };
        // 展开、收起的动画期间高度跟着过渡。
        let height = |h: f32| {
            (self.overlays.picker.fold.as_ref())
                .map_or(h, |fold| fold.clock.between(fold.before.height, h))
        };
        if self.picker_chooses_form_base() {
            let field = self.dialog_layout().base;
            let top = window.y + 8.0;
            let bottom = window.bottom() - 8.0;
            // 与字段的距离和远程菜单相同，不贴着字段的焦点框。
            let below = menu_below(field).1;
            let above = field.y - (below - field.bottom());
            let down = (bottom - below).max(0.0);
            let up = (above - top).max(0.0);
            let wanted = chrome + wanted as f32 * PICKER_ROW;
            let opens_up = down < wanted && up > down;
            let room = if opens_up { up } else { down };
            let h = height(wanted.min(room.max(chrome + PICKER_ROW))).min((bottom - top).max(0.0));
            let y = if opens_up { above - h } else { below };
            let y = y.clamp(top, (bottom - h).max(top));
            let w = field.w.min(GIT_PICKER_WIDTH.1).min(most);
            let x = field.x.clamp(
                window.x + 8.0,
                (window.right() - 8.0 - w).max(window.x + 8.0),
            );
            self.layout.picker = Rect::new(x, y, w, h);
            return;
        }
        if self.overlays.picker.anchor == GitAnchor::Compare {
            let y = crate::theme::TOP_BAR_END + crate::theme::TOOLBAR_H + 16.0;
            let room = (window.bottom() - 16.0 - y).max(chrome + PICKER_ROW);
            let w = GIT_PICKER_WIDTH.1.min(most);
            let h = height(chrome + list(room));
            let x = (window.x + (window.w - w) / 2.0).max(8.0);
            self.layout.picker = Rect::new(x, y, w, h);
            return;
        }
        if self.overlays.picker.anchor == GitAnchor::Toolbar {
            // 从工具栏的分支按钮往下展开：左边和按钮对齐，底边不越过状态栏上方。
            let Some(&(chip, _)) = self
                .hits
                .toolbar
                .iter()
                .find(|(_, button)| *button == crate::app::ToolbarButton::Branch)
            else {
                return;
            };
            let y = chip.bottom() + GIT_PICKER_GAP;
            let room = (window.bottom() - crate::theme::STATUS_HEIGHT - 12.0 - y)
                .max(chrome + PICKER_ROW);
            let w = STATUS_PICKER_W
                .max(GIT_PICKER_WIDTH.0)
                .min(GIT_PICKER_WIDTH.1)
                .min(most);
            let h = height(chrome + list(room));
            let x = chip.x.min(window.right() - 8.0 - w).max(8.0);
            self.layout.picker = Rect::new(x, y, w, h);
            return;
        }
        if self.overlays.picker.anchor == GitAnchor::Status {
            // 从状态栏往上展开：底边贴着分支名的上沿，右边和它对齐，放不下时往左挪。
            let Some(&(item, _)) =
                (self.hits.status.iter()).find(|(_, i)| *i == crate::app::StatusItem::Branch)
            else {
                return;
            };
            let bottom = item.y - GIT_PICKER_GAP;
            let room = bottom - (crate::theme::TOP_BAR_END + crate::theme::TOOLBAR_H);
            let w = STATUS_PICKER_W.min(most);
            let h = height(chrome + list(room));
            let x = (item.right() - w).min(window.right() - 8.0 - w).max(8.0);
            self.layout.picker = Rect::new(x, bottom - h, w, h);
            return;
        }
        let (row, bottom) = if self.picker_filters_log() {
            // 从日志标题栏的「分支」按钮往下展开：位置取绘制时记录的按钮区域。底边与日志列表的
            // 底边相距 8，与面板离窗口左右边缘的距离相同。
            let Some(&(button, _)) =
                (self.hits.log.iter()).find(|(_, t)| *t == crate::app::git::log::LogTarget::Branch)
            else {
                return;
            };
            (button, self.log_parts().list.bottom() - 8.0)
        } else {
            let parts = self.commit_parts();
            let row = match self.overlays.picker.anchor {
                GitAnchor::Location => parts.location.unwrap_or(parts.branch),
                _ => parts.branch,
            };
            let sidebar = self.layout.sidebar;
            (row, sidebar.bottom() - (row.x - sidebar.x))
        };
        let y = row.bottom() + GIT_PICKER_GAP;
        let room = bottom - y;
        let w = row
            .w
            .clamp(GIT_PICKER_WIDTH.0, GIT_PICKER_WIDTH.1)
            .min(most);
        let h = height(chrome + list(room));
        let x = row.x.min(window.right() - 8.0 - w).max(8.0);
        self.layout.picker = Rect::new(x, y, w, h);
    }

    /// 点击选择面板里的 `part`。
    pub(in crate::app) fn press_picker_part(&mut self, part: PickerPart) {
        match part {
            PickerPart::More(row) => self.press_picker_more(row),
            PickerPart::StarRow(row) => {
                if let Some(index) = self.picker_branch_at(row) {
                    self.toggle_favorite_branch(index);
                }
            }
            PickerPart::Pull | PickerPart::Push | PickerPart::Fetch => {
                if !self.picker_action_enabled(part) {
                    return;
                }
                let command = self.picker_action_command(part);
                self.close_picker();
                self.run_branch_command(command);
            }
            // 新建分支使用窗口正中的表单对话框（名称、基于、创建后签出），与命令面板和分支菜单中
            // 的「新建分支」共用。
            PickerPart::NewBranch => {
                self.close_picker();
                self.open_branch_dialog(None, None);
            }
            PickerPart::NewWorktree => {
                self.close_picker();
                self.open_worktree_dialog();
            }
            PickerPart::ForgetFolder(row) => self.forget_picker_folder(row),
            PickerPart::ForgetRemote(row) => self.forget_remote_row(row),
            PickerPart::DockPlaces => self.pin_places(),
            PickerPart::ConfigureShortcut(hit) => self.open_palette_shortcut(hit),
        }
        self.request_redraw();
    }

    /// 返回分支选择器第 `row` 行的分支在分支列表中的下标；该行不是分支时为 `None`。
    pub(crate) fn picker_branch_at(&self, row: usize) -> Option<usize> {
        match self.overlays.picker.branch_rows.as_ref()?.get(row)? {
            BranchRow::Branch { index, .. } => Some(*index),
            _ => None,
        }
    }

    /// 点击第 `row` 行行尾的「⋯」。
    fn press_picker_more(&mut self, row: usize) {
        self.overlays.picker.selected = row;
        if let Some(index) = self.picker_branch_at(row) {
            self.open_branch_row_menu(MenuTarget::BranchOps(index));
            return;
        }
        let tag =
            (self.overlays.picker.branch_rows.as_ref()).and_then(|rows| match rows.get(row) {
                Some(BranchRow::Tag(index)) => Some(*index),
                _ => None,
            });
        if let Some(index) = tag {
            self.open_branch_row_menu(MenuTarget::TagOps(index));
            return;
        }
        let rows = self.overlays.picker.location_rows.as_ref();
        let place = rows.and_then(|rows| rows.get(row)).cloned();
        if let Some(place) = place {
            self.open_location_row_menu(row, &place);
        }
    }

    /// 选择面板的第 `row` 行能否选中：列出分支时每一行都能选，只要这一行存在。
    pub(in crate::app) fn picker_row_selectable(&self, row: usize) -> bool {
        (self.overlays.picker.branch_rows.as_ref()).is_none_or(|rows| row < rows.len())
    }

    /// 面板是否正在列出分支。
    pub(crate) fn picker_lists_branches(&self) -> bool {
        self.overlays.picker.branch_rows.is_some()
    }

    /// 是否正从 `anchor` 展开着分支选择器：触发它的按钮据此保持按下的样式。
    pub(crate) fn branch_picker_from(&self, anchor: GitAnchor) -> bool {
        self.picker_lists_branches() && self.overlays.picker.anchor == anchor
    }

    /// 是否为日志的分支筛选：从日志标题栏展开，选中的分支只修改日志的筛选条件，不切换分支。
    pub(crate) fn picker_filters_log(&self) -> bool {
        self.branch_picker_from(GitAnchor::Log)
    }

    /// 是否为比较用的选择器：选中的分支或标签用于与文件比较，或作为分支比较的另一方（见
    /// `PickerState::compare_file`），不切换分支。
    pub(crate) fn picker_compares_branch(&self) -> bool {
        self.branch_picker_from(GitAnchor::Compare)
    }

    /// 是否从表单的起点字段展开。
    pub(crate) fn picker_chooses_form_base(&self) -> bool {
        self.branch_picker_from(GitAnchor::FormBase)
    }

    /// 是否提供行尾分支和标签菜单。
    pub(crate) fn picker_has_branch_menus(&self) -> bool {
        !self.picker_compares_branch() && !self.picker_chooses_form_base()
    }

    /// 返回选择面板底栏的高度（逻辑像素）：只有列出工作树时有底栏。
    pub(crate) fn git_picker_footer(&self) -> f32 {
        if self.picker_lists_worktrees() {
            GIT_PICKER_FOOT
        } else {
            0.0
        }
    }

    /// 搜索框下面有没有操作一段（拉取、推送、获取、新建分支、新建工作树）：列出分支时有。
    pub(crate) fn picker_has_actions(&self) -> bool {
        self.picker_lists_branches() && !self.picker_filters_log() && self.picker_has_branch_menus()
    }

    /// 拉取、推送、获取（`part`）对应的 Git 操作：按住 ⌥ 时拉取换成另一种方式（平时合并时是
    /// 拉取并变基，平时变基时是拉取并合并）。
    pub(crate) fn picker_action_command(&self, part: PickerPart) -> MenuCommand {
        match part {
            PickerPart::Pull if self.pointer.modifiers.alt_key() => {
                self.picker_action_command_with_alt(part)
            }
            PickerPart::Pull => MenuCommand::GitPull,
            PickerPart::Push => MenuCommand::GitPush,
            _ => MenuCommand::GitFetch,
        }
    }

    /// 按住 ⌥ 时 `part` 对应的 Git 操作：拉取是与平时相反的方式，其余不变。
    pub(crate) fn picker_action_command_with_alt(&self, part: PickerPart) -> MenuCommand {
        match (part, self.pulls_with_rebase()) {
            (PickerPart::Pull, true) => MenuCommand::GitPullMerge,
            (PickerPart::Pull, false) => MenuCommand::GitPullRebase,
            (PickerPart::Push, _) => MenuCommand::GitPush,
            _ => MenuCommand::GitFetch,
        }
    }

    /// 拉取、推送、获取（`part`）现在能不能用：有 Git 操作在跑时都不能；没有远程时都不能；拉取要
    /// 当前分支有上游；推送要在分支上（没有上游时推上去并设为上游）。
    pub(crate) fn picker_action_enabled(&self, part: PickerPart) -> bool {
        if self.git.branch.running.is_some() || self.git.remotes.is_empty() {
            return false;
        }
        match part {
            PickerPart::Pull => self.has_upstream(),
            PickerPart::Push => self.on_branch(),
            _ => true,
        }
    }

    /// `HEAD` 是否在一个分支上（不是游离的 `HEAD`）。
    pub(crate) fn on_branch(&self) -> bool {
        (self.git.status.as_ref())
            .is_some_and(|s| matches!(s.head, Some(winc_editor::git::Head::Branch(_))))
    }

    /// 操作一段里的 `part` 现在能不能用：新建分支、新建工作树始终可用，其余见
    /// [`Self::picker_action_enabled`]。
    pub(crate) fn picker_part_enabled(&self, part: PickerPart) -> bool {
        match part {
            PickerPart::NewBranch | PickerPart::NewWorktree => true,
            part => self.picker_action_enabled(part),
        }
    }

    /// 命令「Git：切换分支…」：提交视图开着时从分支行展开分支选择器，否则从状态栏的分支名；状态栏
    /// 也保存时先打开提交视图。
    pub(in crate::app) fn switch_branch_from_command(&mut self) {
        if self.commit_shown() {
            return self.open_branch_picker(GitAnchor::Branch);
        }
        let on_status =
            (self.hits.status.iter()).any(|(_, i)| *i == crate::app::StatusItem::Branch);
        if on_status {
            return self.open_branch_picker(GitAnchor::Status);
        }
        self.show_commit();
        self.open_branch_picker(GitAnchor::Branch);
    }

    /// 从 `anchor` 展开分支选择器。
    pub(in crate::app) fn open_branch_picker(&mut self, anchor: crate::app::GitAnchor) {
        self.finish_name_input();
        self.overlays.picker.places = None;
        self.overlays.picker.location_rows = None;
        self.overlays.picker.folders = false;
        self.overlays.picker.recent_files = false;
        self.overlays.picker.languages = false;
        self.overlays.picker.wsl_distros = false;
        self.overlays.picker.snippets = false;
        self.overlays.picker.python = None;
        self.overlays.picker.notices = false;
        self.overlays.picker.vim_list = None;
        self.overlays.picker.remote = None;
        if anchor != GitAnchor::Compare {
            self.overlays.picker.compare_file = None;
        }
        self.overlays.picker.anchor = anchor;
        if anchor == GitAnchor::FormBase {
            self.overlays.picker.form_branch_folders.clear();
            self.ime.field_preedit.clear();
        }
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|d| d.id);
        self.overlays.picker.input.set_text("");
        self.overlays.picker.branch_rows = Some(Vec::new());
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        if anchor == GitAnchor::FormBase {
            self.picker_reveal();
        }
        self.reset_blink();
        self.request_redraw();
    }

    /// 按查询重新排列各行，并选中一行。
    ///
    /// 没有查询（只有空白字符同样视为没有）时：日志的分支筛选选中已应用的筛选；其余情况在没有
    /// 单列最近使用时选中当前分支，选中的行记为自动选中（`Picker::default`）。其他情况选中第一个
    /// 分支，没有分支时选中第一个能选中的行。为分支比较选另一方时不自动选中当前分支。
    pub(in crate::app) fn branch_picker_refresh(&mut self) {
        let rows = self.current_branch_rows();
        let plain = needle(self.overlays.picker.input.text()).is_empty();
        let is_current = |row: &BranchRow| {
            matches!(row, BranchRow::Branch { index, .. }
                if self.git.branches.get(*index).is_some_and(|b| b.current))
        };
        let selectable = |row: &BranchRow| {
            matches!(
                row,
                BranchRow::Branch { .. } | BranchRow::Tag(_) | BranchRow::CurrentHead(_)
            )
        };
        // 当前分支与自己比较没有结果；与单个文件比较时可以看出尚未提交的改动，照常选中。
        let skips_current = self.picker_compares_branch()
            && (self.overlays.picker.compare_file.as_ref()).is_none_or(|(root, path)| root == path);
        let current = if !plain || skips_current {
            None
        } else if self.picker_chooses_form_base() {
            self.applied_form_base_row(&rows)
        } else if self.picker_filters_log() {
            self.applied_log_filter_row(&rows)
        } else if matches!(rows.first(), Some(BranchRow::Locals { recent: true, .. })) {
            None
        } else {
            rows.iter().position(is_current)
        };
        self.overlays.picker.selected = current
            .or_else(|| {
                let skipped = |row: &BranchRow| skips_current && is_current(row);
                rows.iter().position(|row| selectable(row) && !skipped(row))
            })
            .or_else(|| rows.iter().position(selectable))
            .or_else(|| (!rows.is_empty()).then_some(0))
            .unwrap_or(0);
        self.overlays.picker.default = plain.then_some(self.overlays.picker.selected);
        self.set_branch_rows(rows);
        self.picker_reveal();
    }

    /// 查找表单起点在分支列表中的下标，未指定起点时查找当前分支。
    fn form_base_index(&self) -> Option<usize> {
        let base = self.overlays.form_dialog.as_ref()?.base.as_deref();
        self.git
            .branches
            .iter()
            .position(|branch| base.map_or(branch.current, |name| branch.name == name))
    }

    /// 返回表单已选起点所在的行，用于初始选中和绘制对勾。
    pub(crate) fn applied_form_base_row(&self, rows: &[BranchRow]) -> Option<usize> {
        let default = self.overlays.form_dialog.as_ref()?.base.is_none();
        let index = self.form_base_index();
        rows.iter().position(|row| match row {
            BranchRow::Branch { index: i, .. } => index == Some(*i),
            BranchRow::CurrentHead(_) => default && index.is_none(),
            _ => false,
        })
    }

    /// 返回日志分支筛选中已应用的筛选所在的行；筛选的分支已不在列表中（如已删除）时返回
    /// 「全部」一行，回车即清除该筛选。
    fn applied_log_filter_row(&self, rows: &[BranchRow]) -> Option<usize> {
        if let Some(scope) = self.log_branch_scope() {
            let target = match scope {
                BranchScope::All => BranchRow::All,
                BranchScope::Local => BranchRow::LocalAll,
                BranchScope::Remote => BranchRow::RemoteAll,
            };
            if let Some(pos) = rows.iter().position(|row| *row == target) {
                return Some(pos);
            }
        }
        let filter = self.log_branch_filter();
        let applied = rows.iter().position(|row| match row {
            BranchRow::Branch { index, .. } => {
                (self.git.branches.get(*index)).is_some_and(|b| filter == Some(b.name.as_str()))
            }
            _ => false,
        });
        applied.or_else(|| rows.iter().position(|row| *row == BranchRow::All))
    }

    /// 分支列表从 `before` 刷新以后重排：下标可能已经指向别的分支，选中项按名字留住。
    pub(in crate::app) fn branch_picker_refreshed(&mut self, before: &[Branch]) {
        if self.picker_lists_branches() {
            self.keep_branch_selection(before);
        }
    }

    /// 查询在名字 `text` 里命中的字符下标：绘制时标出来。
    pub(crate) fn git_picker_matched(&self, text: &str) -> Vec<usize> {
        matched(&needle(self.overlays.picker.input.text()), text)
    }

    /// 重新排列各行，留住 `before` 列表下选中的那一项；它不在了时选中第一个能选中的行。
    fn keep_branch_selection(&mut self, before: &[Branch]) {
        let selected = (self.overlays.picker.branch_rows.as_ref())
            .and_then(|rows| rows.get(self.overlays.picker.selected))
            .cloned();
        let default = self.overlays.picker.default == Some(self.overlays.picker.selected);
        let rows = self.current_branch_rows();
        let same = |row: &BranchRow| {
            selected
                .as_ref()
                .is_some_and(|s| s.same(row, before, &self.git.branches))
        };
        self.overlays.picker.selected = rows
            .iter()
            .position(same)
            .or_else(|| {
                (self.picker_chooses_form_base()
                    && needle(self.overlays.picker.input.text()).is_empty())
                .then(|| self.applied_form_base_row(&rows))
                .flatten()
            })
            .or_else(|| (!rows.is_empty()).then_some(0))
            .unwrap_or(0);
        // 自动选中的行换了位置仍是自动选中的。
        self.overlays.picker.default = default.then_some(self.overlays.picker.selected);
        self.set_branch_rows(rows);
        self.relayout();
        self.request_redraw();
    }

    fn current_branch_rows(&self) -> Vec<BranchRow> {
        let query = needle(self.overlays.picker.input.text());
        let form = self.picker_chooses_form_base();
        let list = BranchList {
            branches: &self.git.branches,
            recent: if form { &[] } else { &self.git.recent_branches },
            favorites: self.favorite_branches_for_current(),
            query: &query,
            text: self.overlays.picker.input.text(),
            toggled: if form {
                &self.overlays.picker.form_branch_folders
            } else {
                &self.git.branch_folders
            },
            tags: if form { &[] } else { &self.git.tags },
        };
        if form {
            let mut rows = branch_rows_for_base(&list, self.form_base_index());
            rows.retain(|r| !matches!(r, BranchRow::Create(_)));
            if !self.git.branches.iter().any(|branch| branch.current) {
                let oid = self
                    .git
                    .status
                    .as_ref()
                    .and_then(|status| status.oid.as_deref());
                let label = oid.map_or_else(
                    || t!("git-form-base-current-commit").to_owned(),
                    |oid| t!("git-worktree-detached", oid = super::super::log::short(oid)),
                );
                if query.is_empty()
                    || rate(&query, &label).is_some()
                    || oid.is_some_and(|oid| rate(&query, oid).is_some())
                {
                    rows.insert(0, BranchRow::CurrentHead(label));
                }
            }
            return rows;
        }
        let rows = branch_rows(&list);
        if self.picker_compares_branch() {
            return without_recent(rows)
                .into_iter()
                .filter(|r| !matches!(r, BranchRow::Create(_)))
                .collect();
        }
        if !self.picker_filters_log() {
            return rows;
        }
        // 日志的分支筛选：与平时同样的分组、目录（日志左侧的分支面板也是这样），最上面是
        // 「全部分支」「本地分支」「远程分支」（有收藏分支时再加「收藏分支」），没有「最近」
        // 一组（见 `without_recent`），筛选不新建分支。
        let mut scopes = Vec::new();
        if query.is_empty() {
            scopes.extend([BranchRow::All, BranchRow::LocalAll, BranchRow::RemoteAll]);
            if !self.favorite_branches_for_current().is_empty() {
                scopes.push(BranchRow::FavoriteAll);
            }
        }
        let rows = rows
            .into_iter()
            .filter(|r| !matches!(r, BranchRow::Create(_)));
        scopes.into_iter().chain(rows).collect()
    }

    fn set_branch_rows(&mut self, rows: Vec<BranchRow>) {
        self.overlays.picker.hits = (0..rows.len()).collect();
        self.overlays.picker.branch_rows = Some(rows);
    }

    /// 返回向下（`down`）或向上移动一步后选中的行，跳过分组标题；到达两端后不动。
    pub(in crate::app) fn branch_picker_step(&self, down: bool) -> usize {
        let rows = self
            .overlays
            .picker
            .branch_rows
            .as_deref()
            .unwrap_or_default();
        let at = self.overlays.picker.selected;
        let next = if down {
            (at + 1 < rows.len()).then_some(at + 1)
        } else {
            at.checked_sub(1)
        };
        next.unwrap_or(at)
    }

    /// 确认选中的行。
    pub(in crate::app) fn branch_picker_accept(&mut self) {
        let row = (self.overlays.picker.branch_rows.as_ref())
            .and_then(|rows| rows.get(self.overlays.picker.selected))
            .cloned();
        if self.picker_chooses_form_base() {
            let chosen = match &row {
                Some(BranchRow::CurrentHead(_)) => Some(None),
                Some(BranchRow::Branch { index, .. }) => self
                    .git
                    .branches
                    .get(*index)
                    .map(|branch| (!branch.current).then(|| branch.name.clone())),
                _ => None,
            };
            if let Some(base) = chosen {
                self.close_picker();
                self.choose_form_base(base);
                return;
            }
        }
        // 比较：选分支或标签后与目标文件或当前分支比较，分组和目录仍然展开或收起。读取时写出
        // 完整的引用名：短名称在标签、本地分支、远程分支同名时按 Git 的顺序解析，可能指向别处。
        if self.picker_compares_branch() {
            let chosen = match &row {
                Some(BranchRow::Branch { index, .. }) => self.git.branches.get(*index).map(|b| {
                    let kind = if b.remote { "remotes" } else { "heads" };
                    (format!("refs/{kind}/{}", b.name), b.name.clone())
                }),
                Some(BranchRow::Tag(index)) => self
                    .git
                    .tags
                    .get(*index)
                    .map(|tag| (format!("refs/tags/{tag}"), tag.clone())),
                _ => None,
            };
            if let Some((rev, label)) = chosen {
                let target = self.overlays.picker.compare_file.take();
                self.close_picker();
                match target {
                    // 目标是仓库根目录时比较整个分支，从当前分支的改动看起。
                    Some((root, path)) if root == path => {
                        self.git_compare_branch(rev, label, false);
                    }
                    Some((root, path)) => self.compare_file_with_branch(root, path, rev, label),
                    None => self.change_compare_target(rev, label),
                }
                return;
            }
            if matches!(
                row,
                Some(
                    BranchRow::Create(_)
                        | BranchRow::All
                        | BranchRow::LocalAll
                        | BranchRow::RemoteAll
                        | BranchRow::FavoriteAll
                )
            ) {
                return;
            }
        }
        // 日志的分支筛选：选分支、标签只看它的提交，选范围行按全部、仅本地或仅远程筛选，
        // 组、目录仍然展开或收起。
        if self.picker_filters_log() {
            let scope = match &row {
                Some(BranchRow::All) => Some(BranchScope::All),
                Some(BranchRow::LocalAll) => Some(BranchScope::Local),
                Some(BranchRow::RemoteAll) => Some(BranchScope::Remote),
                _ => None,
            };
            if let Some(scope) = scope {
                self.close_picker();
                self.change_log_query(|q| {
                    q.branches.clear();
                    q.branch_scope = scope;
                });
                return;
            }
            if matches!(row, Some(BranchRow::FavoriteAll)) {
                let branches: Vec<String> = self
                    .favorite_branches_for_current()
                    .iter()
                    .filter_map(|(remote, name)| {
                        self.git
                            .branches
                            .iter()
                            .find(|b| b.remote == *remote && b.name == *name)
                            .map(|b| b.name.clone())
                    })
                    .collect();
                if !branches.is_empty() {
                    self.close_picker();
                    self.change_log_query(|q| {
                        q.branch_scope = BranchScope::All;
                        q.branches = branches;
                    });
                }
                return;
            }
            let chosen = match &row {
                Some(BranchRow::Branch { index, .. }) => {
                    self.git.branches.get(*index).map(|b| b.name.clone())
                }
                Some(BranchRow::Tag(index)) => self.git.tags.get(*index).cloned(),
                _ => None,
            };
            if let Some(branch) = chosen {
                self.close_picker();
                self.change_log_query(|q| {
                    q.branch_scope = BranchScope::All;
                    q.branches = vec![branch];
                });
                return;
            }
            if matches!(row, Some(BranchRow::Create(_))) {
                return;
            }
        }
        if let Some(((remote, path), _)) = row.as_ref().and_then(BranchRow::fold_key) {
            self.toggle_branch_folder(remote, path);
            return;
        }
        match row {
            Some(BranchRow::Tag(index)) => self.run_picker_tag(None, index),
            Some(BranchRow::Branch { index, .. }) => self.pick_branch(index),
            Some(BranchRow::Create(name)) => self.create_branch_from_picker(name, None),
            _ => {}
        }
    }

    /// 选了第 `index` 个分支：当前分支只关闭选择器；被别的工作树占着时切到那个工作树；不能签出
    /// 的（工作树目录已不在）打开操作菜单，灰掉的菜单项说明原因；有未提交的更改时先询问。
    pub(in crate::app) fn pick_branch(&mut self, index: usize) {
        let Some(branch) = self.git.branches.get(index).cloned() else {
            return;
        };
        let local = local_name(&branch);
        if branch.current {
            self.close_picker();
            return;
        }
        if self.git.stale_branches().contains(&local) {
            self.open_branch_row_menu(MenuTarget::BranchOps(index));
            return;
        }
        if let Some(i) = self.git.worktree_holding(local) {
            self.close_picker();
            self.open_worktree_asking(i);
            return;
        }
        let changes = self.git.status.as_ref().map_or(0, tracked_changes);
        self.close_picker();
        // 未跟踪的文件不计入：它们同样可能使 git 拒绝切换，由 `switch_branch` 处理。
        if changes == 0 {
            self.switch_branch(branch, false);
            return;
        }
        let head = (self.git.branches.iter())
            .find(|b| b.current)
            .map_or("HEAD", |b| b.name.as_str());
        let message = t!("git-switch-dirty", branch = local);
        let detail = t!("git-switch-dirty-detail", current = head, count = changes);
        let buttons = vec![
            AlertButton::new(t!("git-switch-carry")),
            AlertButton::new(t!("git-switch-stash")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(&message, &detail, buttons, None, move |choice, _| {
            (choice < 2).then(|| UserEvent::GitSwitchBranch(branch.clone(), choice == 1))
        });
    }

    /// 切换到 `branch`；`stash` 时先储藏未提交的更改，否则更改留在工作区。
    pub(in crate::app) fn switch_branch(&mut self, branch: Branch, stash: bool) {
        if stash {
            self.stash_then_checkout(branch);
        } else {
            self.carry_then_checkout(branch);
        }
    }

    fn toggle_branch_folder(&mut self, remote: bool, path: String) {
        let before = self.picker_fold_before();
        let key = (remote, path);
        let form_base = self.picker_chooses_form_base();
        let folders = if form_base {
            &mut self.overlays.picker.form_branch_folders
        } else {
            &mut self.git.branch_folders
        };
        if !folders.remove(&key) {
            folders.insert(key);
        }
        if !form_base {
            self.git.refs_version += 1;
        }
        let branches = self.git.branches.clone();
        self.keep_branch_selection(&branches);
        self.start_picker_fold(before);
    }

    /// 处理没有查询时的左右键：右键展开目录、打开分支的操作菜单，左键收起目录、回到上一级目录。
    /// 返回是否已处理；有查询时左右键移动输入框的光标。
    pub(in crate::app) fn branch_picker_side(&mut self, right: bool) -> bool {
        if !self.picker_lists_branches() || !self.overlays.picker.input.text().is_empty() {
            return false;
        }
        let Some(row) = (self.overlays.picker.branch_rows.as_ref())
            .and_then(|rows| rows.get(self.overlays.picker.selected))
            .cloned()
        else {
            return false;
        };
        if let Some(((remote, path), open)) = row.fold_key() {
            if open != right {
                self.toggle_branch_folder(remote, path);
            } else if right {
                self.overlays.picker.selected = self.branch_picker_step(true);
                self.overlays.picker.default = None;
                self.picker_reveal();
                self.request_redraw();
            } else {
                self.select_parent_branch_folder();
            }
            return true;
        }
        match (row, right) {
            (BranchRow::Tag(index), true) if self.picker_has_branch_menus() => {
                self.open_branch_row_menu(MenuTarget::TagOps(index));
            }
            (BranchRow::Branch { index, .. }, true) if self.picker_has_branch_menus() => {
                self.open_branch_row_menu(MenuTarget::BranchOps(index));
            }
            (_, false) => self.select_parent_branch_folder(),
            _ => {}
        }
        true
    }

    /// 选中当前行所在的目录；已经在最外层时不动。
    fn select_parent_branch_folder(&mut self) {
        let rows = self
            .overlays
            .picker
            .branch_rows
            .as_deref()
            .unwrap_or_default();
        let depth_of = |row: &BranchRow| match row {
            BranchRow::Folder { depth, .. } | BranchRow::Branch { depth, .. } => Some(*depth),
            _ => None,
        };
        let Some(depth) = rows.get(self.overlays.picker.selected).and_then(depth_of) else {
            return;
        };
        // 远程分支一组没有层数，`None` 比任何层数都小：最外层的远程分支回到这一组。
        let parent = (0..self.overlays.picker.selected).rev().find(|&i| {
            matches!(
                rows[i],
                BranchRow::Folder { .. }
                    | BranchRow::Favorites { .. }
                    | BranchRow::Remotes { .. }
                    | BranchRow::Locals { .. }
            ) && depth_of(&rows[i]) < Some(depth)
        });
        if let Some(parent) = parent {
            self.overlays.picker.selected = parent;
            self.overlays.picker.default = None;
            self.picker_reveal();
            self.request_redraw();
        }
    }

    /// 对第 `index` 个标签执行 `op`：`None` 是签出它指向的提交（先确认），其余见 [`TagOp`]。
    pub(in crate::app) fn run_picker_tag(&mut self, op: Option<TagOp>, index: usize) {
        let Some(name) = self.git.tags.get(index).cloned() else {
            return;
        };
        self.close_picker();
        match op {
            Some(op) => self.run_tag_op(op, name),
            None => self.confirm_log(crate::app::git::log::LogConfirmed::CheckoutTag(name)),
        }
    }

    /// 在选中行的右端弹出菜单 `target`。
    pub(in crate::app) fn open_branch_row_menu(&mut self, target: MenuTarget) {
        let parts = crate::app::workspace::picker::picker_parts(self, self.layout.picker);
        let row = parts.row(self.overlays.picker.selected, self.overlays.picker.scroll);
        self.open_context_menu(target, (row.right() - 14.0, row.bottom()));
    }

    /// 关闭选择器，从 `from`（`None` 是当前分支）新建分支 `name` 并切换过去。
    fn create_branch_from_picker(&mut self, name: String, from: Option<String>) {
        self.close_picker();
        self.git_new_branch(name, from, true, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_branch(name: &str, current: bool, time: i64) -> Branch {
        Branch {
            name: name.to_owned(),
            oid: String::new(),
            current,
            remote: false,
            local: String::new(),
            upstream: None,
            ahead: 0,
            behind: 0,
            gone: false,
            time,
        }
    }

    #[test]
    fn current_local_branch_is_pinned_with_full_name_and_others_sort_by_name() {
        let branches = vec![
            local_branch("z-branch", false, 500),
            local_branch("feat/foo/bar", true, 100),
            local_branch("a-branch", false, 10),
            local_branch("feat/other", false, 900),
            local_branch("bug/fix", false, 20),
        ];
        let toggled = HashSet::new();
        let list = BranchList {
            branches: &branches,
            recent: &[],
            favorites: &[],
            query: &[],
            text: "",
            toggled: &toggled,
            tags: &[],
        };
        let rows = branch_rows(&list);
        assert_eq!(
            rows,
            vec![
                BranchRow::Locals {
                    recent: false,
                    count: 5,
                    open: true,
                },
                BranchRow::Branch {
                    index: 1,
                    depth: 0,
                    label: "feat/foo/bar".to_owned(),
                },
                BranchRow::Folder {
                    remote: false,
                    path: "bug".to_owned(),
                    label: "bug".to_owned(),
                    depth: 0,
                    count: 1,
                    open: false,
                },
                BranchRow::Folder {
                    remote: false,
                    path: "feat".to_owned(),
                    label: "feat".to_owned(),
                    depth: 0,
                    count: 1,
                    open: false,
                },
                BranchRow::Branch {
                    index: 2,
                    depth: 0,
                    label: "a-branch".to_owned(),
                },
                BranchRow::Branch {
                    index: 0,
                    depth: 0,
                    label: "z-branch".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn favorite_branches_are_pinned_in_local_and_remote_groups() {
        let mut remote_fav = local_branch("origin/feat/pinned", false, 30);
        remote_fav.remote = true;
        let mut remote_other = local_branch("origin/feat/other", false, 40);
        remote_other.remote = true;
        let branches = vec![
            local_branch("main", false, 100),
            local_branch("feat/current", true, 200),
            local_branch("feat/star", false, 50),
            local_branch("feat/normal", false, 60),
            remote_fav,
            remote_other,
        ];
        let favorites = vec![
            (false, "feat/star".to_owned()),
            (false, "main".to_owned()),
            (true, "origin/feat/pinned".to_owned()),
        ];
        // 展开远程分组以验证远程收藏置顶。
        let mut toggled = HashSet::new();
        toggled.insert((true, String::new()));
        let list = BranchList {
            branches: &branches,
            recent: &[],
            favorites: &favorites,
            query: &[],
            text: "",
            toggled: &toggled,
            tags: &[],
        };
        let rows = branch_rows(&list);
        assert_eq!(
            rows,
            vec![
                BranchRow::Favorites {
                    count: 3,
                    open: true,
                },
                BranchRow::Branch {
                    index: 2,
                    depth: 0,
                    label: "feat/star".to_owned(),
                },
                BranchRow::Branch {
                    index: 0,
                    depth: 0,
                    label: "main".to_owned(),
                },
                BranchRow::Branch {
                    index: 4,
                    depth: 0,
                    label: "feat/pinned".to_owned(),
                },
                BranchRow::Locals {
                    recent: false,
                    count: 4,
                    open: true,
                },
                BranchRow::Branch {
                    index: 1,
                    depth: 0,
                    label: "feat/current".to_owned(),
                },
                BranchRow::Branch {
                    index: 2,
                    depth: 0,
                    label: "feat/star".to_owned(),
                },
                BranchRow::Branch {
                    index: 0,
                    depth: 0,
                    label: "main".to_owned(),
                },
                BranchRow::Folder {
                    remote: false,
                    path: "feat".to_owned(),
                    label: "feat".to_owned(),
                    depth: 0,
                    count: 1,
                    open: false,
                },
                BranchRow::Remotes {
                    count: 2,
                    open: true,
                },
                BranchRow::Branch {
                    index: 4,
                    depth: 0,
                    label: "feat/pinned".to_owned(),
                },
                BranchRow::Folder {
                    remote: true,
                    path: "feat".to_owned(),
                    label: "feat".to_owned(),
                    depth: 0,
                    count: 1,
                    open: false,
                },
            ]
        );
    }
}
