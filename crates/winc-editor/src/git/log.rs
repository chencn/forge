//! Git 日志标签的数据：取回来的提交、每一行的提交图、选中的提交和它的详情。
//!
//! 日志与并排差异都是只读文档（[`crate::Document::log`]），滚动、标签栏都走文档的通用逻辑：
//! 一个提交一行，`scroll_line` 就是滚到第几个提交。提交分批取回（[`LogView::begin`] 要一批，
//! [`LogView::finish`] 接上交回来的），提交图从上一批继续往下算。取提交、取详情都在后台线程
//! 里完成，本模块只保存结果和取提交的进度。

mod merge;
mod stream;
pub use stream::RepositoryLog;

use std::path::PathBuf;
use std::sync::Arc;

use winc_core::graph::{Graph, GraphRow};

use crate::git::{Commit, CommitFile, LogQuery, Ref};
pub use merge::{Recount, Staged};

impl Ref {
    /// 返回分支或标签的名称，远程分支带远程名；分离的 `HEAD` 为 `None`。
    pub fn name(&self) -> Option<&str> {
        match self {
            Ref::Head(name) | Ref::Branch(name) | Ref::Remote(name) | Ref::Tag(name) => Some(name),
            Ref::Detached => None,
        }
    }

    /// 返回界面上显示的文字；`remote` 是并入本地分支的远程名（见 [`Commit::labels`]）。
    pub fn label(&self, remote: Option<&str>) -> String {
        let name = self.name().unwrap_or("HEAD");
        match remote {
            Some(remote) => format!("{name} · {remote}"),
            None => name.to_owned(),
        }
    }
}

/// 日志中提交的身份；共享同一对象号的不同仓库仍是独立条目。
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct CommitKey {
    /// 合并日志中的来源；单仓库日志使用视图的根目录。
    pub repository: Option<Arc<PathBuf>>,
    /// 完整提交号。
    pub oid: String,
}

impl CommitKey {
    /// 是否与同一仓库中的提交匹配。
    pub fn matches(&self, commit: &Commit) -> bool {
        self.oid == commit.oid && self.repository == commit.repository
    }
}

impl Commit {
    /// 当前提交是否为所在仓库检出的提交。
    pub fn is_head(&self) -> bool {
        self.refs
            .iter()
            .any(|r| matches!(r, Ref::Head(_) | Ref::Detached))
    }

    /// 包含来源仓库的提交身份。
    pub fn key(&self) -> CommitKey {
        CommitKey {
            oid: self.oid.clone(),
            repository: self.repository.clone(),
        }
    }

    /// 返回界面上逐个显示的引用。与本地分支同名且指向同一提交的远程分支并入本地分支，
    /// 第二项是并入本地分支的远程名。
    pub fn labels(&self) -> Vec<(&Ref, Option<&str>)> {
        let local = |branch: &str| {
            (self.refs.iter()).any(|r| matches!(r, Ref::Head(n) | Ref::Branch(n) if n == branch))
        };
        let remote_of = |branch: &str| {
            self.refs.iter().find_map(|r| match r {
                Ref::Remote(name) => name
                    .split_once('/')
                    .filter(|(_, b)| *b == branch)
                    .map(|(remote, _)| remote),
                _ => None,
            })
        };
        (self.refs.iter())
            .filter_map(|r| match r {
                Ref::Head(name) | Ref::Branch(name) => Some((r, remote_of(name))),
                Ref::Remote(name) => {
                    let branch = name.split_once('/').map_or(name.as_str(), |(_, b)| b);
                    (!local(branch)).then_some((r, None))
                }
                _ => Some((r, None)),
            })
            .collect()
    }
}

/// 第一批取回的提交数（个）。
///
/// 之后每批取已经取回的条数（最多 [`MAX_BATCH`] 个），各批从同一个开着的 `git log` 继续读
/// （[`crate::git::Git::log_stream`]）；批量随之翻倍，翻很深的历史时后台往返次数更少。
pub const BATCH: usize = 500;
/// 一批最多取的提交数（个）。
///
/// 一条记录几百字节，两万条离一次输出的上限（64 MiB）还很远。
pub const MAX_BATCH: usize = 20_000;

