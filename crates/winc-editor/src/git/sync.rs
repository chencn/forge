//! 与当前分支的上游同步：拉取上游新增的提交，推送本地新增的提交。
//!
//! 两边都有对方没有的提交时，上游多出的提交若都是本分支以前的版本（修改上一次提交、变基等
//! 改写了已推送的提交），确认后以本地为准推送；上游有本地从未有过的提交时，先拉取再推送。
//!
//! 拉取时未提交的更改先由 `git` 储藏（`--autostash`），拉取完成后再恢复，见 [`Carried`]。

use super::*;

/// 同一轮刷新内读取的远程和当前分支设置。
#[derive(Debug, Default)]
pub struct SyncSettings {
    /// 全部远程名，含只有推送地址的远程。
    pub remotes: Vec<String>,
    /// 有获取地址的远程。
    pub remote_list: Vec<Remote>,
    /// 发布新分支时优先使用的远程。
    pub publish_remote: Option<String>,
    /// 推送的实际目标，分支名省略 `refs/heads/`。
    pub destination: Option<(String, String)>,
    /// 拉取当前分支时默认使用变基。
    pub pull_rebase: bool,
}

/// [`Git::sync`] 的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Synced {
    /// 同步完成，内容是最后一步 `git` 的结论。
    Done(String),
    /// 需要强制推送才能同步，尚未推送；内容是上游将被替换的提交数。
    NeedsForce(usize),
}

/// 拉取前未提交的更改在拉取完成后的去向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Carried {
    /// 已恢复到工作区，或者拉取前没有未提交的更改。
    Restored,
    /// 已恢复，但部分更改与拉取到的内容冲突，冲突已在工作区中标记；原更改仍保留在储藏中。
    Conflicted,
    /// 未能恢复，更改保留在储藏中。
    Kept,
}

/// 同一次预览读出的提交与远端位置，强制推送时按此位置校验。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferPreview {
    /// 最新的提交在前。
    pub subjects: Vec<String>,
    /// 包含超出显示上限的提交。
    pub total: usize,
    /// 预览失败时为 `None`。有效预览中，空串只允许创建新引用，否则须匹配远程跟踪分支的提交号。
    pub expected: Option<String>,
}

/// 推送的目标，用来算出会送出哪些提交（见 [`Git::outgoing`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outgoing<'a> {
    /// 当前分支的上游。
    Upstream,
    /// 还没有上游的分支第一次推送：任何远程分支都没有的提交。
    Publish,
    /// 远程 `remote` 上的分支 `branch`；那里还没有这个分支时，是该远程的任何分支都没有的提交。
    To {
        /// 远程名。
        remote: &'a str,
        /// 远程上的分支名。
        branch: &'a str,
    },
}

/// 各项操作所需的最低 `git` 版本：`switch`、`restore` 与 `--end-of-options` 自该版本起齐备。
pub const MINIMUM_VERSION: (u32, u32) = (2, 24);

/// 支持 `push --force-if-includes` 的最低 `git` 版本。
const FORCE_IF_INCLUDES: (u32, u32) = (2, 30);
/// 合并方式的拉取接受 `--autostash` 的最低版本；更早的只在变基时接受。
const MERGE_AUTOSTASH: (u32, u32) = (2, 27);

