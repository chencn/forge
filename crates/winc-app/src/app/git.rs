//! Git 模块的界面线程部分：决定何时刷新仓库状态，收到结果后更新文件树、状态栏和已打开的差异；
//! 读取文件在 `HEAD` 中的版本并打开差异。
//!
//! 模块关闭或打开的目录不在仓库中时不查找 `git`，也不启动线程。`git status` 在后台线程上运行，
//! 同一时刻最多一次，运行期间又有变化时在完成后补做一次。打开差异时，读取 `HEAD` 与磁盘内容、
//! 判断二进制与大小、解码和逐行比较都在后台完成，界面线程只提供文档内容的快照。

pub(crate) mod blame;
pub(crate) mod branch;
pub(super) mod changes;
pub(crate) mod clone;
pub(crate) mod combined;
pub(super) mod commit;
mod diffs;
mod discovery;
pub(super) mod fetch;
pub(crate) mod form;
mod image;
mod line_counts;
pub(crate) mod location_picker;
pub(crate) mod log;
pub(crate) mod merge;
pub(crate) mod panel;
pub(crate) mod question;
pub(crate) mod rebase;
mod refresh;
mod repo_list;
mod repository;
pub(super) mod rewrite;
mod stepping;
mod tree_marks;
mod web;
pub(crate) mod worktree;

use crate::app::NoticeAction;
use crate::app::scroll::set_scroll_line;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ropey::Rope;
use winc_editor::diff_view::{BlameSource, DiffSide, DiffView};
use winc_editor::encoding::{decode_known, decode_unknown};
use winc_editor::format::Cancel;
use winc_editor::git::{self, Branch, Change, Git, Stash, Status, Unavailable, Worktree};
use winc_editor::shell::Shell;
use winc_editor::{DocumentId, Encoding, LARGE_FILE, looks_binary};
use winc_i18n::t;

use super::diff::worktree_title;
pub(crate) use diffs::DiffKind;
// Git 的测试（只在 Unix 上编译）按 `crate::app::git::Target` 打开差异。
use super::{App, Focus, UserEvent};
use crate::app::NoticeKind;
#[cfg(all(test, unix))]
pub(super) use diffs::Target;
use diffs::{DiffTab, Prepared};
use winc_layout::SidebarView;

/// Git 视图可见时补查本地状态的间隔；系统漏发通知时定期重新读取（取自调参）。
const STATUS_RECHECK: Duration = Duration::from_secs(5);
/// Git 视图可见时补查远端状态的间隔，减少监视范围不足时的远端请求。
const REMOTE_STATUS_RECHECK: Duration = Duration::from_secs(15);
/// 文件监视触发的后台刷新合并等待时长：多 Agent 密集写工作树时把连续事件合并为一次，避免进程风暴。
const WATCH_COALESCE: Duration = Duration::from_millis(350);
/// 后台其他分支/标签变动触发的日志重拉合并等待时长：避免多 Agent 连续提交时提交图反复清空重建。
const LOG_RELOAD_COALESCE: Duration = Duration::from_millis(300);

/// 界面线程与各后台任务共用的 [`Git`]。
///
/// 第一个找到 `git` 的任务写入结果，之后的任务直接使用；未找到时不写入，由下一个任务重新查找
/// （用户可能刚安装 `git`）。每个 [`Git`] 各自记录仓库的信任状态，共用同一个实例才能使用户对
/// 仓库配置的信任决定在各任务之间一致。
#[derive(Debug, Clone, Default)]
pub(crate) struct SharedGit(Arc<Mutex<Option<Git>>>);

impl SharedGit {
    /// 返回已找到的 `git`；尚未查找或未找到时返回 `None`。
    pub(crate) fn get(&self) -> Option<Git> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 返回共用的 `git`，尚未找到时就地查找并写入；两个任务同时找到时保留先写入的结果。
    ///
    /// 第一次查找需要等待读取用户 shell 的环境，因此只在后台线程上调用。
    pub(in crate::app) fn resolve(
        &self,
        shell: &Shell,
        program: Option<&str>,
    ) -> Result<Git, Unavailable> {
        if let Some(git) = self.get() {
            return Ok(git);
        }
        let found = match Git::find_with(shell, program) {
            // Windows 上安装 `git` 会改动系统记录的 `PATH`，有变化时再找一次。
            Err(Unavailable::NotInstalled) if cfg!(windows) && shell.refresh_path() => {
                Git::find_with(shell, program)?
            }
            found => found?,
        };
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        Ok(slot.get_or_insert(found).clone())
    }

    /// 记录已找到的 `git`，之后不再查找。
    pub(super) fn keep(&self, git: Git) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(git);
    }
}

/// 返回后台任务找不到 `git` 时向用户显示的原因。
pub(in crate::app) fn unusable(e: &Unavailable) -> String {
    t!("git-unusable", error = e.to_string())
}

/// 一次后台刷新的结果。
struct Outcome {
    /// 刷新的仓库；结果送达时当前仓库已更换则丢弃。
    root: PathBuf,
    /// 读取到的状态；失败时为原因。
    status: Result<Status, String>,
    /// 失败的原因是否为没有可用的 `git`。
    missing: bool,
    /// 分支、储藏与工作树列表。
    ///
    /// 状态读取失败，或本次只刷新状态（[`App::git_refresh_status`]）时不读取。
    refs: Option<Refs>,
}

/// 随 `.git/config` 变化或首次打开仓库时读取的低频仓库配置。
struct RepoConfig {
    /// 远程和本分支的推送、拉取设置。
    sync: git::SyncSettings,
    /// 仓库的公共 Git 目录；取不到时为 `None`。
    common_dir: Option<PathBuf>,
    /// 提交信息模板（见 [`Git::commit_template`]），没有配置或读不到时为 `None`。
    template: Option<String>,
}

/// 与状态一起刷新的列表；这些列表只随 `.git` 中的内容变化。
struct Refs {
    /// 本地和远程分支，本地的在前。
    branches: Vec<Branch>,
    /// 各个标签的名字，最近创建的在前。
    tags: Vec<String>,
    /// 仓库配置；首次读取、手动刷新、切换分支或配置变化时读取。
    config: Option<RepoConfig>,
    /// 储藏，最新的在前。
    stashes: Vec<Stash>,
    /// 最近切换到过的分支名，最近的在前。
    recent_branches: Vec<String>,
    /// 工作树列表；读取失败（`git` 版本过旧、超时）时为 `None`，保留此前的列表，
    /// 否则被占用的分支、窗口标题和新建工作树的存放位置都会出错。
    worktrees: Option<Vec<Worktree>>,
    /// 仓库所在系统中用户的主目录。
    home: Option<PathBuf>,
    /// 仓库所在系统中 `git` 的主、次版本号；读不出时为 `None`。
    version: Option<(u32, u32)>,
    /// 最近提交的作者和自己写的提交信息（见 [`Git::recent_history`]）；这次没有读时为 `None`。
    history: Option<winc_editor::git::RecentHistory>,
}

/// 读取各位置的分支和改动数时，每读完多少个位置写入一次结果（个）。
///
/// 各位置逐个读取，同时只运行一个 `git` 进程。仓库很多时先读完的位置不必等待其余位置。
const SUMMARY_BATCH: usize = 32;