/// 日志标签的数据。
#[derive(Debug, Default)]
pub struct LogView {
    /// 已经取回来的提交，孩子在前。
    pub commits: Vec<Commit>,
    /// 每个提交那一行的提交图，和 `commits` 一一对应。
    pub graph: Vec<GraphRow>,
    /// `HEAD` 所在的提交在 `commits` 里的下标，取回来时记下（见 [`Self::head_row`]）。
    head: Option<usize>,
    /// 提交图的泳道状态，跨批次保留。
    lanes: Graph,
    /// 已经取完了（最后一批不满所要的个数）。
    pub complete: bool,
    /// 后台取提交取到哪一步了。
    fetch: Fetch,
    /// 取提交失败的原因（比如仓库还没有提交）。
    pub error: Option<String>,
    /// 选中的提交（`commits` 的下标）。
    pub selected: Option<usize>,
    /// 按住 `Shift` 选中一段提交时，这一段的另一端（`commits` 的下标）；与 `selected` 之间的
    /// 提交（含两端）都选中。只选中一个提交时为 `None`。
    pub anchor: Option<usize>,
    /// 按住 `⌘`（Windows、Linux 上是 `Ctrl`）单击选中的各个提交（`commits` 的下标，从上到下，
    /// 含 `selected`）。只在选中的提交不相连时有值，相连的按一段处理（`anchor`）。
    pub marked: Vec<usize>,
    /// 选中的提交的详情；取回来之前只有提交号。
    pub details: Option<Details>,
    /// 换选中项之前已经取齐的详情。
    ///
    /// 新的详情取回来之前，详情栏继续显示之前已取齐的详情，避免先换说明、再留空、再分几步显示
    /// 文件列表。
    pub previous: Option<Details>,
    /// 详情一栏滚动的距离（逻辑像素）。
    pub details_scroll: f32,
    /// 重取的次数；后台请求交回来时该值不匹配就丢弃。
    generation: u64,
    /// 所在仓库的根目录，取提交、详情和差异都在这里取。
    pub root: Option<PathBuf>,
    /// 同时显示的仓库；为空时只显示 `root`。
    pub repositories: Vec<PathBuf>,
    /// 筛选条件。
    pub query: LogQuery,
    /// 正在比较两个版本（两个提交，或者两个分支）：详情一栏换成两者之间改了的文件。
    pub compare: Option<Compare>,
    /// 发起或退出比较的次数；与输入的版本比较的结果返回时次数已变即为过时，不再使用。
    pub compare_request: u64,
    /// 重取了、新的第一批还没到。
    ///
    /// `commits`、`graph` 还是重取之前的内容，仍然可以显示和点击，第一批到达时整体替换
    /// （`LogView::append`）。
    pub stale: bool,
    /// 重取之后先接上了按提交号找到的提交（[`LogView::finish_pinned`]），第一批的其余提交还没到。
    pinned_first: bool,
    /// 按非当前分支筛选时，该分支可达但尚未合入当前 `HEAD` 的提交号集合；不按分支筛选或仅筛选
    /// 当前分支时为 `None`。
    pub unmerged: Option<std::collections::HashSet<String>>,
    /// 最近看过或预取过的提交详情，新的在后面，最多 [`DETAILS_CACHE`] 个；来回选择、用键盘
    /// 上下移动时不必再等后台。
    cache: Vec<Details>,
}

/// 详情缓存最多保留的提交数（个）。
///
/// 一屏上下翻动、用键盘连续经过的提交数远小于该值；每条详情含提交说明和文件列表，不宜无上限
/// 地积累。
pub const DETAILS_CACHE: usize = 64;

/// 后台取提交取到哪一步了。
///
/// 同一时刻只运行一个 `git log`，作废的请求也算在内：输入筛选文字时不会每个字都启动一个
/// 进程。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Fetch {
    /// 没有在取。
    #[default]
    Idle,
    /// 后台有一个请求在跑。
    Running {
        /// 发出请求时是第几次重取（[`LogView::reset`]）。
        generation: u64,
        /// 这一批要几个：返回的条数少于该数量时表示已取完。
        max: usize,
        /// 运行期间又重取了、需要按新的条件取：这一批结果交回来之后丢弃，再取一次。
        refetch: bool,
    },
}