/// 解释 `pull.rebase`、`branch.<分支>.rebase` 的值：变基为 `Some(true)`，合并为
/// `Some(false)`，无法识别时为 `None`。
fn rebase_value(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" | "merges" | "m" | "interactive" | "i" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

/// 从 `git version` 的输出（`git version 2.54.0 (Apple Git-157)`、
/// `git version 2.47.1.windows.2`）读出主、次版本号。
pub(super) fn parse_version(output: &str) -> Option<(u32, u32)> {
    let number = output.trim().strip_prefix("git version ")?;
    let mut parts = number.split(['.', ' ']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

impl Git {
    /// 与当前分支的上游同步。
    ///
    /// 先获取上游的最新状态。只落后时拉取，只领先时推送。两边都有新提交时，上游多出的提交若都
    /// 可由本分支引用日志中的某条记录到达，`force` 时用 `--force-with-lease`（`git` 够新时再加
    /// `--force-if-includes`）推送本地版本，否则返回 [`Synced::NeedsForce`]，不改动本地和上游。
    /// 上游有本地从未有过的提交时先拉取再推送，拉取的方式 `rebase` 同 [`Git::pull`]。
    ///
    /// # Errors
    ///
    /// 没有上游、拉取出现冲突、推送被拒绝（包括上游在本地最后一次获取之后又有了新提交）时返回
    /// `git` 给出的原因。
    pub fn sync(&self, root: &Path, force: bool, rebase: Option<bool>) -> Result<Synced, String> {
        self.require_trust(root)?;
        let cancel = Cancel::default();
        // 先获取：上游在上次获取之后的新提交也计入，判断分叉时依据的是上游当前的状态。
        self.operate(root, &["fetch"])?;
        let behind = self.count(root, &["HEAD..@{upstream}"], &cancel)?;
        let ahead = self.count(root, &["@{upstream}..HEAD"], &cancel)?;
        if ahead > 0 && behind > 0 && self.rewritten(root, &cancel)? {
            if !force {
                return Ok(Synced::NeedsForce(behind));
            }
            // 上面已经按引用日志确认过上游多出的提交本地都见过；`--force-if-includes` 让 `git` 在
            // 推送的那一刻再查一遍，两次检查之间上游又变了也会被拒绝。该选项 2.30 才有。
            let mut args = vec!["push".to_owned(), "--force-with-lease".to_owned()];
            if self.version(root, &cancel) >= Some(FORCE_IF_INCLUDES) {
                args.push("--force-if-includes".to_owned());
            }
            args.extend(self.push_target(root, &cancel));
            return self.operate(root, &args).map(Synced::Done);
        }
        let mut summary = String::new();
        if behind > 0 {
            summary = self.pull(root, rebase)?;
        }
        // 拉取时合并产生的提交同样需要推送。
        if self.count(root, &["@{upstream}..HEAD"], &cancel)? > 0 {
            let mut args = vec!["push".to_owned()];
            args.extend(self.push_target(root, &cancel));
            summary = self.operate(root, &args)?;
        }
        Ok(Synced::Done(summary))
    }

    /// 从上游拉取：`rebase` 为真时变基，为假时合并，为 `None` 时按配置（[`Git::pull_rebases`]）。
    ///
    /// 未配置 `pull.rebase` 时 `git` 拒绝拉取分叉的分支，因此这时显式按合并方式拉取。未提交的更改
    /// 由 `git` 先储藏、拉取完成后恢复（`--autostash`）；拉取产生冲突时，更改在合并或变基结束后
    /// 恢复，结果见 [`Git::carried`]。2.27 以前的 `git` 合并时不接受 `--autostash`，这时不带：更改
    /// 会被拉取的内容覆盖时 `git` 拒绝拉取，更改不会丢失。
    ///
    /// # Errors
    ///
    /// 没有上游、出现冲突、未跟踪的文件会被拉取到的文件覆盖时返回 `git` 给出的原因。
    pub fn pull(&self, root: &Path, rebase: Option<bool>) -> Result<String, String> {
        let configured = rebase.is_none().then(|| self.pull_rebases(root)).flatten();
        let mut args = vec!["pull"];
        match (rebase, configured) {
            (Some(true), _) => args.push("--rebase"),
            (Some(false), _) | (None, None) => args.push("--no-rebase"),
            (None, Some(_)) => {}
        }
        if rebase.or(configured) == Some(true) || self.merge_autostash(root) {
            args.push("--autostash");
        }
        self.operate(root, &args)
    }

    /// 合并方式的拉取能否带 `--autostash`（见 [`MERGE_AUTOSTASH`]）。
    fn merge_autostash(&self, root: &Path) -> bool {
        self.version(root, &Cancel::default()) >= Some(MERGE_AUTOSTASH)
    }

    /// 从远程 `remote` 的分支 `branch` 拉取到当前分支，`rebase` 为真时变基、否则合并，返回
    /// `git` 的结论；未提交的更改的处理同 [`Git::pull`]。
    ///
    /// # Errors
    ///
    /// `remote`、`branch` 以 `-` 开头，或出现冲突、远程没有该分支时返回原因。
    pub fn pull_from(
        &self,
        root: &Path,
        remote: &str,
        branch: &str,
        rebase: bool,
    ) -> Result<String, String> {
        if remote.starts_with('-') || branch.starts_with('-') {
            return Err(winc_i18n::t!("git-push-no-remote").to_owned());
        }
        let mode = if rebase { "--rebase" } else { "--no-rebase" };
        let mut args = vec!["pull", mode];
        if rebase || self.merge_autostash(root) {
            args.push("--autostash");
        }
        args.extend(["--end-of-options", remote, branch]);
        self.operate(root, &args)
    }

    /// 把本地分支 `branch` 快进到它的上游：取上游的分支写进本地引用（`git fetch <远程>
    /// <上游>:refs/heads/<分支>`），上游在本仓库（远程为 `.`）时同样适用。
    ///
    /// 用于拉取未签出的分支；当前分支的拉取走 [`Git::pull`]。
    ///
    /// # Errors
    ///
    /// 分支没有上游、不能快进、远程已没有上游的分支，或分支在其他工作树中签出时返回原因。
    pub fn fast_forward(&self, root: &Path, branch: &str) -> Result<String, String> {
        let (remote, merge) = self.upstream(root, branch)?;
        let spec = format!("{merge}:refs/heads/{branch}");
        self.operate(root, &["fetch", "--end-of-options", &remote, &spec])
    }

    /// 本地分支 `branch` 可推送删除的上游：（远程，完整引用，展示名）。
    ///
    /// 按该分支自己的 `branch.<名字>.remote` 与 `branch.<名字>.merge` 计算，与签出后删除上游
    /// 远程分支相同；上游在本仓库（远程为 `.`）或没有上游时不能删。
    ///
    /// # Errors
    ///
    /// 没有上游、上游不在远程，或名字以 `-` 开头时返回原因。
    pub fn upstream_delete_target(
        &self,
        root: &Path,
        branch: &str,
    ) -> Result<(String, String, String), String> {
        let (remote, merge) = self.upstream(root, branch)?;
        // 上游在本仓库时没有可推送删除的远程分支。
        if remote == "." {
            return Err(winc_i18n::t!("git-no-remote").to_owned());
        }
        let short = merge.strip_prefix("refs/heads/").unwrap_or(&merge);
        let label = format!("{remote}/{short}");
        let spec = if merge.starts_with("refs/") {
            merge
        } else {
            format!("refs/heads/{merge}")
        };
        Ok((remote, spec, label))
    }

    /// 把 `head`（`HEAD` 或一个提交号）推送到远程 `remote` 的分支 `branch`；`tags` 为真时一并
    /// 推送全部标签，`track` 为真时把它设为上游。
    /// 强制推送时 `expected` 是预览时目标的提交号，空串表示目标必须尚不存在。
    ///
    /// `branch` 以 `refs/` 开头时是完整的引用名，按原样推送：代码评审服务以推到
    /// `refs/for/<目标分支>` 表示提交评审。
    ///
    /// # Errors
    ///
    /// `remote`、`branch` 以 `-` 开头，或 `git` 报错（被拒绝、需要认证）时返回原因。
    pub fn push_to(
        &self,
        root: &Path,
        (head, remote, branch): (&str, &str, &str),
        tags: bool,
        track: bool,
        expected: Option<&str>,
    ) -> Result<String, String> {
        self.require_trust(root)?;
        if remote.starts_with('-') || branch.starts_with('-') {
            return Err(winc_i18n::t!("git-push-no-remote").to_owned());
        }
        let target = match branch.starts_with("refs/") {
            true => branch.to_owned(),
            false => format!("refs/heads/{branch}"),
        };
        let spec = format!("{head}:{target}");
        let mut args = vec!["push"];
        if tags {
            args.push("--tags");
        }
        if track {
            args.push("--set-upstream");
        }
        let lease = expected.map(|oid| format!("--force-with-lease={target}:{oid}"));
        args.extend(lease.as_deref());
        args.extend(["--end-of-options", remote, &spec]);
        self.operate(root, &args)
    }

    /// 推送本地分支 `branch`（不必是当前分支）：`publish` 为假时推到上游，为真时发布，目标见
    /// [`Git::branch_destination`]。发布到同名的分支时把它设为上游。
    ///
    /// # Errors
    ///
    /// 选不出目标、`git` 报错（被拒绝、需要认证）时返回原因。
    pub fn push_branch(&self, root: &Path, branch: &str, publish: bool) -> Result<String, String> {
        let (remote, target) = self.branch_destination(root, branch, publish)?;
        let source = format!("refs/heads/{branch}");
        let track = publish && target == source;
        self.push_to(root, (&source, &remote, &target), false, track, None)
    }

    /// 推送本地分支 `branch` 时的（远程，完整的目标引用），与签出该分支后推送相同。
    ///
    /// `publish` 为真时发布：远程按 [`Git::publish_target`] 为该分支选出，目标是远程为它配置的
    /// 推送的引用，没有时是同名的分支。为假时按推送去的远程、远程配置的推送的引用和
    /// `push.default` 推到上游或同名的分支。
    ///
    /// # Errors
    ///
    /// 没有可用的远程、分支没有上游，或 `git` 运行失败时返回原因。
    pub fn branch_destination(
        &self,
        root: &Path,
        branch: &str,
        publish: bool,
    ) -> Result<(String, String), String> {
        if branch.starts_with('-') {
            return Err(winc_i18n::t!("git-push-no-remote").to_owned());
        }
        let cancel = Cancel::default();
        if publish {
            let remote = self.publish_target(root, Some(branch))?;
            let target = self.configured_push(root, &remote, Some(branch), &cancel);
            let target = target.unwrap_or_else(|| format!("refs/heads/{branch}"));
            return Ok((remote, target));
        }
        let config = self.sync_config(root, &cancel);
        SyncConfig::parse(&config, branch)
            .branch_target(branch)
            .ok_or_else(|| winc_i18n::t!("git-branch-no-upstream", name = branch).to_owned())
    }

    /// 返回最新一条储藏的提交号；没有储藏时为 `None`。
    ///
    /// 拉取前记下，拉取后交给 [`Git::carried`]，判断未提交的更改是否留在了新的储藏里。
    pub fn stash_tip(&self, root: &Path) -> Option<String> {
        let mut command = self.command(root);
        command.args(["rev-parse", "-q", "--verify", "refs/stash"]);
        let stdout = self
            .run(&mut command, STATUS_TIMEOUT, &Cancel::default())
            .ok()?;
        Some(String::from_utf8_lossy(&stdout).trim().to_owned())
    }

    /// 按提交号 `oid` 恢复储藏中的更改，已暂存的内容仍然暂存。成功后删除该条储藏。暂存的内容与
    /// 工作区不同又未能恢复时保留储藏，更改已恢复而储藏仍在时返回说明原因的提示。
    ///
    /// 暂存区无法恢复时 `git` 不改动工作区，这时只恢复工作区中的内容。其他失败（例如未跟踪的文件
    /// 已存在）可能已经恢复了一部分，不再重试。
    ///
    /// # Errors
    ///
    /// 恢复储藏失败时返回 Git 给出的原因。
    pub fn restore_stash(&self, root: &Path, oid: &str) -> Result<Option<String>, String> {
        if let Err(error) = self.operate(
            root,
            &["stash", "apply", "--index", "--end-of-options", oid],
        ) {
            let mut command = self.command(root);
            command.args(["diff-index", "--quiet", "--ignore-submodules=all"]);
            command.args(["HEAD", "--"]);
            self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())
                .map_err(|_| error)?;
            self.operate(root, &["stash", "apply", "--end-of-options", oid])?;
            // 储藏的第二个父提交是当时的暂存区。
            let mut command = self.command(root);
            command.args(["diff-tree", "--quiet", &format!("{oid}^2"), oid, "--"]);
            if self
                .run(&mut command, STATUS_TIMEOUT, &Cancel::default())
                .is_err()
            {
                return Ok(Some(winc_i18n::t!("git-switch-index-kept").to_owned()));
            }
        }
        Ok(self
            .stash(root, "drop", oid)
            .err()
            .map(|error| winc_i18n::t!("git-switch-drop-failed", error = error)))
    }

    /// 是否工作区中有未合并（冲突）的文件；`git` 运行失败时按没有处理。
    ///
    /// 只看标准输出：`git` 在标准错误上的提示（例如换行符将被转换）不是文件名。不进入子模块：
    /// 其配置不在信任检查的范围内。
    pub fn has_unmerged(&self, root: &Path) -> bool {
        let mut command = self.command(root);
        command.args(["diff", "--name-only", "--diff-filter=U", "--no-ext-diff"]);
        command.arg("--ignore-submodules=dirty");
        self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())
            .is_ok_and(|names| !names.trim_ascii().is_empty())
    }

    /// 返回拉取完成后未提交的更改的去向；`before` 是拉取前的 [`Git::stash_tip`]。
    ///
    /// `git` 恢复更改失败时把更改存为一条新的储藏：有未合并的文件时是冲突，否则是未能恢复。
    pub fn carried(&self, root: &Path, before: Option<&str>) -> Carried {
        if self.has_unmerged(root) {
            return Carried::Conflicted;
        }
        if self.stash_tip(root).as_deref() != before {
            return Carried::Kept;
        }
        Carried::Restored
    }

    /// 返回把 `head`（`HEAD` 或一个提交号）推送到 `target` 会送出的提交：最新的在前、最多
    /// `limit` 个提交的标题，以及这样的提交一共多少个。
    ///
    /// # Errors
    ///
    /// 远程名、分支名、`head` 以 `-` 开头，或 `git` 运行失败时返回原因。
    pub fn outgoing(
        &self,
        root: &Path,
        target: Outgoing<'_>,
        head: &str,
        limit: usize,
    ) -> Result<TransferPreview, String> {
        if head.starts_with('-') {
            return Err(winc_i18n::t!("git-rebase-not-on-branch").to_owned());
        }
        let (range, expected) = match target {
            Outgoing::Upstream => (vec![format!("@{{upstream}}..{head}")], String::new()),
            Outgoing::Publish => (
                [head, "--not", "--remotes"].map(String::from).into(),
                String::new(),
            ),
            Outgoing::To { remote, branch } => {
                if remote.starts_with('-') || branch.starts_with('-') {
                    return Err(winc_i18n::t!("git-push-no-remote").to_owned());
                }
                let expected = self.tracking_tip(root, remote, branch)?;
                let range = if expected.is_empty() {
                    vec![head.into(), "--not".into(), format!("--remotes={remote}")]
                } else {
                    vec![format!("{expected}..{head}")]
                };
                (range, expected)
            }
        };
        self.subjects(root, &range, limit, expected)
    }

    /// 以完整引用名读取远程跟踪分支，避免计算标题、总数和推送条件时各自解析可变的分支名。没有该
    /// 分支时返回空串。
    ///
    /// # Errors
    ///
    /// `branch` 是分支以外的引用，或 `git` 运行失败时返回原因。
    pub fn tracking_tip(&self, root: &Path, remote: &str, branch: &str) -> Result<String, String> {
        let branch = match branch.strip_prefix("refs/heads/") {
            Some(name) => name,
            None if branch.starts_with("refs/") => {
                return Err(winc_i18n::t!("git-push-no-remote").to_owned());
            }
            None => branch,
        };
        let tracking = format!("refs/remotes/{remote}/{branch}");
        let mut command = self.command(root);
        // for-each-ref 找不到目标时成功且无输出。过滤掉同名前缀下的子分支。
        command.args([
            "for-each-ref",
            "--count=1",
            "--format=%(refname) %(objectname)",
            &tracking,
        ]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, &Cancel::default())?;
        let line = String::from_utf8_lossy(&stdout);
        Ok(match line.trim().split_once(' ') {
            Some((name, oid)) if name == tracking => oid.to_owned(),
            _ => String::new(),
        })
    }

    /// 返回拉取远程 `remote` 的分支 `branch` 时会带来的提交：最新的至多 `limit` 个提交的标题
    /// （最新的在前）和提交总数，按本地记下的远程分支计算。
    ///
    /// # Errors
    ///
    /// `remote`、`branch` 以 `-` 开头，本地没有该远程分支，或 `git` 运行失败时返回原因。
    pub fn incoming(
        &self,
        root: &Path,
        remote: &str,
        branch: &str,
        limit: usize,
    ) -> Result<TransferPreview, String> {
        if remote.starts_with('-') || branch.starts_with('-') {
            return Err(winc_i18n::t!("git-push-no-remote").to_owned());
        }
        let tip = self.tracking_tip(root, remote, branch)?;
        if tip.is_empty() {
            return Err(winc_i18n::t!("git-pull-form-branch-missing").to_owned());
        }
        self.subjects(root, &[format!("HEAD..{tip}")], limit, tip)
    }

    /// 返回 `range` 中最新的至多 `limit` 个提交的标题（最新的在前）和提交总数。
    fn subjects(
        &self,
        root: &Path,
        range: &[String],
        limit: usize,
        expected: String,
    ) -> Result<TransferPreview, String> {
        let cancel = Cancel::default();
        let total = self.count(root, range, &cancel)?;
        let mut command = self.command(root);
        let count = format!("--max-count={limit}");
        // `log.showSignature` 等配置会在标题之间插入签名校验的输出，这里关掉。
        let args = ["log", "--no-show-signature", "--format=%s", &count];
        command.args(args).args(range);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, &cancel)?;
        let subjects = String::from_utf8_lossy(&stdout);
        Ok(TransferPreview {
            subjects: subjects.lines().map(str::to_owned).collect(),
            total,
            expected: Some(expected),
        })
    }

    /// 返回 `root` 所在系统中 `git` 的主、次版本号；读不出时为 `None`。
    pub fn version(&self, root: &Path, cancel: &Cancel) -> Option<(u32, u32)> {
        let mut command = self.command(root);
        command.arg("version");
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel).ok()?;
        parse_version(&String::from_utf8_lossy(&stdout))
    }

    /// 返回 `range` 中的提交数（`git rev-list --count`）。
    fn count(
        &self,
        root: &Path,
        range: &[impl AsRef<OsStr>],
        cancel: &Cancel,
    ) -> Result<usize, String> {
        let mut command = self.command(root);
        command.args(["rev-list", "--count"]).args(range);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        Ok(String::from_utf8_lossy(&stdout).trim().parse().unwrap_or(0))
    }

    /// 返回拉取当前分支时配置的方式：`branch.<分支>.rebase` 优先，其次 `pull.rebase`；为
    /// `true`、`merges`、`interactive` 时是变基（`Some(true)`），为 `false` 时是合并，都没有
    /// 配置时为 `None`。
    pub fn pull_rebases(&self, root: &Path) -> Option<bool> {
        let cancel = Cancel::default();
        let branch = self.current_branch(root, &cancel).unwrap_or_default();
        let values = self.sync_config(root, &cancel);
        SyncConfig::parse(&values, &branch).pull_rebase
    }

    /// 保留完整引用名，避免同名标签使 --short 加上 heads/ 前缀。只去掉行尾换行符，
    /// 其他 Unicode 空白可以是引用名的一部分。
    fn head_ref(&self, root: &Path, cancel: &Cancel) -> Result<String, String> {
        let mut command = self.command(root);
        command.args(["symbolic-ref", "--quiet", "HEAD"]);
        let branch = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        Ok(String::from_utf8_lossy(&branch)
            .trim_end_matches(['\n', '\r'])
            .to_owned())
    }

    /// 返回当前分支的名字；分离头指针时为 `None`。
    pub fn current_branch(&self, root: &Path, cancel: &Cancel) -> Option<String> {
        self.head_ref(root, cancel)
            .ok()?
            .strip_prefix("refs/heads/")
            .map(str::to_owned)
    }

    /// 推送当前分支时写在 `git push` 后面的目标：`--end-of-options`、远程和 `HEAD:<目标>`（见
    /// [`Git::upstream_push`]）；没有时为空，由 `git` 按配置决定。
    pub(super) fn push_target(&self, root: &Path, cancel: &Cancel) -> Vec<String> {
        let Some((remote, target)) = self.upstream_push(root, cancel) else {
            return Vec::new();
        };
        vec![
            "--end-of-options".to_owned(),
            remote,
            format!("HEAD:{target}"),
        ]
    }

    /// 有上游的当前分支推送时要写明的（远程，目标引用）：远程配置了对应当前分支的推送的引用时按
    /// 它，上游与当前分支不同名时是上游；其余情况为 `None`。
    ///
    /// `push.default` 默认的 `simple` 拒绝推到不同名的上游，从别人的合并请求签出的分支常常这样；
    /// 这时同其他 Git 客户端一样推到上游。用户设置了 `push.default`，或推送去另一个远程时按其
    /// 设置（见 [`upstream_target`]）。
    fn upstream_push(&self, root: &Path, cancel: &Cancel) -> Option<(String, String)> {
        let branch = self.current_branch(root, cancel)?;
        upstream_target(&self.sync_config(root, cancel), &branch)
    }

    /// 读出决定推送目标和拉取方式的配置项，格式同 `git config -z --get-regexp`。
    fn sync_config(&self, root: &Path, cancel: &Cancel) -> String {
        let pattern = concat!(
            r"^(push\.default|remote\.(pushdefault|.*\.push)",
            r"|branch\..*\.(remote|merge|pushremote|rebase)|pull\.rebase)$"
        );
        let mut command = self.command(root);
        command.args(["config", "-z", "--get-regexp", pattern]);
        // 一项都没有配置时 `git` 以 1 退出。
        let stdout = self
            .run(&mut command, STATUS_TIMEOUT, cancel)
            .unwrap_or_default();
        String::from_utf8_lossy(&stdout).into_owned()
    }

    /// 把分支 `branch`（`None` 时是当前分支）推到远程 `remote` 时，`remote.<名字>.push` 中对应
    /// 它的一项给出的目标引用；没有配置、没有对应的项或分离头指针时为 `None`。
    pub(super) fn configured_push(
        &self,
        root: &Path,
        remote: &str,
        branch: Option<&str>,
        cancel: &Cancel,
    ) -> Option<String> {
        let branch = match branch {
            Some(branch) => branch.to_owned(),
            None => self.current_branch(root, cancel)?,
        };
        let mut command = self.command(root);
        command.args(["config", "--get-all", &format!("remote.{remote}.push")]);
        let stdout = self.run(&mut command, STATUS_TIMEOUT, cancel).ok()?;
        refspec_target(String::from_utf8_lossy(&stdout).lines(), &branch)
    }

    /// 返回发布分支 `branch`（`None` 时是当前分支）时使用的远程：优先取分支和仓库配置的推送
    /// 目标，其次是 `origin`，都没有时取第一个；跳过以 `-` 开头的远程名。
    ///
    /// # Errors
    ///
    /// 没有可用的远程或 `git` 运行失败时返回原因。
    pub fn publish_target(&self, root: &Path, branch: Option<&str>) -> Result<String, String> {
        let cancel = Cancel::default();
        let remotes = self.remotes(root, &cancel)?;
        let mut usable = remotes.iter().filter(|r| !r.starts_with('-'));
        let first = usable
            .next()
            .ok_or_else(|| winc_i18n::t!("git-push-no-remote").to_owned())?;
        if usable.next().is_none() {
            return Ok(first.clone());
        }
        let current;
        let branch = match branch {
            Some(branch) => branch,
            None => {
                current = self.current_branch(root, &cancel).unwrap_or_default();
                &current
            }
        };
        let config = self.sync_config(root, &cancel);
        SyncConfig::parse(&config, branch)
            .publish_remote(&remotes)
            .ok_or_else(|| winc_i18n::t!("git-push-no-remote").to_owned())
    }

    /// 用状态查询得到的分支名计算菜单里的同步目标，避免多次查找当前分支和远程。
    pub fn sync_settings(&self, root: &Path, head: Option<&Head>, cancel: &Cancel) -> SyncSettings {
        let (remotes, remote_list) = self.remote_list(root, cancel).unwrap_or_default();
        let branch = match head {
            Some(Head::Branch(name)) => name.as_str(),
            _ => "",
        };
        let values = self.sync_config(root, cancel);
        let config = SyncConfig::parse(&values, branch);
        let publish_remote = config.publish_remote(&remotes);
        let destination = config.destination(branch, publish_remote.as_deref());
        SyncSettings {
            remotes,
            remote_list,
            publish_remote,
            destination,
            pull_rebase: config.pull_rebase.unwrap_or(false),
        }
    }

    /// 返回推送当前分支实际推到的（远程，目标），目标是分支时去掉 `refs/heads/`。
    ///
    /// `publish` 为发布用的远程时只在它配置了推送的引用时返回，否则推到同名分支，为 `None`。
    /// `publish` 为 `None` 时是「推送」的去向：写明目标时见 `upstream_target`，其余由 `git` 按
    /// 配置决定（见 `SyncConfig::branch_target`），没有上游时按发布。分离头指针、没有可用的远程、上游在本
    /// 仓库或 `push.default` 为 `nothing` 时为 `None`。
    pub fn push_destination(&self, root: &Path, publish: Option<&str>) -> Option<(String, String)> {
        let cancel = Cancel::default();
        if let Some(remote) = publish {
            let target = self.configured_push(root, remote, None, &cancel)?;
            return short_destination(remote.to_owned(), target);
        }
        let branch = self.current_branch(root, &cancel)?;
        let values = self.sync_config(root, &cancel);
        let config = SyncConfig::parse(&values, &branch);
        let publish = if config.remote.is_none() {
            config.publish_remote(&self.remotes(root, &cancel).ok()?)
        } else {
            None
        };
        config.destination(&branch, publish.as_deref())
    }

    /// 从同一次配置查询中取出上游远程和引用，供快进和删除共用。
    fn upstream(&self, root: &Path, branch: &str) -> Result<(String, String), String> {
        let values = self.sync_config(root, &Cancel::default());
        let config = SyncConfig::parse(&values, branch);
        let (Some(remote), Some(merge)) = (config.remote, config.merge) else {
            return Err(winc_i18n::t!("git-branch-no-upstream", name = branch).to_owned());
        };
        if [branch, remote, merge].iter().any(|s| s.starts_with('-')) {
            return Err(winc_i18n::t!("git-push-no-remote").to_owned());
        }
        Ok((remote.to_owned(), merge.to_owned()))
    }

    /// 上游多出的提交是否都可由当前分支引用日志中的某条记录到达，即都是本分支以前的版本。
    ///
    /// 引用日志中的提交号经标准输入以 `^` 前缀传给 `git rev-list`，记录较多时不受命令行长度
    /// 限制。
    fn rewritten(&self, root: &Path, cancel: &Cancel) -> Result<bool, String> {
        let branch = self.head_ref(root, cancel)?;

        let mut command = self.command(root);
        command
            .args(["log", "--walk-reflogs", "--format=%H", "--end-of-options"])
            .arg(&branch)
            .arg("--");
        let history = self.run(&mut command, STATUS_TIMEOUT, cancel)?;
        let input: Vec<u8> = String::from_utf8_lossy(&history)
            .lines()
            .filter(|oid| !oid.is_empty())
            .flat_map(|oid| format!("^{oid}\n").into_bytes())
            .collect();

        let mut command = self.command(root);
        command
            .args(["rev-list", "--count", "@{upstream}", "^HEAD", "--stdin"])
            .stderr(Stdio::piped());
        match process::run(&mut command, input, STATUS_TIMEOUT, cancel) {
            Ok(output) if output.status.success() => {
                Ok(String::from_utf8_lossy(&output.stdout).trim() == "0")
            }
            Ok(output) => Err(failure(&output.stderr)),
            Err(e) => Err(describe(&e)),
        }
    }
}