/// 后台仓库扫描的结果。
struct ScannedRepositories {
    /// 查找的根目录。
    dir: PathBuf,
    /// 找到的仓库列表。
    found: Vec<PathBuf>,
    /// 确认已不存在的已知仓库列表。
    missing: Vec<PathBuf>,
}
/// 多仓库「推送提交」对话框中的单个仓库条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushRepoEntry {
    /// 仓库根目录。
    pub root: PathBuf,
    /// 展示名（仓库目录名）。
    pub name: String,
    /// 在工作区仓库列表中的下标（用于稳定着色）。
    pub color_index: usize,
    /// 当前本地分支名。
    pub branch: String,
    /// 推送目标远程名（如 `origin`）。
    pub remote: String,
    /// 推送目标分支名（如 `main`）。
    pub target: String,
    /// 该分支尚未设置上游，推送时需要 `-u` 发布。
    pub publish: bool,
    /// 会送出的提交预览。
    pub commits: git::TransferPreview,
    /// 是否勾选一并推送（有待推提交或待发布时默认勾选）。
    pub checked: bool,
}

/// 判断仓库 `root` 的当前分支是否已设置上游跟踪分支。
pub(in crate::app::git) fn repo_has_upstream(git: &winc_editor::git::Git, root: &Path) -> bool {
    git.operate(
        root,
        &[
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ],
    )
    .is_ok()
}

impl PushRepoEntry {
    /// 在后台读出工作区内仓库 `root` 的当前分支、推送目标和待推提交。
    ///
    /// 处于分离头指针或没有可用远程仓库时返回 `None`。
    pub fn read(git: &winc_editor::git::Git, root: &Path, color_index: usize) -> Option<Self> {
        let branch = git
            .operate(root, &["symbolic-ref", "--short", "HEAD"])
            .ok()?
            .trim()
            .to_owned();
        if branch.is_empty() {
            return None;
        }
        let (remote, target) = git.push_destination(root, None)?;
        let publish = !repo_has_upstream(git, root);
        let intent = if publish {
            commit::PushIntent::Publish(remote.clone())
        } else {
            commit::PushIntent::Push
        };
        let dest = (remote.clone(), target.clone());
        let outgoing = PushPreview::outgoing(&intent, Some(&dest));
        let commits = git
            .outgoing(root, outgoing, "HEAD", commit::PUSH_PREVIEW)
            .unwrap_or_default();
        let checked = commits.total > 0 || publish;
        Some(Self {
            name: winc_editor::display_name(root).into_owned(),
            root: root.to_path_buf(),
            color_index,
            branch,
            remote,
            target,
            publish,
            commits,
            checked,
        })
    }
}

/// 等着确认的推送：要做的推送、推送的源、会送出的提交和实际推到的目标。
pub struct PushPreview {
    pub intent: commit::PushIntent,
    /// 推送的源：当前分支、其他本地分支，或推送到某个提交为止。
    pub source: commit::PushSource,
    /// 预览中的提交以及据以计算的远程跟踪分支位置。
    pub commits: git::TransferPreview,
    /// 实际推到的（远程，目标），见 `Git::push_destination`；取不到时为 `None`，对话框按上游或
    /// 同名分支填写。
    pub destination: Option<(String, String)>,
    /// 多仓库工作区中全部可推送仓库的统一列表（含当前仓库；单仓库或按提交/指定分支推送时为空）。
    pub repos: Vec<PushRepoEntry>,
}

impl PushPreview {
    /// 不列出提交的预览：读不出会送出的提交时仍然确认。
    pub fn empty(intent: commit::PushIntent, source: commit::PushSource) -> Self {
        Self {
            intent,
            source,
            commits: git::TransferPreview::default(),
            destination: None,
            repos: Vec::new(),
        }
    }

    /// 在后台读出从 `source` 推送的实际目标及提交。发布其他分支时按该分支的配置选择远程。
    ///
    /// # Errors
    ///
    /// 读不出会送出的提交时返回 `git` 给出的原因。
    pub fn read(
        git: &winc_editor::git::Git,
        root: &Path,
        mut intent: commit::PushIntent,
        source: commit::PushSource,
    ) -> Result<Self, String> {
        let destination = match &source {
            commit::PushSource::Branch(name) => {
                let publish = matches!(intent, commit::PushIntent::Publish(_));
                let (remote, target) = git.branch_destination(root, name, publish)?;
                if publish {
                    intent = commit::PushIntent::Publish(remote.clone());
                }
                let target = target
                    .strip_prefix("refs/heads/")
                    .map(str::to_owned)
                    .unwrap_or(target);
                Some((remote, target))
            }
            _ => git.push_destination(
                root,
                match &intent {
                    commit::PushIntent::Publish(remote) => Some(remote),
                    _ => None,
                },
            ),
        };
        // 发布到的同名分支已存在时按它的位置计算，强制推送据此检查远程分支有没有变化。
        let published = match (&intent, &destination) {
            (commit::PushIntent::Publish(remote), None) => git
                .current_branch(root, &Cancel::default())
                .filter(|branch| {
                    let tip = git.tracking_tip(root, remote, branch);
                    tip.is_ok_and(|tip| !tip.is_empty())
                })
                .map(|branch| (remote.clone(), branch)),
            _ => None,
        };
        let outgoing = Self::outgoing(&intent, destination.as_ref().or(published.as_ref()));
        let commits = git.outgoing(root, outgoing, &source.rev(), commit::PUSH_PREVIEW)?;
        Ok(Self {
            intent,
            source,
            commits,
            destination,
            repos: Vec::new(),
        })
    }

    /// 默认目标和手动输入的分支使用相同的预览规则。评审引用没有远程跟踪分支，按上游计算。
    fn outgoing<'a>(
        intent: &commit::PushIntent,
        target: Option<&'a (String, String)>,
    ) -> git::Outgoing<'a> {
        if let Some((remote, branch)) = target
            && (!branch.starts_with("refs/") || branch.starts_with("refs/heads/"))
        {
            return git::Outgoing::To { remote, branch };
        }
        match intent {
            commit::PushIntent::Publish(_) => git::Outgoing::Publish,
            _ => git::Outgoing::Upstream,
        }
    }
}

