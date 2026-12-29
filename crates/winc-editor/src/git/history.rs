//! 读取历史：日志、提交的内容与文件、逐行追溯、贮藏，以及某个版本中的文件内容。

use super::*;

/// 按说明或作者筛选时为提交图遍历的历史长度上限（个提交），超出时不画图。
///
/// 画图使筛选多遍历两次历史。在 10 万个提交的本机仓库上实测各约 0.3 s，遍历结果每个提交约
/// 85 字节；取 5 万使额外耗时约 0.3 s。
const GRAPH_LIMIT: usize = 50_000;

/// 远端仓库的 [`GRAPH_LIMIT`]：遍历结果经连接传回，上限时每次筛选约 0.9 MB。
const REMOTE_GRAPH_LIMIT: usize = 10_000;

/// 作者筛选候选最多扫描的提交数（个），避免百万提交仓库执行 `git shortlog` 全量扫描卡死。
const AUTHOR_SCAN_LIMIT: &str = "--max-count=10000";

impl Git {
    /// 日志作者候选，按提交数排序。同名作者用邮箱区分。
    ///
    /// # Errors
    ///
    /// 命令出错、超时或取消时返回原因。
    pub fn log_authors(&self, root: &Path, cancel: &Cancel) -> Result<Vec<String>, String> {
        let mut command = self.command(root);
        command
            .args(["shortlog", "-sne", AUTHOR_SCAN_LIMIT])
            .args(ALL_REVISIONS)
            .arg("--");
        let out = self.run(&mut command, LOG_TIMEOUT, cancel)?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|line| line.split_once('\t').map(|(_, author)| author.to_owned()))
            .collect())
    }

    /// 仅从提交树列出文件和目录，不遍历工作区或读取文件。
    ///
    /// # Errors
    ///
    /// 命令出错、超时或取消时返回原因。
    pub fn log_paths(&self, root: &Path, cancel: &Cancel) -> Result<Vec<String>, String> {
        let mut command = self.command(root);
        command.args(["log", "-1", "--format=%H", "--ignore-missing", "HEAD", "--"]);
        let head = self.run(&mut command, LOG_TIMEOUT, cancel)?;
        let head = String::from_utf8_lossy(&head);
        if head.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut command = self.command(root);
        command.args(["ls-tree", "-rtz", "--name-only", head.trim()]);
        let out = self.run(&mut command, LOG_TIMEOUT, cancel)?;
        Ok(out
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .filter_map(|path| std::str::from_utf8(path).ok().map(str::to_owned))
            .collect())
    }

    /// 返回 `path` 在 `HEAD` 里的内容，见 [`Git::content_at`]。
    ///
    /// `HEAD` 里没有该文件（包括还没有提交过）时返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub fn head_content(
        &self,
        root: &Path,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<Option<Vec<u8>>, String> {
        self.content_at(root, "HEAD", path, cancel)
    }

    /// 返回 `path` 在暂存区中的内容，见 [`Git::content_at`]。
    ///
    /// 暂存区中没有该文件、文件处于冲突中时返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub fn index_content(
        &self,
        root: &Path,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<Option<Vec<u8>>, String> {
        self.content_at(root, "", path, cancel)
    }

    /// 日志：按 `query` 筛过的提交，孩子在前，按时间排，用 [`LogStream::next`] 一批一批地读。
    ///
    /// 不指定分支时是 `HEAD`、所有分支、远程分支、标签能走到的提交（不含储藏和其他命名空间的
    /// 引用），文件历史只用当前分支。
    /// `git log` 进程一直开着，从它停下的地方继续读；重新起进程时要走过跳过的提交，越翻越慢。
    ///
    /// # Errors
    ///
    /// 文件不在仓库里、`git` 无法启动时返回原因；`git` 报的错在读第一批时返回。
    pub fn log_stream(&self, root: &Path, query: &LogQuery) -> Result<LogStream, String> {
        self.log_stream_cancellable(root, query, &Cancel::default())
    }

    /// 同 [`Git::log_stream`]，`cancel` 取消时终止本机的 `git log`：另一个线程上正在读的一批随即
    /// 返回错误。远端仓库的 `git log` 不随之终止，读完这一批为止。
    ///
    /// # Errors
    ///
    /// 同 [`Git::log_stream`]，已经取消时同样返回原因。
    pub fn log_stream_cancellable(
        &self,
        root: &Path,
        query: &LogQuery,
        cancel: &Cancel,
    ) -> Result<LogStream, String> {
        // 固定的提交优先；否则筛选文字形如提交号时，按提交号找到的提交排在最前面。
        let pinned = match &query.pin {
            Some(oid) => self.commit_by_hash(root, oid),
            None => self.commit_by_hash(root, query.text.trim()),
        };
        let mut command = self.command(root);
        command.args(["log", "--date-order", "--decorate=full", "--no-color"]);
        add_filters(&mut command, query);
        // 按路径筛选：父提交改写成往下最近一个也改过这些路径的提交，`%P` 写的是改写后的。
        if query.rewrites_parents() {
            command.arg("--parents");
        }
        command.arg(LOG_DATE).arg(LOG_FORMAT);
        // 按行范围查找时文件写在 `-L` 里，不能再写路径；`-s` 不输出每个提交改了这段的哪些地方。
        let range = match (&query.path, query.lines) {
            (Some(path), Some((start, end))) => {
                // 路径按原样接在后面：不是 UTF-8 的文件名也不受影响。
                let mut range = std::ffi::OsString::from(format!("-L{start},{end}:"));
                range.push(slash_path(root, path)?);
                Some(range)
            }
            _ => None,
        };
        match &range {
            Some(range) => {
                command.arg("-s").arg(range);
            }
            None if query.path.is_some() => {
                command.arg("--follow");
            }
            None => {}
        }
        add_revisions(&mut command, query);
        // `--` 分隔版本与路径：存在与分支同名的目录或文件时，`git` 不会因无法区分版本与路径而
        // 报错；以 `-` 开头的路径规格也不会被当作选项。
        command.arg("--");
        if let Some(path) = query.path.as_ref().filter(|_| range.is_none()) {
            command.arg(slash_path(root, path)?);
        } else if query.path.is_none() {
            command.args(&query.paths);
        }
        // 按提交号找到的提交固定排在最前面，打乱了父子顺序，不画图。
        let links = match query.skips_commits() && !query.graphless() && pinned.is_none() {
            true => self.filtered_links(root, query, cancel),
            false => HashMap::new(),
        };
        let stream =
            process::Stream::spawn_cancellable(&mut command, cancel).map_err(|e| describe(&e))?;
        Ok(LogStream {
            stream,
            pinned,
            skip: None,
            links,
        })
    }

    /// 返回按说明或作者筛选时各提交在提交图中向下的连线。
    ///
    /// 历史超过 `GRAPH_LIMIT`（远端仓库为 `REMOTE_GRAPH_LIMIT`）个提交或查询失败时返回空表，
    /// 日志照常列出而不画提交图。
    fn filtered_links(
        &self,
        root: &Path,
        query: &LogQuery,
        cancel: &Cancel,
    ) -> HashMap<String, Box<[Link]>> {
        let limit = match winc_backend::is_remote(root) {
            true => REMOTE_GRAPH_LIMIT,
            false => GRAPH_LIMIT,
        };
        // 列出的提交用 `git log` 取，与日志本身的匹配一致：作者按 `.mailmap` 映射后的身份匹配，
        // `rev-list` 不做映射。
        let list = |shown: bool| {
            let mut command = self.command(root);
            if shown {
                command.args(["log", "--format=%H"]);
                add_filters(&mut command, query);
            } else {
                command.args(["rev-list", "--date-order", "--parents"]);
                command.arg(format!("--max-count={}", limit + 1));
            }
            add_revisions(&mut command, query);
            command.arg("--").args(&query.paths);
            let out = self.run(&mut command, LOG_TIMEOUT, cancel).ok()?;
            Some(String::from_utf8_lossy(&out).into_owned())
        };
        let Some(all) = list(false) else {
            return HashMap::new();
        };
        let history: Vec<(&str, Vec<&str>)> = (all.lines())
            .filter_map(|line| {
                let mut oids = line.split_whitespace();
                Some((oids.next()?, oids.collect()))
            })
            .collect();
        // 超过上限时不再遍历第二次。
        let Some(shown) = (history.len() <= limit).then(|| list(true)).flatten() else {
            return HashMap::new();
        };
        (winc_core::graph::links(&history, &shown.lines().collect()).into_iter())
            .map(|(oid, links)| (oid.to_owned(), links.into()))
            .collect()
    }

    /// 筛选文字形如提交号（4 位以上的十六进制）且能解析为某个提交时，返回该提交。
    ///
    /// 日志筛选同时匹配说明和提交号，使用户粘贴提交号即可定位提交。`git log` 无法按
    /// 「说明或提交号」筛选，因此该提交单独读取并排在最前面。
    pub(super) fn commit_by_hash(&self, root: &Path, text: &str) -> Option<Box<Commit>> {
        if !is_commit_hash(text) {
            return None;
        }
        let mut command = self.command(root);
        command
            .args([
                "log",
                "--no-walk",
                "--decorate=full",
                "--no-color",
                LOG_DATE,
                LOG_FORMAT,
            ])
            .arg("--end-of-options")
            .arg(format!("{text}^{{commit}}"));
        let stdout = self
            .run(&mut command, STATUS_TIMEOUT, &Cancel::default())
            .ok()?;
        let commit = parse_log(&String::from_utf8_lossy(&stdout))
            .into_iter()
            .next()?;
        commit
            .oid
            .starts_with(&text.to_ascii_lowercase())
            .then(|| Box::new(commit))
    }

    /// 把提交号（可以缩写）、分支名或标签名 `revision` 解析成完整的提交号。
    ///
    /// 提交号也可以是任何分支都走不到的提交（例如修改上次提交之前的那一个），只要对象仍在
    /// 仓库中。
    ///
    /// # Errors
    ///
    /// `revision` 为空、含有空白或控制字符、无法唯一解析为一个提交，或 Git 查询失败时返回
    /// 原因。
    pub fn resolve_revision(
        &self,
        root: &Path,
        revision: &str,
        cancel: &Cancel,
    ) -> Result<String, String> {
        let unresolved = || winc_i18n::t!("git-go-to-unresolved").to_owned();
        // 以 `-` 开头的文字会被当成选项；较旧的 Git 的 `rev-parse` 不支持 `--end-of-options`，
        // 因此直接拒绝。
        let valid = !revision.is_empty()
            && !revision.starts_with('-')
            && !revision
                .chars()
                .any(|c| c.is_whitespace() || c.is_control());
        if !valid {
            return Err(unresolved());
        }
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "--quiet"]);
        command.arg(format!("{revision}^{{commit}}"));
        let stdout = self
            .run(&mut command, SHOW_TIMEOUT, cancel)
            .map_err(|_| unresolved())?;
        let oid = String::from_utf8_lossy(&stdout).trim().to_owned();
        if is_commit_hash(&oid) {
            Ok(oid)
        } else {
            Err(unresolved())
        }
    }

    /// 返回提交 `oid` 的补丁（`git format-patch` 的格式，含作者、时间、说明和改动），可以用
    /// `git am` 应用到别的仓库。
    ///
    /// # Errors
    ///
    /// Git 运行失败时返回原因；合并提交 `git` 不生成补丁，返回说明。
    pub fn commit_patch(&self, root: &Path, oid: &str, cancel: &Cancel) -> Result<String, String> {
        // `format-patch -1` 跳过合并提交：给它合并提交时生成的是更早的另一个提交的补丁，先认出
        // 合并提交（有第二个父提交）。
        if self
            .resolve_revision(root, &format!("{oid}^2"), cancel)
            .is_ok()
        {
            return Err(winc_i18n::t!("git-patch-merge").to_owned());
        }
        let mut command = self.command(root);
        // 完整的十六进制提交号不以 `-` 开头，不会被当成选项。
        command.args(["format-patch", "-1", "--stdout", "--no-color", oid]);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        if stdout.is_empty() {
            return Err(winc_i18n::t!("git-patch-merge").to_owned());
        }
        Ok(String::from_utf8_lossy(&stdout).into_owned())
    }

    /// 返回包含提交 `oid` 的本地分支和远程分支的短名，本地的在前，各自按名字排序；不含远程的
    /// `HEAD`（如 `origin/HEAD`）。
    ///
    /// # Errors
    ///
    /// Git 查询失败时返回原因。
    pub fn containing_branches(
        &self,
        root: &Path,
        oid: &str,
        cancel: &Cancel,
    ) -> Result<Vec<String>, String> {
        let mut command = self.command(root);
        command.args(["for-each-ref", "--format=%(refname)", "--contains"]);
        // 完整的十六进制提交号不以 `-` 开头，不会被当成选项。
        command.args([oid, "refs/heads", "refs/remotes"]);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        let text = String::from_utf8_lossy(&stdout);
        fn short(name: &str) -> Option<(u8, &str)> {
            let local = name.strip_prefix("refs/heads/").map(|n| (0, n));
            local.or_else(|| name.strip_prefix("refs/remotes/").map(|n| (1, n)))
        }
        let mut names: Vec<(u8, &str)> = (text.lines())
            .filter_map(short)
            .filter(|(kind, name)| *kind == 0 || !name.ends_with("/HEAD"))
            .collect();
        names.sort();
        Ok(names.into_iter().map(|(_, n)| n.to_owned()).collect())
    }

    /// 提交 `oid` 是否在不筛选的日志中：能从某个分支、远程分支、标签或 `HEAD` 走到，与
    /// [`Git::log_stream`] 列出的范围相同。
    ///
    /// # Errors
    ///
    /// Git 查询失败时返回原因。
    pub fn in_log(&self, root: &Path, oid: &str, cancel: &Cancel) -> Result<bool, String> {
        let mut command = self.command(root);
        // 只需要知道是否至少有一个引用包含该提交：`--count=1` 命中首个引用即停止。
        command.args([
            "for-each-ref",
            "--count=1",
            "--format=%(refname)",
            "--contains",
        ]);
        command.args([oid, "refs/heads", "refs/remotes", "refs/tags"]);
        if !self.run(&mut command, SHOW_TIMEOUT, cancel)?.is_empty() {
            return Ok(true);
        }
        // 分离的 `HEAD` 不是引用，单独判断。
        Ok(self.is_ancestor(root, oid, "HEAD", cancel))
    }

    /// 为本地仓库建立 `commit-graph` 索引（`git commit-graph write --reachable --split`），
    /// 生成拓扑代次编号以加速大型仓库的 `--date-order` 提交图遍历。
    ///
    /// 使用 `--split` 生成增量分层链，避免后续更新整库重写；不启用 `--changed-paths` 以防
    /// 百万提交仓库首次全量计算树差异耗时数分钟。较旧的 Git（2.23 之前）不支持 `--split`
    /// 时自动回退为 `--reachable`。
    ///
    /// # Errors
    ///
    /// 仓库未获信任、命令失败、超时或被取消时返回原因。
    pub fn write_commit_graph(&self, root: &Path, cancel: &Cancel) -> Result<(), String> {
        let args = ["commit-graph", "write", "--reachable", "--split"];
        if let Err(refused) = self.require_trust(root) {
            output::record(root, &args, None, refused.as_bytes());
            return Err(refused);
        }
        let run = |args: &[&str]| {
            self.run_controlled(
                root,
                args,
                Vec::new(),
                OPERATION_TIMEOUT,
                |_| {},
                Control {
                    cancel: cancel.clone(),
                    watch: None,
                },
            )
            .map(|_| ())
        };
        match run(&args) {
            Ok(()) => Ok(()),
            Err(err) if !cancel.is_cancelled() && err.contains("split") => {
                run(&["commit-graph", "write", "--reachable"])
            }
            Err(err) => Err(err),
        }
    }

    /// 返回 `branches` 可达但尚未合入当前 `HEAD` 的提交号集合（最多返回 2000 条）。
    ///
    /// 用于在日志中按分支筛选时区分哪些提交尚未合并到当前分支。
    ///
    /// # Errors
    ///
    /// `git` 运行失败（例如仓库尚无 `HEAD` 提交）、超时或被取消时返回原因。
    pub fn unmerged_commits(
        &self,
        root: &Path,
        branches: &[String],
        cancel: &Cancel,
    ) -> Result<std::collections::HashSet<String>, String> {
        let mut command = self.command(root);
        command.args(["rev-list", "--max-count=2000"]);
        let mut added = false;
        for branch in branches {
            if !branch.is_empty() && !branch.starts_with('-') {
                command.arg(branch);
                added = true;
            }
        }
        if !added {
            return Ok(std::collections::HashSet::new());
        }
        command.arg("^HEAD");
        let output = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        Ok(String::from_utf8_lossy(&output)
            .lines()
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// 返回文件 `path` 在当前历史中最近一次提交之前的那个提交号（`git log -n 2` 的第二条）。
    ///
    /// 文件未提交或历史上只有一次提交时返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// 路径不在仓库内或 `git` 运行失败、超时、被取消时返回原因。
    pub fn previous_revision(
        &self,
        root: &Path,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<Option<String>, String> {
        let rel = slash_path(root, path)?;
        let mut command = self.command(root);
        command.args(["log", "--format=%H", "-n", "2", "--"]);
        command.arg(&rel);
        let out = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        let text = String::from_utf8_lossy(&out);
        Ok(text
            .lines()
            .nth(1)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned))
    }

    /// 提交 `ancestor` 是否为 `descendant` 的祖先（或同一个提交）；查询失败时视为不是。
    ///
    /// 两者须为完整的提交号或 `HEAD`：不以 `-` 开头，不会被当成选项。
    pub fn is_ancestor(
        &self,
        root: &Path,
        ancestor: &str,
        descendant: &str,
        cancel: &Cancel,
    ) -> bool {
        let mut command = self.command(root);
        command.args(["merge-base", "--is-ancestor", ancestor, descendant]);
        self.run(&mut command, SHOW_TIMEOUT, cancel).is_ok()
    }

    /// 返回 `a`、`b` 两个提交的分叉点（最近的公共祖先）。
    ///
    /// 两者须为完整的提交号：不以 `-` 开头，不会被当成选项。
    ///
    /// # Errors
    ///
    /// 两者没有公共祖先（含浅克隆里读不到）或 `git` 运行失败时返回原因。
    pub fn merge_base(
        &self,
        root: &Path,
        a: &str,
        b: &str,
        cancel: &Cancel,
    ) -> Result<String, String> {
        let mut command = self.command(root);
        command.args(["merge-base", a, b]);
        let stdout = self
            .run(&mut command, SHOW_TIMEOUT, cancel)
            .map_err(|_| winc_i18n::t!("git-compare-no-fork").to_owned())?;
        Ok(String::from_utf8_lossy(&stdout).trim().to_owned())
    }

    /// 返回 `tip` 相对 `base` 落后和领先的提交数；`git` 运行失败时返回 `None`。
    ///
    /// 两者须为完整的引用名、提交号或 `HEAD`：不以 `-` 开头，不会被当成选项。
    pub fn divergence(
        &self,
        root: &Path,
        base: &str,
        tip: &str,
        cancel: &Cancel,
    ) -> Option<(u32, u32)> {
        let mut command = self.command(root);
        command.args(["rev-list", "--left-right", "--count"]);
        command.arg(format!("{base}...{tip}"));
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel).ok()?;
        let text = String::from_utf8_lossy(&stdout);
        let mut counts = text.split_whitespace().map(str::parse::<u32>);
        Some((counts.next()?.ok()?, counts.next()?.ok()?))
    }

    /// 储藏列表，最新的在前。
    ///
    /// # Errors
    ///
    /// `git` 运行失败时返回原因。
    pub fn stashes(&self, root: &Path, cancel: &Cancel) -> Result<Vec<Stash>, String> {
        let mut command = self.command(root);
        // 时间用 `%ci`（提交者的本地时间）的前 16 个字符：`--date` 会把 `%gd` 换成按日期的写法
        // （`stash@{2026-…}`），不能用来格式化 `%cd`。
        command.args([
            "stash",
            "list",
            "--format=%gd%x1f%H%x1f%P%x1f%ct%x1f%ci%x1f%gs",
        ]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        Ok(String::from_utf8_lossy(&stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(6, '\u{1f}');
                let (name, oid) = (fields.next()?, fields.next()?);
                let parents = fields
                    .next()?
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect();
                let time = fields.next()?.parse().unwrap_or(0);
                let local = fields.next()?.chars().take(16).collect();
                Some(Stash {
                    name: name.to_owned(),
                    oid: oid.to_owned(),
                    parents,
                    time,
                    local,
                    message: fields.next()?.to_owned(),
                })
            })
            .collect())
    }

    /// 对提交号为 `oid` 的储藏执行 `git stash <verb>`，返回 `git` 的结论。
    ///
    /// `verb` 是 `apply`、`pop` 或 `drop`。`git stash pop`、`drop` 只接受 `stash@{n}` 形式的名字，
    /// 编号会随储藏的增删改变，因此执行前按提交号查出当前的名字。
    ///
    /// # Errors
    ///
    /// 储藏已不存在时返回说明这一点的文案；其余情况同 [`Git::operate`]。
    pub fn stash(&self, root: &Path, verb: &str, oid: &str) -> Result<String, String> {
        let stashes = self.stashes(root, &Cancel::default())?;
        let Some(stash) = stashes.iter().find(|s| s.oid == oid) else {
            return Err(winc_i18n::t!("git-stash-gone").to_owned());
        };
        self.operate(root, &["stash", verb, "--end-of-options", &stash.name])
    }

    /// 删除确认时列出的储藏。按当前储藏编号从大到小删除，避免前一次删除改变后续编号。
    ///
    /// # Errors
    ///
    /// 列表读取或删除失败时返回 Git 的说明。
    pub fn drop_stashes(&self, root: &Path, oids: &[String]) -> Result<String, String> {
        let stashes = self.stashes(root, &Cancel::default())?;
        if !oids.is_empty() && stashes.iter().map(|s| &s.oid).eq(oids) {
            self.operate(root, &["stash", "clear"])?;
        } else {
            for stash in stashes
                .iter()
                .rev()
                .filter(|stash| oids.contains(&stash.oid))
            {
                self.operate(root, &["stash", "drop", "--end-of-options", &stash.name])?;
            }
        }
        Ok(String::new())
    }

    /// 逐行追溯：返回每一行最后是哪次提交改的。
    ///
    /// `contents` 是编辑器里该文件当前的内容（含未保存的修改），改过还没提交的行算「未提交」。
    /// 它整个移交给写标准输入的线程，不再复制，因此行号和编辑器里的行号一一对应。
    ///
    /// # Errors
    ///
    /// `git` 运行失败（文件没被跟踪、仓库还没有提交）时返回原因。
    pub fn blame(
        &self,
        root: &Path,
        path: &Path,
        contents: Vec<u8>,
        cancel: &Cancel,
    ) -> Result<Blame, String> {
        self.run_blame(root, path, (&["--contents", "-"], contents), cancel)
    }

    /// 逐行追溯提交 `rev` 中的文件 `path`：差异里历史版本的一侧。
    ///
    /// # Errors
    ///
    /// `git` 运行失败（该提交中没有这个文件）时返回原因。
    pub fn blame_revision(
        &self,
        root: &Path,
        path: &Path,
        rev: &str,
        cancel: &Cancel,
    ) -> Result<Blame, String> {
        // `git blame` 不认 `--end-of-options`：以 `-` 开头的不当作版本。
        if rev.starts_with('-') {
            return Err(rev.to_owned());
        }
        self.run_blame(root, path, (&[rev], Vec::new()), cancel)
    }

    /// 运行 `git blame`：`args` 是写在路径之前的参数（内容来源或版本），`input` 是标准输入。
    fn run_blame(
        &self,
        root: &Path,
        path: &Path,
        (args, input): (&[&str], Vec<u8>),
        cancel: &Cancel,
    ) -> Result<Blame, String> {
        let relative = slash_path(root, path)?;
        let mut command = self.command(root);
        command
            // 不使用 textconv：转换后的行与编辑器中的行不对应，转换命令也来自仓库的配置。
            .args(["blame", "--no-textconv", "--porcelain"])
            .args(args)
            .arg("--")
            .arg(relative)
            .stderr(Stdio::piped());
        match process::run(&mut command, input, LOG_TIMEOUT, cancel) {
            Ok(output) if output.status.success() => Ok(parse_blame(&output.stdout)),
            Ok(output) => Err(failure(&output.stderr)),
            Err(e) => Err(describe(&e)),
        }
    }

    /// 提交 `oid` 的完整说明。
    ///
    /// # Errors
    ///
    /// `git` 运行失败时返回原因。
    pub fn commit_message(
        &self,
        root: &Path,
        oid: &str,
        cancel: &Cancel,
    ) -> Result<String, String> {
        let mut command = self.command(root);
        command.args(["show", "-s", "--format=%B", "--end-of-options", oid]);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        Ok(String::from_utf8_lossy(&stdout).trim_end().to_owned())
    }

    /// 返回提交 `oid` 相对于 `parent`（根提交传 `None`）改动的文件及各文件的增删行数，按路径
    /// 排序。
    ///
    /// # Errors
    ///
    /// `git` 运行失败时返回原因。
    pub fn commit_files(
        &self,
        root: &Path,
        parent: Option<&str>,
        oid: &str,
        cancel: &Cancel,
    ) -> Result<Vec<CommitFile>, String> {
        let mut files = self.diff_tree(root, parent, oid, &[], cancel)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// 返回版本 `rev` 与当前工作区之间改动的文件及各文件的增删行数，按路径排序。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub fn worktree_diff_files(
        &self,
        root: &Path,
        rev: &str,
        cancel: &Cancel,
    ) -> Result<Vec<CommitFile>, String> {
        let mut command = self.command(root);
        command.args([
            "diff",
            "-M",
            "-l200",
            "-z",
            "--raw",
            "--numstat",
            // 不进入子模块：其配置不在信任检查的范围内。
            "--ignore-submodules=dirty",
            "--end-of-options",
            rev,
            "--",
        ]);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        let mut files = parse_diff_tree(&stdout, root);
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// 返回版本 `old`（`None` 为空树）到 `new` 之间，`paths`（绝对路径）这几个文件的改动及增删
    /// 行数，按路径排序；没有改动的文件不在其中。
    ///
    /// 与打开这些文件的差异时对照的两个版本相同，行数因此与差异一致。改名的文件要把改名前后
    /// 的路径都列在 `paths` 里，才能认出是改名。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub fn files_between(
        &self,
        root: &Path,
        old: Option<&str>,
        new: &str,
        paths: &[PathBuf],
        cancel: &Cancel,
    ) -> Result<Vec<CommitFile>, String> {
        // 没有路径时不加路径参数，会取回两个版本之间的全部改动。
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let old = match old {
            Some(old) => old.to_owned(),
            None => self.empty_tree(root, cancel)?,
        };
        let mut files = Vec::new();
        for batch in super::pathspec::path_batches(root, paths) {
            files.extend(self.diff_tree(root, Some(&old), new, &batch, cancel)?);
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// 空树的对象号。
    ///
    /// 不写死：SHA-1 和 SHA-256 的仓库里空树的对象号不同。
    ///
    /// # Errors
    ///
    /// `git` 运行失败、超时或被取消时返回原因。
    pub(super) fn empty_tree(&self, root: &Path, cancel: &Cancel) -> Result<String, String> {
        let mut command = self.command(root);
        command.args(["hash-object", "-t", "tree", "--stdin"]);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        let oid = String::from_utf8_lossy(&stdout).trim().to_owned();
        if oid.is_empty() {
            return Err("git hash-object returned no object id".to_owned());
        }
        Ok(oid)
    }

    /// `git diff-tree` 取 `parent`（根提交为 `None`）到 `oid` 改动的文件和行数，未排序；
    /// `specs` 非空时只取这些路径参数（[`super::pathspec::relative_all`]）下的。
    fn diff_tree(
        &self,
        root: &Path,
        parent: Option<&str>,
        oid: &str,
        specs: &[std::ffi::OsString],
        cancel: &Cancel,
    ) -> Result<Vec<CommitFile>, String> {
        // 文件和行数一次取齐：`--raw` 的各条在前，`--numstat` 的各条按同样的顺序跟在后面。
        // `-l200` 限定重命名检测上限，避免万级文件改动的大提交触发 O(N²) 耗时超时。
        let mut command = self.command(root);
        command.args([
            "diff-tree",
            "-r",
            "-M",
            "-l200",
            "-z",
            "--no-commit-id",
            "--raw",
            "--numstat",
        ]);
        // 提交号来自日志，分支名来自仓库：加 `--end-of-options`，以 `-` 开头的参数不会被当作选项。
        match parent {
            Some(parent) => command.args(["--end-of-options", parent, oid]),
            // 根提交和空树比；不写空树的对象号：SHA-1 和 SHA-256 的仓库里该对象号不同。
            None => command.args(["--root", "--end-of-options", oid]),
        };
        command.arg("--").args(specs);
        let stdout = self.run(&mut command, SHOW_TIMEOUT, cancel)?;
        Ok(parse_diff_tree(&stdout, root))
    }

    /// 文件 `path` 在版本 `rev`（提交号、分支名……；空字符串是暂存区）里的内容，套用检出时
    /// 的转换；该版本里没有该文件时为 `None`。
    ///
    /// # Errors
    ///
    /// `git` 运行失败（版本不存在、对象损坏、必需的过滤器失败……）、超时或被取消时返回原因。
    pub fn content_at(
        &self,
        root: &Path,
        rev: &str,
        path: &Path,
        cancel: &Cancel,
    ) -> Result<Option<Vec<u8>>, String> {
        let relative = slash_path(root, path)?;
        let mut command = self.command(root);
        command
            // `--filters` 套用 `git` 检出时的转换（autocrlf 的换行、LFS、textconv 以外的
            // 过滤器），取到的内容和检出到工作区的文件相同，才能和工作区逐行比较。
            .args(["cat-file", "--filters", "--end-of-options"])
            .arg(joined_arg(&[OsStr::new(rev), OsStr::new(":"), &relative]))
            // 要按 `git` 的报错认出「没有该文件」，报错不能被翻译成用户的语言。
            .env("LC_ALL", "C")
            .stderr(Stdio::piped());
        match process::run(&mut command, Vec::new(), SHOW_TIMEOUT, cancel) {
            Ok(output) if output.status.success() => Ok(Some(output.stdout)),
            Ok(output) if output.status.code() == Some(128) && absent(&output.stderr, rev) => {
                Ok(None)
            }
            Ok(output)
                if output.status.code() == Some(128)
                    && unnamed(&output.stderr, rev)
                    && self.has_version(root, rev, cancel) =>
            {
                Ok(None)
            }
            Ok(output) => Err(failure(&output.stderr)),
            Err(e) => Err(describe(&e)),
        }
    }

    /// 版本 `rev` 是否存在；暂存区（空字符串）和还没有提交过的 `HEAD` 也算存在。
    pub(super) fn has_version(&self, root: &Path, rev: &str, cancel: &Cancel) -> bool {
        if rev.is_empty() || rev == "HEAD" {
            return true;
        }
        // 较早的 `git` 没有 `--end-of-options`：以 `-` 开头的不当作版本。
        if rev.starts_with('-') {
            return false;
        }
        let mut command = self.command(root);
        command.args(["rev-parse", "--verify", "--quiet"]);
        command.arg(format!("{rev}^{{tree}}"));
        self.run(&mut command, SHOW_TIMEOUT, cancel).is_ok()
    }
}

/// 追加日志按说明、作者和日期筛选的选项。
fn add_filters(command: &mut Command, query: &LogQuery) {
    let text = query.text.trim();
    if query.skips_commits() {
        command.args(["--regexp-ignore-case", "--fixed-strings"]);
    }
    if !text.is_empty() {
        command.arg(format!("--grep={text}"));
    }
    // 几个 `--author` 之间是「或」：任一作者的提交都列出。作者按 `.mailmap` 映射后的身份匹配，
    // 与列表中显示的一致（`LOG_FORMAT`）。
    command.arg("--use-mailmap");
    for author in &query.authors {
        command.arg(format!("--author={author}"));
    }
    if let Some(days) = query.since_days {
        command.arg(format!("--since={days}.days.ago"));
    }
    if query.first_parent {
        command.arg("--first-parent");
    }
}

/// 所有本地分支、远程分支、标签与游离的 HEAD；允许仓库还没有提交。
const ALL_REVISIONS: [&str; 5] = [
    "--ignore-missing",
    "--branches",
    "--remotes",
    "--tags",
    "HEAD",
];

/// 仓库 `root` 是否已有 `commit-graph` 索引（兼容单体 `commit-graph` 与分层
/// `commit-graphs/commit-graph-chain`，以及附属工作树）。
///
/// 远端仓库或无法定位 `.git` 目录时返回 `true`，不触发本地建索引提示。
pub fn has_commit_graph(root: &Path) -> bool {
    if winc_backend::is_remote(root) {
        return true;
    }
    let Some(common_dir) = git_common_dir(root) else {
        return true;
    };
    let info = common_dir.join("objects").join("info");
    winc_backend::fs::is_file(info.join("commit-graph"))
        || winc_backend::fs::is_file(info.join("commit-graphs").join("commit-graph-chain"))
}

/// 追加日志从哪些提交往回查找；其后只能是 `--` 和路径。
///
/// 分支名前面加 `--end-of-options`：叫 `-x` 的分支不会被当成选项。
fn add_revisions(command: &mut Command, query: &LogQuery) {
    match (query.branches.as_slice(), query.branch_scope, &query.path) {
        ([], BranchScope::All, Some(_)) => {
            command.arg("HEAD");
        }
        ([], BranchScope::All, None) => {
            command.args(ALL_REVISIONS);
        }
        ([], BranchScope::Local, _) => {
            command.arg("--branches");
        }
        ([], BranchScope::Remote, _) => {
            command.arg("--remotes");
        }
        (branches, _, _) => {
            command
                .args(["--ignore-missing", "--end-of-options"])
                .args(branches);
        }
    }
}
