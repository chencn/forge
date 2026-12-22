//! 合并目录变化、补查 Git 状态，并在引用变化时并发读取分支和仓库设置。

use std::time::Instant;

use super::{
    Cancel, Git, Path, REMOTE_STATUS_RECHECK, Refs, RepoConfig, STATUS_RECHECK, Status, commit,
};
use crate::app::App;

impl App {
    /// `.git` 不在可靠的监视范围内、Git 视图可见且窗口有焦点时，定时补查仓库状态。
    ///
    /// 监视可靠时变化都由通知即时刷新（通知过多时监视改报整体重扫），不定时运行 `git`。补查时
    /// 仅在发现分支或提交变化后重读引用。刷新结束后重新计时，远端主机断开时跳过补查。
    pub(in crate::app) fn git_status_tick(&mut self, now: Instant) -> Option<Instant> {
        let visible = self.commit_shown()
            || self.git_panel_shown()
            || self
                .editor
                .active()
                .is_some_and(|d| d.log.is_some() || d.diff.is_some());
        let root = self.git.root.as_deref()?;
        let remote = winc_backend::locate(root);
        let disconnected = remote
            .as_ref()
            .is_some_and(|at| !winc_backend::remote::is_connected(&at.target));
        let idle = !self.window.focused || self.unseen();
        if !self.git_enabled()
            || !visible
            || idle
            || disconnected
            || self.git.running.is_some()
            || self.git_watched()
        {
            self.git.recheck_due = None;
            return None;
        }
        if self.git.recheck_due.is_none_or(|due| now >= due) {
            let interval = if remote.is_some() {
                REMOTE_STATUS_RECHECK
            } else {
                STATUS_RECHECK
            };
            let due = self.git.recheck_due.replace(now + interval);
            if due.is_some()
                && self.git.branch.running.is_none()
                && !self.git.commit.staging_active()
            {
                self.git.others_wanted = true;
                self.git_refresh_status();
            }
        }
        self.git.recheck_due
    }

    /// 驱动文件监视合并刷新（`refresh_due`）与后台日志重拉合并（`log_reload_due`）。
    ///
    /// 当用户正在执行分支切换/合并/变基（`git.branch.running`）或暂存操作时，推迟后台刷新，
    /// 避免与前台 Git 操作争抢 `.git` 锁和磁盘 I/O。
    pub(in crate::app) fn git_coalesce_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut next: Option<Instant> = None;
        if let Some(due) = self.git.refresh_due {
            if now >= due {
                if self.git.running.is_some() {
                    // 已有刷新在运行：交由 `poll_git` 结束后接力，不再空转定时器。
                    self.git.again = true;
                    self.git.refresh_due = None;
                } else if self.git.branch.running.is_none() && !self.git.commit.staging_active() {
                    self.git.refresh_due = None;
                    self.git_refresh_status();
                } else {
                    let retry = now + super::WATCH_COALESCE;
                    self.git.refresh_due = Some(retry);
                    next = Some(retry);
                }
            } else {
                next = Some(due);
            }
        }
        if let Some(due) = self.git.log_reload_due {
            if now >= due {
                self.git.log_reload_due = None;
                self.reload_logs();
            } else {
                next = Some(next.map_or(due, |n| n.min(due)));
            }
        }
        next
    }

    /// 当前仓库的 `.git` 是否在可靠的目录监视范围内：仓库根位于监视的目录中，`.git` 是目录。
    ///
    /// 工作树、子模块的 `.git` 是文件，真正的目录在其他位置；`.git` 的位置取自上一次读到的
    /// 状态，不访问文件系统。
    pub(in crate::app) fn git_watched(&self) -> bool {
        let watcher = (self.disk.watcher.as_ref()).filter(|w| w.reliable());
        let git_dir = (self.git.status.as_ref()).and_then(|status| status.git_dir.as_deref());
        watcher
            .zip(self.git.root.as_deref())
            .is_some_and(|(w, root)| {
                root.starts_with(w.root()) && git_dir == Some(root.join(".git").as_path())
            })
    }
}

impl Refs {
    /// 状态查询完成后再并发读取各组数据，共用仓库信任检查结果和取消信号。
    /// 最多同时运行四条 Git 命令，避免在大型仓库中争抢磁盘。
    pub(super) fn read(
        git: &Git,
        root: &Path,
        cancel: &Cancel,
        status: &Status,
        read_config: bool,
        read_version: bool,
        read_authors: bool,
    ) -> Self {
        std::thread::scope(|scope| {
            let primary = scope.spawn(|| {
                let branches = git.branches(root, cancel).unwrap_or_default();
                let worktrees = git.worktrees(root, cancel).ok();
                (branches, worktrees)
            });
            let secondary = scope.spawn(|| {
                let stashes = git.stashes(root, cancel).unwrap_or_default();
                let recent_branches = git.recent_branches(root, cancel).unwrap_or_default();
                let tags = git.tags(root, cancel).unwrap_or_default();
                (stashes, recent_branches, tags)
            });
            let config_worker = read_config.then(|| {
                let head = status.head.as_ref();
                scope.spawn(move || RepoConfig {
                    sync: git.sync_settings(root, head, cancel),
                    common_dir: git.common_dir(root, cancel).ok(),
                    template: git.commit_template(root, cancel),
                })
            });
            let meta_worker = (read_version || read_authors).then(|| {
                scope.spawn(|| {
                    let version = read_version.then(|| git.version(root, cancel)).flatten();
                    let history = read_authors
                        .then(|| {
                            let (commits, own) = (commit::AUTHOR_COMMITS, commit::OWN_MESSAGES);
                            git.recent_history(root, status, commits, own, cancel).ok()
                        })
                        .flatten();
                    (version, history)
                })
            });
            let (branches, worktrees) = primary.join().unwrap_or_default();
            let (stashes, recent_branches, tags) = secondary.join().unwrap_or_default();
            let config = config_worker.and_then(|h| h.join().ok());
            let (version, history) = meta_worker
                .and_then(|h| h.join().ok())
                .unwrap_or((None, None));
            Refs {
                branches,
                tags,
                config,
                stashes,
                recent_branches,
                worktrees,
                home: winc_editor::wsl::home_dir(root),
                version,
                history,
            }
        })
    }
}
