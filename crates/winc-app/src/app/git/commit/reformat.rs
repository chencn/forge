//! 提交前修复和格式化：开着时（提交按钮的菜单），提交前先用修复工具、再用格式化工具整理要提交的
//! 文件，再提交。
//!
//! 只整理整个文件都提交的：勾选式下有取消勾选的改动、暂存视图中只暂存了一部分的文件照原样
//! 提交，否则整理后的内容与选好的改动对不上。工具与手动格式化相同；还没有允许运行的项目工具
//! 不在提交途中询问，跳过对应的文件。格式化在磁盘上进行：勾选式下打开着的文件先保存；暂存
//! 视图提交的是暂存区，有未保存修改、或磁盘上与暂存区不同的文件不整理，暂存区只多出格式的变化。

use ropey::Rope;
use winc_core::LineEnding;
use winc_editor::format::{Cancel as FormatCancel, Job, Survey, Task};
use winc_editor::git::Change;

use super::*;
use crate::app::NoticeKind;
use crate::app::editor::format::CommitTool;

impl App {
    /// 提交前修复和格式化：开着其中一项、这次还没整理过时在后台整理要提交的文件，返回 `true`，
    /// 提交等整理完再继续（[`App::reformatted`]）。整理过一次后放行这一次提交。
    pub(super) fn reformat_first(&mut self) -> bool {
        let tasks = [
            (self.state.commit_fix, Task::Fix),
            (self.state.commit_reformat, Task::Format),
        ]
        .into_iter()
        .filter_map(|(on, task)| on.then_some(task))
        .collect::<Vec<Task>>();
        if std::mem::take(&mut self.git.commit.reformat_passed) || tasks.is_empty() {
            return false;
        }
        let Some(status) = self.git.status.as_ref() else {
            return false;
        };
        let staging = self.git.commit.staging();
        let whole = |entry: &Entry| {
            let gone = [entry.staged, entry.unstaged].contains(&Some(Change::Deleted));
            !gone && !entry.is_dir && !entry.conflicted()
        };
        let paths: Vec<PathBuf> = if staging {
            let staged = status.entries.iter().filter(|e| e.staged.is_some());
            staged
                .filter(|e| e.unstaged.is_none() && whole(e))
                .map(|e| e.path.clone())
                .collect()
        } else {
            let commit = &self.git.commit;
            let picked = commit.picked_entries(status);
            picked
                .filter(|e| whole(e) && !commit.skips_hunks(e))
                .map(|e| e.path.clone())
                .collect()
        };
        // 其他仓库里一并提交的文件同样先整理，记下所在的仓库：暂存区视图中整理后要重新暂存。
        let root = self.git.root.clone().unwrap_or_default();
        let mut targets: Vec<(PathBuf, PathBuf)> =
            paths.into_iter().map(|p| (p, root.clone())).collect();
        targets.extend(self.other_reformat_paths());
        let dirty: HashSet<PathBuf> = if staging {
            // 不保存也不整理有未保存修改的文件：保存后重新暂存会把没有暂存的修改带进提交。
            (self.editor.documents.iter())
                .filter(|d| d.is_dirty())
                .filter_map(|d| d.path.clone())
                .collect()
        } else {
            let paths: Vec<PathBuf> = targets.iter().map(|(p, _)| p.clone()).collect();
            if !self.save_dirty_documents(&paths) {
                return false;
            }
            HashSet::new()
        };
        let project = self.project_format();
        // 每个文件依次修复、格式化，与保存时的先后相同。
        let tools: Vec<(PathBuf, PathBuf, Vec<CommitTool>)> = (targets.into_iter())
            .map(|(path, repo)| {
                let tools: Vec<CommitTool> = (tasks.iter())
                    .filter_map(|&task| self.commit_tool(&path, project.as_ref(), task))
                    .collect();
                (path, repo, tools)
            })
            .filter(|(_, _, tools)| !tools.is_empty())
            .collect();
        if tools.is_empty() {
            return false;
        }
        let formatter = self.format.formatter.clone();
        let sender = self.git.commit.results.0.clone();
        // 选择工具要逐级检查项目中的文件，与格式化一起在后台进行。
        // 后台核对用户对项目工具的选择时，使用开始整理时状态的副本。
        let workspace = self.editor.root().map(Path::to_path_buf);
        let links = self.editor.folder_links();
        let state = self.state.clone();
        self.git.commit.busy = true;
        self.run_git_job(move |git, root| {
            let mut changed: Vec<(PathBuf, PathBuf)> = Vec::new();
            let mut failed = 0;
            // 各文件共用一次查询：同一级目录中的同一个文件只检查一次。
            let mut survey = Survey::default();
            for (path, repo, tools) in tools {
                // 符号链接指向的文件不在这次提交中，不整理。
                let regular = winc_backend::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
                if !regular || (!dirty.is_empty() && dirty.contains(&links.document_path(&path))) {
                    continue;
                }
                // 状态可能已经过时：磁盘上的内容此刻与暂存区不同的文件照原样提交。
                let matches = || (git.as_ref()).is_ok_and(|git| git.matches_index(&repo, &path));
                if staging && !matches() {
                    continue;
                }
                let Ok(bytes) = winc_backend::fs::read(&path) else {
                    continue;
                };
                let Ok(text) = String::from_utf8(bytes) else {
                    continue;
                };
                let mut rope = Rope::from_str(&text);
                let line_ending = LineEnding::detect(&rope);
                // 某一步没有成功：这个文件照原样提交，不写下其余几步的结果。
                let (mut touched, mut broke) = (false, false);
                for tool in tools {
                    let Some((plan, timeout)) =
                        tool.plan(&mut survey, &formatter, &path, workspace.as_deref(), &state)
                    else {
                        continue;
                    };
                    let job = Job {
                        plan,
                        text: rope.clone(),
                        line_ending,
                        timeout,
                    };
                    let Ok(result) = formatter.run(job, &FormatCancel::default()) else {
                        broke = true;
                        break;
                    };
                    for change in &result.changes {
                        change.apply(&mut rope);
                    }
                    touched |= !result.changes.is_empty();
                }
                failed += usize::from(broke);
                if broke || !touched {
                    continue;
                }
                // 整理期间文件又保存过：保留新的内容，照原样提交。
                if !winc_backend::fs::read(&path).is_ok_and(|now| now == text.as_bytes()) {
                    failed += 1;
                    continue;
                }
                // 尽量经临时文件替换，写入中途失败时通常不影响原文件。
                let options = winc_backend::fs::SaveOptions {
                    in_memory: true,
                    ..Default::default()
                };
                let write = |out: &mut dyn std::io::Write| rope.write_to(out);
                match winc_backend::fs::save(&path, &options, write) {
                    Ok(_) => changed.push((path, repo)),
                    Err(_) => failed += 1,
                }
            }
            // 暂存区视图提交的是暂存区：整理过的文件在各自的仓库里重新暂存。
            if staging && let Ok(git) = git {
                let mut repos: Vec<&PathBuf> = changed.iter().map(|(_, r)| r).collect();
                repos.sort();
                repos.dedup();
                for repo in repos {
                    let files: Vec<PathBuf> = (changed.iter())
                        .filter(|(_, r)| r == repo)
                        .map(|(p, _)| p.clone())
                        .collect();
                    // 没能重新暂存：整理过的内容留在工作区，提交的仍是原来暂存的。
                    if git.stage(repo, &files).is_err() {
                        failed += files.len();
                    }
                }
            }
            let done = changed.len().saturating_sub(failed);
            let outcome = Outcome::Reformatted(done, failed, tasks, root.to_path_buf());
            let _ = sender.send(outcome);
        });
        true
    }