/// Git 模块的状态。
pub(crate) struct GitState {
    /// 当前仓库的根目录；模块关闭或目录中没有仓库时为 `None`。
    pub root: Option<PathBuf>,
    /// 打开的目录中可用的仓库（见 [`App::git_discover`]）；有多个时由位置选择器列出。
    pub repositories: Vec<PathBuf>,
    /// 上次跟随的标签（[`App::git_follow_active`]）；只在切换标签时查找文件所在的仓库。
    followed: Option<DocumentId>,
    /// 后台查找远端标签所在仓库的结果，见 [`App::git_take_followed`]。
    follow_found: Arc<Mutex<Option<repo_list::FoundRoot>>>,
    /// 用户对该目录仓库列表的调整：手动添加的仓库和从列表中移除的仓库。
    pub(crate) edits: winc_config::SessionRepositories,
    /// 后台查找手动添加的仓库的结果，见 [`App::git_take_added`]。
    added: Arc<Mutex<Option<repo_list::FoundRoot>>>,
    /// 正在进行的增删行数统计，见 `line_counts` 模块。
    line_counts_running: Option<Cancel>,
    /// 最近一次开始的增删行数统计的代数，只采用这一次的结果。
    line_counts_serial: u64,
    /// 后台统计完成的增删行数：（代数，结果）。
    line_counts_done: Arc<Mutex<Option<(u64, winc_editor::git::LineCounts)>>>,
    /// 各仓库未跟踪文件的行数缓存：统计增删行数时只重新读取有变化的未跟踪文件。
    untracked_lines: Arc<winc_editor::git::UntrackedLines>,
    /// 上次查找嵌套仓库时的（状态的代数，各仓库状态的版本），见
    /// [`App::adopt_nested_repositories`]。
    nested_seen: (u64, u64),
    /// 各仓库最近一次读取的状态；位置选择器据此显示分支和改动数，切换仓库时先显示该状态。
    summaries: Arc<Mutex<HashMap<PathBuf, Status>>>,
    /// `summaries` 每改一次加 1（后台读到新状态、切换仓库时放进、取出）：按它缓存由这些状态
    /// 排出来的东西（见 `App::commit_other_rows`）。
    summaries_version: Arc<std::sync::atomic::AtomicU64>,
    /// 上次按其他仓库的状态更新差异标签时 `summaries_version` 的值（见
    /// [`App::refresh_other_diffs`]）。
    diffs_seen: u64,
    /// 各仓库最近一次读取的工作树；位置选择器据此在仓库下列出工作树。
    summary_worktrees: Arc<Mutex<HashMap<PathBuf, Vec<Worktree>>>>,
    /// 离开各仓库时记下的分支、储藏、工作树和上一次提交，切换回去时先显示。
    kept: HashMap<PathBuf, location_picker::KeptRefs>,
    /// 排好的全部位置，见 `App::cached_places`。
    places: std::cell::RefCell<Option<location_picker::PlacesCache>>,
    /// 当前仓库各工作树相对当前 `HEAD` 的差异，与 `summaries` 一起读取。
    summary_divergence: Arc<Mutex<HashMap<PathBuf, location_picker::Divergence>>>,
    /// 正在运行的读取；重新读取全部仓库时取消。
    summaries_running: Option<Cancel>,
    /// 正在运行的读取尚未读到的仓库，读取结束后为 `None`。
    summaries_queue: Arc<Mutex<Option<VecDeque<PathBuf>>>>,
    /// 监视通知要求重读其他仓库的时刻和仓库集合。
    summaries_due: Option<(Instant, HashSet<PathBuf>)>,
    /// 上次读取全部仓库之后，仓库列表不变时各仓库的状态是否仍可能已变化。
    summaries_stale: bool,
    /// 当前仓库的状态刷新后是否重读其他仓库：变化可能不只发生在当前仓库时为 `true`。
    pub(in crate::app) others_wanted: bool,
    /// 后台深层查找（[`App::git_scan_repositories`]）的结果。
    scanned: Arc<Mutex<Option<ScannedRepositories>>>,
    /// 正在运行的深层查找；重新查找时取消。
    scan_running: Option<Cancel>,
    /// 查找期间收到的新仓库变化通知：`Some(true)` 表示需要完整重扫，`Some(false)` 表示仅核对已知仓库。
    scan_again: Option<bool>,
    /// 各工作区目录生效的 `git.ignoredRepositories` 规则（用户配置与项目配置合并）。
    pub(in crate::app) ignored_repositories: HashMap<PathBuf, repo_list::IgnoredRepositories>,
    /// 共用的 `git`（[`SharedGit`]），第一次使用时在后台查找。
    pub(super) tool: SharedGit,
    /// 最近一次成功的 `git status`。
    pub status: Option<Status>,
    /// 本地和远程分支（本地分支在前），与状态一起刷新。
    pub branches: Arc<Vec<Branch>>,
    /// 当前仓库的各个标签，最近创建的在前；分支选择器的「标签」一组列出它们。
    pub tags: Vec<String>,
    /// 仓库配置的远程名，与状态一起刷新。
    pub remotes: Arc<Vec<String>>,
    /// 仓库配置的远程仓库和地址，与状态一起刷新。
    pub remote_list: Vec<winc_editor::git::Remote>,
    /// 发布当前分支时使用的远程，与状态一起刷新；没有远程时为 `None`。
    pub publish_remote: Option<String>,
    /// 「推送」当前分支实际推到的地方（见 `Git::sync_settings`），与状态一起刷新。菜单、提示
    /// 据此写明去向：它可能不是上游，例如配置了代码评审的引用。
    pub push_target: Option<String>,
    /// 拉取当前分支时是否配置为变基，与状态一起刷新；「拉取自…」的「变基」默认按它勾选。
    pub pull_rebase: bool,
    /// 储藏，最新的在前，与状态一起刷新。
    pub stashes: Vec<Stash>,
    /// 最近切换到过的分支名，最近的在前，与状态一起刷新。
    pub recent_branches: Vec<String>,
    /// 仓库的工作树，主工作树在最前，与状态一起刷新；只有一个工作树时为空。
    pub worktrees: Vec<Worktree>,
    /// 仓库所在系统中用户的主目录，与分支一起刷新；`git.worktreeRoot` 开头的 `~/` 展开为该目录。
    pub home: Option<PathBuf>,
    /// 最近一次刷新失败的原因（找不到 `git`、`git` 报错）；刷新成功后清除。
    pub problem: Option<String>,
    /// `problem` 是否为没有可用的 `git`：这时提交视图不写「点击刷新按钮重试」。
    pub missing: bool,
    /// 状态的版本号，每更新一次加 1；提交视图据此判断绘制时记录的行是否仍然有效。
    pub generation: u64,
    /// 分支、标签、最近分支或折叠目录的版本号，变动时加 1；日志分支面板据此命中缓存。
    pub(crate) refs_version: u64,
    /// 文件树使用的各路径状态（[`Status::decorations`]）。
    pub decorations: HashMap<PathBuf, Change>,
    /// 其他仓库的各路径状态，见 [`GitState::change_of`]。
    other_marks: tree_marks::OtherMarks,
    /// 被忽略且未跟踪的文件和目录（[`Status::ignored`]）。
    ///
    /// 文件树以淡色绘制这些路径，其下的变化不触发状态刷新。
    ignored_paths: HashSet<PathBuf>,
    /// 正在运行的刷新；`None` 表示没有在运行。
    running: Option<Cancel>,
    /// 下一次补查状态的时刻，Git 视图不可见或正在刷新时不安排。
    recheck_due: Option<Instant>,
    /// 文件监视合并刷新到期时刻：在窗口期内吸收连续事件，到期后合并执行一次刷新。
    pub(super) refresh_due: Option<Instant>,
    /// 后台其他分支/标签变动后的日志重拉合并到期时刻。
    pub(super) log_reload_due: Option<Instant>,
    /// 运行期间是否又收到刷新请求；为真时完成后再刷新一次。
    again: bool,
    /// 下一次刷新是否同时读取分支与储藏（由 [`App::git_refresh`] 设置，读取时清除）。
    refs_wanted: bool,
    /// 下一次引用刷新是否同时重读低频仓库配置（远程、提交模板、变基配置等）。
    config_wanted: bool,
    /// 刚完成的操作可能改动了引用（标签、远程分支）：下一次读到状态时重新读取已打开的日志。
    ///
    /// 状态中只能看出 `HEAD` 和分支的变化，标签的增删看不出。
    logs_outdated: bool,
    /// 已打开的 Git 差异标签；状态刷新后按需原地更新，标签关闭时移除。
    diff_tabs: HashMap<DocumentId, DiffTab>,
    /// 「未提交的更改」标签；没有打开时为 `None`。
    pub(crate) combined: Option<combined::CombinedTab>,
    /// 最近一次切换到的文件。
    stepped: Option<stepping::Stepped>,
    /// 最近一次预览请求的序号。
    pub(super) preview_seq: u64,
    /// 冲突文件单击发起的预览，用于在双击打开文件时取消。
    conflict_preview: Option<diffs::ConflictPreview>,
    /// 本次运行中已询问过是否信任的仓库配置指纹（[`git::Risks::fingerprint`]）。
    ///
    /// 用户选择不信任后本次运行不再询问，下次启动时重新询问。
    asked_trust: Vec<u64>,
    /// 需要询问是否信任、但提示框未能弹出（窗口上已有其他提示框）；为 `true` 时由
    /// [`App::tick`] 再次询问。
    trust_due: bool,
    sender: Sender<Outcome>,
    receiver: Receiver<Outcome>,
    prepared: (Sender<Prepared>, Receiver<Prepared>),
    /// 提交视图：勾选、提交信息。
    pub commit: commit::CommitState,
    /// 行号栏的改动标记和已展开的改动卡片。
    pub changes: changes::LineChanges,
    /// 提交视图上下文一行中各控件宽度的过渡。
    pub context_row: commit::ContextRow,
    /// 日志标签的后台通道和点击区域。
    pub log: log::LogState,
    /// 窗口底部的 Git 面板和其中的日志。
    pub panel: panel::GitPanel,
    /// 逐行追溯（`git blame`）的状态。
    pub blame: blame::BlameState,
    /// 正在进行的分支操作。
    pub branch: branch::BranchState,
    /// 文件内合并冲突的解决状态：识别出的冲突与可点击区域。
    pub merge: merge::MergeState,
    /// 位置选择器是否列出全部仓库和它们的工作树；否则只列当前仓库的工作树。
    pub location_all: bool,
    /// 后台读到的、等着确认的推送：要做的推送、会送出的提交的标题和总数（见
    /// [`App::ask_push`]）。
    pub push_preview: Arc<Mutex<Option<PushPreview>>>,
    /// 推送或拉取对话框改了目标后在后台读到的提交（见 [`App::refresh_transfer_list`]）。
    pub(super) transfer_commits: Arc<Mutex<Option<git::TransferPreview>>>,
    /// 克隆对话框的目标目录在后台检查的结果，按完成的先后排列（见 [`App::refresh_clone_check`]）。
    pub(in crate::app) clone_check: Arc<Mutex<Vec<(PathBuf, clone::CloneTarget)>>>,
    /// 正在进行的克隆的总进度（百分点），由克隆的线程写入（见 [`App::submit_clone`]）；还没有
    /// 进度时为 [`clone::NO_PROGRESS`]。
    pub(in crate::app) clone_progress: Arc<std::sync::atomic::AtomicU8>,
    /// 已提示过 `git` 版本过低：每次运行只提示一次。
    pub(super) old_git_warned: bool,
    /// 定时获取的状态（见 [`fetch`]）。
    pub(super) auto_fetch: fetch::AutoFetch,
    /// 当前仓库最近提交的作者（`名字 <邮箱>`），提交按钮的菜单里用来添加共同作者。
    pub(crate) authors: Vec<String>,
    /// 当前仓库里自己最近写的提交信息，最近的在前：在别处（终端、其他工具）提交的也在其中，
    /// 补在本程序记住的提交信息后面。
    pub(crate) own_messages: Vec<String>,
    /// 仓库配置的当前用户的邮箱（见 [`winc_editor::git::RecentHistory::me`]）；日志的作者筛选里
    /// 「我」按它筛选。没有读到时为空。
    pub(crate) my_email: String,
    /// 上次读取作者时的提交号。切换仓库时清空。
    authors_for: Option<String>,
    /// 已经读过 `git` 版本的仓库：每个仓库每次运行只读一次，不随每次刷新多运行一条命令。
    version_read: HashSet<PathBuf>,
    /// 输出标签的文档标识和已显示的字节数。
    output_shown: Option<(DocumentId, u64)>,
    /// 输出标签已打开且没有待处理的更新通知。
    output_ready: Arc<std::sync::atomic::AtomicBool>,
    /// 分支选择器里改变过默认展开状态的目录：（是否远程，目录路径）。
    pub branch_folders: HashSet<(bool, String)>,
}