/// 要后台取的一批提交：前 `skip` 个已经取回来了，本次再取最多 `max` 个。
///
/// 交回结果时连同 `generation` 一并交给 [`LogView::finish`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    /// 已经取回来几个提交；为 0 时从头开一个 `git log`。
    pub skip: usize,
    /// 最多取几个。
    pub max: usize,
    /// 发出请求时是第几次重取。
    pub generation: u64,
}

/// 一批提交交回来的结果，见 [`LogView::finish`]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// 接上了（或者记下了失败的原因）。
    ///
    /// `first`：这是重取之后、或者刚打开时的第一批。
    Applied {
        /// 是不是第一批。
        first: bool,
    },
    /// 这一批作废了，运行期间又重取过：按现在的条件再取一次（[`LogView::begin`]）。
    Refetch,
    /// 这一批作废了，不再使用。
    Dropped,
}

/// 分支比较的两方：看的是一方自与另一方分叉以来的改动。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchSides {
    /// 当前分支的名称。
    pub current: String,
    /// 另一方（分支或标签）的完整引用名。
    pub other: String,
    /// 另一方显示的名称。
    pub label: String,
    /// 为真时看的是另一方的改动，否则是当前分支的。
    pub reversed: bool,
}

/// 比较两个版本：从 `from`（旧的）到 `to`（新的）改了哪些文件。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compare {
    /// 旧的一边：提交号或分支名。
    pub from: String,
    /// 新的一边。
    pub to: String,
    /// `from` 由输入的分支名或标签名解析而来时的那个名称，显示时代替提交号。
    pub from_name: Option<String>,
    /// `to` 由输入的分支名或标签名解析而来时的那个名称，显示时代替提交号。
    pub to_name: Option<String>,
    /// 为真时新的一边是本地工作区，此时 `to` 为空，差异对照 `from` 与磁盘上的文件。
    pub worktree: bool,
    /// 分支比较的两方：`from` 是两者的分叉点，`to` 是改动所属一方的提交。
    pub branches: Option<BranchSides>,
    /// 合并查看选中的几个提交时的个数。选中的是一段时，`from` 是其中最早一个的父提交，`to` 是
    /// 最新的；不相连的几个提交见 [`Compare::picked`]。
    pub commits: Option<usize>,
    /// 合并查看按住 `⌘` 单击选中的几个提交时，它们的提交号，新的在前；其他时候为空。`from`、
    /// `to` 只用来标识这一次合并，取最早和最新的所选提交。
    pub picked: Vec<String>,
    /// `picked` 中已经取回改动文件的提交；齐了就合并（[`Compare::add_part`]）。
    pub parts: Vec<Part>,
    /// 合并后各文件对照的两个版本，与 `files` 一一对应；不相连的几个提交里，各文件最早、最晚
    /// 被改动的提交不同，没有统一的两个版本。其他时候为空。
    pub spans: Vec<Span>,
    /// 改了的文件；取回来之前为 `None`。
    pub files: Option<Vec<CommitFile>>,
    /// 取文件列表失败的原因。
    pub error: Option<String>,
    /// 已合并、等着按真实差异重算行数的文件（[`Compare::take_recounts`]），重算好之前不列出。
    pub staged: Option<Staged>,
}

/// 合并后的文件对照的两个版本：旧的一侧（根提交没有，为 `None`）和新的一侧。
pub type Span = (Option<String>, String);

/// 一个所选提交改动的文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    /// 提交号。
    pub oid: String,
    /// 改动的文件对照的版本：第一个父提交，根提交为 `None`（[`Details::base`]）。
    pub base: Option<String>,
    /// 改动的文件。
    pub files: Vec<CommitFile>,
}

/// 选中的提交的详情。
#[derive(Debug, Clone, Default)]
pub struct Details {
    /// 合并日志中的来源，与对应提交保持一致。
    pub repository: Option<Arc<PathBuf>>,
    /// 查找所在分支失败；重新选择或刷新后重试。
    pub branches_failed: bool,
    /// 提交号。
    pub oid: String,
    /// 完整的说明。
    pub message: Option<String>,
    /// 改动的文件（和 `base` 比）。
    pub files: Option<Vec<CommitFile>>,
    /// 改动的文件对照的版本：第一个父提交，根提交为 `None`。按路径筛选的日志里列表上的父提交
    /// 是改写过的（[`crate::git::LogQuery::rewrites_parents`]），这里是真正的父提交。
    pub base: Option<String>,
    /// 取详情失败的原因。
    pub error: Option<String>,
    /// 包含该提交的本地分支和远程分支（[`crate::git::Git::containing_branches`]），本地的在前；
    /// 取回来之前为 `None`。分支随时会变，重取日志时作废。
    pub branches: Option<Vec<String>>,
}

