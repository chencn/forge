//! Git 的分支操作：点提交视图的分支行、状态栏的分支名打开分支选择器（见 `picker`）。
//!
//! 提交视图标题行的「⋯」里有获取、拉取、推送、新建分支、新建工作树和储藏；每个分支另有操作菜单：
//! 签出、在新工作树中签出、从这里新建分支、拉取、推送、合并到当前分支、变基、删除。操作都在
//! 后台运行，同一时刻只做一件，运行期间状态栏的分支名后面显示在做什么；做完在状态栏说结论（失败
//! 时右上角说原因）、刷新仓库状态，并重新读被改动过的文件。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender, channel};

use winc_editor::git::{Branch, BranchDeleted, Carried, Git, Operation, Remote, Stash};
use winc_i18n::t;

use super::commit::{COMMITTED_SHOWN, PushIntent};
use super::question;
use super::unusable;
use super::worktree::RemoveCheck;
use crate::app::NoticeKind;
use crate::app::animation::{Clock, TREE_ANIMATION};
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use crate::app::{AlertButton, App, UserEvent};
use crate::askpass::{Listener, Question};

/// 对一个分支做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BranchOp {
    /// 签出该分支；远程分支签出成同名的本地分支并跟踪它。
    Checkout,
    /// 在新工作树中签出（`App::new_worktree_for`），建好在新窗口打开。
    NewWorktree,
    /// 从该分支新建分支（输入名字）。
    NewFrom,
    /// 合并到当前分支。
    Merge,
    /// 把当前分支变基到该分支上。
    Rebase,
    /// 重命名（输入新名字），只用于本地分支。
    Rename,
    /// 收藏或取消收藏分支（按仓库持久化保存，并在分组内置顶）。
    ToggleFavorite,
    /// 把分支名复制到剪贴板；当前分支和远程分支同样可用。
    CopyName,
    /// 删除本地或远程跟踪分支（先确认；本地未合并的再确认一次才强制删除）。
    Delete,
    /// 和当前分支比较：打开日志，列出一方自分叉以来的改动（见 `App::git_compare_branch`）。
    Compare,
    /// 拉取：当前分支按设置拉取，其他分支快进到上游。
    Pull,
    /// 推送到上游，没有上游时发布。
    Push,
    /// 在浏览器中打开远程仓库里的这个分支（本地分支是它的上游）。
    OpenInBrowser,
    /// 复制远程仓库里这个分支的网页链接。
    CopyWebLink,
}

impl BranchOp {
    /// 操作菜单的各组，顺序就是菜单里的顺序：切换和新建、比较和网页、拉取和推送、合到当前
    /// 分支、重命名和复制、删除。
    const GROUPS: [&[BranchOp]; 5] = [
        &[BranchOp::Checkout, BranchOp::NewWorktree, BranchOp::NewFrom],
        &[
            BranchOp::Compare,
            BranchOp::OpenInBrowser,
            BranchOp::CopyWebLink,
        ],
        &[BranchOp::Pull, BranchOp::Push],
        &[BranchOp::Merge, BranchOp::Rebase],
        &[
            BranchOp::ToggleFavorite,
            BranchOp::Rename,
            BranchOp::CopyName,
            BranchOp::Delete,
        ],
    ];

    /// 菜单里的文字：不写分支名。菜单是从这个分支的那一行弹出来的，另一边总是当前分支。
    pub fn label(self) -> &'static str {
        match self {
            BranchOp::Checkout => t!("git-branch-checkout"),
            BranchOp::NewWorktree => t!("git-branch-checkout-new-worktree"),
            BranchOp::NewFrom => t!("git-branch-new-from"),
            BranchOp::Merge => t!("git-branch-merge-into-current"),
            BranchOp::Rebase => t!("git-branch-rebase-current-onto"),
            BranchOp::ToggleFavorite => t!("git-branch-favorite"),
            BranchOp::Rename => t!("git-branch-rename"),
            BranchOp::CopyName => t!("git-branch-copy-name"),
            BranchOp::Delete => t!("git-branch-delete"),
            BranchOp::Compare => t!("git-branch-compare-with-current"),
            BranchOp::Pull => t!("menu-git-pull"),
            BranchOp::Push => t!("menu-git-push"),
            BranchOp::OpenInBrowser => t!("git-open-in-browser"),
            BranchOp::CopyWebLink => t!("git-copy-web-link"),
        }
    }
}

/// 对日志里一个标签做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TagOp {
    /// 从该标签新建分支（输入名字）。
    NewBranch,
    /// 把该标签指向的提交合并到当前分支。
    Merge,
    /// 推送到远程仓库。
    Push,
    /// 把标签名复制到剪贴板。
    CopyName,
    /// 删除本地标签（先确认）。
    Delete,
    /// 从远程仓库删除（先确认）。
    DeleteRemote,
}

impl TagOp {
    /// 全部操作，顺序就是子菜单里的顺序。
    pub const ALL: [TagOp; 6] = [
        TagOp::NewBranch,
        TagOp::Merge,
        TagOp::Push,
        TagOp::CopyName,
        TagOp::Delete,
        TagOp::DeleteRemote,
    ];

    /// 子菜单里的文字。
    pub fn label(self) -> &'static str {
        match self {
            TagOp::NewBranch => t!("git-tag-new-branch"),
            TagOp::Merge => t!("git-branch-merge-into-current"),
            TagOp::Push => t!("git-tag-push"),
            TagOp::CopyName => t!("git-tag-copy-name"),
            TagOp::Delete => t!("git-tag-delete"),
            TagOp::DeleteRemote => t!("git-tag-delete-remote"),
        }
    }

    /// 是否修改仓库；修改仓库的操作在另一个 Git 操作运行时不可用。
    pub fn changes_repository(self) -> bool {
        self != TagOp::CopyName
    }
}

/// 对一个远程仓库做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RemoteOp {
    /// 修改地址。
    Edit,
    /// 移除（先确认）。
    Remove,
}

impl RemoteOp {
    /// 子菜单里的文字。
    pub fn label(self) -> &'static str {
        match self {
            RemoteOp::Edit => t!("git-remote-edit"),
            RemoteOp::Remove => t!("git-remote-remove"),
        }
    }
}

/// 对一条储藏做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StashOp {
    /// 应用到工作区，储藏留着（`stash apply`）。
    Apply,
    /// 应用到工作区并删掉这条储藏（`stash pop`）。
    Pop,
    /// 删掉这条储藏（`stash drop`，先确认）。
    Drop,
}

impl StashOp {
    /// 全部操作，顺序就是子菜单里的顺序。
    pub const ALL: [StashOp; 3] = [StashOp::Apply, StashOp::Pop, StashOp::Drop];

    /// 子菜单里的文字。
    pub fn label(self) -> &'static str {
        match self {
            StashOp::Apply => t!("git-stash-apply"),
            StashOp::Pop => t!("git-stash-pop"),
            StashOp::Drop => t!("git-stash-drop"),
        }
    }
}