#[cfg(test)]
mod tests;

/// 从 `git config -z --get-regexp` 的输出 `config` 中找出当前分支 `branch` 推送时要写明的
/// （远程，目标引用）。
///
/// 推送去的远程（`branch.<名字>.pushRemote`、`remote.pushDefault`，没有时是上游所在的远程）
/// 配置了推送的引用（`remote.<名字>.push`，例如推到代码评审的 `refs/for/<分支>`）、其中有对应
/// 当前分支的一项时，按它推送（见 [`refspec_target`]）：只推当前分支，不像不带参数的
/// `git push` 那样按通配的规则推送全部分支。
///
/// 否则上游与当前分支同名、设置了 `push.default`，或推送去的远程不是上游所在的远程时为
/// `None`，交给 `git` 按配置推送：后一种是从一个仓库拉取、推到另一个仓库，`git` 推到同名的分支。
/// 上游在本仓库（远程为 `.`）、不是分支，或远程名以 `-` 开头时同样为 `None`。
pub(super) fn upstream_target(config: &str, branch: &str) -> Option<(String, String)> {
    let config = SyncConfig::parse(config, branch);
    let remote = config.remote?;
    let pushes_to = config.push_remote.or(config.push_default).unwrap_or(remote);
    if let Some(target) = config.configured(pushes_to, branch) {
        return (pushes_to != "." && !pushes_to.starts_with('-'))
            .then(|| (pushes_to.to_owned(), target));
    }
    let merge = config.merge?;
    let upstream = merge.strip_prefix("refs/heads/")?;
    (config.mode.is_none()
        && upstream != branch
        && pushes_to == remote
        && remote != "."
        && !remote.starts_with('-'))
    .then(|| (remote.to_owned(), merge.to_owned()))
}