impl Details {
    /// 包含来源仓库的提交身份。
    pub fn key(&self) -> CommitKey {
        CommitKey {
            oid: self.oid.clone(),
            repository: self.repository.clone(),
        }
    }

    /// 详情与提交是否属于同一仓库中的同一对象。
    pub fn matches(&self, commit: &Commit) -> bool {
        self.oid == commit.oid && self.repository == commit.repository
    }
}

impl LogView {
    /// 空的日志，等着取第一批。
    pub fn new() -> Self {
        LogView::default()
    }

    /// 当前查询涉及的仓库，单仓库和合并日志使用相同的顺序。
    pub fn roots(&self) -> &[PathBuf] {
        if self.repositories.is_empty() {
            self.root.as_slice()
        } else {
            &self.repositories
        }
    }

    /// 选中提交的仓库；尚未选中时使用日志默认仓库。
    pub fn selected_root(&self) -> Option<&std::path::Path> {
        self.selected
            .and_then(|i| self.commits.get(i))
            .and_then(|c| c.repository.as_deref())
            .map(PathBuf::as_path)
            .or(self.root.as_deref())
    }

    /// 返回是否正在后台取当前条件下的提交（已作废的请求仍在运行、正排队等再取时也算）。
    pub fn is_loading(&self) -> bool {
        matches!(self.fetch, Fetch::Running { generation, refetch, .. }
            if refetch || generation == self.generation)
    }

    /// 重取的次数：每次重取（换筛选条件、刷新）加一。
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// 要取下一批时调用：返回要后台取的那一批，后台把结果交给 [`LogView::finish`]。
    ///
    /// 已经取完或正在取时返回 `None`；后台跑着重取之前的请求时也返回 `None`，并记下跑完之后再取。
    pub fn begin(&mut self) -> Option<Request> {
        if self.complete || self.is_loading() {
            return None;
        }
        if let Fetch::Running { refetch, .. } = &mut self.fetch {
            *refetch = true;
            return None;
        }
        let skip = self.next_skip();
        let max = skip.clamp(BATCH, MAX_BATCH);
        self.fetch = Fetch::Running {
            generation: self.generation,
            max,
            refetch: false,
        };
        Some(Request {
            skip,
            max,
            generation: self.generation,
        })
    }

    /// 后台交回了第 `generation` 次重取时要的那一批：没有作废时接上（失败时记下原因，不再向下取）；
    /// 作废了时丢弃；运行期间又重取过的再取一次。
    pub fn finish(&mut self, generation: u64, result: Result<Vec<Commit>, String>) -> Arrival {
        let Fetch::Running { max, refetch, .. } = std::mem::take(&mut self.fetch) else {
            return Arrival::Dropped;
        };
        if generation != self.generation {
            return if refetch {
                Arrival::Refetch
            } else {
                Arrival::Dropped
            };
        }
        let first = self.stale || self.commits.is_empty() || std::mem::take(&mut self.pinned_first);
        match result {
            Ok(commits) => self.append(commits, max),
            Err(e) => {
                self.drop_stale();
                self.complete = true;
                self.error = Some(e);
            }
        }
        Arrival::Applied { first }
    }

    /// 后台在第 `generation` 次重取的第一批之前先交回了按提交号找到的提交
    /// （[`crate::git::LogStream::take_pinned`]）：没有作废时换掉重取之前的提交，把它接成第一行。
    ///
    /// 这一批仍在读取，其余的提交之后交给 [`LogView::finish`]，届时同样算作第一批。
    pub fn finish_pinned(&mut self, generation: u64, commit: Commit) -> Arrival {
        let running = matches!(self.fetch, Fetch::Running { generation: g, .. } if g == generation);
        if !running || generation != self.generation || self.next_skip() != 0 {
            return Arrival::Dropped;
        }
        self.pinned_first = true;
        self.push(vec![commit]);
        Arrival::Applied { first: true }
    }