/// 一次操作成功之后要做的事。
pub(super) enum Then {
    /// 没有了：说一声做完了。
    Nothing,
    /// 工作树变了：重新取工作树列表。
    Refresh,
    /// 新建了工作树或克隆了仓库：重新取列表，打开它；`true` 是在新窗口打开。
    Open(PathBuf, bool),
    /// 当前目录成为了仓库：重新查找仓库。
    Rescan,
    /// 读取好了交互式变基的范围：打开对话框，不说做完了。
    RebasePlan(Box<winc_editor::git::RebasePlan>),
    /// 读取好了改写历史要用的内容：打开对话框或确认（[`App::history_loaded`]），不说做完了。
    History(Box<super::rewrite::Loaded>),
    /// 检查完要移除的工作树：确认以后移除（[`App::confirm_remove_worktree`]），不说做完了。
    ConfirmRemove(RemoveCheck),
    /// 同步需要强制推送：确认以后推送（[`App::confirm_force_push`]），不说做完了；内容是上游将被
    /// 替换的提交数。
    ConfirmForcePush(usize),
    /// 操作已完成，但有需要用户处理的情况：显示这条提示，不说做完了。
    Warn(String),
    /// 要删除的分支未完全合并：确认以后强制删除（[`App::confirm_force_delete_branch`]），不说
    /// 做完了；内容是分支名，以及确认时是否勾选一并删除上游远程。
    ConfirmForceDelete(String, bool),
    /// 重命名分支完成：把收藏记录从旧分支名迁移到新分支名。
    RenamedBranch(String, String),
}

/// 一次操作的结果。
struct Done {
    /// 第几个操作（[`BranchState::started`]）：换目录以后又起了新操作时，认得出这是之前的。
    id: u64,
    /// 在哪个仓库里做的；操作开始时当前目录不是仓库时为 `None`。
    root: Option<PathBuf>,
    /// 做的是什么（「推送」「签出「dev」」），用在提示里。
    what: String,
    result: Result<(String, Then), String>,
}

/// 输入请求从后台线程到界面线程的通道，每项是所属操作的编号和请求。
type QuestionChannel = (Sender<(u64, Question)>, Receiver<(u64, Question)>);

/// 分支操作的状态。
pub(crate) struct BranchState {
    /// 正在做的事；状态栏的分支名后面显示它。
    pub running: Option<String>,
    /// 上一个操作成功后，同步控件显示对勾的时钟。
    pub finished: Option<Clock>,
    /// 起过几个操作；正在做的是第几个。
    pub(in crate::app) started: u64,
    results: (Sender<Done>, Receiver<Done>),
    /// 后台送达的输入请求及其所属操作的编号。
    pub(super) questions: QuestionChannel,
    /// 对话框正在处理的请求：所属操作的编号和答复通道；丢弃通道表示取消。
    pub(in crate::app) asking: Option<(super::question::Asker, Sender<String>)>,
    /// 正在询问的登录请求的「记住密码」标记；该请求不提供此选项时为 `None`。
    pub(in crate::app) remember: Option<Arc<AtomicBool>>,
    /// 用户是否取消了当前操作的输入请求；为真时该操作的失败不按错误提示。
    pub(in crate::app) declined: bool,
    /// 可以取消的操作（克隆）的编号及其取消标记；操作结束时清除。
    pub(in crate::app) cancel: Option<(u64, winc_editor::format::Cancel)>,
    /// 登录对话框中填写的密码、提问的来源及其远程地址，用于答复同一来源随后的密码请求，
    /// 该来源结束时清除。
    pub(in crate::app) password: Option<(super::question::Asker, String, String)>,
}

impl Default for BranchState {
    fn default() -> Self {
        BranchState {
            running: None,
            finished: None,
            started: 0,
            results: channel(),
            questions: channel(),
            asking: None,
            remember: None,
            declined: false,
            cancel: None,
            password: None,
        }
    }
}

/// 提交视图「⋯」里的 Git 操作：进行中的合并、变基的继续、跳过和中止，储藏更改，远程仓库。
///
/// 拉取、推送、获取和新建分支、工作树都在分支选择器里，各条储藏在改动列表下面的储藏一组里，回滚
/// 勾选的文件在组标题上，这里不再列出。
pub(crate) fn branch_menu(
    remotes: &[Remote],
    operation: Option<Operation>,
    busy: bool,
) -> Vec<MenuEntry> {
    use MenuCommand::*;
    let mut entries = Vec::new();
    // 合并、变基停下来等着处理冲突：最上面是继续和中止。
    if let Some(operation) = operation {
        entries.push(MenuEntry::Item(GitContinue, !busy));
        // 合并只有一个提交，没有可以跳过的。
        if operation != Operation::Merge {
            entries.push(MenuEntry::Item(GitSkip, !busy));
        }
        entries.push(MenuEntry::Item(GitAbort, !busy));
        entries.push(MenuEntry::Separator);
    }
    entries.push(MenuEntry::Item(GitStash, !busy));
    entries.push(MenuEntry::Separator);
    // 远程仓库：每个远程一个子菜单（修改地址、移除），最后是添加。
    let mut items: Vec<MenuEntry> = (remotes.iter().enumerate())
        .map(|(i, remote)| {
            let ops = [RemoteOp::Edit, RemoteOp::Remove]
                .into_iter()
                .map(|op| MenuEntry::Item(GitRemote(op, i), !busy))
                .collect();
            MenuEntry::Submenu(remote.name.clone(), ops)
        })
        .collect();
    if !remotes.is_empty() {
        items.push(MenuEntry::Separator);
    }
    items.push(MenuEntry::Item(GitAddRemote, !busy));
    entries.push(MenuEntry::Submenu(t!("git-remotes-menu").to_owned(), items));
    entries
}

/// 分支选择器里第 `index` 个标签的操作菜单，和分支的菜单同样分组：签出和新建、合并到当前
/// 分支、推送、复制名字和删除，组之间有分隔线。
pub(crate) fn tag_ops(index: usize, busy: bool) -> Vec<MenuEntry> {
    let item = |op: Option<TagOp>| {
        let enabled = !busy || op.is_some_and(|op| !op.changes_repository());
        MenuEntry::Item(MenuCommand::PickerTag(op, index), enabled)
    };
    vec![
        item(None),
        item(Some(TagOp::NewBranch)),
        MenuEntry::Separator,
        item(Some(TagOp::Merge)),
        MenuEntry::Separator,
        item(Some(TagOp::Push)),
        MenuEntry::Separator,
        item(Some(TagOp::CopyName)),
        item(Some(TagOp::Delete)),
        item(Some(TagOp::DeleteRemote)),
    ]
}

/// 第 `index` 条储藏的菜单：应用、应用并删除，分隔线，删除（删除先确认）。
pub(crate) fn stash_ops(index: usize, busy: bool) -> Vec<MenuEntry> {
    let mut ops: Vec<MenuEntry> = (StashOp::ALL.into_iter())
        .map(|op| MenuEntry::Item(MenuCommand::GitStashOp(op, index), !busy))
        .collect();
    ops.insert(2, MenuEntry::Separator);
    ops
}

/// 全部储藏的菜单，每条一个子菜单（见 [`stash_ops`]）：提交视图里储藏多到列不下时弹出。
pub(crate) fn stash_menu(stashes: &[Stash], busy: bool) -> Vec<MenuEntry> {
    let mut menu: Vec<_> = stashes
        .iter()
        .enumerate()
        .map(|(i, stash)| MenuEntry::Submenu(stash_title(stash), stash_ops(i, busy)))
        .collect();
    if !stashes.is_empty() {
        menu.push(MenuEntry::Separator);
        menu.push(MenuEntry::Item(MenuCommand::GitDropAllStashes, !busy));
    }
    menu
}