impl Default for GitState {
    fn default() -> Self {
        let (sender, receiver) = channel();
        GitState {
            root: None,
            repositories: Vec::new(),
            followed: None,
            follow_found: Arc::default(),
            edits: Default::default(),
            added: Arc::default(),
            line_counts_running: None,
            line_counts_serial: 0,
            line_counts_done: Arc::default(),
            untracked_lines: Arc::default(),
            nested_seen: (u64::MAX, u64::MAX),
            summaries: Arc::default(),
            summaries_version: Arc::default(),
            diffs_seen: 0,
            summary_worktrees: Arc::default(),
            kept: HashMap::new(),
            places: std::cell::RefCell::new(None),
            summary_divergence: Arc::default(),
            summaries_running: None,
            summaries_queue: Arc::default(),
            summaries_due: None,
            summaries_stale: false,
            others_wanted: false,
            scanned: Arc::default(),
            scan_running: None,
            scan_again: None,
            ignored_repositories: HashMap::new(),
            tool: SharedGit::default(),
            status: None,
            branches: Arc::default(),
            tags: Vec::new(),
            remotes: Arc::default(),
            remote_list: Vec::new(),
            publish_remote: None,
            push_target: None,
            pull_rebase: false,
            stashes: Vec::new(),
            recent_branches: Vec::new(),
            worktrees: Vec::new(),
            home: None,
            problem: None,
            missing: false,
            generation: 0,
            refs_version: 0,
            decorations: HashMap::new(),
            other_marks: tree_marks::OtherMarks::default(),
            ignored_paths: HashSet::new(),
            running: None,
            recheck_due: None,
            refresh_due: None,
            log_reload_due: None,
            again: false,
            refs_wanted: false,
            config_wanted: true,
            logs_outdated: false,
            diff_tabs: HashMap::new(),
            combined: None,
            stepped: None,
            preview_seq: 0,
            conflict_preview: None,
            asked_trust: Vec::new(),
            trust_due: false,
            sender,
            receiver,
            commit: Default::default(),
            changes: Default::default(),
            context_row: Default::default(),
            log: Default::default(),
            panel: Default::default(),
            blame: Default::default(),
            branch: Default::default(),
            merge: Default::default(),
            location_all: false,
            output_shown: None,
            output_ready: Arc::default(),
            push_preview: Arc::default(),
            transfer_commits: Arc::default(),
            clone_check: Arc::default(),
            clone_progress: Arc::new(clone::NO_PROGRESS.into()),
            old_git_warned: false,
            version_read: HashSet::new(),
            authors: Vec::new(),
            own_messages: Vec::new(),
            my_email: String::new(),
            authors_for: None,
            auto_fetch: fetch::AutoFetch::default(),
            branch_folders: HashSet::new(),
            prepared: channel(),
        }
    }
}

impl GitState {
    /// 记下各仓库的状态（`summaries`）改过了。
    pub(crate) fn summaries_changed(&self) {
        (self.summaries_version).fetch_add(1, std::sync::atomic::Ordering::Release);
    }

    /// 各仓库状态的版本，见 `summaries_version`。
    pub(crate) fn summaries_version(&self) -> u64 {
        self.summaries_version
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// 返回在 `git` 命令中指代分支 `name` 的写法：与标签同名时加上 `heads/` 或 `remotes/`，否则
    /// `git` 取标签，新建分支、工作树时则拒绝。不是分支名时原样返回。
    pub(super) fn branch_rev(&self, name: String) -> String {
        if !self.tags.contains(&name) {
            return name;
        }
        let known = |remote| (self.branches.iter()).any(|b| b.remote == remote && b.name == name);
        match (known(false), known(true)) {
            (true, _) => format!("heads/{name}"),
            (false, true) => format!("remotes/{name}"),
            (false, false) => name,
        }
    }

    /// 切换到仓库 `next` 之前清空状态。
    ///
    /// `next` 是同一仓库的另一个工作树时保留共用的工作树列表和远程，使徽章、位置行和同步控件
    /// 在后台读取完成之前即显示正确内容，不出现短暂的空白。
    pub(in crate::app) fn clear_for(&mut self, next: Option<&Path>) {
        let same_repository = next.is_some_and(|next| self.shares_repository(next));
        let worktrees = std::mem::take(&mut self.worktrees);
        let remotes = std::mem::take(&mut self.remotes);
        self.clear();
        if same_repository {
            self.worktrees = worktrees;
            self.remotes = remotes;
        }
    }

    /// 仓库或 Git 程序更换后，旧任务即使已经发回结果也不能覆盖新状态。
    fn cancel_refresh(&mut self) {
        if let Some(cancel) = self.running.take() {
            cancel.cancel();
            (self.sender, self.receiver) = channel();
        }
        if let Some(cancel) = self.line_counts_running.take() {
            cancel.cancel();
            self.line_counts_done = Arc::default();
        }
        self.tool = SharedGit::default();
        self.again = false;
        self.refresh_due = None;
        self.config_wanted = false;
    }

    /// 停止正在运行的刷新并清空状态。
    ///
    /// 未找到 `git` 的结论同样清除，下次重新查找。
    fn clear(&mut self) {
        self.cancel_refresh();
        self.conflict_preview = None;
        self.recheck_due = None;
        self.refs_wanted = false;
        self.others_wanted = false;
        self.root = None;
        self.push_preview = Arc::default();
        self.transfer_commits = Arc::default();
        self.status = None;
        self.branches = Arc::default();
        self.tags.clear();
        self.refs_version += 1;
        self.remotes = Arc::default();
        self.remote_list.clear();
        self.publish_remote = None;
        self.push_target = None;
        self.pull_rebase = false;
        self.stashes.clear();
        self.worktrees.clear();
        self.home = None;
        self.authors.clear();
        self.own_messages.clear();
        self.my_email.clear();
        self.authors_for = None;
        self.problem = None;
        self.missing = false;
        self.generation += 1;
        self.decorations.clear();
        self.ignored_paths.clear();
        self.other_marks.clear();
    }
}

impl App {
    /// Git 模块是否已开启。
    pub(crate) fn git_enabled(&self) -> bool {
        self.config.git_enabled.unwrap_or(false)
    }