fn short_destination(remote: String, target: String) -> Option<(String, String)> {
    let target = target
        .strip_prefix("refs/heads/")
        .map(str::to_owned)
        .unwrap_or(target);
    (remote != ".").then_some((remote, target))
}

/// `git config -z --get-regexp` 的输出中与分支同步有关的配置项。
struct SyncConfig<'a> {
    /// 上游所在的远程（`branch.<名字>.remote`）。
    remote: Option<&'a str>,
    /// 上游的引用（`branch.<名字>.merge`）。
    merge: Option<&'a str>,
    /// 分支指定的推送远程优先于仓库默认值。
    push_remote: Option<&'a str>,
    /// 仓库指定的推送远程。
    push_default: Option<&'a str>,
    /// 当前分支的变基偏好，未配置时沿用仓库设置。
    pull_rebase: Option<bool>,
    /// `push.default` 的值。
    mode: Option<&'a str>,
    /// 各远程配置的推送的引用：（远程，规则）。
    specs: Vec<(&'a str, &'a str)>,
}

impl<'a> SyncConfig<'a> {
    /// 读出分支 `branch` 的各项；同一项写了几次时以最后一次为准，与 `git` 相同。
    fn parse(config: &'a str, branch: &str) -> Self {
        let prefix = format!("branch.{branch}.");
        let (mut rebase, mut pull) = (None, None);
        let (mut remote, mut merge, mut push_remote, mut push_default) = (None, None, None, None);
        let (mut mode, mut specs) = (None, Vec::new());
        for (name, value) in config.split('\0').filter_map(|e| e.split_once('\n')) {
            match name {
                "push.default" => mode = Some(value),
                "remote.pushdefault" => push_default = Some(value),
                "pull.rebase" => pull = Some(value),
                _ if name.starts_with(&prefix) => match &name[prefix.len()..] {
                    "pushremote" => push_remote = Some(value),
                    "remote" => remote = Some(value),
                    "merge" => merge = Some(value),
                    "rebase" => rebase = Some(value),
                    _ => {}
                },
                _ => {
                    let pushed = name
                        .strip_prefix("remote.")
                        .and_then(|n| n.strip_suffix(".push"));
                    specs.extend(pushed.map(|remote| (remote, value)));
                }
            }
        }
        Self {
            remote,
            merge,
            push_remote,
            push_default,
            pull_rebase: rebase.or(pull).and_then(rebase_value),
            mode,
            specs,
        }
    }