/// 分支选择器里第 `index` 个分支的操作菜单：按 `BranchOp::GROUPS` 分组，组之间有分隔线。
///
/// `branches` 是本地分支在前、远程分支在后的列表，当前分支只能从它新建分支、拉取、推送、
/// 重命名和复制名字；`held` 是被别的工作树签出的本地分支，它们的「签出」是切到那个工作树，
/// 不能删除、拉取；`stale` 是被目录已经不在的工作树占着的分支，git 仍然不允许签出、删除，要先
/// 清理。仓库没有远程（`has_remotes` 为假）时没有「拉取」；远程仓库没有网页（`web` 为假）时
/// 没有「在浏览器中打开」和「复制网页链接」。远程跟踪分支可以删除（推送删除），但不能重命名。
pub(crate) fn branch_ops(
    index: usize,
    branches: &[Branch],
    held: &[&str],
    stale: &[&str],
    busy: bool,
    has_remotes: bool,
    web: bool,
) -> Vec<MenuEntry> {
    use MenuCommand::GitBranch;
    let Some(branch) = branches.get(index) else {
        return Vec::new();
    };
    let current = branches.iter().find(|b| b.current).map(|b| b.name.as_str());
    let items = |group: &[BranchOp]| -> Vec<MenuEntry> {
        group
            .iter()
            .copied()
            .filter(|op| match op {
                BranchOp::Pull if !has_remotes => false,
                // 远程仓库有网页、分支在远程仓库里（远程分支，或有上游的本地分支）时才有网页。
                BranchOp::OpenInBrowser | BranchOp::CopyWebLink => {
                    web && (branch.remote || branch.upstream.is_some())
                }
                // 当前分支不能签出、合并、变基、删除自己。
                _ if branch.current => matches!(
                    op,
                    BranchOp::NewFrom
                        | BranchOp::Pull
                        | BranchOp::Push
                        | BranchOp::ToggleFavorite
                        | BranchOp::Rename
                        | BranchOp::CopyName
                ),
                // 远程分支不在这里拉取、推送。
                BranchOp::Pull | BranchOp::Push => !branch.remote,
                // 已经在其他工作树里签出着、又是当前分支（`origin/main` 在 `main` 上）：
                // 不能再签出该分支。
                BranchOp::NewWorktree => {
                    let local = local_name(branch);
                    !held.contains(&local) && !stale.contains(&local) && Some(local) != current
                }
                // 远程分支不能重命名；删除可以（推送到远程删除）。
                BranchOp::Rename => !branch.remote,
                _ => true,
            })
            .map(|op| {
                // 被别的工作树签出的本地分支 git 不允许删除；签出就是切到那个工作树，不改仓库，忙的
                // 时候也能点。远程分支的删除只受「忙」限制。远程分支看签出后的本地分支。
                let elsewhere = held.contains(&local_name(branch));
                let gone = stale.contains(&local_name(branch));
                let enabled = match op {
                    BranchOp::Delete if branch.remote => !busy,
                    BranchOp::Delete => !busy && !elsewhere && !gone,
                    // 复制名字与收藏不改仓库，忙的时候也能点。
                    BranchOp::ToggleFavorite
                    | BranchOp::CopyName
                    | BranchOp::OpenInBrowser
                    | BranchOp::CopyWebLink => true,
                    BranchOp::Checkout if elsewhere => true,
                    BranchOp::Checkout if gone => false,
                    // 没有上游（含上游已被删除）时无从拉取；在其他工作树签出的分支 git 不允许更新。
                    BranchOp::Pull => !busy && branch.upstream.is_some() && !elsewhere,
                    _ => !busy,
                };
                MenuEntry::Item(GitBranch(op, index), enabled)
            })
            .collect()
    };
    let mut entries = Vec::new();
    for group in BranchOp::GROUPS {
        let group = items(group);
        if !group.is_empty() && !entries.is_empty() {
            entries.push(MenuEntry::Separator);
        }
        entries.extend(group);
    }
    entries
}

/// 签出分支 `branch` 得到的本地分支名：远程分支去掉远程名（`origin/dev` → `dev`）。
pub(crate) fn local_name(branch: &Branch) -> &str {
    if branch.remote {
        branch
            .name
            .split_once('/')
            .map_or(branch.name.as_str(), |(_, l)| l)
    } else {
        &branch.name
    }
}

/// 把「远程名/分支名」拆成（远程，分支）；远程名可含 `/`，按已知远程名匹配最长的一个。
pub(crate) fn split_upstream<'a>(
    upstream: &'a str,
    remotes: &'a [String],
) -> Option<(&'a str, &'a str)> {
    remotes
        .iter()
        .filter(|r| upstream.starts_with(&format!("{r}/")))
        .max_by_key(|r| r.len())
        .map(|r| (r.as_str(), &upstream[r.len() + 1..]))
}

/// 储藏在菜单里的名字：git 记下的说明去掉「On main: 」这样的开头。
///
/// 超过 40 个字符的截短并加省略号（菜单一行放得下的长度）。
pub(crate) fn stash_title(stash: &Stash) -> String {
    let message = stash
        .message
        .split_once(": ")
        .map_or(stash.message.as_str(), |(_, rest)| rest);
    let mut title: String = message.chars().take(40).collect();
    if message.chars().count() > 40 {
        title.push('…');
    }
    title
}

impl App {
    /// 推送当前分支要做的事：有上游时推送，没有时发布到 `publish_remote`（状态还没读到时按
    /// `origin`、第一个远程的顺序选择）；没有远程时提示原因并返回 `None`。
    pub(in crate::app) fn push_intent(&mut self) -> Option<PushIntent> {
        if self.has_upstream() {
            return Some(PushIntent::Push);
        }
        let fallback = (self.git.remotes.iter())
            .find(|r| *r == "origin")
            .or(self.git.remotes.first());
        let remote = self.git.publish_remote.clone().or(fallback.cloned());
        if remote.is_none() {
            self.notify(NoticeKind::Warning, t!("git-push-no-remote"));
        }
        remote.map(PushIntent::Publish)
    }

    /// 发布分支 `branch` 去往的地方不是远程上的同名分支（配置了推送的引用，例如代码评审）时返回
    /// 它；这时发布不设上游。
    pub(crate) fn publish_elsewhere(&self, branch: &str) -> Option<&str> {
        let target = self.git.push_target.as_deref()?;
        let remote = self.git.publish_remote.as_deref()?;
        (target != format!("{remote}/{branch}")).then_some(target)
    }

    /// 拉取、同步时是否变基（设置 `git.pull`）；按 Git 的配置时为 `None`。
    pub(in crate::app) fn pull_mode(&self) -> Option<bool> {
        self.config.git_pull.unwrap_or_default().rebase()
    }

    /// 拉取当前分支时实际是否变基：设置指明了方式时按设置，否则按 Git 的配置。
    pub(in crate::app) fn pulls_with_rebase(&self) -> bool {
        self.pull_mode().unwrap_or(self.git.pull_rebase)
    }

    pub(in crate::app) fn has_upstream(&self) -> bool {
        self.git
            .branches
            .iter()
            .any(|b| b.current && b.upstream.is_some())
    }

