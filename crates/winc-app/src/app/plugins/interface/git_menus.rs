//! Git 视图菜单中的插件菜单项：菜单所指的仓库及其中的提交、文件、分支、标签或储藏。

use std::path::{Path, PathBuf};

use winc_config::plugin::{ContextVariable, MenuLocation};
use winc_editor::git::{Branch, Stash};

use super::*;
use crate::app::input::context_menu::MenuTarget;

/// Git 菜单所指的对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GitObject {
    /// 提交：完整的提交号与说明的第一行。
    Commit {
        /// 完整的提交号。
        commit: String,
        /// 说明的第一行。
        subject: String,
    },
    /// 改动的文件。
    Change {
        /// 文件的路径。
        file: PathBuf,
        /// 文件属于提交时为完整的提交号。
        commit: Option<String>,
        /// 提交视图中的文件是否有暂存的改动，其他文件为 `None`。
        staged: Option<bool>,
    },
    /// 分支。
    Branch {
        /// 分支名，远程分支带着远程名。
        name: String,
        /// 是否为远程分支。
        remote: bool,
    },
    /// 标签名。
    Tag(String),
    /// 储藏。
    Stash {
        /// 储藏的名字，例如 `stash@{0}`。
        name: String,
        /// `git` 记下的说明。
        subject: String,
    },
    /// 仓库本身。
    Repository,
}

/// 插件菜单项作用的 Git 对象及其所在仓库。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitMenuTarget {
    /// 仓库的根目录。
    pub(crate) repository: PathBuf,
    /// 菜单所指的对象。
    pub(crate) object: GitObject,
}

impl GitMenuTarget {
    /// 对象所在的菜单位置。
    pub(in crate::app) fn location(&self) -> MenuLocation {
        match self.object {
            GitObject::Commit { .. } => MenuLocation::Commit,
            GitObject::Change { .. } => MenuLocation::Change,
            GitObject::Branch { .. } => MenuLocation::Branch,
            GitObject::Tag(_) => MenuLocation::Tag,
            GitObject::Stash { .. } => MenuLocation::Stash,
            GitObject::Repository => MenuLocation::Repository,
        }
    }

    /// 改动的文件，其他对象为 `None`。
    pub(in crate::app) fn file(&self) -> Option<&Path> {
        match &self.object {
            GitObject::Change { file, .. } => Some(file),
            _ => None,
        }
    }

    /// 变量 `variable` 的文字，仓库以外的 Git 变量在对象没有该值时为 `None`。
    pub(in crate::app) fn text(&self, variable: ContextVariable) -> Option<&str> {
        match (variable, &self.object) {
            (ContextVariable::GitCommit, GitObject::Commit { commit, .. }) => Some(commit),
            (ContextVariable::GitCommit, GitObject::Change { commit, .. }) => commit.as_deref(),
            (ContextVariable::GitBranch, GitObject::Branch { name, .. }) => Some(name),
            (ContextVariable::GitTag, GitObject::Tag(name)) => Some(name),
            (ContextVariable::GitStash, GitObject::Stash { name, .. }) => Some(name),
            _ => None,
        }
    }
}

/// 菜单 `menu` 为 Git 视图中的菜单时，返回插件菜单项在其中的位置。
fn git_location(menu: &MenuTarget) -> Option<MenuLocation> {
    Some(match menu {
        MenuTarget::LogCommit(_) | MenuTarget::HistoryCommit(_) | MenuTarget::LastCommit => {
            MenuLocation::Commit
        }
        MenuTarget::CommitFile(..) | MenuTarget::LogFile(..) => MenuLocation::Change,
        MenuTarget::BranchOps(_) => MenuLocation::Branch,
        MenuTarget::TagOps(_) => MenuLocation::Tag,
        MenuTarget::StashRow(_) => MenuLocation::Stash,
        MenuTarget::Repository(_) => MenuLocation::Repository,
        _ => return None,
    })
}

