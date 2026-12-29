//! 日志里提交菜单上改写历史的操作：编辑提交说明、修正或压缩到此提交、删除提交、推送此前所有
//! 提交。
//!
//! 范围和要推送的提交先在后台读出，读到以后再打开对话框或请用户确认。

use crate::app::git::PushPreview;
use crate::app::git::commit::PushSource;
use winc_editor::git::{RebaseAction, RebasePlan, RebaseStep};
use winc_i18n::t;

use super::branch::Then;
use super::log::{LogConfirmed, short};
use crate::app::{App, NoticeKind};

/// 提交以后并入的历史提交：提交信息以 `fixup!` 或 `squash!` 开头，提交后变基并入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Autosquash {
    /// 并入的提交，完整的提交号。
    pub oid: String,
    /// 为真时压缩（两段说明都留下），否则修正（只留原来的说明）。
    pub squash: bool,
    /// 提交信息的第一行：「fixup! 原来的说明」。
    pub subject: String,
    /// 变基的基点；从根提交开始时为 `None`。
    pub base: Option<String>,
    /// 范围内已推送的提交数。
    pub pushed: usize,
}

/// 在后台读好、等用户处理的改写。
pub(in crate::app) enum Loaded {
    /// 编辑提交说明的范围：打开对话框。
    Reword(RebasePlan),
    /// 删除提交的范围及要删除的提交号：确认后删除。
    Drop(RebasePlan, Vec<String>),
    /// 修正（`false`）或压缩（`true`）到此提交的范围：打开提交卡片。
    Into(RebasePlan, bool),
    /// 压缩开头的这么多个提交的范围：打开编辑说明的对话框。
    Squash(RebasePlan, usize),
    /// 推送到某个提交为止：打开推送对话框，列出会送出的提交。
    PushUpTo(PushPreview),
}

impl App {
    /// 读取改写提交 `oid` 的信息的范围，打开编辑提交说明的对话框。
    pub(in crate::app) fn start_reword(&mut self, oid: String) {
        self.git_operate_then(t!("git-op-rebase-load").into(), move |git, root| {
            let plan = git.reword_plan(root, &oid)?;
            Ok((String::new(), Then::History(Box::new(Loaded::Reword(plan)))))
        });
    }

    /// 读取压缩日志里选中的提交 `oids`（新的在前）要重新应用的范围，打开编辑说明的对话框；
    /// 支持当前分支线性历史上的连续或非连续提交，非连续提交会自动重排到最早选中提交之后压缩。
    pub(in crate::app) fn start_squash_commits(&mut self, oids: Vec<String>) {
        if oids.is_empty() {
            return;
        }
        self.git_operate_then(t!("git-op-rebase-load").into(), move |git, root| {
            let mut plan = load_rewrite_plan(git, root, &oids)?;
            // 将选中的提交按原时间顺序排到最前面压缩，未选中的中间提交顺延其后保持 pick。
            let (mut chosen, rest): (Vec<_>, Vec<_>) = plan
                .commits
                .into_iter()
                .partition(|c| oids.contains(&c.oid));
            let count = chosen.len();
            chosen.extend(rest);
            plan.commits = chosen;
            let loaded = Loaded::Squash(plan, count);
            Ok((String::new(), Then::History(Box::new(loaded))))
        });
    }

    /// 读取删除单个提交 `oid` 要重新应用的范围，确认后删除。
    pub(in crate::app) fn start_drop_commit(&mut self, oid: String) {
        self.start_drop_commits(vec![oid]);
    }

    /// 读取删除选中的多个提交 `oids`（新的在前）要重新应用的范围，确认后删除。
    pub(in crate::app) fn start_drop_commits(&mut self, oids: Vec<String>) {
        if oids.is_empty() {
            return;
        }
        self.git_operate_then(t!("git-op-rebase-load").into(), move |git, root| {
            let plan = load_rewrite_plan(git, root, &oids)?;
            Ok((
                String::new(),
                Then::History(Box::new(Loaded::Drop(plan, oids))),
            ))
        });
    }

    /// 读取修正（`squash` 为假）或压缩到提交 `oid` 的范围，在提交卡片里写好说明。
    pub(in crate::app) fn start_commit_into(&mut self, oid: String, squash: bool) {
        self.git_operate_then(t!("git-op-rebase-load").into(), move |git, root| {
            let plan = git.rebase_plan(root, &oid)?;
            Ok((
                String::new(),
                Then::History(Box::new(Loaded::Into(plan, squash))),
            ))
        });
    }

    /// 读取推送到提交 `oid` 为止会送出的提交，打开推送对话框。
    pub(in crate::app) fn start_push_up_to(&mut self, oid: String) {
        let Some(intent) = self.push_intent() else {
            return;
        };
        self.git_operate_then(t!("git-op-rebase-load").into(), move |git, root| {
            git.on_branch(root, &oid)?;
            let preview = PushPreview::read(git, root, intent, PushSource::Commit(oid))?;
            let loaded = Loaded::PushUpTo(preview);
            Ok((String::new(), Then::History(Box::new(loaded))))
        });
    }