    /// 目录监视中只有索引或工作区文件变化时刷新状态，引用或配置变化时一并读取分支。
    /// 仓库根目录或其上级目录变化时核对仓库，确认仓库消失后重新查找。
    ///
    /// 是否被忽略以 `git` 上次给出的忽略列表为准（[`GitState::is_ignored`]）。该列表只含未跟踪的
    /// 路径，因此已跟踪的文件即使匹配忽略规则，其改动仍然触发刷新。不在列表中的新文件触发一次
    /// 刷新，之后即出现在列表中；`.gitignore` 自身不被忽略，其改动触发的刷新会得到新的列表。
    pub(super) fn git_paths_changed(
        &mut self,
        changes: &winc_editor::Changes,
        origin: Option<&Path>,
    ) {
        let winc_editor::Changes {
            ref paths,
            rescan,
            git,
            ref git_dirs,
            git_index_only,
            repository,
            git_config,
        } = *changes;
        if !self.git_enabled() {
            return;
        }
        // 没有当前仓库时，只有 `.git` 本身出现或重新扫描才可能多出仓库；其余的 `git` 变化来自
        // 查找范围之外的仓库（依赖目录中的仓库等），不重新查找。更深的仓库由后台查找加入。
        if self.git.root.is_none() {
            if rescan || repository {
                self.git_find_first();
            }
            return;
        }
        if self.git_repositories_changed(changes, origin) {
            self.git_rediscover_with(rescan || repository);
        }
        let Some(root) = self.git.root.as_deref() else {
            return;
        };
        let overlaps = |repo: &Path, dir: &Path| repo.starts_with(dir) || dir.starts_with(repo);
        let mut others = self.git.other_repositories_of(paths, root);
        let refresh = if rescan || git {
            self.git.summaries_stale = true;
            if let Some(dir) = origin {
                let own =
                    |dir: &Path, repo: &Path| dir.ends_with(".git") && dir.parent() == Some(repo);
                // 变化都在列出的仓库自己的 `.git` 中时，只重读这些仓库、包含它们的仓库，以及共用这些
                // `.git` 的工作树和子模块。其余情况无法对应到仓库，全部重读。
                let known = !rescan
                    && !git_dirs.is_empty()
                    && (git_dirs.iter())
                        .all(|dir| self.git.repositories.iter().any(|repo| own(dir, repo)));
                let shared = git_dirs.iter().any(|dir| {
                    own(dir, root) || self.git.worktrees.iter().any(|w| own(dir, &w.path))
                });
                let summaries = (self.git.summaries.lock()).unwrap_or_else(PoisonError::into_inner);
                let worktrees =
                    (self.git.summary_worktrees.lock()).unwrap_or_else(PoisonError::into_inner);
                let inside = |repo: &Path| {
                    (git_dirs.iter().filter_map(|dir| dir.parent()))
                        .any(|dir| repo.starts_with(dir))
                };
                let git_dir_of = |repo: &Path| {
                    let dir = if repo == root {
                        self.git.status.as_ref().and_then(|s| s.git_dir.as_deref())
                    } else {
                        summaries.get(repo).and_then(|s| s.git_dir.as_deref())
                    };
                    dir.filter(|gd| !gd.ends_with(".git") || gd.parent() == Some(repo))
                };
                let touched = |repo: &Path| {
                    git_dirs.iter().any(|dir| dir.starts_with(repo))
                        || match git_dir_of(repo) {
                            Some(gd) => git_dirs.iter().any(|dir| gd.starts_with(dir)),
                            None => {
                                inside(repo)
                                    || (shared && self.git.worktrees.iter().any(|w| w.path == repo))
                                    || (git_dirs.iter().filter_map(|dir| dir.parent()))
                                        .filter_map(|main| worktrees.get(main))
                                        .flatten()
                                        .any(|w| w.path == repo)
                            }
                        }
                };
                let in_origin = |repo: &Path| {
                    overlaps(repo, dir)
                        || git_dir_of(repo).is_some_and(|gd| overlaps(gd, dir))
                        || (repo == root
                            && self.git.worktrees.iter().any(|w| overlaps(&w.path, dir)))
                        || touched(repo)
                };
                for repo in &self.git.repositories {
                    if repo != root
                        && in_origin(repo)
                        && (!known || touched(repo))
                        && !others.contains(repo)
                    {
                        others.push(repo.clone());
                    }
                }
                in_origin(root) && (!known || git_dir_of(root).is_none() || touched(root))
            } else {
                self.git.others_wanted = true;
                true
            }
        } else {
            false
        };
        if refresh {
            self.git.refs_wanted |= rescan || !git_index_only;
            self.git.config_wanted |= rescan || git_config;
            self.schedule_git_refresh();
        } else if !rescan
            && !git
            && paths
                .iter()
                .any(|p| p.starts_with(root) && !self.git.is_ignored(p))
        {
            self.schedule_git_refresh();
        }
        // 其他仓库里的文件变了：重新读取这些仓库的状态，文件树里的标记随之更新。
        if self.window.handle.is_none() {
            self.git_reread_summaries(others);
        } else if !others.is_empty() {
            self.git
                .summaries_due
                .get_or_insert_with(|| (Instant::now() + WATCH_COALESCE, HashSet::new()))
                .1
                .extend(others);
        }
    }

    /// 在没有前台分支操作或暂存进行时立即刷新状态，否则退回合并节流调度。
    fn trigger_git_refresh(&mut self) {
        if self.git.branch.running.is_none() && !self.git.commit.staging_active() {
            self.git_refresh_status();
        } else {
            self.schedule_git_refresh();
        }
    }

    /// 编辑器保存文档 `id` 后，若文件属于当前或已知仓库且未被忽略，立即触发 Git 状态刷新，
    /// 无需等待文件监视往返及二次防抖。
    pub(in crate::app) fn git_document_saved(&mut self, id: DocumentId) {
        if !self.git_enabled() {
            return;
        }
        let Some(path) = self.editor.document(id).and_then(|d| d.path.clone()) else {
            return;
        };
        if let Some(root) = self.git.root.as_deref() {
            let others = self
                .git
                .other_repositories_of(std::slice::from_ref(&path), root);
            if path.starts_with(root) && !self.git.is_ignored(&path) {
                self.trigger_git_refresh();
            }
            self.git_reread_summaries(others);
        }
    }