    /// 分支和仓库指定的远程可能已删除，按优先级只选仍存在且可用的远程。
    fn publish_remote(&self, remotes: &[String]) -> Option<String> {
        let mut usable = remotes.iter().filter(|name| !name.starts_with('-'));
        [
            self.push_remote,
            self.push_default,
            self.remote,
            Some("origin"),
        ]
        .into_iter()
        .flatten()
        .find_map(|name| usable.clone().find(|r| r.as_str() == name))
        .or_else(|| usable.next())
        .cloned()
    }

    /// 找出推送本地分支 `branch` 时的（远程，完整的目标引用）：不签出该分支，推到
    /// 签出后不带参数的 `git push` 推到的地方。
    ///
    /// 推送去的远程配置了对应该分支的推送的引用时按它；推送去的不是上游所在的远程时推到同名的
    /// 分支；否则按 `push.default`：`current`、`matching` 推到同名的分支，`nothing` 不推送，其余
    /// （含未设置）推到上游。没有上游，或远程名以 `-` 开头时为 `None`。
    fn branch_target(&self, branch: &str) -> Option<(String, String)> {
        let remote = self.remote?;
        let pushes_to = self.push_remote.or(self.push_default).unwrap_or(remote);
        if pushes_to.starts_with('-') {
            return None;
        }
        let same = || format!("refs/heads/{branch}");
        let target = match (self.configured(pushes_to, branch), self.mode) {
            (Some(target), _) => target,
            _ if pushes_to != remote => same(),
            (None, Some("current" | "matching")) => same(),
            (None, Some("nothing")) => return None,
            (None, _) => self.merge?.to_owned(),
        };
        Some((pushes_to.to_owned(), target))
    }

