//! 提交列表的选区只属于一个仓库。其他仓库沿用相同的光标、锚点和多选状态。

use super::*;
use crate::app::git::DiffKind;
use crate::app::git::diffs::Target;

impl App {
    pub(in crate::app) fn commit_selection_root(&self) -> Option<&Path> {
        match self.git.commit.selection_root.as_deref() {
            Some(root) => (self.commit_shows_others()
                && self.git.repositories.iter().any(|r| r == root))
            .then_some(root),
            None => self.git.root.as_deref(),
        }
    }

    pub(super) fn scope_commit_selection(&mut self, root: Option<&Path>) {
        let commit = &mut self.git.commit;
        if commit.selection_root.as_deref() != root {
            commit.clear_selection();
            commit.selection_root = root.map(Path::to_path_buf);
        }
    }

    /// 只暂存了一部分的文件有两行，刷新后原来的一行消失时跟随剩下的一行。
    fn other_staged_row(&self, entry: &Entry) -> bool {
        entry.staged.is_some()
            && !entry.conflicted()
            && (entry.unstaged.is_none()
                || self.commit_preferred_group(&entry.path) == Some(CommitGroup::Staged))
    }

    pub(crate) fn other_file_selected(
        &self,
        root: &Path,
        entry: &Entry,
        side: Option<bool>,
    ) -> bool {
        self.git.commit.selection_root.as_deref() == Some(root)
            && self.commit_is_selected(&entry.path)
            && side.is_none_or(|staged| self.other_staged_row(entry) == staged)
    }

    /// 依照屏幕上的行序计算范围，跳过标题和目录。先取得行列表，再读取仓库状态，避免重复加锁。
    pub(super) fn other_file_rows(&self, repo: usize) -> Vec<(PathBuf, Option<CommitGroup>)> {
        let rows = self.commit_other_rows();
        self.other_status(repo, |_, status| {
            rows.iter()
                .filter_map(|row| {
                    let (r, i, staged) = match *row {
                        OtherRow::File(r, i) => (r, i, false),
                        OtherRow::Staged(r, i) => (r, i, true),
                        OtherRow::TreeFile(r, i, group, _) => (r, i, group == OtherGroup::Staged),
                        _ => return None,
                    };
                    if r != repo {
                        return None;
                    }
                    let group = self.git.commit.staging().then_some(if staged {
                        CommitGroup::Staged
                    } else {
                        CommitGroup::Changes
                    });
                    Some((status.entries.get(i)?.path.clone(), group))
                })
                .collect()
        })
        .unwrap_or_default()
    }

    pub(in crate::app) fn select_other_file(
        &mut self,
        target: CommitTarget,
        context: bool,
    ) -> Option<PathBuf> {
        let (repo, index, staged) = match target {
            CommitTarget::OtherFile(r, i) | CommitTarget::OtherCheck(r, i) => (r, i, false),
            CommitTarget::OtherStagedFile(r, i) => (r, i, true),
            _ => return None,
        };
        let side = self.git.commit.staging().then_some(staged);
        let (root, path, conflicted, selected) = self.other_status(repo, |root, status| {
            let entry = status.entries.get(index)?;
            Some((
                root.to_owned(),
                entry.path.clone(),
                entry.conflicted(),
                self.other_file_selected(root, entry, side),
            ))
        })??;
        self.set_focus(Focus::CommitList);
        self.scope_commit_selection(Some(&root));
        let group = side.map(|s| {
            if s {
                CommitGroup::Staged
            } else {
                CommitGroup::Changes
            }
        });
        if context && selected {
            return Some(path);
        }
        if !context && self.command_held() {
            let moved = self.commit_is_selected(&path) && !selected;
            self.toggle_commit_path(path.clone(), group, moved);
        } else if !context && self.pointer.modifiers.shift_key() {
            let rows = self.other_file_rows(repo);
            let to = rows.iter().position(|(p, g)| *p == path && *g == group)?;
            let from = self
                .git
                .commit
                .anchor
                .as_ref()
                .and_then(|a| {
                    let preferred = self.commit_preferred_group(a);
                    rows.iter()
                        .position(|(p, g)| p == a && *g == preferred)
                        .or_else(|| rows.iter().position(|(p, _)| p == a))
                })
                .unwrap_or(to);
            let commit = &mut self.git.commit;
            commit.anchor = Some(rows[from].0.clone());
            commit.marked.clear();
            for (file, g) in &rows[from.min(to)..=from.max(to)] {
                commit.marked.entry(file.clone()).or_insert(*g);
            }
            commit.marked.insert(path.clone(), group);
            commit.selected = Some(path.clone());
            commit.cursor = group.map(|g| (path.clone(), g));
        } else {
            let (x, y) = self.pointer.mouse;
            if !context && self.click_count(x, y) >= 2 && self.may_be_file(&path) {
                if conflicted {
                    self.cancel_conflict_preview(&path);
                }
                self.open_path(&path);
                self.set_focus(Focus::Editor);
                return Some(path);
            }
            let commit = &mut self.git.commit;
            commit.marked.clear();
            commit.anchor = Some(path.clone());
            commit.selected = Some(path.clone());
            commit.cursor = group.map(|g| (path.clone(), g));
            if !context {
                self.preview_commit_selection(path.clone(), false);
            }
        }
        self.request_redraw();
        Some(path)
    }

    /// 在预览标签里打开选中的 `path` 的差异。`compare` 的含义同 [`App::select_commit_file_in`]。
    pub(super) fn preview_commit_selection(&mut self, path: PathBuf, compare: bool) {
        let Some(root) = self.git.commit.selection_root.clone() else {
            return self.select_commit_file_in(path, None, compare);
        };
        if !compare && self.preview_untracked(&path) {
            return;
        }
        let Some((kind, conflict)) = self
            .status_in(&root, |status| {
                let entry = status.entries.iter().find(|e| e.path == path)?;
                let kind = if !self.git.commit.staging() || entry.conflicted() {
                    DiffKind::Whole
                } else if self.other_staged_row(entry) {
                    DiffKind::Staged
                } else {
                    DiffKind::Unstaged
                };
                Some((kind, entry.conflicted()))
            })
            .flatten()
        else {
            return;
        };
        if conflict {
            self.remember_conflict_preview(path.clone());
        }
        self.git.preview_seq += 1;
        self.fetch_diff(&path, Target::Preview(self.git.preview_seq), kind);
    }

    pub(super) fn other_selection_key(&mut self, key: &Key) -> bool {
        let command = match key {
            Key::Named(NamedKey::Enter) => MenuCommand::GitOpenFile,
            Key::Named(NamedKey::Backspace | NamedKey::Delete) => MenuCommand::GitRollbackFile,
            Key::Named(NamedKey::Space) => {
                let Some(root) = self.commit_selection_root() else {
                    return true;
                };
                let Some(path) = &self.git.commit.selected else {
                    return true;
                };
                let on = if self.git.commit.staging() {
                    self.status_in(root, |s| {
                        s.entries
                            .iter()
                            .any(|e| e.path == *path && !self.other_staged_row(e))
                    })
                    .unwrap_or(false)
                } else {
                    !self.other_checked(path)
                };
                MenuCommand::CommitCheck(on)
            }
            Key::Named(NamedKey::Escape) if self.commit_multi_selected() => {
                self.git.commit.marked.clear();
                self.git.commit.anchor = self.git.commit.selected.clone();
                self.request_redraw();
                return true;
            }
            _ => return false,
        };
        if let Some(root) = self.commit_selection_root() {
            self.run_commit_file_command(command, root.to_owned(), self.commit_selection());
        }
        true
    }
}