    /// 安排一次合并节流后的后台刷新；无窗口环境（单元测试）直接同步触发，避免测试等待定时器。
    pub(super) fn schedule_git_refresh(&mut self) {
        if self.window.handle.is_none() {
            self.git_refresh_status();
            return;
        }
        if self.git.refresh_due.is_none() || self.git.running.is_some() {
            self.git.refresh_due = Some(Instant::now() + WATCH_COALESCE);
        }
    }

    /// 刷新仓库状态以及分支、储藏列表（含低频仓库配置），提交视图列着其他仓库时一并重读它们。
    ///
    /// 不在仓库中时不做任何操作；正在刷新时，完成后再补做一次。
    pub(super) fn git_refresh(&mut self) {
        self.git.refs_wanted = true;
        self.git.config_wanted = true;
        self.git.others_wanted = true;
        self.git_refresh_status();
    }

    /// 刷新状态。普通保存、暂存不重读引用；发现分支或提交已变化时一并刷新，
    /// 避免先于监视通知读取新状态后错过分支配置的更新。
    pub(super) fn git_refresh_status(&mut self) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        if self.git.running.is_some() {
            self.git.again = true;
            return;
        }
        self.git.refresh_due = None;
        self.git.recheck_due = None;
        // 尚未读取到状态时（刚打开、上次出错）同样没有分支列表，因此一并读取。
        let first = self.git.status.is_none();
        let refs = std::mem::take(&mut self.git.refs_wanted) || first;
        let read_config = refs && (std::mem::take(&mut self.git.config_wanted) || first);
        let prev_head = self.git.status.as_ref().and_then(|s| s.head.clone());
        let prev_oid = self.git.status.as_ref().and_then(|s| s.oid.clone());
        let cancel = Cancel::default();
        self.git.running = Some(cancel.clone());
        let sender = self.git.sender.clone();
        let read_version =
            refs && !self.git.old_git_warned && !self.git.version_read.contains(&root);
        let authors_for = self.git.authors_for.clone();
        let my_email = self.git.my_email.clone();
        // 上次未找到 `git` 时本次在后台重新查找（用户可能刚安装）。
        self.spawn_git(UserEvent::GitStatus, move |tool| {
            let usable = |git: Git| git.reaches(&root).then_some(git);
            let tool = tool.and_then(|git| usable(git).ok_or(Unavailable::NotInstalled));
            let missing = tool.is_err();
            let (status, refs) = match &tool {
                Err(e) => (Err(e.to_string()), None),
                Ok(git) => {
                    let (root, cancel) = (&root, &cancel);
                    if read_config {
                        git.invalidate_inspection(root);
                    }
                    // 先读状态：其中对仓库配置的检查结果会被记住，随后同时进行的各项直接使用，
                    // 不各自再检查一遍。
                    let status = git.status(root, cancel);
                    let refs = status.as_ref().ok().and_then(|status_ok| {
                        let branch_changed = prev_head != status_ok.head;
                        let identity_changed = my_email != status_ok.user_email;
                        if cancel.is_cancelled()
                            || (!refs
                                && !branch_changed
                                && !identity_changed
                                && prev_oid == status_ok.oid)
                        {
                            return None;
                        }
                        let read_authors =
                            first || identity_changed || authors_for != status_ok.oid;
                        Some(Refs::read(
                            git,
                            root,
                            cancel,
                            status_ok,
                            read_config || branch_changed,
                            read_version,
                            read_authors,
                        ))
                    });
                    (status, refs)
                }
            };
            let _ = sender.send(Outcome {
                root,
                status,
                missing,
                refs,
            });
        });
    }

    /// `version` 低于 [`winc_editor::git::MINIMUM_VERSION`] 时提示一次：部分命令在旧版本上
    /// 会因不认识的选项而失败。读不出版本时不提示。
    pub(in crate::app) fn warn_old_git(&mut self, version: Option<(u32, u32)>) {
        let minimum = winc_editor::git::MINIMUM_VERSION;
        let Some(found) = version.filter(|v| *v < minimum && !self.git.old_git_warned) else {
            return;
        };
        self.git.old_git_warned = true;
        let (found, minimum) = (
            format!("{}.{}", found.0, found.1),
            format!("{}.{}", minimum.0, minimum.1),
        );
        self.notify(
            NoticeKind::Warning,
            t!(
                "git-version-too-old",
                version = found.as_str(),
                minimum = minimum.as_str()
            ),
        );
    }

    /// 在后台执行一项 Git 任务，完成后以 `done` 唤醒界面线程接收结果。
    ///
    /// 线程的启动与唤醒见 [`App::spawn_blocking_then`]。
    ///
    /// `work` 收到共用的 `git`（尚未找到时在后台查找，找不到时为原因）。`work` 运行 `git` 并等待
    /// 其结束（拉取、推送等待网络，提交等待钩子），因此使用单独的线程，不占用共用的线程池；
    /// 各 Git 功能的后台任务都由此启动。
    pub(in crate::app) fn spawn_git(
        &mut self,
        done: UserEvent,
        work: impl FnOnce(Result<Git, Unavailable>) + Send + 'static,
    ) {
        let resolve = self.git_resolver();
        self.spawn_blocking_then(done, move || work(resolve()));
    }

    // 各种后台任务共用配置快照的构造和解析逻辑。
    #[inline(never)]
    fn git_resolver(&self) -> impl FnOnce() -> Result<Git, Unavailable> + Send + use<> {
        let (tool, shell) = (self.git.tool.clone(), self.format.formatter.shell().clone());
        let program = self.config.git_path.clone();
        // 共用的 `git` 只在这里取得：是否信任所有仓库、是否借用本机的提交者身份由各副本共用。
        let trust_all = self.config.git_trust_all_repositories == Some(true);
        let identity = self.config.remote_git_identity == Some(true);
        #[inline(never)]
        move || {
            let git = tool.resolve(&shell, program.as_deref())?;
            git.trust_all(trust_all);
            git.borrow_identity(identity);
            Ok(git)
        }
    }