    /// 接上取回来的一批提交，见 [`LogView::push`]。
    ///
    /// 取回的条数不满 `max` 个时说明已经取完了。
    fn append(&mut self, commits: Vec<Commit>, max: usize) {
        self.complete = commits.len() < max;
        self.push(commits);
    }

    /// 接上提交（重取之后的第一批先换掉重取之前的提交），算好它们的提交图（见
    /// [`crate::git::LogQuery::graphless`]）。
    fn push(&mut self, commits: Vec<Commit>) {
        if std::mem::take(&mut self.stale) {
            self.drop_stale();
        }
        let graphless = self.query.graphless();
        for (i, commit) in commits.iter().enumerate() {
            if self.head.is_none() && commit.is_head() {
                self.head = Some(self.commits.len() + i);
            }
            // 给对象号加来源编号，同一提交在两个工作树中也不会连接到另一仓库的车道。
            let source = commit
                .repository
                .as_ref()
                .and_then(|root| self.repositories.iter().position(|r| r == root.as_ref()));
            let row = match (source, &commit.links) {
                _ if graphless || (self.query.skips_commits() && commit.links.is_none()) => {
                    GraphRow::default()
                }
                (None, Some(links)) => self.lanes.push_links(&commit.oid, links),
                (None, None) => self.lanes.push(&commit.oid, &commit.parents),
                (Some(i), links) => {
                    let qualify = |oid: &str| format!("{i}:{oid}");
                    let oid = qualify(&commit.oid);
                    if let Some(links) = links {
                        let links: Vec<_> = links
                            .iter()
                            .map(|link| winc_core::graph::Link {
                                oid: qualify(&link.oid),
                                skips: link.skips,
                            })
                            .collect();
                        self.lanes.push_links(&oid, &links)
                    } else {
                        let parents: Vec<_> = commit.parents.iter().map(|p| qualify(p)).collect();
                        self.lanes.push(&oid, &parents)
                    }
                }
            };
            self.graph.push(row);
        }
        self.commits.extend(commits);
    }

    /// 从头再取（`HEAD`、分支、筛选条件变了）。
    ///
    /// 已经取回来的提交先留着画（`stale`），新的第一批到了再换掉；选中的提交和它的详情留着，
    /// 取回来之后按提交号重新选上它。后台还在跑的请求就此作废，交回来时丢弃。
    pub fn reset(&mut self) {
        self.generation += 1;
        self.stale = !self.commits.is_empty();
        self.complete = false;
        self.error = None;
        // 重取后各提交的下标会变，选中的几个提交只按选中的那一个重新选上，合并的改动随之作废。
        self.anchor = None;
        self.marked.clear();
        if self.compare.as_ref().is_some_and(|c| c.commits.is_some()) {
            self.compare = None;
        }
        if self.selected.is_none() {
            self.details = None;
        }
        // 重取多半是分支变了（提交、拉取、切换）：包含各提交的分支重新查。
        let details = self.details.iter_mut().chain(&mut self.previous);
        for d in details.chain(&mut self.cache) {
            d.branches = None;
            d.branches_failed = false;
        }
    }

    /// 构造指向新仓库 `root` 的空视图，递增代次计数并沿用仍在运行中的后台请求状态。
    fn blank_next(&self, root: Option<PathBuf>, branches: Vec<String>) -> LogView {
        LogView {
            root,
            query: LogQuery {
                branches,
                ..LogQuery::default()
            },
            generation: self.generation + 1,
            compare_request: self.compare_request + 1,
            fetch: self.fetch,
            ..LogView::default()
        }
    }

    /// 换成仓库 `root` 的日志，从头取：提交、选中项、详情、比较和筛选条件都清空，筛选只留
    /// `branches`。后台还在跑的请求就此作废。
    pub fn restart(&mut self, root: Option<PathBuf>, branches: Vec<String>) {
        *self = self.blank_next(root, branches);
    }