    /// 提交前的整理做完了：说明整理了 `count` 个文件、`failed` 个没能整理而照原样提交，随后提交；
    /// `tasks` 是做了的几步（修复、格式化），说明中写明。
    pub(super) fn reformatted(&mut self, count: usize, failed: usize, tasks: &[Task], root: &Path) {
        // 换过仓库：进行中的提交和推送的意图属于当前仓库，不改动。
        if self.git.root.as_deref() != Some(root) {
            return;
        }
        self.git.commit.busy = false;
        // 用提示而不是状态栏：状态栏随后会换成提交完成的消息。
        let (fix, format) = (tasks.contains(&Task::Fix), tasks.contains(&Task::Format));
        if failed > 0 {
            let message = match (fix, format) {
                (true, true) => t!("git-commit-fix-reformat-failed", count = failed),
                (true, false) => t!("git-commit-fix-failed", count = failed),
                _ => t!("git-commit-reformat-failed", count = failed),
            };
            self.notify(NoticeKind::Warning, message);
        } else if count > 0 {
            let message = match (fix, format) {
                (true, true) => t!("git-commit-fixed-reformatted", count = count),
                (true, false) => t!("git-commit-fixed", count = count),
                _ => t!("git-commit-reformatted", count = count),
            };
            self.notify(NoticeKind::Done, message);
        }
        self.git.commit.reformat_passed = true;
        self.git_commit_resumed();
    }

    /// 打开或关闭提交前格式化（提交按钮的菜单）。
    pub(super) fn toggle_reformat(&mut self) {
        self.update_state(move |state| state.commit_reformat = !state.commit_reformat);
    }

    /// 打开或关闭提交前修复（提交按钮的菜单）。
    pub(super) fn toggle_commit_fix(&mut self) {
        self.update_state(move |state| state.commit_fix = !state.commit_fix);
    }
}