    fn destination(&self, branch: &str, publish: Option<&str>) -> Option<(String, String)> {
        if branch.is_empty() || branch.starts_with('-') {
            return None;
        }
        let (remote, target) = if self.remote.is_some() {
            self.branch_target(branch)?
        } else {
            let remote = publish?;
            let target = self
                .configured(remote, branch)
                .unwrap_or_else(|| format!("refs/heads/{branch}"));
            (remote.to_owned(), target)
        };
        short_destination(remote, target)
    }

    /// 远程 `remote` 为分支 `branch` 配置的推送的目标引用（见 [`refspec_target`]）。
    fn configured(&self, remote: &str, branch: &str) -> Option<String> {
        let own = self.specs.iter().filter(|(r, _)| *r == remote);
        refspec_target(own.map(|(_, spec)| *spec), branch)
    }
}

/// 按推送的引用规则 `specs`（`remote.<名字>.push` 的各项）返回当前分支 `branch` 推到的远程
/// 引用，取第一个对应的规则；没有时为 `None`。
///
/// 规则写作 `[+]<源>:<目标>`，源是 `HEAD`、分支名、`refs/heads/<分支>`，或含一个 `*` 的通配
/// （`refs/heads/*:refs/for/*`）。没有 `:` 的规则推到同名的引用，与不配置相同；排除规则（`^`
/// 开头）和删除远程引用的规则（源为空）不对应任何分支。
pub(super) fn refspec_target<'a>(
    specs: impl IntoIterator<Item = &'a str>,
    branch: &str,
) -> Option<String> {
    let full = format!("refs/heads/{branch}");
    specs.into_iter().find_map(|spec| {
        let spec = spec.trim_ascii();
        let (src, dst) = spec.strip_prefix('+').unwrap_or(spec).split_once(':')?;
        if src.is_empty() || src.starts_with('^') || dst.is_empty() {
            return None;
        }
        match (src.split_once('*'), dst.split_once('*')) {
            (Some((head, tail)), Some((before, after))) => {
                let name = full.strip_prefix(head)?.strip_suffix(tail)?;
                Some(format!("{before}{name}{after}"))
            }
            (None, None) => ["HEAD", "@", branch, &full]
                .contains(&src)
                .then(|| dst.to_owned()),
            _ => None,
        }
    })
}