    /// 在指定仓库根目录 `root` 执行同步操作（拉取、获取、推送）。
    ///
    /// 若 `root` 为当前仓库则直接复用 [`Self::run_branch_command`]（含推送预览确认）；
    /// 若为子仓或其他仓库则在后台直接针对该目录执行，不强制切换当前仓库。
    pub(in crate::app) fn run_repo_sync_command(&mut self, root: PathBuf, command: MenuCommand) {
        if self.git.root.as_deref() == Some(root.as_path()) {
            self.run_branch_command(command);
            return;
        }
        use MenuCommand::*;
        match command {
            GitFetch => self.git_operate_in(root, t!("git-op-fetch").into(), |git, root| {
                git.operate(root, &["fetch", "--all", "--prune"])
                    .map(|summary| (summary, Then::Nothing))
            }),
            GitPull | GitPullRebase | GitPullMerge => {
                let (what, rebase) = match command {
                    GitPullRebase => (t!("git-op-pull-rebase"), Some(true)),
                    GitPullMerge => (t!("git-op-pull-merge"), Some(false)),
                    _ => (t!("git-op-pull"), self.pull_mode()),
                };
                self.git_operate_in(root, what.into(), move |git, root| {
                    keep_changes(git, root, what, |git| git.pull(root, rebase))
                });
            }
            GitPush => self.git_operate_in(root, t!("git-op-push").into(), |git, root| {
                let upstream = [
                    "rev-parse",
                    "--abbrev-ref",
                    "--symbolic-full-name",
                    "@{upstream}",
                ];
                let tracked = git.operate(root, &upstream).is_ok();
                git.push(root, tracked)
                    .map(|summary| (summary, Then::Nothing))
            }),
            _ => {}
        }
    }

    /// 执行提交视图「⋯」里的 Git 操作 `command`。
    pub(in crate::app) fn run_branch_command(&mut self, command: MenuCommand) {
        use MenuCommand::*;
        match command {
            GitFetch => self.git_operate(t!("git-op-fetch").into(), |git, root| {
                git.operate(root, &["fetch", "--all", "--prune"])
            }),
            GitPull | GitPullRebase | GitPullMerge => {
                let (what, rebase) = match command {
                    GitPullRebase => (t!("git-op-pull-rebase"), Some(true)),
                    GitPullMerge => (t!("git-op-pull-merge"), Some(false)),
                    _ => (t!("git-op-pull"), self.pull_mode()),
                };
                self.git_operate_then(what.into(), move |git, root| {
                    keep_changes(git, root, what, |git| git.pull(root, rebase))
                });
            }
            GitAddRemote => self.open_remote_dialog(None),
            GitRemote(op, i) => {
                let Some(remote) = self.git.remote_list.get(i).cloned() else {
                    return;
                };
                match op {
                    RemoteOp::Edit => self.open_remote_dialog(Some(remote)),
                    RemoteOp::Remove => self.confirm_remove_remote(remote.name),
                }
            }
            // 推送前确认目标远程（[`App::ask_push`]）。
            GitPush => {
                if let Some(intent) = self.push_intent() {
                    self.ask_push(intent);
                }
            }
            GitStash => self.open_stash_prompt(),
            GitContinue | GitSkip | GitAbort => {
                let Some(operation) = self.git.status.as_ref().and_then(|s| s.operation) else {
                    return;
                };
                match command {
                    GitSkip => self.git_operate(t!("git-op-skip").into(), move |git, root| {
                        git.skip_operation(root, operation)
                    }),
                    // 合并在提交视图里完成：写好（已经填上的）提交信息再提交。
                    GitContinue if operation == Operation::Merge => self.show_commit(),
                    GitContinue => self
                        .git_operate(continue_what(operation).into(), move |git, root| {
                            git.continue_operation(root, operation)
                        }),
                    _ => self.git_operate(abort_what(operation).into(), move |git, root| {
                        git.abort_operation(root, operation)
                    }),
                }
            }
            _ => {}
        }
    }

    /// 对储藏 `stash` 执行 `op`。
    ///
    /// 储藏按提交号指定（[`Git::stash`]），确认和执行期间其他储藏的增删不影响目标。
    pub(in crate::app) fn run_stash_op(&mut self, op: StashOp, stash: Stash) {
        let (name, oid) = (stash.name.clone(), stash.oid.clone());
        match op {
            StashOp::Apply => self.git_operate(
                t!("git-op-stash-apply", name = name.as_str()),
                move |git, root| git.stash(root, "apply", &oid),
            ),
            StashOp::Pop => self.git_operate(
                t!("git-op-stash-pop", name = name.as_str()),
                move |git, root| git.stash(root, "pop", &oid),
            ),
            StashOp::Drop => self.confirm_drop_stash(stash),
        }
    }

    /// 把分支 `name` 合并到当前分支。
    pub(in crate::app) fn git_merge_branch(&mut self, name: String) {
        self.git_operate(
            t!("git-op-merge", name = name.as_str()),
            move |git, root| git.operate(root, &["merge", "--no-edit", "--end-of-options", &name]),
        );
    }

    /// 对分支 `branch` 执行操作菜单中的 `op`。
    pub(in crate::app) fn run_branch_op(&mut self, op: BranchOp, branch: Branch) {
        let name = branch.name.clone();
        match op {
            // 分支已经在其他工作树里签出：git 不允许重复签出，改为切到该工作树。
            BranchOp::Checkout if let Some(i) = self.git.worktree_holding(local_name(&branch)) => {
                self.open_worktree_asking(i);
            }
            BranchOp::NewWorktree => self.new_worktree_for(&branch),
            BranchOp::Checkout if branch.remote => {
                // 已经有同名的本地分支就切过去，没有就建一个跟踪它的。
                let local = local_name(&branch);
                let exists = self
                    .git
                    .branches
                    .iter()
                    .any(|b| !b.remote && b.name == local);
                let local = local.to_owned();
                self.git_operate(
                    t!("git-op-checkout", name = local.as_str()),
                    move |git, root| {
                        if exists {
                            git.operate(root, &["switch", "--end-of-options", &local])
                        } else {
                            git.operate(root, &["switch", "--track", "--end-of-options", &name])
                        }
                    },
                );
            }
            BranchOp::Checkout => self.git_operate(
                t!("git-op-checkout", name = name.as_str()),
                move |git, root| git.operate(root, &["switch", "--end-of-options", &name]),
            ),
            BranchOp::NewFrom => {
                self.open_branch_dialog(Some(name), None);
            }
            BranchOp::Merge => self.git_merge_branch(name),
            BranchOp::Rebase => self.git_operate(
                t!("git-op-rebase-onto", name = name.as_str()),
                move |git, root| git.operate(root, &["rebase", "--end-of-options", &name]),
            ),
            BranchOp::ToggleFavorite => {
                self.toggle_favorite_branch_key(branch.remote, branch.name);
            }
            BranchOp::Rename => self.open_rename_prompt(name),
            BranchOp::CopyName => {
                self.flash(t!("git-branch-copied", name = name.as_str()));
                self.set_clipboard(name, false);
            }
            BranchOp::Delete if branch.remote => self.confirm_delete_remote_branch(name),
            BranchOp::Delete => self.confirm_delete_branch(name),
            BranchOp::Compare => {
                let kind = if branch.remote { "remotes" } else { "heads" };
                self.git_compare_branch(format!("refs/{kind}/{name}"), name, false);
            }
            BranchOp::OpenInBrowser | BranchOp::CopyWebLink => {
                if let Some(url) = self.branch_web_link(&branch) {
                    self.open_web_link(url, op == BranchOp::CopyWebLink);
                }
            }
            BranchOp::Pull => self.pull_branch(branch),
            BranchOp::Push => self.ask_push_branch(branch),
        }
    }