impl App {
    /// 菜单 `menu` 所指的 Git 对象。菜单不在 Git 视图中，或没有插件菜单项位于该处时为 `None`。
    ///
    /// `branches`、`stashes` 与 `tags` 为弹出菜单时的分支、储藏和标签列表，菜单中的下标按它们解释。
    pub(super) fn plugin_git_target(
        &self,
        all: &Contributions,
        menu: &MenuTarget,
        branches: &[Branch],
        stashes: &[Stash],
        tags: &[String],
    ) -> Option<GitMenuTarget> {
        let location = git_location(menu)?;
        if all.interface.menu_locations[location as usize].is_empty() {
            return None;
        }
        let root = || self.git.root.clone();
        let (repository, object) = match menu {
            MenuTarget::LogCommit(oid) => {
                let commit = (self.log_view()?.commits.iter()).find(|c| c.oid == *oid)?;
                let subject = commit.subject.clone();
                let commit = oid.clone();
                (
                    self.active_log_root()?.to_path_buf(),
                    GitObject::Commit { commit, subject },
                )
            }
            MenuTarget::HistoryCommit(oid) => {
                let subject = self.history_commit(oid)?.0.subject;
                (
                    root()?,
                    GitObject::Commit {
                        commit: oid.clone(),
                        subject,
                    },
                )
            }
            MenuTarget::LastCommit => {
                let head = self.git.status.as_ref()?.oid.as_deref();
                let last =
                    (self.git.commit.last.as_ref()).filter(|l| Some(l.oid.as_str()) == head)?;
                let (commit, subject) = (last.oid.clone(), last.subject.clone());
                (root()?, GitObject::Commit { commit, subject })
            }
            // 选中多个文件时菜单作用于整个选区，插件菜单项只作用于一个文件，不列出。
            MenuTarget::CommitFile(..) if self.commit_multi_selected() => return None,
            MenuTarget::CommitFile(path, _) => {
                let mut entries = self.git.status.iter().flat_map(|s| &s.entries);
                let entry = entries.find(|e| e.path == *path)?;
                let object = GitObject::Change {
                    file: path.clone(),
                    commit: None,
                    staged: Some(entry.staged.is_some()),
                };
                (root()?, object)
            }
            MenuTarget::LogFile(_, path) => {
                let view = self.log_view()?;
                // 比较两个版本时文件不属于某一个提交。
                let commit = (view.compare.is_none())
                    .then(|| view.selected_oid().map(str::to_owned))
                    .flatten();
                let object = GitObject::Change {
                    file: path.clone(),
                    commit,
                    staged: None,
                };
                (self.active_log_root()?.to_path_buf(), object)
            }
            MenuTarget::BranchOps(index) => {
                let branch = branches.get(*index)?;
                let (name, remote) = (branch.name.clone(), branch.remote);
                (root()?, GitObject::Branch { name, remote })
            }
            MenuTarget::TagOps(index) => (root()?, GitObject::Tag(tags.get(*index)?.clone())),
            MenuTarget::StashRow(index) => {
                let stash = stashes.get(*index)?;
                let (name, subject) = (stash.name.clone(), stash.message.clone());
                (root()?, GitObject::Stash { name, subject })
            }
            MenuTarget::Repository(root) => (root.clone(), GitObject::Repository),
            _ => return None,
        };
        Some(GitMenuTarget { repository, object })
    }

    /// 对菜单 `menu` 处插件菜单项的目标及其位置调用 `f`，`menu` 处不能放插件菜单项时返回
    /// `None`。Git 视图中的菜单按 [`Self::plugin_git_target`] 取目标。
    pub(super) fn with_plugin_menu_target<R>(
        &self,
        all: &Contributions,
        menu: &MenuTarget,
        (branches, stashes, tags): (&[Branch], &[Stash], &[String]),
        f: impl FnOnce(PluginTarget<'_>, MenuLocation) -> R,
    ) -> Option<R> {
        if let Some(git) = self.plugin_git_target(all, menu, branches, stashes, tags) {
            return Some(f(PluginTarget::Git(&git), git.location()));
        }
        let (at, location) = self.plugin_menu_target(menu)?;
        Some(f(at, location))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_menu_uses_snapshotted_tags_after_live_refresh() {
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        app.git.root = Some(PathBuf::from("/repo"));
        app.git.tags = vec!["v2.0".into(), "v1.0".into()];
        let mut all = Contributions::default();
        all.interface.menu_locations[MenuLocation::Tag as usize].push(0);
        let snapshot = vec!["v1.0".into()];
        let target = app
            .plugin_git_target(&all, &MenuTarget::TagOps(0), &[], &[], &snapshot)
            .unwrap();
        assert!(matches!(target.object, GitObject::Tag(ref name) if name == "v1.0"));
    }
}
