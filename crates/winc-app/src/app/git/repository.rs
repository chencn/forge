//! 创建仓库和管理远程仓库：初始化当前目录、添加和修改远程仓库，以及标签的推送和删除；克隆见
//! [`super::clone`]。

use std::path::Path;

use winc_editor::git::{Remote, TagTarget};
use winc_i18n::t;

use super::branch::{TagOp, Then};
use super::form::{FormKind, FormPlan};
use super::log::LogConfirmed;
use crate::app::editor::find::ref_name_field;
use crate::app::{App, TextField};
use winc_layout::DialogPart;

impl App {
    /// 在当前目录中初始化仓库，完成后重新查找仓库。
    pub(in crate::app) fn git_init(&mut self) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };
        self.git_operate_in(root, t!("git-op-init").into(), |git, dir| {
            let summary = git.init(dir)?;
            // 新仓库顺带生成一份 `.gitignore`（已有时不动）：构建产物不会一上来就全是未跟踪的
            // 文件。写不成不算初始化失败。
            git.write_starter_ignore(dir);
            Ok((summary, Then::Rescan))
        });
    }

    /// 打开添加远程仓库（`remote` 为 `None`）或修改其地址的对话框。
    pub(in crate::app) fn open_remote_dialog(&mut self, remote: Option<Remote>) {
        if self.overlays.form_dialog.is_some() {
            return;
        }
        match remote {
            Some(remote) => {
                let mut url = TextField::default();
                url.set_text(&remote.url);
                let kind = FormKind::Remote {
                    editing: Some(remote.name),
                };
                self.show_form_dialog(kind, url, DialogPart::Branch);
            }
            None => {
                let kind = FormKind::Remote { editing: None };
                self.show_form_dialog(kind, ref_name_field(), DialogPart::Branch);
                if let Some(dialog) = &mut self.overlays.form_dialog {
                    dialog.second = TextField::default();
                }
            }
        }
    }

    /// 按填写的内容，说明添加（`editing` 为 `None`）或修改远程仓库的结果。
    pub(super) fn remote_plan(&self, editing: Option<&str>, first: &str, second: &str) -> FormPlan {
        let (name, url) = match editing {
            Some(name) => (name, first.trim()),
            None => (first.trim(), second.trim()),
        };
        let exists = editing.is_none() && self.git.remote_list.iter().any(|r| r.name == name);
        let (problem, problem_in) = if name.starts_with('-') {
            (Some(t!("git-form-name-leading-dash")), None)
        } else if exists {
            (Some(t!("git-remote-name-exists")), None)
        } else if url.starts_with('-') {
            (
                Some(t!("git-remote-url-invalid")),
                editing.is_none().then_some(DialogPart::Second),
            )
        } else {
            (None, None)
        };
        FormPlan {
            enabled: !name.is_empty() && !url.is_empty() && problem.is_none(),
            problem: problem.map(str::to_owned),
            problem_in,
            confirm: if editing.is_some() {
                t!("git-remote-save-button")
            } else {
                t!("git-remote-add-button")
            },
            base: String::new(),
            base_enabled: false,
            dir: None,
        }
    }

    /// 提交远程仓库的对话框。
    pub(super) fn submit_remote(&mut self, editing: Option<String>) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        let first = dialog.name.text().trim().to_owned();
        let second = dialog.second.text().trim().to_owned();
        match editing {
            Some(name) => self.git_operate_then(
                t!("git-op-remote-edit", name = name.as_str()),
                move |git, root| {
                    git.operate(root, &["remote", "set-url", "--", &name, &first])
                        .map(|summary| (summary, Then::Refresh))
                },
            ),
            None => self.git_operate_then(
                t!("git-op-remote-add", name = first.as_str()),
                move |git, root| {
                    git.operate(root, &["remote", "add", "--", &first, &second])
                        .map(|summary| (summary, Then::Refresh))
                },
            ),
        }
    }

    /// 确认后移除远程仓库 `name`。
    pub(in crate::app) fn confirm_remove_remote(&mut self, name: String) {
        self.confirm_log(LogConfirmed::RemoveRemote(name));
    }

    /// 执行已确认的移除远程仓库。
    pub(in crate::app) fn remove_remote(&mut self, name: String) {
        self.git_operate_then(
            t!("git-op-remote-remove", name = name.as_str()),
            move |git, root| {
                git.operate(root, &["remote", "remove", "--", &name])
                    .map(|summary| (summary, Then::Refresh))
            },
        );
    }

    /// 对标签 `name` 执行 `op`；删除前先确认。
    pub(in crate::app) fn run_tag_op(&mut self, op: TagOp, name: String) {
        match op {
            TagOp::NewBranch => {
                // 与分支同名时写明是标签，否则按分支处理。
                let shared = self.git.branches.iter().any(|b| b.name == name);
                let from = if shared { format!("tags/{name}") } else { name };
                self.open_branch_dialog(Some(from), None);
            }
            TagOp::Merge => self.git_operate(
                t!("git-op-merge", name = name.as_str()),
                move |git, root| {
                    git.operate(root, &["merge", "--no-edit", "--end-of-options", &name])
                },
            ),
            TagOp::Push => self.git_operate(
                t!("git-op-tag-push", name = name.as_str()),
                move |git, root| git.push_tag(root, &name),
            ),
            TagOp::CopyName => {
                self.flash(t!("git-tag-copied", name = name.as_str()));
                self.set_clipboard(name, false);
            }
            TagOp::Delete => self.confirm_log(LogConfirmed::DeleteTag(name, TagTarget::Local)),
            TagOp::DeleteRemote => {
                self.confirm_log(LogConfirmed::DeleteTag(name, TagTarget::Remote));
            }
        }
    }

    /// 执行已确认的删除标签。
    pub(in crate::app) fn delete_tag(&mut self, name: String, target: TagTarget) {
        match target {
            TagTarget::Local => self.git_operate(
                t!("git-op-tag-delete", name = name.as_str()),
                move |git, root| git.operate(root, &["tag", "--delete", "--end-of-options", &name]),
            ),
            TagTarget::Remote => self.git_operate(
                t!("git-op-tag-delete-remote", name = name.as_str()),
                move |git, root| git.delete_remote_tag(root, &name),
            ),
        }
    }
}