    /// 拉取本地分支 `branch`：当前分支与提交视图「⋯」里的「拉取」相同，其他分支快进到上游
    /// （见 `Git::fast_forward`），不能快进时说明原因。
    fn pull_branch(&mut self, branch: Branch) {
        if branch.current {
            self.run_branch_command(MenuCommand::GitPull);
            return;
        }
        let name = branch.name;
        let what = t!("git-op-pull-branch", name = name.as_str());
        self.git_operate(what, move |git, root| git.fast_forward(root, &name));
    }

    /// 储藏工作区和暂存区里的改动（含未跟踪的文件），再切换到 `branch`。
    ///
    /// 切换失败时把储藏恢复回来，失败的原因里写明更改的位置。
    pub(in crate::app) fn stash_then_checkout(&mut self, branch: Branch) {
        let (local, track, message) = self.switch_plan(&branch);
        self.git_operate(
            t!("git-op-checkout", name = local.as_str()),
            move |git, root| {
                let stashed = stash_changes(git, root, &message)?;
                run_switch(git, root, &branch.name, &local, track).map_err(|error| {
                    if stashed {
                        restored_error(git, root, &error)
                    } else {
                        error
                    }
                })
            },
        );
    }

    /// 切换到 `branch`，未提交的更改留在工作区。
    ///
    /// 改动的文件在两个分支上内容不同时 git 拒绝切换：这时储藏更改、切换，再把更改应用到新分支。
    /// 不依赖错误文字判断原因：错误文字随系统语言变化。更改无法完整应用时储藏保留，并提示用户。
    pub(in crate::app) fn carry_then_checkout(&mut self, branch: Branch) {
        let (local, track, message) = self.switch_plan(&branch);
        let what = t!("git-op-checkout", name = local.as_str());
        self.git_operate_then(what, move |git, root| {
            let Err(refused) = run_switch(git, root, &branch.name, &local, track) else {
                return Ok((String::new(), Then::Nothing));
            };
            // 储藏失败（例如合并未完成）或没有可储藏的内容时，报告的仍是切换失败的原因。
            if !stash_changes(git, root, &message).unwrap_or(false) {
                return Err(refused);
            }
            run_switch(git, root, &branch.name, &local, track)
                .map_err(|error| restored_error(git, root, &error))?;
            let Err(error) = git.operate(root, &["stash", "pop"]) else {
                return Ok((String::new(), Then::Nothing));
            };
            // 恢复失败不一定有冲突：未跟踪的文件在新分支上已存在时，git 不写冲突标记。
            let conflicted = git.has_unmerged(root);
            let branch = local.as_str();
            let warning = if conflicted {
                t!("git-switch-carry-conflict", branch = branch)
            } else {
                t!("git-switch-carry-unapplied", branch = branch, error = error)
            };
            Ok((String::new(), Then::Warn(warning)))
        });
    }

    /// 返回切换到 `branch` 需要的（本地分支名，是否新建跟踪分支，储藏说明）。
    fn switch_plan(&self, branch: &Branch) -> (String, bool, String) {
        let local = local_name(branch).to_owned();
        let track =
            branch.remote && !(self.git.branches.iter()).any(|b| !b.remote && b.name == local);
        let current = (self.git.branches.iter())
            .find(|b| b.current)
            .map_or_else(String::new, |b| b.name.clone());
        let message = t!("git-switch-stash-message", branch = current.as_str());
        (local, track, message)
    }

    /// 储藏工作区和暂存区里的改动（含未跟踪的文件），说明是 `message`（空着时 git 自己写）。
    pub(in crate::app) fn git_stash(&mut self, message: &str) {
        let message = message.trim().to_owned();
        self.git_operate(t!("git-op-stash").into(), move |git, root| {
            let mut args = vec!["stash", "push", "--include-untracked"];
            if !message.is_empty() {
                args.extend(["--message", message.as_str()]);
            }
            git.operate(root, &args)
        });
    }