    /// 后台读好了 `loaded`。
    pub(super) fn history_loaded(&mut self, loaded: Loaded) {
        match loaded {
            Loaded::Reword(plan) => self.open_reword_dialog(plan),
            Loaded::Squash(plan, count) => self.open_squash_dialog(plan, count),
            Loaded::Drop(plan, oids)
                if plan.base.is_none() && plan.commits.iter().all(|c| oids.contains(&c.oid)) =>
            {
                self.notify(NoticeKind::Warning, t!("git-rebase-all-dropped"));
            }
            Loaded::Drop(plan, oids) => {
                self.confirm_log(LogConfirmed::DropCommit(Box::new(plan), oids))
            }
            Loaded::Into(plan, squash) => {
                let Some(target) = plan.commits.first() else {
                    return;
                };
                let word = if squash { "squash!" } else { "fixup!" };
                self.begin_commit_into(Autosquash {
                    oid: target.oid.clone(),
                    squash,
                    subject: format!("{word} {}", target.subject),
                    base: plan.base.clone(),
                    pushed: plan.pushed,
                });
            }
            Loaded::PushUpTo(preview) => self.open_push_dialog(preview),
        }
    }

    /// 提交了 `target` 的 `fixup!`、`squash!` 提交以后变基，把它并入目标。
    pub(in crate::app) fn run_autosquash(&mut self, target: Autosquash) {
        let what = match target.squash {
            true => t!("git-op-squash-into", commit = short(&target.oid)),
            false => t!("git-op-fixup", commit = short(&target.oid)),
        };
        self.git_operate_then(what, move |git, root| {
            let stopped = git.autosquash(root, &target.oid, target.base.as_deref())?;
            let then = match stopped {
                true => Then::Warn(t!("git-rebase-stopped").to_owned()),
                false => Then::Nothing,
            };
            Ok((String::new(), then))
        });
    }

    /// 删除 `plan` 中位于 `oids` 内的提交，其余提交按原顺序重新应用。
    pub(in crate::app) fn drop_commit(&mut self, plan: RebasePlan, oids: Vec<String>) {
        let steps: Vec<RebaseStep> = plan
            .commits
            .into_iter()
            .map(|commit| {
                let action = if oids.contains(&commit.oid) {
                    RebaseAction::Drop
                } else {
                    RebaseAction::Pick
                };
                RebaseStep {
                    oid: commit.oid,
                    action,
                    message: None,
                }
            })
            .collect();
        if steps.is_empty() || oids.is_empty() {
            return;
        }
        let what = if oids.len() == 1 {
            t!("git-op-drop-commit", commit = short(&oids[0]))
        } else {
            t!("git-op-drop-commits", count = oids.len())
        };
        let base = plan.base;
        self.git_operate_then(what, move |git, root| {
            let stopped = git.interactive_rebase(root, base.as_deref(), &steps)?;
            let then = match stopped {
                true => Then::Warn(t!("git-rebase-stopped").to_owned()),
                false => Then::Nothing,
            };
            Ok((String::new(), then))
        });
    }
}

/// 读取改写 `oids`（新的在前）所需的变基范围，并确认所有选中的提交都在当前分支线性历史中。
fn load_rewrite_plan(
    git: &winc_editor::git::Git,
    root: &std::path::Path,
    oids: &[String],
) -> Result<RebasePlan, String> {
    let oldest = oids
        .last()
        .ok_or_else(|| t!("git-rewrite-not-on-branch").to_owned())?;
    let plan = git.rebase_plan(root, oldest)?;
    if !oids
        .iter()
        .all(|oid| plan.commits.iter().any(|c| c.oid == *oid))
    {
        return Err(t!("git-rewrite-not-on-branch").to_owned());
    }
    Ok(plan)
}

/// 删除提交的确认框内容：（标题，说明，确认按钮的文字）。
pub(in crate::app) fn drop_prompt(
    plan: &RebasePlan,
    oids: &[String],
) -> (String, String, &'static str) {
    let multi = oids.len() > 1;
    let title = if multi {
        t!("git-drop-commits-confirm", count = oids.len())
    } else {
        let subject = plan.commits.first().map_or("", |c| c.subject.as_str());
        t!("git-drop-commit-confirm", subject = subject)
    };
    let mut detail = if multi {
        t!("git-drop-commits-confirm-detail")
    } else {
        t!("git-drop-commit-confirm-detail")
    }
    .to_owned();
    let later = plan.commits.len().saturating_sub(oids.len().max(1));
    if later > 0 {
        detail.push('\n');
        detail.push_str(&t!("git-drop-commit-confirm-later", count = later));
    }
    if plan.pushed > 0 {
        detail.push('\n');
        detail.push_str(if multi {
            t!("git-drop-commits-confirm-pushed")
        } else {
            t!("git-drop-commit-confirm-pushed")
        });
    }
    (title, detail, t!("git-drop-commit-confirm-button"))
}