    /// 切换仓库前若 `allow_cache` 为真且当前日志为可复用的单仓库默认视图，则连同已加载提交
    /// 一并取出并把当前视图重置到新仓库 `root`；否则仅执行 [`LogView::restart`]。
    pub fn switch_root(
        &mut self,
        root: Option<PathBuf>,
        branches: Vec<String>,
        allow_cache: bool,
    ) -> Option<(PathBuf, LogView)> {
        let next = self.blank_next(root, branches);
        let can_cache = allow_cache
            && self.root.is_some()
            && self.repositories.is_empty()
            && self.query == next.query
            && !self.is_loading()
            && !self.stale
            && self.error.is_none()
            && !self.commits.is_empty()
            && self.compare.is_none();
        if !can_cache {
            *self = next;
            return None;
        }
        let mut prev = std::mem::replace(self, next);
        prev.fetch = Fetch::Idle;
        let prev_root = prev.root.clone()?;
        Some((prev_root, prev))
    }

    /// 用缓存的日志视图替换当前内容（切换回最近查看过的仓库时使用）。
    ///
    /// 递增代次计数以作废旧的后台请求，同时保留正在运行的旧请求槽位（清除 `refetch`），
    /// 防止旧请求结束时覆写已恢复的视图或误触发重拉。
    pub fn restore_from(&mut self, mut cached: LogView) {
        cached.generation = self.generation + 1;
        cached.compare_request = self.compare_request + 1;
        cached.fetch = match self.fetch {
            Fetch::Idle => Fetch::Idle,
            Fetch::Running {
                generation, max, ..
            } => Fetch::Running {
                generation,
                max,
                refetch: false,
            },
        };
        *self = cached;
    }

    /// 记下包含提交 `oid` 的分支：选中的、之前显示的和缓存里的详情一并更新。
    pub fn set_branches(&mut self, key: &CommitKey, branches: Result<&[String], ()>) {
        let details = self.details.iter_mut().chain(&mut self.previous);
        for d in details
            .chain(&mut self.cache)
            .filter(|d| d.oid == key.oid && d.repository == key.repository)
        {
            d.branches_failed = branches.is_err();
            d.branches = branches.ok().map(<[String]>::to_vec);
        }
    }

    /// 丢弃重取之前的提交（新的第一批到了，或者重取失败了）。
    fn drop_stale(&mut self) {
        self.stale = false;
        self.commits.clear();
        self.graph.clear();
        self.head = None;
        self.lanes = Graph::default();
        self.selected = None;
        self.anchor = None;
        self.marked.clear();
    }

    /// 下一批从第几个提交继续取；重取时从头。
    fn next_skip(&self) -> usize {
        if self.stale { 0 } else { self.commits.len() }
    }

    /// `HEAD` 所在的提交在 `commits` 里的下标；还没取到时返回 `None`。
    ///
    /// 日志每帧都要知道 `HEAD` 在哪一行（画它的泳道、判断它是不是第一行），取回来时记下，
    /// 不必每帧在上万个提交里找。
    pub fn head_row(&self) -> Option<usize> {
        self.head
    }

    /// 返回缓存里已取齐的提交 `oid` 的详情；没有缓存时返回 `None`。
    pub fn cached(&self, key: &CommitKey) -> Option<&Details> {
        self.cache
            .iter()
            .rev()
            .find(|d| d.oid == key.oid && d.repository == key.repository)
    }

    /// 记下一个取回来的详情；同一个提交的旧记录换掉，超过 [`DETAILS_CACHE`] 个时丢弃最早的。
    pub fn remember(&mut self, details: Details) {
        self.cache
            .retain(|d| d.oid != details.oid || d.repository != details.repository);
        if self.cache.len() >= DETAILS_CACHE {
            self.cache.remove(0);
        }
        self.cache.push(details);
    }

    /// 返回显示行数：一个提交一行，没有提交时也占一行（写提示）。
    pub fn row_count(&self) -> usize {
        self.commits.len().max(1)
    }

