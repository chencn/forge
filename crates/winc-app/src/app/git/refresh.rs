//! 补查 Git 状态：`.git` 不在可靠的监视范围内时，Git 视图可见期间定时重读工作区状态。

use std::time::Instant;

use super::STATUS_RECHECK;
use crate::app::App;

impl App {
    /// `.git` 不在可靠的监视范围内、Git 视图可见且窗口有焦点时，定时补查本地状态。
    ///
    /// 监视可靠时变化都由通知即时刷新（通知过多时监视改报整体重扫），不定时运行 `git`。补查只
    /// 读取状态，不读取分支、储藏，也不访问远程仓库。
    pub(in crate::app) fn git_status_tick(&mut self, now: Instant) -> Option<Instant> {
        let visible = self.commit_shown()
            || self.git_panel_shown()
            || self
                .editor
                .active()
                .is_some_and(|d| d.log.is_some() || d.diff.is_some());
        let local = self
            .git
            .root
            .as_deref()
            .is_some_and(|root| !winc_backend::is_remote(root));
        let idle = !self.window.focused || self.unseen();
        if !self.git_enabled() || !local || !visible || idle || self.git_watched() {
            self.git.recheck_due = None;
            return None;
        }
        let due = *self.git.recheck_due.get_or_insert(now + STATUS_RECHECK);
        if now >= due {
            self.git.recheck_due = Some(now + STATUS_RECHECK);
            if self.git.running.is_none()
                && self.git.branch.running.is_none()
                && !self.git.commit.staging_active()
            {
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