    /// 删除储藏前先确认（删掉就找不回来了）；没有窗口时（测试中）直接删。
    fn confirm_drop_stash(&mut self, stash: Stash) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let message = t!("git-stash-drop-confirm", name = stash_title(&stash));
        if self.window.handle.is_some() {
            let detail = t!("git-stash-drop-confirm-detail");
            let button = t!("git-stash-drop-confirm-button");
            self.show_confirm(&message, detail, button, move |ok| {
                let op = super::log::LogConfirmed::DropStash(Box::new(stash.clone()));
                ok.then_some(UserEvent::GitLogConfirmed(root.clone(), op))
            });
            return;
        }
        // 没有窗口（测试中）时直接删除。
        self.run_log_confirmed(super::log::LogConfirmed::DropStash(Box::new(stash)));
    }

    /// 删除本地分支前先确认；它的上游是仍在的同名远程分支时，可勾选一并删除（此时不显示「仅删除
    /// 本地」的说明，以免和勾选框矛盾）。
    ///
    /// 只配对同名分支：从远程的主分支新建的分支以主分支为上游，删它时不能提供删除主分支。
    fn confirm_delete_branch(&mut self, name: String) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let message = t!("git-branch-delete-confirm", name = name.as_str());
        let button = t!("git-branch-delete-confirm-button");
        // 本地上游（没有远程前缀）同样不提供「同时删除远程」。
        let upstream = self
            .git
            .branches
            .iter()
            .find(|b| !b.remote && b.name == name)
            .and_then(|b| if b.gone { None } else { b.upstream.clone() })
            .filter(|u| {
                split_upstream(u, &self.git.remotes).is_some_and(|(_, branch)| branch == name)
            });
        let Some(upstream) = upstream else {
            let detail = t!("git-branch-delete-confirm-detail");
            let op = super::log::LogConfirmed::DeleteBranch(name, false, false);
            self.show_confirm(&message, detail, button, move |ok| {
                ok.then(|| UserEvent::GitLogConfirmed(root.clone(), op.clone()))
            });
            return;
        };
        let also = t!(
            "git-branch-delete-also-remote",
            upstream = upstream.as_str()
        );
        let buttons = vec![
            AlertButton::destructive(button),
            AlertButton::cancel(t!("common-cancel")),
        ];
        // 勾选框单独说明「同时删除远程」，主句下不再放「仅删除本地」的句子。
        self.show_alert(
            &message,
            "",
            buttons,
            Some((&also, false)),
            move |i, checked| {
                (i == 0).then(|| {
                    UserEvent::GitLogConfirmed(
                        root.clone(),
                        super::log::LogConfirmed::DeleteBranch(name.clone(), false, checked),
                    )
                })
            },
        );
    }

    /// 删除远程跟踪分支前先确认；跟踪它的同名本地分支可以删除时，可勾选一并删除（此时不显示
    /// 说明）。
    fn confirm_delete_remote_branch(&mut self, name: String) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let message = t!("git-branch-delete-remote-confirm", name = name.as_str());
        let button = t!("git-branch-delete-confirm-button");
        let local = self.local_paired_with(&name);
        let also =
            (local.as_ref()).map(|local| t!("git-branch-delete-also-local", name = local.as_str()));
        let buttons = vec![
            AlertButton::destructive(button),
            AlertButton::cancel(t!("common-cancel")),
        ];
        let checkbox = also.as_deref().map(|label| (label, false));
        let detail = match checkbox {
            Some(_) => "",
            None => t!("git-branch-delete-remote-confirm-detail"),
        };
        self.show_alert(&message, detail, buttons, checkbox, move |i, checked| {
            let local = local.clone().filter(|_| checked);
            (i == 0).then(|| {
                UserEvent::GitLogConfirmed(
                    root.clone(),
                    super::log::LogConfirmed::DeleteRemoteBranch(name.clone(), local),
                )
            })
        });
    }

    /// 返回跟踪远程分支 `remote`（如 `origin/feat`）且同名的本地分支；它是当前分支，或被其他
    /// 工作树占着时不返回（同本地删除的置灰规则）。
    fn local_paired_with(&self, remote: &str) -> Option<String> {
        let (_, name) = split_upstream(remote, &self.git.remotes)?;
        let held = self.git.held_branches().contains(&name);
        let stale = self.git.stale_branches().contains(&name);
        (self.git.branches.iter())
            .find(|b| !b.remote && !b.current && b.name == name)
            .filter(|b| b.upstream.as_deref() == Some(remote) && !held && !stale)
            .map(|b| b.name.clone())
    }

    /// 要删除的分支未完全合并：用提示框询问，确认后才强制删除；`also_remote` 是第一次确认时勾选
    /// 要一并删除上游远程。
    fn confirm_force_delete_branch(&mut self, name: String, also_remote: bool) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let message = t!("git-branch-force-delete-confirm", name = name.as_str());
        let detail = t!("git-branch-force-delete-confirm-detail");
        let button = t!("git-branch-force-delete-confirm-button");
        let op = super::log::LogConfirmed::DeleteBranch(name, true, also_remote);
        self.show_confirm(&message, detail, button, move |ok| {
            ok.then(|| UserEvent::GitLogConfirmed(root.clone(), op.clone()))
        });
    }

    /// 在后台删除本地分支 `name`（[`Git::delete_branch`]）；未完全合并而 `force` 为假时转为询问。
    /// `also_remote` 为真时，先按该分支自己的上游配置算出要删的远程引用，本地删成功后再推送删除。
    pub(in crate::app) fn run_delete_branch(
        &mut self,
        name: String,
        force: bool,
        also_remote: bool,
    ) {
        self.git_operate_then(
            t!("git-op-delete-branch", name = name.as_str()),
            move |git, root| {
                // 本地分支一删，`branch.<名字>.*` 配置就没了：要删的上游必须在删本地之前算好。
                // 勾了「同时删除远程」却算不出目标时整笔失败，避免只删本地却提示删错了远程名。
                let pending = if also_remote {
                    Some(git.upstream_delete_target(root, &name)?)
                } else {
                    None
                };
                let deleted = git.delete_branch(root, &name, force)?;
                Ok(match deleted {
                    BranchDeleted::Done(summary) => match pending {
                        None => (summary, Then::Nothing),
                        Some((remote, spec, label)) => {
                            match git.delete_remote_branch(root, &remote, &spec) {
                                Ok(remote_summary) => {
                                    let combined = if summary.is_empty() {
                                        remote_summary
                                    } else if remote_summary.is_empty() {
                                        summary
                                    } else {
                                        format!("{summary}; {remote_summary}")
                                    };
                                    (combined, Then::Nothing)
                                }
                                Err(error) => {
                                    let warning = t!(
                                        "git-branch-delete-remote-failed-after-local",
                                        name = name.as_str(),
                                        upstream = label.as_str(),
                                        error = error
                                    );
                                    (String::new(), Then::Warn(warning))
                                }
                            }
                        }
                    },
                    BranchDeleted::NeedsForce => {
                        (String::new(), Then::ConfirmForceDelete(name, also_remote))
                    }
                })
            },
        );
    }

    /// 在后台删除远程跟踪分支 `name`（`origin/feat`）；给出 `local` 时远程删除成功后再删这个本地
    /// 分支，未完全合并时不强制删除，改为提示。
    pub(in crate::app) fn run_delete_remote_branch(&mut self, name: String, local: Option<String>) {
        self.git_operate_then(
            t!("git-op-delete-remote-branch", name = name.as_str()),
            move |git, root| {
                // 按操作时仓库里的远程列表拆分名称，不沿用界面缓存。
                let remotes = git.remotes(root, &winc_editor::format::Cancel::default())?;
                let Some((remote, branch)) = split_upstream(&name, &remotes) else {
                    return Err(t!("git-no-remote").to_owned());
                };
                let summary = git.delete_remote_branch(root, remote, branch)?;
                let Some(local) = &local else {
                    return Ok((summary, Then::Nothing));
                };
                let warning = match git.delete_branch(root, local, false) {
                    Ok(BranchDeleted::Done(_)) => return Ok((summary, Then::Nothing)),
                    Ok(BranchDeleted::NeedsForce) => t!(
                        "git-branch-delete-local-unmerged-after-remote",
                        remote = name.as_str(),
                        name = local.as_str()
                    ),
                    Err(error) => t!(
                        "git-branch-delete-local-failed-after-remote",
                        remote = name.as_str(),
                        name = local.as_str(),
                        error = error
                    ),
                };
                Ok((String::new(), Then::Warn(warning)))
            },
        );
    }

    /// 新建分支 `name`（从 `from` 开始，可以是分支或提交，`None` 是当前分支），`checkout` 为真时
    /// 切过去；`track` 为 `Some(true)` 时显式跟踪起点，`Some(false)` 时不设置上游，`None` 时沿用
    /// Git 默认行为。
    pub(in crate::app) fn git_new_branch(
        &mut self,
        name: String,
        from: Option<String>,
        checkout: bool,
        track: Option<bool>,
    ) {
        if name.is_empty() {
            return;
        }
        self.git_operate(
            t!("git-op-new-branch", name = name.as_str()),
            move |git, root| {
                // `--create` 把下一个参数当作它的值，`--end-of-options` 要放在名字与选项之后。
                let mut args = if checkout {
                    vec!["switch", "--create", name.as_str()]
                } else {
                    vec!["branch"]
                };
                match track {
                    Some(true) => args.push("--track"),
                    Some(false) => args.push("--no-track"),
                    None => {}
                }
                args.push("--end-of-options");
                if !checkout {
                    args.push(name.as_str());
                }
                if let Some(from) = from.as_deref() {
                    args.push(from);
                }
                git.operate(root, &args)
            },
        );
    }

    /// 在提交 `at` 上打标签 `name`；名字已经有了时 git 说原因。
    ///
    /// `message` 不为空时打附注标签（`git tag -m`），配置了 `tag.gpgsign=true` 时 git 给它签名。
    /// `message` 为空时打轻量标签：配置了 `tag.gpgsign=true` 时 git 会改打需要说明的签名附注
    /// 标签，没有说明就失败（`no tag message?`），所以对这一次命令关掉它。`tag.gpgsign` 是
    /// git 2.23 加入的，更早的版本不认识这项配置，`-c` 传进去也只是被忽略。
    pub(in crate::app) fn git_new_tag(&mut self, name: &str, message: &str, at: String) {
        let name = name.trim().to_owned();
        let message = message.trim().to_owned();
        if name.is_empty() {
            return;
        }
        self.git_operate(
            t!("git-op-new-tag", name = name.as_str()),
            move |git, root| {
                let (name, at) = (name.as_str(), at.as_str());
                if message.is_empty() {
                    let lightweight = ["-c", "tag.gpgsign=false", "tag"];
                    git.operate(
                        root,
                        &[&lightweight[..], &["--end-of-options", name, at]].concat(),
                    )
                } else {
                    let annotated = ["tag", "-m", message.as_str(), "--end-of-options", name, at];
                    git.operate(root, &annotated)
                }
            },
        );
    }

    /// 返回当前仓库收藏的分支列表 `(是否远程, 分支名)`。
    pub(crate) fn favorite_branches_for_current(&self) -> &[(bool, String)] {
        self.git
            .root
            .as_ref()
            .and_then(|root| self.state.favorite_branches.get(root))
            .map_or(&[], Vec::as_slice)
    }

    /// 分支 `branch` 是否在当前仓库的收藏列表中。
    pub(crate) fn is_favorite_branch(&self, branch: &Branch) -> bool {
        self.favorite_branches_for_current()
            .iter()
            .any(|(remote, name)| *remote == branch.remote && name == &branch.name)
    }

    /// 切换 `self.git.branches[index]` 的收藏状态。
    pub(in crate::app) fn toggle_favorite_branch(&mut self, index: usize) {
        let Some(branch) = self.git.branches.get(index) else {
            return;
        };
        self.toggle_favorite_branch_key(branch.remote, branch.name.clone());
    }

    /// 切换当前仓库下 `(remote, name)` 的收藏状态并持久化保存。
    fn toggle_favorite_branch_key(&mut self, remote: bool, name: String) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let key = (remote, name);
        self.update_state(move |state| {
            let list = state.favorite_branches.entry(root.clone()).or_default();
            if let Some(pos) = list.iter().position(|item| *item == key) {
                list.remove(pos);
                if list.is_empty() {
                    state.favorite_branches.remove(&root);
                }
            } else {
                list.push(key);
            }
        });
        self.git.refs_version += 1;
        if self.picker_lists_branches() {
            self.branch_picker_refresh();
        }
        self.request_redraw();
    }

    /// 清理当前仓库中已被删除的失效收藏分支（仅在分支列表已成功加载非空时调用）。
    pub(super) fn prune_favorite_branches(&mut self) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        if self.git.branches.is_empty() {
            return;
        }
        let Some(existing) = self.state.favorite_branches.get(&root) else {
            return;
        };
        let keep: Vec<(bool, String)> = existing
            .iter()
            .filter(|(remote, name)| {
                self.git
                    .branches
                    .iter()
                    .any(|b| b.remote == *remote && b.name == *name)
            })
            .cloned()
            .collect();
        if keep.len() == existing.len() {
            return;
        }
        self.update_state(move |state| {
            if keep.is_empty() {
                state.favorite_branches.remove(&root);
            } else {
                state.favorite_branches.insert(root, keep);
            }
        });
    }

    /// 重命名本地分支后，把对应的收藏记录同步迁移到新名字。
    fn rename_favorite_branch(&mut self, old: &str, new: &str) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let has_old = self
            .state
            .favorite_branches
            .get(&root)
            .is_some_and(|list| list.iter().any(|(r, n)| !*r && n == old));
        if !has_old {
            return;
        }
        let (old, new) = (old.to_owned(), new.to_owned());
        self.update_state(move |state| {
            if let Some(list) = state.favorite_branches.get_mut(&root) {
                for (remote, name) in list.iter_mut() {
                    if !*remote && *name == old {
                        *name = new.clone();
                    }
                }
                let mut seen = std::collections::HashSet::new();
                list.retain(|item| seen.insert(item.clone()));
            }
        });
        self.git.refs_version += 1;
    }

    /// 把本地分支 `old` 重命名为 `name`；名字不合法或已被占用时由 `git` 说明原因。
    pub(in crate::app) fn git_rename_branch(&mut self, old: String, name: &str) {
        let name = name.trim().to_owned();
        if name.is_empty() || name == old {
            return;
        }
        let what = t!("git-op-rename-branch", name = old.as_str());
        self.git_operate_then(what, move |git, root| {
            git.operate(root, &["branch", "--move", "--end-of-options", &old, &name])
                .map(|summary| (summary, Then::RenamedBranch(old, name)))
        });
    }

    /// 在后台做一件会改仓库的事 `what`，同一时刻只做一件。
    pub(super) fn git_operate(
        &mut self,
        what: String,
        work: impl FnOnce(&Git, &Path) -> Result<String, String> + Send + 'static,
    ) {
        self.git_operate_then(what, move |git, root| {
            work(git, root).map(|summary| (summary, Then::Nothing))
        });
    }

    /// 和 [`App::git_operate`] 一样，成功之后还要做 `work` 交回来的 [`Then`]。
    pub(super) fn git_operate_then(
        &mut self,
        what: String,
        work: impl FnOnce(&Git, &Path) -> Result<(String, Then), String> + Send + 'static,
    ) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        self.git_operate_in(root, what, work);
    }

    /// 和 [`App::git_operate_then`] 一样，但在目录 `dir` 中进行，`dir` 可以不是当前仓库。
    pub(super) fn git_operate_in(
        &mut self,
        dir: PathBuf,
        what: String,
        work: impl FnOnce(&Git, &Path) -> Result<(String, Then), String> + Send + 'static,
    ) {
        if self.git.branch.running.is_some() {
            self.flash(t!("git-op-busy"));
            return;
        }
        let root = self.git.root.clone();
        let sender = self.git.branch.results.0.clone();
        self.git.branch.running = Some(what.clone());
        self.git.branch.finished = None;
        self.git.branch.declined = false;
        self.git.branch.started += 1;
        let id = self.git.branch.started;
        let wake = self.link.proxy.clone();
        let questions = self.git.branch.questions.0.clone();
        // 凭据只为本机运行的 `git` 保存：远端主机和发行版中的 `git` 访问不到本机的凭据存储。
        let remember = self.config.git_remember_credentials != Some(false)
            && winc_editor::git::runs_here(&dir);
        self.spawn_git(UserEvent::GitOperated, move |tool| {
            let result = match tool {
                Ok(git) => {
                    // 端点只在操作期间存在，`listener` 在本分支结束时被丢弃。
                    let listener =
                        wake.and_then(|proxy| question::listen(proxy, questions, id, remember));
                    let askpass = listener.as_ref().and_then(Listener::askpass);
                    let result = work(&git.with_askpass(askpass), &dir);
                    if let Some(listener) = &listener {
                        // 部分失败以提醒返回，其中带有失败原因，按失败处理。
                        listener.finish(match &result {
                            Err(error) => Some(error.as_str()),
                            Ok((_, Then::Warn(warning))) => Some(warning.as_str()),
                            Ok(_) => None,
                        });
                    }
                    result
                }
                Err(e) => Err(unusable(&e)),
            };
            let _ = sender.send(Done {
                id,
                root,
                what,
                result,
            });
        });
        self.request_redraw();
    }

    /// 同步控件上对勾的不透明度：过渡和侧栏里展开、收起的时长相同，没有对勾时为 0。
    pub(crate) fn sync_check(&self) -> f32 {
        self.git
            .branch
            .finished
            .map_or(0.0, |clock| clock.pulse(TREE_ANIMATION))
    }

    /// 收下后台做完的分支操作。
    pub(in crate::app) fn poll_branch_ops(&mut self) {
        while let Ok(done) = self.git.branch.results.1.try_recv() {
            self.end_git_questions(done.id);
            if self
                .git
                .branch
                .cancel
                .as_ref()
                .is_some_and(|(id, _)| *id == done.id)
            {
                self.git.branch.cancel = None;
            }
            // 做的时候换了目录（换的时候 `running` 已经清掉，见 `git_folder_changed`）：只说一声在
            // 哪个仓库里做完了；新建的工作树仍然打开，检查完的不再移除。换回原来的目录、又起了新
            // 操作时根目录对得上但不是正在做的这个，同样按旧结果处理，不清掉新操作的 `running`。
            let stale = self.git.branch.running.is_none() || self.git.branch.started != done.id;
            if stale || self.git.root != done.root {
                let root = done.root.unwrap_or_default();
                let name = winc_editor::display_name(&root);
                match done.result {
                    Ok((
                        _,
                        Then::ConfirmRemove(_)
                        | Then::ConfirmForcePush(_)
                        | Then::ConfirmForceDelete(..)
                        | Then::RebasePlan(_)
                        | Then::History(_),
                    )) => {}
                    Ok((_, Then::Warn(warning))) => self.notify(NoticeKind::Warning, warning),
                    Ok((_, then)) => {
                        self.flash(t!("git-op-done-in", name = name, what = done.what));
                        // 已经换了目录：当前窗口不再换过去，在新窗口打开。
                        if let Then::Open(path, _) = then {
                            self.open_in_new_window(&path);
                        }
                    }
                    Err(e) => {
                        let what = done.what;
                        let message = t!("git-op-failed-in", name = name, what = &what, error = e);
                        self.report_git_failure(Some(&root), &what, message);
                    }
                }
                continue;
            }
            self.git.branch.running = None;
            // 只读出范围、要推送的提交时仓库没有变化，日志不必重读。
            let read = matches!(done.result, Ok((_, Then::RebasePlan(_) | Then::History(_))));
            self.git.logs_outdated |= done.result.is_ok() && !read;
            // 操作由表单对话框发起时：成功则关闭对话框，失败则在对话框中显示原因。
            let error = done.result.as_ref().err().map(String::as_str);
            if self.form_operation_done(done.id, error) && error.is_some() {
                continue;
            }
            match done.result {
                Ok((_, Then::ConfirmRemove(check))) => self.confirm_remove_worktree(check),
                Ok((_, Then::ConfirmForcePush(count))) => self.confirm_force_push(count),
                Ok((_, Then::Warn(warning))) => self.notify(NoticeKind::Warning, warning),
                Ok((_, Then::RebasePlan(plan))) => self.open_rebase_dialog(*plan),
                Ok((_, Then::History(loaded))) => self.history_loaded(*loaded),
                Ok((_, Then::ConfirmForceDelete(name, also_remote))) => {
                    self.confirm_force_delete_branch(name, also_remote)
                }
                Ok((summary, then)) => {
                    if summary.is_empty() {
                        self.flash(t!("git-op-done", what = done.what));
                    } else {
                        let what = done.what;
                        self.flash(t!("git-op-done-summary", what = what, summary = summary));
                    }
                    if let Then::RenamedBranch(old, new) = &then {
                        self.rename_favorite_branch(old, new);
                    }
                    self.worktree_done(then);
                    // 只更新帧间隔：对勾是操作结果，动态效果关闭时也要显示。
                    let _ = self.clock(COMMITTED_SHOWN);
                    self.git.branch.finished = Some(Clock::new(COMMITTED_SHOWN));
                }
                Err(e) => {
                    let what = done.what;
                    let message = t!("git-op-failed", what = &what, error = e);
                    self.report_git_failure(done.root.as_deref(), &what, message);
                }
            }
            // 切换分支、拉取、合并都会改工作区里的文件。
            self.check_disk();
        }
        self.request_redraw();
    }
}