    /// 提交 `oid` 是否在 `HEAD` 上（是 `HEAD` 或它的祖先），按已列出的提交和父提交判断。
    ///
    /// 按说明、作者、路径、日期筛选过，或 `HEAD` 不在列表里时，列出的提交连不起来，返回 `None`。
    /// 列表按 `--date-order` 排列，子提交都在父提交前面，`HEAD` 到 `oid` 之间的提交已经列出。
    pub fn on_head(&self, oid: &str) -> Option<bool> {
        let query = &self.query;
        let gaps = query.skips_commits() || query.rewrites_parents() || query.since_days.is_some();
        if query.graphless() || gaps {
            return None;
        }
        let target = self.commit_row(oid)?;
        let source = &self.commits[target].repository;
        let head = self
            .commits
            .iter()
            .position(|c| &c.repository == source && c.is_head())?;
        if target < head {
            return Some(false);
        }
        // 从 `HEAD` 沿父提交往下走；只有排在 `HEAD` 和 `oid` 之间的提交可能在路上。
        let rows = &self.commits[head..=target];
        let index: std::collections::HashMap<&str, usize> = (rows.iter().enumerate())
            .filter(|(_, c)| &c.repository == source)
            .map(|(i, c)| (c.oid.as_str(), i))
            .collect();
        let mut reached = vec![false; rows.len()];
        reached[0] = true;
        for i in 0..rows.len() {
            if !reached[i] {
                continue;
            }
            for parent in &rows[i].parents {
                if let Some(&j) = index.get(parent.as_str()) {
                    reached[j] = true;
                }
            }
        }
        Some(reached[rows.len() - 1])
    }

    /// 选中的一段提交的首尾两行（`commits` 的下标，上面的在前）；只选中一个提交时为 `None`。
    pub fn selected_range(&self) -> Option<(usize, usize)> {
        let (anchor, selected) = (self.anchor?, self.selected?);
        (anchor != selected).then(|| (anchor.min(selected), anchor.max(selected)))
    }

    /// 选中的各行（`commits` 的下标，从上到下）：一段、不相连的几个，或者只有选中的那一个。
    pub fn selected_rows(&self) -> Vec<usize> {
        if !self.marked.is_empty() {
            return self.marked.clone();
        }
        match self.selected_range() {
            Some((top, bottom)) => (top..=bottom)
                .filter(|&row| self.same_repository(&[top, row]))
                .collect(),
            None => self.selected.into_iter().collect(),
        }
    }

    /// 是否选中了不止一个提交。
    pub fn multi_selected(&self) -> bool {
        self.anchor.is_some() || !self.marked.is_empty()
    }

    /// 按住 `⌘` 单击第 `row` 行之后选中的各行（从上到下）：已选中的取消选中，否则加入；只剩
    /// 的一个不取消。
    pub fn toggled_rows(&self, row: usize) -> Vec<usize> {
        if !self.same_repository(&[row, self.selected.unwrap_or(row)]) {
            return vec![row];
        }
        let mut rows = self.selected_rows();
        match rows.binary_search(&row) {
            Ok(at) if rows.len() > 1 => _ = rows.remove(at),
            Ok(_) => {}
            Err(at) => rows.insert(at, row),
        }
        rows
    }

    /// 指定行是否全部来自同一仓库；无效行或空列表返回假。
    pub fn same_repository(&self, rows: &[usize]) -> bool {
        let Some((&first, rest)) = rows.split_first() else {
            return false;
        };
        let Some(first) = self.commits.get(first) else {
            return false;
        };
        rest.iter().all(|&i| {
            self.commits
                .get(i)
                .is_some_and(|c| c.repository == first.repository)
        })
    }

    /// 当前选中仓库中的提交位置，避免相同对象号匹配另一个仓库。
    pub fn commit_row(&self, oid: &str) -> Option<usize> {
        let repository = self
            .selected
            .and_then(|i| self.commits.get(i))
            .and_then(|c| c.repository.as_ref());
        self.commits
            .iter()
            .position(|c| c.oid == oid && c.repository.as_ref() == repository)
    }

    /// 选中的提交身份。
    pub fn selected_key(&self) -> Option<CommitKey> {
        self.selected
            .and_then(|i| self.commits.get(i))
            .map(Commit::key)
    }

    /// 选中的提交号。
    pub fn selected_oid(&self) -> Option<&str> {
        self.selected
            .and_then(|i| self.commits.get(i))
            .map(|c| c.oid.as_str())
    }

    /// 返回第 `from..to` 行里提交图最宽需要的车道数。
    pub fn graph_width(&self, rows: std::ops::Range<usize>) -> usize {
        let end = rows.end.min(self.graph.len());
        self.graph[rows.start.min(end)..end]
            .iter()
            .map(|r| r.width)
            .max()
            .unwrap_or(1)
    }
}

#[cfg(test)]
mod tests;