    /// 接收后台刷新的结果；成功时同时更新已打开的 Git 差异。
    pub(super) fn poll_git(&mut self) {
        self.git_take_scan();
        self.git_take_line_counts();
        self.take_push_preview();
        self.take_transfer_commits();
        self.take_branch_suggestions();
        self.take_clone_check();
        self.take_auto_fetch();
        // 其他仓库的状态由后台直接写入，读完时同样到达这里：列着其他仓库时重新绘制。
        if self.commit_shows_others() && self.commit_shown() {
            self.prune_other_checked();
            self.request_redraw();
        }
        let mut changed = false;
        let mut refreshed = false;
        let mut reread = false;
        while let Ok(outcome) = self.git.receiver.try_recv() {
            if self.git.root.as_deref() != Some(outcome.root.as_path()) {
                continue;
            }
            self.git.running = None;
            // 这份状态读取于暂存的操作写完之前：不采用，随后重新读取。
            if self.git.commit.outdates_status() {
                if let Some(refs) = outcome.refs {
                    self.git.refs_wanted = true;
                    self.git.config_wanted |= refs.config.is_some();
                }
                reread = true;
                continue;
            }
            match outcome.status {
                Ok(status) => {
                    // `HEAD`、分支或标签变化（提交、切换、新建、删除）时，重新读取已打开的日志。
                    let head_moved = self
                        .git
                        .status
                        .as_ref()
                        .is_some_and(|old| old.oid != status.oid);
                    let refs = outcome.refs.as_ref();
                    let branches_changed = refs.is_some_and(|r| *self.git.branches != r.branches);
                    let refs_moved = self.git.status.is_some()
                        && (branches_changed || refs.is_some_and(|r| self.git.tags != r.tags));
                    let forced_reload = std::mem::take(&mut self.git.logs_outdated);
                    if let Some(watcher) = &self.disk.watcher {
                        watcher.set_own_git_dir(status.git_dir.as_deref());
                    }
                    self.git.changes.head_is(status.oid.as_deref());
                    self.git.commit.head_is(status.oid.as_deref());
                    self.git.decorations = status.decorations(&outcome.root);
                    self.git.ignored_paths = status.ignored.iter().cloned().collect();
                    // 有变化的文件数超过上限时，只在首次超过时提示，之后的刷新不再重复提示。
                    let was_truncated = self.git.status.as_ref().is_some_and(|s| s.truncated);
                    if status.truncated && !was_truncated {
                        let count = winc_editor::git::STATUS_LIMIT;
                        self.notify(
                            NoticeKind::Warning,
                            t!("git-status-truncated", count = count),
                        );
                    }
                    let rows = self.commit_shown().then(|| self.commit_rows());
                    let both_clean = status.entries.is_empty()
                        && self
                            .git
                            .status
                            .as_ref()
                            .is_some_and(|old| old.entries.is_empty() && old.oid == status.oid);
                    let old = self.git.status.replace(status);
                    if let (Some(root), Some(status)) =
                        (self.git.root.clone(), self.git.status.as_ref())
                        && self.git.commit.sync_status_to_active(&root, status)
                    {
                        self.persist_changelists(&root);
                    }
                    if !both_clean {
                        self.git_count_lines();
                    }
                    self.carry_checks_in();
                    self.carry_commit_rows(old, rows);
                    if let Some(refs) = outcome.refs {
                        let before =
                            std::mem::replace(&mut self.git.branches, Arc::new(refs.branches));
                        self.prune_favorite_branches();
                        self.git.stashes = refs.stashes;
                        self.git.tags = refs.tags;
                        self.git.recent_branches = refs.recent_branches;
                        self.git.refs_version += 1;
                        let mut remotes_changed = false;
                        if let Some(cfg) = refs.config {
                            remotes_changed = *self.git.remotes != cfg.sync.remotes;
                            self.git.remotes = Arc::new(cfg.sync.remotes);
                            self.git.remote_list = cfg.sync.remote_list;
                            self.git.publish_remote = cfg.sync.publish_remote;
                            self.git.pull_rebase = cfg.sync.pull_rebase;
                            self.git.push_target = cfg.sync.destination.map(|(remote, target)| {
                                if target.starts_with("refs/") {
                                    target
                                } else {
                                    format!("{remote}/{target}")
                                }
                            });
                            self.git.commit.set_template(cfg.template);
                            if let Some(watcher) = &mut self.disk.watcher {
                                watcher.watch_git_dir(cfg.common_dir.as_deref());
                            }
                        }
                        self.git.home = refs.home;
                        if refs.version.is_some() {
                            self.git.version_read.insert(outcome.root.clone());
                        }
                        self.warn_old_git(refs.version);
                        if let Some(history) = refs.history {
                            self.git.authors_for =
                                self.git.status.as_ref().and_then(|s| s.oid.clone());
                            self.git.authors = history.authors;
                            self.git.own_messages = history.own;
                            self.git.my_email = history.me;
                            self.git.commit.message_history_changed();
                        }
                        self.branch_picker_refreshed(&before);
                        if branches_changed || remotes_changed {
                            self.refresh_branch_suggestions();
                        }
                        let mut listed = false;
                        if let Some(worktrees) = refs.worktrees
                            && self.git.worktrees != worktrees
                        {
                            self.git.worktrees = worktrees;
                            self.location_picker_refreshed();
                            self.update_window_title();
                            listed = true;
                        }
                        // 只有工作树列表变动、位置选择器打开、或提交视图展示的其他仓库可能有变化时
                        // 才扫描其他位置，避免每次 `.git` 变动都串行扫描所有仓库和工作树。
                        let others = self.commit_shows_others() && self.commit_shown();
                        if listed
                            || (others && self.git.others_wanted)
                            || self.picker_lists_locations()
                        {
                            self.git.others_wanted = false;
                            self.git_read_summaries();
                        } else if others && self.git_has_worktrees() {
                            // 当前仓库的其他工作树与它共用分支。
                            self.git_reread_summaries(vec![outcome.root.clone()]);
                        }
                    }
                    self.git.problem = None;
                    self.git.missing = false;
                    self.fetch_last_commit();
                    refreshed = true;
                    if forced_reload || head_moved {
                        self.git.log_reload_due = None;
                        self.reload_logs();
                        self.git.commit.history.outdate();
                    } else if refs_moved {
                        // 仅其他分支/标签变动（如后台 Agent 提交）：合并短时间内的连续变动再重拉日志。
                        if self.window.handle.is_none() {
                            self.reload_logs();
                        } else if self.git.log_reload_due.is_none() {
                            self.git.log_reload_due = Some(Instant::now() + LOG_RELOAD_COALESCE);
                        }
                        self.git.commit.history.outdate();
                    }
                }
                Err(e) => {
                    self.git.status = None;
                    self.git.decorations.clear();
                    self.git.problem = Some(e);
                    self.git.missing = outcome.missing;
                }
            }
            self.git.generation += 1;
            changed = true;
        }
        // 暂存的操作仍在进行时由其结束后读取（见 `App::staging_finished`）。
        if reread && !self.git.commit.staging_active() {
            self.git_refresh_status();
        }
        if changed {
            self.check_git_trust();
            if std::mem::take(&mut self.git.again) {
                self.trigger_git_refresh();
            }
            // 只读了状态的刷新没有读其他仓库：列着其他仓库并且它们可能有变化时补读。
            if std::mem::take(&mut self.git.others_wanted)
                && self.commit_shows_others()
                && self.commit_shown()
            {
                self.git_read_summaries();
            }
            if refreshed {
                self.refresh_git_diffs();
                self.refresh_git_blame();
                self.refresh_combined();
                self.sync_index_texts();
                self.prefill_merge_message();
                self.prefill_commit_template();
            }
            // 改动全部提交后，提交卡片随之收起。
            self.settle_commit_focus();
            self.request_redraw();
        }
        self.refresh_other_diffs();
        self.git_take_added();
        self.git_take_followed();
        self.adopt_nested_repositories();
    }

    /// 检查仓库配置是否会让 `git` 运行命令（[`Git::untrusted`]），必要时询问用户是否信任。
    ///
    /// 信任过相同配置时正常使用，否则询问用户一次。用户回答之前，读取状态时不运行这些命令，
    /// 修改仓库的操作被拒绝；被拒绝的操作的失败提示上可以再次确认（[`App::review_git_trust`]）。
    /// 提示框未能弹出时记下，由 [`App::tick`] 在下一次事件时再次询问。
    pub(in crate::app) fn check_git_trust(&mut self) {
        self.git.trust_due = false;
        let (Some(root), Some(git)) = (self.git.root.clone(), self.git.tool.get()) else {
            return;
        };
        // 只读取后台读取状态时的检查结果，不在界面线程上运行 `git`。
        let Some(risks) = git.known_untrusted(&root) else {
            return;
        };
        if self.state.trusted_repo(&root) == Some(risks.fingerprint) {
            git.trust(&root, risks.fingerprint);
            return;
        }
        if self.git.asked_trust.contains(&risks.fingerprint) {
            return;
        }
        // 窗口已有其他提示框时不显示，也不记录指纹，其他提示框关闭后再询问。
        if self.ask_git_trust(&root, &risks) {
            self.git.asked_trust.push(risks.fingerprint);
        } else {
            self.git.trust_due = true;
        }
    }

    /// 是否有未能弹出的信任询问在等待：等待时由 [`App::tick`] 再次调用
    /// [`App::check_git_trust`]。
    pub(in crate::app) fn git_trust_due(&self) -> bool {
        self.git.trust_due && self.overlays.alert.is_none()
    }