/// 返回储藏工作区和暂存区改动（含未跟踪的文件）的 git 参数。
fn stash_args(message: &str) -> [&str; 5] {
    ["stash", "push", "--include-untracked", "--message", message]
}

/// 储藏工作区和暂存区里的改动（含未跟踪的文件），返回是否新建了储藏。
///
/// 没有可储藏的内容时 `stash push` 同样成功，因此比较储藏的顶端：没有新建储藏时，调用方不能
/// 执行 `stash pop`，否则恢复的是无关的旧储藏。
fn stash_changes(git: &Git, root: &Path, message: &str) -> Result<bool, String> {
    let before = git.stash_tip(root);
    git.operate(root, &stash_args(message))?;
    Ok(git.stash_tip(root) != before)
}

/// 切换到本地分支 `local`；`track` 时新建跟踪远程分支 `name` 的本地分支。
fn run_switch(
    git: &Git,
    root: &Path,
    name: &str,
    local: &str,
    track: bool,
) -> Result<String, String> {
    if track {
        git.operate(root, &["switch", "--track", "--end-of-options", name])
    } else {
        git.operate(root, &["switch", "--end-of-options", local])
    }
}

/// 执行包含拉取的操作 `pull`（拉取、同步），完成后检查未提交的更改是否已恢复（见
/// [`Git::carried`]），返回操作的结果和后续动作：未能完整恢复时提示更改所在的位置。`what` 是
/// 操作的名称。
pub(super) fn keep_changes<T>(
    git: &Git,
    root: &Path,
    what: &str,
    pull: impl FnOnce(&Git) -> Result<T, String>,
) -> Result<(T, Then), String> {
    let before = git.stash_tip(root);
    let summary = pull(git)?;
    let then = match git.carried(root, before.as_deref()) {
        Carried::Restored => Then::Nothing,
        Carried::Conflicted => Then::Warn(t!("git-carry-conflict", what = what)),
        Carried::Kept => Then::Warn(t!("git-carry-kept", what = what)),
    };
    Ok((summary, then))
}

/// 切换失败后恢复储藏，返回写明更改位置的错误。
fn restored_error(git: &Git, root: &Path, error: &str) -> String {
    match git.operate(root, &["stash", "pop"]) {
        Ok(_) => t!("git-switch-failed-restored", error = error),
        Err(_) => t!("git-switch-failed-stashed", error = error),
    }
}

/// 继续 `operation` 时提示中「做的是什么」的文字。
fn continue_what(operation: Operation) -> &'static str {
    match operation {
        Operation::Merge => t!("git-op-continue-merge"),
        Operation::Rebase => t!("git-op-continue-rebase"),
        Operation::CherryPick => t!("git-op-continue-cherry-pick"),
        Operation::Revert => t!("git-op-continue-revert"),
    }
}

/// 中止 `operation` 时提示中「做的是什么」的文字。
fn abort_what(operation: Operation) -> &'static str {
    match operation {
        Operation::Merge => t!("git-op-abort-merge"),
        Operation::Rebase => t!("git-op-abort-rebase"),
        Operation::CherryPick => t!("git-op-abort-cherry-pick"),
        Operation::Revert => t!("git-op-abort-revert"),
    }
}

pub(crate) mod picker;

#[cfg(test)]
mod tests;
