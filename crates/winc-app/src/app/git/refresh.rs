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
        if let Some((due, _)) = &self.git.summaries_due {
            if now < *due {
                next = Some(next.map_or(*due, |n| n.min(*due)));
            } else if let Some((_, changed)) = self.git.summaries_due.take() {
                let others = self
                    .git
                    .repositories
                    .iter()
                    .filter(|r| Some(*r) != self.git.root.as_ref() && changed.contains(*r))
                    .cloned()
                    .collect();
                self.git_reread_summaries(others);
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
        let git_dir = (self.git.status.as_ref()).and_then(|status| status.git_dir.as_deref());
        self.git
            .root
            .as_deref()
            .is_some_and(|root| self.git_repo_watched(root, git_dir))
    }

    /// 仓库 `repo`（上次读到的 `.git` 目录为 `git_dir`）是否在可靠的目录监视范围内。
    pub(in crate::app) fn git_repo_watched(&self, repo: &Path, git_dir: Option<&Path>) -> bool {
        git_dir == Some(repo.join(".git").as_path())
            && self
                .disk
                .watcher
                .iter()
                .chain(&self.disk.extra_watchers)
                .any(|w| w.reliable() && repo.starts_with(w.root()))
    }

    /// 获焦时仅补查未被可靠监视的仓库：当前仓库未被监视时完整刷新，其他仓库只重读未监视者，
    /// 以及有工作树不在仓库列表中的仓库。`reading` 为真时已开始重读全部仓库，不再重读其他仓库。
    pub(in crate::app) fn git_recheck_unwatched(&mut self, reading: bool) {
        if !self.git_watched() {
            self.git_refresh();
        }
        if reading {
            return;
        }
        let mut unwatched: Vec<std::path::PathBuf> = {
            let summaries = self
                .git
                .summaries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.git
                .repositories
                .iter()
                .filter(|repo| {
                    Some(repo.as_path()) != self.git.root.as_deref()
                        && !self.git_repo_watched(
                            repo,
                            summaries.get(*repo).and_then(|s| s.git_dir.as_deref()),
                        )
                })
                .cloned()
                .collect()
        };
        for repo in &self.git.repositories {
            let outside = |tree: &winc_editor::git::Worktree| {
                tree.head.is_some() && !tree.prunable && !self.git.repositories.contains(&tree.path)
            };
            if !unwatched.contains(repo) && self.worktrees_of(repo).iter().any(outside) {
                unwatched.push(repo.clone());
            }
        }
        self.git_reread_summaries(unwatched);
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
                home: if winc_backend::is_remote(root) {
                    winc_editor::remote_env::home_dir(root)
                } else {
                    std::env::home_dir()
                },
                version,
                history,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::app::App;

    #[test]
    fn extra_watcher_marks_repo_watched_and_scopes_git_refresh() {
        let dir = std::env::temp_dir().join(format!("winc-git-extra-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = dir.join("a");
        let b = dir.join("b");
        let c = dir.join("c");
        std::fs::create_dir_all(a.join(".git")).unwrap();
        std::fs::create_dir_all(b.join(".git")).unwrap();
        std::fs::create_dir_all(c.join(".git")).unwrap();
        std::fs::write(a.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(b.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(c.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();

        let config = winc_config::Config {
            git_enabled: Some(true),
            ..winc_config::Config::default()
        };
        let mut app = App::for_test(winc_editor::Editor::default(), config);
        let watcher = winc_editor::Watcher::start(&b, || {}).unwrap();
        app.disk.extra_watchers.push(watcher);
        app.git.root = Some(b.clone());
        app.git.status = Some(Status {
            git_dir: Some(b.join(".git")),
            ..Status::default()
        });
        assert!(app.git_watched());

        app.git.root = Some(a.clone());
        app.git.repositories = vec![a.clone(), b.clone()];
        app.git.running = Some(Cancel::default());
        app.git.summaries_running = Some(Cancel::default());
        let queue = Arc::new(Mutex::new(Some(VecDeque::new())));
        app.git.summaries_queue = Arc::clone(&queue);

        app.git_paths_changed(
            &winc_editor::Changes {
                git: true,
                ..Default::default()
            },
            Some(&b),
        );
        assert!(!app.git.others_wanted);
        assert!(!app.git.refs_wanted);
        assert!(!app.git.again);
        assert_eq!(
            queue.lock().unwrap().clone().unwrap(),
            VecDeque::from([b.clone()])
        );

        // `git_recheck_unwatched` skips watched active/other repos and only queues unwatched ones.
        app.disk.watcher = Some(winc_editor::Watcher::start(&a, || {}).unwrap());
        app.git.root = Some(b.clone());
        app.git.repositories = vec![a.clone(), b.clone(), c.clone()];
        app.git.summaries.lock().unwrap().insert(
            a.clone(),
            Status {
                git_dir: Some(a.join(".git")),
                ..Status::default()
            },
        );
        queue.lock().unwrap().as_mut().unwrap().clear();
        app.git_recheck_unwatched(false);
        assert!(!app.git.again);
        assert_eq!(queue.lock().unwrap().clone().unwrap(), VecDeque::from([c]));

        app.disk.watcher = None;
        drop(app.disk.extra_watchers.drain(..));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_git_dir_changes_refresh_linked_worktrees_across_roots() {
        let dir =
            std::env::temp_dir().join(format!("winc-git-linked-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = dir.join("a");
        let b = dir.join("b");
        let c = dir.join("c");
        let wt = dir.join("wt");
        let wt_git_dir = b.join(".git/worktrees/wt");
        std::fs::create_dir_all(a.join(".git")).unwrap();
        std::fs::create_dir_all(c.join(".git")).unwrap();
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&wt_git_dir).unwrap();
        std::fs::write(a.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(b.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(c.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(wt_git_dir.join("HEAD"), "ref: refs/heads/feature\n").unwrap();
        std::fs::write(wt_git_dir.join("commondir"), "../..\n").unwrap();
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", wt_git_dir.display()),
        )
        .unwrap();

        let config = winc_config::Config {
            git_enabled: Some(true),
            ..winc_config::Config::default()
        };
        let mut app = App::for_test(winc_editor::Editor::default(), config);
        app.git.root = Some(a.clone());
        app.git.repositories = vec![a.clone(), b.clone(), wt.clone(), c.clone()];
        app.git.status = Some(Status {
            git_dir: Some(a.join(".git")),
            ..Status::default()
        });
        {
            let mut summaries = app.git.summaries.lock().unwrap();
            summaries.insert(
                b.clone(),
                Status {
                    git_dir: Some(b.join(".git")),
                    ..Status::default()
                },
            );
            summaries.insert(
                wt.clone(),
                Status {
                    git_dir: Some(wt_git_dir.clone()),
                    ..Status::default()
                },
            );
            summaries.insert(
                c.clone(),
                Status {
                    git_dir: Some(c.join(".git")),
                    ..Status::default()
                },
            );
        }
        app.git.running = Some(Cancel::default());
        app.git.summaries_running = Some(Cancel::default());
        let queue = Arc::new(Mutex::new(Some(VecDeque::new())));
        app.git.summaries_queue = Arc::clone(&queue);

        app.git_paths_changed(
            &winc_editor::Changes {
                git: true,
                git_dirs: vec![b.join(".git")],
                ..Default::default()
            },
            Some(&dir),
        );
        assert!(!app.git.again);
        assert!(app.git.refresh_due.is_none());
        assert_eq!(
            queue.lock().unwrap().clone().unwrap(),
            VecDeque::from([b.clone(), wt.clone()])
        );

        // 活跃仓库是兄弟目录中的附属工作树时，来自主仓库监视器的 `.git` 变化也应触发刷新。
        app.git.root = Some(wt.clone());
        app.git.status = Some(Status {
            git_dir: Some(wt_git_dir),
            ..Status::default()
        });
        app.git.again = false;
        app.git.refresh_due = None;
        queue.lock().unwrap().as_mut().unwrap().clear();

        app.git_paths_changed(
            &winc_editor::Changes {
                git: true,
                git_dirs: vec![b.join(".git")],
                ..Default::default()
            },
            Some(&b),
        );
        assert!(app.git.again || app.git.refresh_due.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
