//! 提交视图中的增删行数：读完状态之后在后台另行统计，统计期间沿用上一次的结果。
//!
//! 统计要比较每个改动文件的内容，比读状态慢得多；分开进行使文件列表随状态立即更新，行数稍后
//! 补上。同一时刻只进行一次统计，新的状态到来时放弃尚未完成的那次。

use super::*;

impl App {
    /// 是否统计并显示增删行数（`git.lineCounts`，默认为是）。
    pub(crate) fn git_line_counts_shown(&self) -> bool {
        self.config.git_line_counts != Some(false)
    }

    /// 在后台统计当前仓库状态中各文件的增删行数，完成后由 [`Self::git_take_line_counts`] 采用。
    ///
    /// 提交视图不在侧栏中时不统计，切换到提交视图时再统计（见 [`App::set_sidebar_view`]）。
    pub(in crate::app) fn git_count_lines(&mut self) {
        if let Some(cancel) = self.git.line_counts_running.take() {
            cancel.cancel();
        }
        let shown = self.panels.sidebar.view == crate::layout::SidebarView::Commit;
        if !self.git_line_counts_shown() || !shown {
            return;
        }
        let (Some(root), Some(status)) = (self.git.root.clone(), self.git.status.as_ref()) else {
            return;
        };
        // 统计只用到条目和 `HEAD`，不复制忽略列表等其余部分。
        let status = Status {
            oid: status.oid.clone(),
            entries: status.entries.clone(),
            ..Status::default()
        };
        self.git.line_counts_serial += 1;
        let serial = self.git.line_counts_serial;
        let cancel = Cancel::default();
        self.git.line_counts_running = Some(cancel.clone());
        let slot = Arc::clone(&self.git.line_counts_done);
        let cache = Arc::clone(&self.git.untracked_lines);
        self.spawn_git(UserEvent::GitStatus, move |tool| {
            let Ok(git) = tool else {
                return;
            };
            let counts = git.line_counts(&root, &status, &cache, &cancel);
            if !cancel.is_cancelled() {
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some((serial, counts));
            }
        });
    }

    /// 采用后台统计完成的增删行数；不是最近一次开始的统计时丢弃（其后状态又更新了，或仓库已
    /// 切换）。
    pub(super) fn git_take_line_counts(&mut self) {
        let done = (self.git.line_counts_done.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some((serial, counts)) = done else {
            return;
        };
        if serial != self.git.line_counts_serial {
            return;
        }
        self.git.line_counts_running = None;
        if let Some(status) = &mut self.git.status
            && status.line_counts != counts
        {
            status.line_counts = counts;
            self.request_redraw();
        }
    }

    /// 打开或关闭 `git.lineCounts` 之后：打开时统计当前仓库和列出的其他仓库，关闭时停止统计。
    pub(in crate::app) fn apply_git_line_counts(&mut self) {
        self.git_count_lines();
        if self.git_line_counts_shown() && self.commit_shows_others() {
            self.git_read_summaries();
        }
        self.request_redraw();
    }
}