    /// 询问用户是否信任仓库 `root` 检查出的配置 `risks`，返回是否显示了提示框。
    ///
    /// 窗口已有其他提示框时不显示。回答见 [`App::answer_git_trust`]。
    fn ask_git_trust(&mut self, root: &Path, risks: &winc_editor::git::Risks) -> bool {
        use crate::app::AlertButton;

        let name = winc_editor::display_name(root).into_owned();
        let message = t!("git-trust-confirm", name = name);
        let mut detail = format!("{}\n\n{}", root.display(), t!("git-trust-confirm-detail"));
        detail.push('\n');
        // 详情中最多列出的配置项数（行）；取自调参：条目更多时详情的高度超出窗口。
        const SHOWN: usize = 8;
        for item in risks.items.iter().take(SHOWN) {
            detail.push_str("\n· ");
            detail.push_str(item);
        }
        if risks.items.len() > SHOWN {
            detail.push('\n');
            detail.push_str(&t!("git-trust-more", count = risks.items.len()));
        }
        let buttons = vec![
            AlertButton::cancel(t!("git-trust-deny")),
            AlertButton::new(t!("git-trust-allow")),
        ];
        let (root, fingerprint) = (root.to_path_buf(), risks.fingerprint);
        self.present_alert(&message, &detail, buttons, None, move |i, _| {
            Some(UserEvent::GitTrust(root.clone(), fingerprint, i == 1))
        })
    }

    /// 操作因仓库 `root` 的配置不可信而被拒绝时，失败提示上的「信任此仓库…」按钮；否则为
    /// `None`。
    ///
    /// 只读取后台检查的结果，不运行 `git`。
    pub(in crate::app) fn git_trust_action(&self, root: Option<&Path>) -> Option<NoticeAction> {
        let root = root?;
        let git = self.git.tool.get()?;
        git.known_untrusted(root)?;
        Some(NoticeAction::TrustGitRepository(root.to_path_buf()))
    }

    /// 再次询问是否信任仓库 `root`：失败提示上的「信任此仓库…」按钮。之前回答过「不信任」时同样
    /// 询问；配置已不需要信任时不询问。
    pub(in crate::app) fn review_git_trust(&mut self, root: &Path) {
        let risks = self
            .git
            .tool
            .get()
            .and_then(|git| git.known_untrusted(root));
        if let Some(risks) = risks {
            self.ask_git_trust(root, &risks);
        }
    }

    /// 「信任所有仓库」改变后按新的设置使用各仓库的配置：读取状态时是否运行仓库配置的命令随之
    /// 改变，重新读取。
    pub(in crate::app) fn git_trust_all_changed(&mut self) {
        if let Some(git) = self.git.tool.get() {
            git.trust_all(self.config.git_trust_all_repositories == Some(true));
        }
        self.git_refresh();
    }

    /// 处理提示框中对是否信任仓库 `root` 配置的回答。
    pub(super) fn answer_git_trust(&mut self, root: &Path, fingerprint: u64, trusted: bool) {
        if !trusted {
            return;
        }
        let trusted = root.to_path_buf();
        self.update_state(move |state| state.trust_repo(&trusted, fingerprint));
        if let Some(git) = self.git.tool.get() {
            git.trust(root, fingerprint);
        }
        self.sync_settings_listed();
        self.git_refresh();
    }

    /// 撤销设置页中第 `index` 条已信任的 Git 仓库，并立即令所有窗口的该仓库回到未信任状态。
    pub(in crate::app) fn untrust_git_repo(&mut self, index: usize) {
        if let Some((root, _)) = self.state.trusted_repos().get(index).cloned() {
            self.revoke_git_trust(Some(root));
        }
    }

    /// 清除全部已信任的 Git 仓库，并立即令所有窗口的仓库回到未信任状态。
    pub(in crate::app) fn clear_trusted_git_repos(&mut self) {
        if !self.state.trusted_repos().is_empty() {
            self.revoke_git_trust(None);
        }
    }

    /// 持久化撤销 `root`（`None` 表示全部）的信任，并同步通知所有编辑器窗口立即失效。
    fn revoke_git_trust(&mut self, root: Option<PathBuf>) {
        let target = root.clone();
        self.update_state(move |state| match target.as_deref() {
            Some(path) => state.untrust_repo(path),
            None => state.clear_trusted_repos(),
        });
        self.apply_git_untrust(root.as_deref());
        if self.is_settings_window() {
            self.link
                .shared
                .request(crate::winc::Request::GitUntrust(root));
        }
    }

    /// 在本窗口中使对 `root`（`None` 表示全部）的 Git 信任失效并刷新状态。
    pub(crate) fn apply_git_untrust(&mut self, root: Option<&Path>) {
        match root {
            Some(path) => {
                self.state.untrust_repo(path);
                if let Some(git) = self.git.tool.get() {
                    git.untrust(path);
                }
            }
            None => {
                self.state.clear_trusted_repos();
                if let Some(git) = self.git.tool.get() {
                    git.clear_trusted();
                }
            }
        }
        self.git.asked_trust.clear();
        self.sync_settings_listed();
        self.git_refresh();
    }

    /// 合并、拣选或还原中断时，将 `git` 生成的提交信息（`MERGE_MSG`）填入提交信息框。
    ///
    /// 每次中断只填入一次；提交信息框已有内容时不修改。
    /// 填入后没有改动过的信息随中断更新：停在下一个提交时换成该提交的信息，操作结束后清空。
    fn prefill_merge_message(&mut self) {
        use winc_editor::git::Operation;
        let status = self.git.status.as_ref();
        let operation = status.and_then(|s| s.operation);
        let stopped_at = status.map(|s| (s.operation, s.stopped_at.clone()));
        let untouched = self.git.commit.prefill_untouched();
        if !matches!(
            operation,
            Some(Operation::Merge | Operation::CherryPick | Operation::Revert)
        ) {
            // 正在提交时信息由提交的结果清空。
            if self.git.commit.busy {
                return;
            }
            self.git.commit.prefilled = None;
            if untouched {
                self.git.commit.message.set_text("");
                self.git.commit.template_used();
            }
            return;
        }
        let wanted = match self.git.commit.prefilled {
            Some(_) => untouched && self.git.commit.prefilled_at != stopped_at,
            None => self.git.commit.message_unwritten(),
        };
        if !wanted {
            return;
        }
        let message = self.git.status.as_ref().and_then(|s| s.message.clone());
        self.git.commit.prefilled_at = stopped_at;
        if message != self.git.commit.prefilled {
            let text = message.as_deref().unwrap_or_default();
            self.git.commit.message.set_text(text);
            self.git.commit.prefilled = message;
        }
    }

    /// 在标签 `id`（文件 `path`）关闭后释放其逐行追溯、改动标记、差异标签记录和日志的 `git log`。
    ///
    /// 没有其他标签打开同一文件时，同时释放该文件在 `HEAD` 中的内容（基准）；日志都已关闭时，日志
    /// 的位置回到设置（见 [`App::settle_log_placement`]）。
    pub(super) fn forget_git_document(&mut self, id: DocumentId, path: Option<&Path>) {
        if self.git.output_shown.is_some_and(|(doc, _)| doc == id) {
            self.stop_git_output();
        }
        self.git.blame.forget(id);
        self.git.log.forget(id);
        self.settle_log_placement();
        self.git.changes.forget_document(id);
        self.git.diff_tabs.remove(&id);
        if self.git.combined.as_ref().is_some_and(|t| t.doc == id) {
            self.git.combined = None;
        }
        if let Some(path) = path
            && !self
                .editor
                .documents
                .iter()
                .any(|d| d.path.as_deref() == Some(path))
        {
            self.git.changes.forget_base(path);
        }
    }
}
