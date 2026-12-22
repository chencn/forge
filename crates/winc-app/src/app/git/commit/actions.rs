//! 提交和回滚：先保存要提交的文件、请用户确认回滚，在后台运行 git 并收下结果。

use std::sync::{Arc, PoisonError};

use crate::app::git::PushPreview;
use winc_editor::git::Synced;
use winc_i18n::t;

use super::picks::discarded_content;
use super::*;
use crate::app::NoticeKind;
use crate::app::git::branch::{Then, keep_changes, split_upstream};
use crate::app::lifecycle::notice::NoticeAction;
use winc_editor::git::{Branch, Git};

/// 回滚的目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RollbackTo {
    /// `HEAD`：放弃暂存区和工作区中的更改。
    Head,
    /// 暂存区：只放弃工作区中的更改。
    Index,
}

/// 分支行右端同步控件的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SyncState {
    /// 仓库没有配置远程。
    NoRemote,
    /// 这时不同步：不在分支上、有进行中的操作，或者在修改上一次提交。
    Hidden,
    /// 和上游一致。
    InSync,
    /// 分支还没有上游：发布到远程。
    Publish,
    /// 领先上游 `n` 个提交：推送。
    Push(u32),
    /// 落后上游 `n` 个提交：拉取。
    Pull(u32),
    /// 两边都有新提交：同步。
    Both {
        /// 领先的提交数。
        ahead: u32,
        /// 落后的提交数。
        behind: u32,
    },
}

/// 需要确认的推送（见 [`App::ask_push`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PushIntent {
    /// 把还没有上游的当前分支发布到这个远程，并设为上游。
    Publish(String),
    /// 把当前分支推送到上游。
    Push,
    /// 同步：拉取上游的新提交，再推送本地的提交。
    Sync,
}

/// 推送的源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PushSource {
    /// 当前分支（`HEAD`）。
    Head,
    /// 本地分支，不必是当前分支。
    Branch(String),
    /// 推送到这个提交为止（完整的提交号），目标是当前分支的上游。
    Commit(String),
}

impl PushSource {
    /// 写在 `git push` 里的源：`HEAD`、`refs/heads/<分支>` 或提交号。
    pub(crate) fn rev(&self) -> String {
        match self {
            PushSource::Head => "HEAD".to_owned(),
            PushSource::Branch(name) => format!("refs/heads/{name}"),
            PushSource::Commit(oid) => oid.clone(),
        }
    }
}

/// 推送的确认框里最多列出几个提交的标题：确认框不能滚动，一屏之内读得完；超出的写明个数，
/// 全部提交在「查看提交」打开的日志里。
pub(crate) const PUSH_PREVIEW: usize = 8;

/// 提交成功后按钮显示「✓ 已提交」的时长（取自调参）。
///
/// 短于状态栏提示的显示时长，足以让用户确认提交已完成。
pub(in crate::app) const COMMITTED_SHOWN: Duration = Duration::from_millis(1600);

impl App {
    /// 分支和上游的关系决定的同步控件状态。
    pub(crate) fn git_sync_state(&self) -> SyncState {
        let Some(status) = self.git.status.as_ref() else {
            return SyncState::Hidden;
        };
        if self.git.remotes.is_empty() {
            return SyncState::NoRemote;
        }
        let on_branch = matches!(status.head, Some(Head::Branch(_)));
        if !on_branch || status.operation.is_some() || self.git.commit.amend {
            return SyncState::Hidden;
        }
        // 分支列表还没读到时不知道有没有上游。
        if self.git.branches.is_empty() {
            return SyncState::Hidden;
        }
        if !self.has_upstream() {
            return SyncState::Publish;
        }
        match (status.ahead, status.behind) {
            (0, 0) => SyncState::InSync,
            (ahead, 0) => SyncState::Push(ahead),
            (0, behind) => SyncState::Pull(behind),
            (ahead, behind) => SyncState::Both { ahead, behind },
        }
    }

    /// 点击同步控件：有差异时同步，没有上游时发布，其余时候获取远程更新。
    ///
    /// 会推送的发布和同步先确认（[`App::ask_push`]）；只拉取时不确认。
    pub(in crate::app) fn git_sync(&mut self) {
        match self.git_sync_state() {
            SyncState::Publish => self.run_branch_command(MenuCommand::GitPush),
            SyncState::Push(_) | SyncState::Both { .. } => self.ask_push(PushIntent::Sync),
            SyncState::Pull(_) => self.run_git_sync(false),
            SyncState::NoRemote | SyncState::Hidden | SyncState::InSync => {
                self.run_branch_command(MenuCommand::GitFetch);
            }
        }
    }

    /// 在后台同步（[`winc_editor::git::Git::sync`]）；需要强制推送而 `force` 为假时转为询问。
    /// 确认强制推送以后，询问前一并提交了的其他仓库仍然推送出去。
    pub(in crate::app) fn run_git_sync(&mut self, force: bool) {
        let others = match force {
            true => std::mem::take(&mut self.git.commit.force_others),
            false => Vec::new(),
        };
        self.run_git_sync_with(others, force);
    }

    /// 同步当前分支，之后把一并提交了的其他仓库 `others` 推送出去（见 [`push_others`]）。
    /// 需要先确认强制推送时记下 `others`，确认以后再推（见 [`App::run_git_sync`]）。
    fn run_git_sync_with(&mut self, others: Vec<PathBuf>, force: bool) {
        self.git.commit.force_others = others.clone();
        let rebase = self.pull_mode();
        self.git_operate_then(t!("git-op-sync").into(), move |git, root| {
            let (synced, then) = keep_changes(git, root, t!("git-op-sync"), |git| {
                git.sync(root, force, rebase)
            })?;
            Ok(match synced {
                Synced::Done(summary) => {
                    push_others(git, &others)?;
                    (summary, then)
                }
                Synced::NeedsForce(count) => (String::new(), Then::ConfirmForcePush(count)),
            })
        });
    }

    /// 发布、推送或同步当前分支前用提示框确认，写明推到哪个远程仓库；配置项 `git.confirmPush`
    /// 为 `false`（提示框上勾选过「不再询问」）时不询问，直接执行。
    pub(in crate::app) fn ask_push(&mut self, intent: PushIntent) {
        if self.config.git_confirm_push == Some(false) {
            self.run_push(intent);
            return;
        }
        self.preview_push(intent);
    }

    /// 推送本地分支 `branch`：有上游时推到上游，没有时发布（见 `Git::push_branch`），确认与
    /// [`App::ask_push`] 相同。当前分支与提交视图「⋯」里的「推送」相同。
    pub(in crate::app) fn ask_push_branch(&mut self, branch: Branch) {
        if branch.current {
            self.run_branch_command(MenuCommand::GitPush);
            return;
        }
        let origin = self.git.remotes.iter().find(|r| *r == "origin");
        let Some(remote) = origin.or(self.git.remotes.first()).cloned() else {
            self.notify(NoticeKind::Warning, t!("git-push-no-remote"));
            return;
        };
        let (name, publish) = (branch.name, branch.upstream.is_none());
        if self.config.git_confirm_push == Some(false) {
            let what = t!("git-op-push-branch", name = name.as_str());
            self.git_operate(what, move |git, root| git.push_branch(root, &name, publish));
            return;
        }
        // 发布的远程按该分支的配置在后台选出；读不出时按 `origin` 或第一个远程确认。
        let intent = match publish {
            true => PushIntent::Publish(remote),
            false => PushIntent::Push,
        };
        let fallback = PushPreview::empty(intent, PushSource::Branch(name.clone()));
        self.preview_push_with(fallback, move |git, root| {
            PushPreview::read_branch(git, root, &name, publish)
        });
    }

    /// 「推送到…」：不论 `git.confirmPush`，都打开推送对话框选远程和目标分支。
    pub(in crate::app) fn push_to(&mut self) {
        if let Some(intent) = self.push_intent() {
            self.preview_push(intent);
        }
    }

    /// 在后台读出 `intent` 会送出的提交，读到以后确认（[`App::take_push_preview`]）。
    fn preview_push(&mut self, intent: PushIntent) {
        let fallback = PushPreview::empty(intent.clone(), PushSource::Head);
        self.preview_push_with(fallback, move |git, root| {
            PushPreview::read(git, root, intent, PushSource::Head)
        });
    }

    /// 在后台用 `read` 读出会送出的提交，读到以后确认（[`App::take_push_preview`]）；读不出时
    /// 仍按 `fallback` 确认，只是不列出提交。
    fn preview_push_with(
        &mut self,
        fallback: PushPreview,
        read: impl FnOnce(&Git, &Path) -> Result<PushPreview, String> + Send + 'static,
    ) {
        // 先在后台读出会送出的提交，读到以后再问（[`App::take_push_preview`]）：确认框里列出它们，
        // 推送之前看得到送出去的是什么。
        let slot = Arc::clone(&self.git.push_preview);
        let Some(root) = self.git.root.clone() else {
            return;
        };
        self.spawn_git(UserEvent::GitStatus, move |tool| {
            let read = (tool.ok()).and_then(|git| read(&git, &root).ok());
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(read.unwrap_or(fallback));
        });
        // 没有事件循环（测试中）时后台的工作已经就地做完：直接取用。
        self.take_push_preview();
    }

    /// 后台读到了会送出的提交：弹出确认框，说明后面列出这些提交的标题；超出的写明还有几个。
    ///
    /// 第二个按钮「查看提交」打开 Git 日志：送出的就是上游的标记上面的那些提交，点开能看各自
    /// 改了哪些文件。
    pub(in crate::app) fn take_push_preview(&mut self) {
        let preview = (self.git.push_preview.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let Some(preview) = preview else {
            return;
        };
        // 推送和发布用推送对话框：可以改远程和目标分支、一并推送标签。同步先拉取再推送，目标
        // 不能改，仍用提示框确认。
        if preview.intent != PushIntent::Sync {
            self.open_push_dialog(preview);
            return;
        }
        let PushPreview {
            intent,
            subjects,
            total,
            ..
        } = preview;
        let (message, mut detail, button) = self.sync_prompt();
        for subject in &subjects {
            detail.push_str("\n· ");
            detail.push_str(subject);
        }
        if total > subjects.len() {
            let more = total - subjects.len();
            detail.push('\n');
            detail.push_str(&t!("git-push-confirm-more", count = more));
        }
        let buttons = vec![
            AlertButton::new(&button),
            AlertButton::new(t!("git-push-confirm-review")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        let asked = Some((t!("common-dont-ask"), false));
        self.show_alert(
            &message,
            &detail,
            buttons,
            asked,
            move |choice, never| match choice {
                0 => Some(UserEvent::GitPushConfirmed(intent.clone(), never)),
                1 => Some(UserEvent::GitShowLog),
                _ => None,
            },
        );
    }

    /// 提示框中确认了 `intent`：勾选了「不再询问」（`never`）时写入配置，然后执行。
    pub(in crate::app) fn push_confirmed(&mut self, intent: PushIntent, never: bool) {
        if never {
            self.config.git_confirm_push = Some(false);
            self.save_config();
        }
        self.run_push(intent);
    }

    /// 推送对话框按了主按钮：把 `source` 推到 `remote` 的分支 `target`，`tags` 为真时一并推送
    /// 全部标签；勾选了「不再询问」（`never`）时写入配置。
    ///
    /// 推送当前分支、目标仍是打开时的 `defaults`、也不推送标签时与直接推送相同
    /// （[`App::run_push`]）；发布到分支时把目标设为上游。
    pub(in crate::app) fn submit_push(
        &mut self,
        intent: PushIntent,
        defaults: (String, String),
        (source, remote, target): (PushSource, String, String),
        tags: bool,
        never: bool,
    ) {
        if never {
            self.config.git_confirm_push = Some(false);
            self.save_config();
        }
        if source == PushSource::Head && !tags && (&remote, &target) == (&defaults.0, &defaults.1) {
            self.run_push(intent);
            return;
        }
        // 推到代码评审等完整引用名（`refs/for/<分支>`）时不设上游。
        let track = matches!(intent, PushIntent::Publish(_)) && !target.starts_with("refs/");
        // 同步改了目标或要一并推送标签：仍然先拉取（与同步相同），再按对话框推送，本地落后上游
        // 时推送才不会被拒绝。
        let sync = matches!(intent, PushIntent::Sync);
        let rebase = self.pull_mode();
        let what = match (&source, sync) {
            (_, true) => t!("git-op-sync").into(),
            (PushSource::Branch(name), false) => t!("git-op-push-branch", name = name.as_str()),
            (_, false) => t!("git-op-push").into(),
        };
        self.git_operate_then(what, move |git, root| {
            let then = match sync {
                true => keep_changes(git, root, t!("git-op-pull"), |git| git.pull(root, rebase))?.1,
                false => Then::Nothing,
            };
            let summary =
                git.push_to(root, (&source.rev(), &remote, &target), tags, track, None)?;
            Ok((summary, then))
        });
    }

    /// 拉取对话框按了主按钮：从 `remote` 的分支 `branch` 拉取到当前分支，`rebase` 为真时变基。
    pub(in crate::app) fn submit_pull(&mut self, (remote, branch): (String, String), rebase: bool) {
        let what = match rebase {
            true => t!("git-op-pull-rebase"),
            false => t!("git-op-pull"),
        };
        self.git_operate_then(what.into(), move |git, root| {
            keep_changes(git, root, what, |git| {
                git.pull_from(root, &remote, &branch, rebase)
            })
        });
    }

    /// 同步的确认框内容：（标题，说明，确认按钮的文字）。
    fn sync_prompt(&self) -> (String, String, String) {
        let current = self.git.branches.iter().find(|b| b.current && !b.remote);
        let upstream = current.and_then(|b| b.upstream.as_deref()).unwrap_or("");
        let (ahead, behind) = (self.git.status.as_ref()).map_or((0, 0), |s| (s.ahead, s.behind));
        // 拉取的来源写远程的地址；取不到地址时写远程名。
        let remote = split_upstream(upstream, &self.git.remotes).map_or(upstream, |(r, _)| r);
        let source = (self.git.remote_list.iter())
            .find(|r| r.name == remote)
            .map_or(remote, |r| r.url.as_str());
        // 推送的去向不是上游时另外写明。
        let detail = match (self.git.push_target.as_deref()).filter(|&to| to != upstream) {
            Some(to) => t!(
                "git-push-confirm-sync-detail-to",
                ahead = ahead,
                behind = behind,
                target = source,
                destination = to
            ),
            None => t!(
                "git-push-confirm-sync-detail",
                ahead = ahead,
                behind = behind,
                target = source
            ),
        };
        (
            t!("git-push-confirm-sync", upstream = upstream),
            detail,
            t!("git-push-confirm-sync-button").to_owned(),
        )
    }

    /// 执行确认过的 `intent`：发布推到确认时写明的远程。
    pub(in crate::app) fn run_push(&mut self, intent: PushIntent) {
        self.run_push_with(intent, Vec::new());
    }

    /// 按 `intent` 推送当前分支，之后把一并提交了的其他仓库 `others` 推送出去（见
    /// [`push_others`]）。
    fn run_push_with(&mut self, intent: PushIntent, others: Vec<PathBuf>) {
        match intent {
            PushIntent::Publish(remote) => {
                self.git_operate(t!("git-op-push").into(), move |git, root| {
                    let summary = git.publish(root, &remote)?;
                    push_others(git, &others).map(|()| summary)
                });
            }
            PushIntent::Push => self.git_operate(t!("git-op-push").into(), move |git, root| {
                let summary = git.push(root, true)?;
                push_others(git, &others).map(|()| summary)
            }),
            PushIntent::Sync => self.run_git_sync_with(others, false),
        }
    }

    /// 同步需要强制推送：用提示框询问，确认后才替换上游的 `count` 个提交。
    pub(in crate::app) fn confirm_force_push(&mut self, count: usize) {
        let branch = (self.git.branches.iter())
            .find(|b| b.current)
            .map_or("HEAD", |b| b.name.as_str());
        let message = t!("git-force-push-confirm", branch = branch);
        let detail = t!("git-force-push-confirm-detail", count = count);
        let button = t!("git-force-push-confirm-button");
        self.show_confirm(&message, &detail, button, |ok| {
            ok.then_some(UserEvent::GitForcePush)
        });
    }

    /// 提交并推送：可以提交时用提示框询问，写明提交多少文件、推到哪个分支；不能提交时由提交的入口
    /// 说明原因。
    pub(in crate::app) fn confirm_commit_and_push(&mut self) {
        self.confirm_commit_then(false);
    }

    /// 提交并同步：可以提交时用提示框询问，写明提交多少文件、在哪个分支上同步；不能提交时由提交的
    /// 入口说明原因。
    pub(in crate::app) fn confirm_commit_and_sync(&mut self) {
        self.confirm_commit_then(true);
    }

    /// 「提交并推送」（`sync` 为假）或「提交并同步」的询问。
    fn confirm_commit_then(&mut self, sync: bool) {
        let ready = !self.git.commit.busy
            && (self.git.status.as_ref())
                .is_some_and(|status| self.commit_blocker(status).is_none());
        if !ready {
            self.git_commit_then(sync);
            return;
        }
        let branch = self
            .git
            .branches
            .iter()
            .find(|b| b.current)
            .map(|b| b.name.clone());
        let count = self.commit_scope().map(|scope| match scope {
            CommitScope::Staged(count) | CommitScope::All(count) => count,
            CommitScope::Nothing => 0,
        });
        // 说明里写明了要暂存全部更改时，确认以后不再另行询问。
        let stages = branch.is_some() && matches!(self.commit_scope(), Some(CommitScope::All(_)));
        let detail = match (count, branch) {
            (Some(count), Some(branch)) => {
                let branch = branch.as_str();
                match (stages, sync) {
                    (false, false) => t!(
                        "git-commit-push-confirm-scope",
                        count = count,
                        branch = branch
                    ),
                    (false, true) => t!(
                        "git-commit-sync-confirm-scope",
                        count = count,
                        branch = branch
                    ),
                    (true, false) => t!(
                        "git-commit-push-confirm-all",
                        count = count,
                        branch = branch
                    ),
                    (true, true) => t!(
                        "git-commit-sync-confirm-all",
                        count = count,
                        branch = branch
                    ),
                }
            }
            _ if sync => t!("git-commit-sync-confirm-detail").to_owned(),
            _ => t!("git-commit-push-confirm-detail").to_owned(),
        };
        // 一并提交的其他仓库也会推送出去：写明是哪几个。
        let others = self.other_commit_names();
        let detail = match others.is_empty() {
            true => detail,
            false => {
                let names = others.join(t!("common-list-separator"));
                let extra = t!(
                    "git-commit-push-others",
                    count = others.len(),
                    names = names
                );
                format!("{detail}\n{extra}")
            }
        };
        let (message, button) = match sync {
            false => (
                t!("git-commit-push-confirm"),
                t!("git-commit-push-confirm-button"),
            ),
            true => (
                t!("git-commit-sync-confirm"),
                t!("git-commit-sync-confirm-button"),
            ),
        };
        let buttons = vec![
            AlertButton::new(button),
            AlertButton::cancel(t!("common-cancel")),
        ];
        self.show_alert(message, &detail, buttons, None, move |choice, _| {
            (choice == 0).then_some(match sync {
                false => UserEvent::GitCommitAndPush(stages),
                true => UserEvent::GitCommitAndSync(stages),
            })
        });
    }

    /// 提交暂存区的内容；没有暂存任何内容时先暂存全部更改（见 [`App::stage_all_first`]）。
    ///
    /// 没写提交信息、没有可以提交的内容时在状态栏说明，不提交。冲突已解决（不再有冲突标记）的
    /// 文件随提交加入暂存区。
    pub(in crate::app) fn git_commit(&mut self) {
        // 这是一次新的、不推送的提交；已有提交在进行或等待时不改它的意图。
        if !self.git.commit.pending() {
            self.git.commit.drop_push_intent();
        }
        self.git_commit_resumed();
    }

    /// 开始或继续进行提交（暂存写完、整理或检查做完之后），「提交以后推送」的意图保留；
    /// 提交没有开始、也没有在等待时放弃该意图。
    pub(super) fn git_commit_resumed(&mut self) {
        self.commit_attempt();
        if !self.git.commit.pending() {
            self.git.commit.drop_push_intent();
        }
    }

    /// [`App::git_commit`] 的一次尝试：返回时提交已在后台进行、在等暂存写完，或没有开始。
    fn commit_attempt(&mut self) {
        if self.git.commit.busy {
            return;
        }
        // 暂存的操作尚未写完：写完后再提交，提交的才是界面上显示的内容。
        if self.git.commit.staging_active() || self.git.commit.other_staging_active() {
            self.git.commit.commit_queued = true;
            return;
        }
        if self.stage_all_first() {
            return;
        }
        // 提交前先格式化、再检查新增的 TODO：都在后台进行，做完再随后提交（见
        // `App::reformatted`、`App::todo_checked`）。
        if self.reformat_first() || self.check_todo_first() {
            return;
        }
        if !self.git.commit.staging() {
            return self.git_commit_picked();
        }
        let message = self.git.commit.commit_message();
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let rebasing = status.operation == Some(Operation::Rebase);
        if self.git.commit.message_unwritten() && !rebasing {
            self.flash(t!("git-commit-message-required"));
            self.set_focus(Focus::CommitMessage);
            return;
        }
        let amend = self.git.commit.amend;
        let scope = CommitScope::of(status);
        // 修改上次提交、合并或变基暂停时只动当前仓库。
        let held = amend || status.operation.is_some();
        let others = if held {
            Vec::new()
        } else {
            self.other_staged_roots()
        };
        let conflicted: Vec<PathBuf> = (status.entries.iter())
            .filter(|e| e.conflicted())
            .map(|e| e.path.clone())
            .collect();
        let own = held || !conflicted.is_empty() || matches!(scope, CommitScope::Staged(_));
        if !own && others.is_empty() {
            self.flash(t!("git-commit-nothing-staged"));
            return;
        }
        // 冲突的文件先保存：下面检查的是磁盘上的内容。
        if !self.save_dirty_documents(&conflicted) {
            return;
        }
        // 仍有冲突标记的文件不能提交，否则 `git add` 将其视为已解决，标记和两侧内容会一并进入
        // 提交；这里读取刚保存的磁盘内容，使编辑器刚移除标记、状态尚未刷新时的结果也正确。
        let unresolved = (conflicted.iter())
            .filter(|path| winc_editor::git::merge::file_has_conflicts(path))
            .count();
        if unresolved > 0 {
            self.flash(t!("git-commit-unresolved-conflicts", count = unresolved));
            return;
        }
        // 变基停下来时：解决了的文件标记为已解决，继续变基（git 用原来的提交信息）。
        if rebasing {
            self.git_operate(t!("git-op-continue-rebase").to_owned(), move |git, root| {
                if !conflicted.is_empty() {
                    git.stage(root, &conflicted)?;
                }
                git.continue_operation(root, Operation::Rebase)
            });
            return;
        }
        let options = winc_editor::git::CommitOptions {
            amend,
            sign_off: self.commit_signs_off(),
            no_verify: self.git.commit.no_verify,
        };
        let committed: Vec<PathBuf> = others.iter().map(|(root, _)| root.clone()).collect();
        self.git.commit.others_left = self.others_left(&committed);
        self.git.commit.committed_with = committed;
        let sender = self.git.commit.results.0.clone();
        self.git.commit.busy = true;
        self.git.commit.stage_all = StageAll::Unasked;
        self.run_git_job(move |git, root| {
            // 先提交当前仓库，再依次提交其他仓库暂存的内容；其中一个失败就停下，已经提交的保留。
            let result = git.and_then(|git| {
                let mut done = CommittedIn::default();
                if own {
                    if !conflicted.is_empty() {
                        git.stage(root, &conflicted)?;
                    }
                    done.add(root, git.commit_with(root, &message, options)?);
                }
                for (other, sign_off) in &others {
                    let options = winc_editor::git::CommitOptions {
                        amend: false,
                        sign_off: *sign_off,
                        ..options
                    };
                    let oid = git.commit_with(other, &message, options);
                    done.add(other, oid.map_err(|error| done.failed(other, &error))?);
                }
                Ok(done.first.unwrap_or_default())
            });
            let _ = sender.send(Outcome::Committed(result, message, root.to_path_buf()));
        });
    }

    /// 保存 `paths` 里在编辑器中开着、还没保存的文档，返回是否全部保存成功。
    ///
    /// 有一个保存失败就停下；失败的原因保存时已经说明了。
    pub(in crate::app) fn save_dirty_documents(&mut self, paths: &[PathBuf]) -> bool {
        for path in paths {
            let canonical = self.editor.document_path(path);
            let dirty = self
                .editor
                .documents
                .iter()
                .find(|d| d.path.as_deref() == Some(canonical.as_path()) && d.is_dirty())
                .map(|d| d.id);
            if let Some(id) = dirty
                && !self.write_document(id, None, true)
            {
                return false;
            }
        }
        true
    }

    /// 确认后中止进行中的合并、变基等操作。
    ///
    /// 中止会丢弃已部分解决的冲突，因此须先确认。
    pub(super) fn confirm_abort(&mut self) {
        let Some(operation) = self.git.status.as_ref().and_then(|s| s.operation) else {
            return;
        };
        let label = operation.label();
        let message = t!("git-abort-confirm", operation = label);
        if self.window.handle.is_some() {
            let detail = t!("git-abort-confirm-detail");
            let button = t!("git-abort-confirm-button", operation = label);
            self.show_confirm(&message, detail, &button, move |ok| {
                ok.then_some(UserEvent::GitAbort)
            });
            return;
        }
        // 没有窗口（测试中）时直接中止。
        self.run_branch_command(crate::app::input::context_menu::MenuCommand::GitAbort);
    }

    /// 确认后跳过变基、拣选等操作停着的这个提交。
    ///
    /// 跳过会丢弃这个提交的更改和为它解决到一半的冲突，因此须先确认。
    pub(super) fn confirm_skip(&mut self) {
        let operation = self.git.status.as_ref().and_then(|s| s.operation);
        if operation.is_none_or(|operation| operation == Operation::Merge) {
            return;
        }
        if self.window.handle.is_some() {
            let message = t!("git-skip-confirm");
            let detail = t!("git-skip-confirm-detail");
            let button = t!("git-skip-confirm-button");
            self.show_confirm(message, detail, button, move |ok| {
                ok.then_some(UserEvent::GitSkip)
            });
            return;
        }
        // 没有窗口（测试中）时直接跳过。
        self.run_branch_command(crate::app::input::context_menu::MenuCommand::GitSkip);
    }

    /// 确认后回滚组 `group` 的全部文件（暂存区视图中回滚到暂存区，见
    /// [`App::confirm_commit_rollback`]）。
    pub(super) fn ask_rollback(&mut self, group: CommitGroup) {
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let root = self.git.root.as_deref();
        let paths: Vec<PathBuf> = status
            .entries
            .iter()
            .filter(|e| self.git.commit.group_holds(root, group, e))
            .map(|e| e.path.clone())
            .collect();
        if !paths.is_empty() {
            self.confirm_commit_rollback(paths);
        }
    }

    /// 读取仓库 `root` 的状态：当前仓库读 `GitState::status`，其他仓库读最近一次读到的状态；
    /// 还没有读到时返回 `None`。
    pub(in crate::app) fn status_in<R>(
        &self,
        root: &Path,
        read: impl FnOnce(&Status) -> R,
    ) -> Option<R> {
        if self.git.root.as_deref() == Some(root) {
            return self.git.status.as_ref().map(read);
        }
        let summaries = (self.git.summaries.lock()).unwrap_or_else(PoisonError::into_inner);
        summaries.get(root).map(read)
    }

    /// 确认后回滚 `paths`：都在第一项所在的仓库中，可以不是当前仓库。
    ///
    /// 暂存区视图中回滚到暂存区，略过没有未暂存更改的文件；只选了冲突的文件时回滚到 `HEAD`，冲突的
    /// 文件在暂存区中没有可还原的版本。勾选式下回滚到 `HEAD`。
    pub(in crate::app) fn confirm_commit_rollback(&mut self, paths: Vec<PathBuf>) {
        if !self.git.commit.staging() {
            self.confirm_rollback(paths);
            return;
        }
        let Some((root, _)) = paths.first().and_then(|path| self.repo_of(path)) else {
            return;
        };
        let pick = |status: &Status| {
            let paths_where = |keep: fn(&Entry) -> bool| -> Vec<PathBuf> {
                (status.entries.iter())
                    .filter(|e| keep(e) && paths.contains(&e.path))
                    .map(|e| e.path.clone())
                    .collect()
            };
            let unstaged = paths_where(|e| e.unstaged.is_some() && !e.conflicted());
            (unstaged, paths_where(Entry::conflicted))
        };
        let (unstaged, conflicts) = self.status_in(&root, pick).unwrap_or_default();
        if unstaged.is_empty() && !conflicts.is_empty() {
            self.confirm_rollback(conflicts);
            return;
        }
        if unstaged.is_empty() {
            self.flash(t!("git-rollback-nothing-unstaged"));
            return;
        }
        self.confirm_rollback_to(unstaged, RollbackTo::Index);
    }

    /// 确认后把 `paths` 回滚到 `HEAD`。
    fn confirm_rollback(&mut self, paths: Vec<PathBuf>) {
        self.confirm_rollback_to(paths, RollbackTo::Head);
    }

    /// 确认后把 `paths` 回滚到 `to`。
    fn confirm_rollback_to(&mut self, paths: Vec<PathBuf>, to: RollbackTo) {
        let message = rollback_message(&paths);
        if self.window.handle.is_some() {
            // 远端主机上没有废纸篓：未跟踪的文件直接删除。
            let remote = paths.iter().any(|path| winc_backend::is_remote(path));
            let detail = match (to, remote) {
                (RollbackTo::Head, false) => t!("git-rollback-confirm-detail"),
                (RollbackTo::Head, true) => t!("git-rollback-confirm-detail-remote"),
                (RollbackTo::Index, false) => t!("git-rollback-confirm-detail-index"),
                (RollbackTo::Index, true) => t!("git-rollback-confirm-detail-index-remote"),
            };
            let button = t!("git-rollback-confirm-button");
            self.show_confirm(&message, detail, button, move |ok| {
                ok.then(|| UserEvent::GitRollback(paths.clone(), to))
            });
            return;
        }
        // 没有窗口（测试中）时直接回滚。
        self.git_rollback(paths, to);
    }

    /// 确认后放弃变更列表中当前仓库勾上的更改：只勾上一部分改动的文件只放弃勾上的改动。
    pub(super) fn confirm_discard_checked(&mut self) {
        let paths: Vec<PathBuf> = (self.checked_rollback_entries())
            .map(|entry| entry.path.clone())
            .collect();
        if paths.is_empty() {
            return;
        }
        if self.window.handle.is_some() {
            let message = rollback_message(&paths);
            let detail = match paths.iter().any(|path| winc_backend::is_remote(path)) {
                false => t!("git-discard-checked-detail"),
                true => t!("git-discard-checked-detail-remote"),
            };
            let button = t!("git-rollback-confirm-button");
            self.show_confirm(&message, detail, button, move |ok| {
                ok.then(|| UserEvent::GitDiscardChecked(paths.clone()))
            });
            return;
        }
        // 没有窗口（测试中）时直接放弃。
        self.git_discard_checked(paths);
    }

    /// 放弃 `paths` 中仍然勾上的更改：整个勾上的文件回滚到 `HEAD`，只勾上一部分改动的文件只
    /// 放弃勾上的改动（见 [`discarded_content`]）。
    pub(in crate::app) fn git_discard_checked(&mut self, paths: Vec<PathBuf>) {
        if self.git.commit.staging() {
            return;
        }
        let (mut whole, mut partial) = (Vec::new(), Vec::new());
        for entry in self.checked_rollback_entries() {
            if !paths.contains(&entry.path) {
                continue;
            }
            match self.git.commit.picks.skips(&entry.path) {
                [] => whole.push(entry.path.clone()),
                skipped => partial.push((entry.path.clone(), skipped.to_vec())),
            }
        }
        self.rollback_files(whole, partial, RollbackTo::Head);
    }

    /// 把 `paths` 回滚到 `to`，未跟踪的文件移到废纸篓。各项都在第一项所在的仓库中，可以不是
    /// 当前仓库。
    ///
    /// 回滚到 `HEAD` 时，新加入版本管理的文件从暂存区移除并移到废纸篓。已打开的文档由目录监视
    /// 重新读取。
    pub(in crate::app) fn git_rollback(&mut self, paths: Vec<PathBuf>, to: RollbackTo) {
        self.rollback_files(paths, Vec::new(), to);
    }

    /// 同 [`App::git_rollback`]，另外把 `partial` 中的文件改为放弃勾上的改动之后的内容（见
    /// [`discarded_content`]）；`partial` 与 `paths` 在同一个仓库中。这些文件留下的都是勾掉的
    /// 改动，成功后取消勾选。
    fn rollback_files(
        &mut self,
        paths: Vec<PathBuf>,
        partial: Vec<(PathBuf, Vec<Skip>)>,
        to: RollbackTo,
    ) {
        let first = paths.first().or(partial.first().map(|(path, _)| path));
        let Some((root, _)) = first.and_then(|path| self.repo_of(path)) else {
            return;
        };
        let sort = |status: &Status| {
            let (mut restore, mut added, mut trash) = (Vec::new(), Vec::new(), Vec::new());
            for entry in status.entries.iter().filter(|e| paths.contains(&e.path)) {
                if entry.untracked() {
                    trash.push(entry.path.clone());
                } else if to == RollbackTo::Index {
                    restore.push(entry.path.clone());
                } else if entry.staged == Some(winc_editor::git::Change::Added) {
                    added.push(entry.path.clone());
                    trash.push(entry.path.clone());
                } else {
                    restore.push(entry.path.clone());
                    restore.extend(entry.from.clone());
                }
            }
            (restore, added, trash)
        };
        let Some((restore, added, trash)) = self.status_in(&root, sort) else {
            return;
        };
        let current = self.git.root.as_deref() == Some(root.as_path());
        let count = paths.len() + partial.len();
        // 本机的文件在界面线程上移到废纸篓（和文件树的删除同一个入口）；远端主机上的文件在后台
        // 直接删除，删完后再刷新一次状态。git 在后台。
        if let Some(first) = trash.first().cloned() {
            let (to_trash, remote) = (self.trash, winc_backend::is_remote(&first));
            let remove = move || crate::system::trash_many(trash, to_trash);
            self.file_work(&first, remove, move |app, results| {
                for (path, result) in results {
                    if let Err(e) = result {
                        let (name, error) = (winc_editor::display_name(&path), e.to_string());
                        app.notify(
                            NoticeKind::Error,
                            t!("git-rollback-file-failed", name = name, error = error),
                        );
                    }
                }
                if remote {
                    app.git_refresh();
                    app.git_read_summaries();
                }
            });
        }
        if restore.is_empty() && added.is_empty() && partial.is_empty() {
            self.flash(t!("git-rollback-done", count = count));
            match current {
                true => self.git_refresh(),
                false => self.git_read_summaries(),
            }
            return;
        }
        let sender = self.git.commit.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.git.commit.busy |= current;
        let unchecked: Vec<PathBuf> = partial.iter().map(|(path, _)| path.clone()).collect();
        self.spawn_git(UserEvent::GitCommit, move |tool| {
            let result = tool.as_ref().map_err(unusable).and_then(|git| {
                match to {
                    RollbackTo::Head => git.rollback(&root, &restore, &added)?,
                    RollbackTo::Index => git.discard_unstaged(&root, &restore)?,
                }
                for (path, skipped) in &partial {
                    let content = discarded_content(git, &root, path, skipped, indent_heuristic)?;
                    // 留下的改动只在这个文件里：写入中途失败时不能只剩部分内容。
                    let options = winc_backend::fs::SaveOptions {
                        in_memory: true,
                        ..Default::default()
                    };
                    let write = |out: &mut dyn std::io::Write| out.write_all(&content);
                    winc_backend::fs::save(path, &options, write)
                        .map_err(|e| format!("{}: {e}", winc_editor::display_name(path)))?;
                }
                Ok(count)
            });
            let _ = sender.send(Outcome::RolledBack(result, root, unchecked));
        });
    }

    /// 收下后台交回来的提交、回滚结果和上一次提交的信息。
    pub(in crate::app) fn poll_commit(&mut self) {
        while let Ok(outcome) = self.git.commit.results.1.try_recv() {
            match outcome {
                Outcome::PeekFiles(request, oid, name, files) => {
                    self.peek_files_arrived(request, oid, name, files);
                }
                Outcome::PeekDiff(request, title, view) => {
                    self.peek_diff_arrived(request, title, view);
                }
                Outcome::History(outcome) => self.history_arrived(outcome),
                Outcome::LastMessage(message) => {
                    // 等结果的时候用户已经关闭了「修改上一次提交」，就不填。
                    if self.git.commit.amend {
                        self.git.commit.message.set_text(&message);
                        self.git.commit.message.set_caret(message.len(), false);
                    }
                }
                Outcome::Committed(result, message, root) => {
                    // 提交的时候已经换到了别的仓库：只说一声结果，不推送（会推到现在这个仓库）、
                    // 也不动现在这个仓库的提交视图（换的时候已经清过，见 `reset_commit_view`）。
                    if self.git.root.as_deref() != Some(root.as_path()) {
                        let name = winc_editor::display_name(&root);
                        match result {
                            Ok(oid) => self.flash(t!("git-commit-done-in", name = name, oid = oid)),
                            Err(e) => {
                                let message = t!("git-commit-failed-in", name = name, error = e);
                                let action = self.git_trust_action(Some(&root));
                                let action = action.unwrap_or(NoticeAction::GitOutput);
                                self.notify_with(NoticeKind::Error, message, action);
                            }
                        }
                        continue;
                    }
                    self.git.commit.busy = false;
                    match result {
                        Ok(oid) => {
                            // 一并提交了的其他仓库：清掉它们的勾选，重读状态。没有一并提交的勾选
                            // 留着，并说明一声。
                            let others = self.git.commit.committed_with.clone();
                            let left = std::mem::take(&mut self.git.commit.others_left);
                            if !others.is_empty() {
                                self.clear_committed_checks();
                                self.git_read_summaries();
                            }
                            // 提交期间用户又改了信息，就留着改过的，不清空。
                            self.remember_commit_message(&message);
                            if self.git.commit.commit_message() == message {
                                self.git.commit.message.remember();
                                self.git.commit.message.set_text("");
                            }
                            self.git.commit.template_used();
                            let subject = message.lines().next().unwrap_or_default();
                            // 「提交并推送」「提交并同步」已经确认过，推送、同步不再询问。没有上游
                            // 时同步无从谈起，与推送一样发布到远程。
                            let sync = std::mem::take(&mut self.git.commit.sync_after);
                            if std::mem::take(&mut self.git.commit.push_after)
                                && let Some(intent) = self.push_intent()
                            {
                                match (sync, intent) {
                                    (true, PushIntent::Push) => {
                                        self.run_git_sync_with(others, false)
                                    }
                                    (_, intent) => self.run_push_with(intent, others),
                                }
                            }
                            // 勾上的都提交了：清理本次提交的路径，保留其他变更列表的未勾选状态。
                            let committed = std::mem::take(&mut self.git.commit.committed_paths);
                            if !self.git.commit.staging() {
                                if self.git.commit.prune_changelist_paths(&root, &committed) {
                                    self.persist_changelists(&root);
                                }
                                self.git.commit.restore_picks_for(&root);
                            } else {
                                self.git.commit.reset_checks();
                            }
                            self.git.commit.amend = false;
                            self.finish_commit_into(&message);
                            self.git.commit.no_verify = false;
                            self.git.commit.draft = None;
                            if left > 0 {
                                self.notify(
                                    NoticeKind::Warning,
                                    t!("git-commit-others-left", count = left),
                                );
                            } else {
                                self.flash(t!("git-commit-done", oid = &oid, subject = subject));
                            }
                            let short: String = oid.chars().take(7).collect();
                            self.git.commit.committed =
                                Some((short, Instant::now() + COMMITTED_SHOWN));
                        }
                        Err(e) => {
                            self.git.commit.committed_paths.clear();
                            self.git.commit.drop_push_intent();
                            self.git.commit.committed_with.clear();
                            self.git.commit.others_left = 0;
                            let action = self.git_trust_action(Some(&root));
                            let action = action.unwrap_or(NoticeAction::GitOutput);
                            self.notify_with(
                                NoticeKind::Error,
                                t!("git-commit-failed", error = e),
                                action,
                            );
                            // 失败前可能已经提交了其他仓库：重读它们的状态。
                            if self.commit_shows_others() {
                                self.git_read_summaries();
                            }
                        }
                    }
                    self.git_refresh();
                }
                Outcome::Staged(result, root) => self.staging_finished(result, &root),
                Outcome::OtherStaged(result) => self.other_staging_finished(result),
                Outcome::TodoChecked(count, root) => self.todo_checked(count, &root),
                Outcome::Generated(id, result) => self.generated(id, result),
                Outcome::Reformatted(count, failed, tasks, root) => {
                    self.reformatted(count, failed, &tasks, &root);
                }
                Outcome::IndexText(root, path, version, text) => {
                    self.index_text_arrived(&root, path, version, text);
                }
                Outcome::Last(last, root) => {
                    let oid = self.git.status.as_ref().and_then(|s| s.oid.as_ref());
                    if self.git.root.as_deref() == Some(root.as_path())
                        && last.as_ref().map(|l| &l.oid) == oid
                    {
                        self.git.commit.last = last;
                    }
                }
                Outcome::Undone(result, last, root) => {
                    let name = winc_editor::display_name(&root);
                    let here = self.git.root.as_deref() == Some(root.as_path());
                    let tag: String = last.oid.chars().take(7).collect();
                    match result {
                        Ok(()) if here => {
                            if self.git.commit.message_unwritten() {
                                self.git.commit.message.set_text(&last.message);
                                let end = last.message.len();
                                self.git.commit.message.set_caret(end, false);
                            }
                            self.flash(t!("git-undo-commit-done", oid = tag));
                        }
                        Ok(()) => self.flash(t!("git-undo-commit-done-in", name = name, oid = tag)),
                        Err(e) => {
                            self.git.commit.last_for = None;
                            self.notify(NoticeKind::Error, t!("git-undo-commit-failed", error = e));
                        }
                    }
                    if here {
                        self.git_refresh();
                    }
                }
                Outcome::RolledBack(result, root, unchecked) => {
                    if self.git.root.as_deref() != Some(root.as_path()) {
                        // 另一个仓库：重读该仓库的状态，打开着的文档由目录监视重新读取。
                        self.git_read_summaries();
                        let name = winc_editor::display_name(&root);
                        match result {
                            Ok(count) => {
                                self.flash(t!("git-rollback-done-in", name = name, count = count))
                            }
                            Err(e) => self.notify(
                                NoticeKind::Error,
                                t!("git-rollback-failed-in", name = name, error = e),
                            ),
                        }
                        continue;
                    }
                    self.git.commit.busy = false;
                    match result {
                        Ok(count) => {
                            for path in &unchecked {
                                self.git.commit.picks.set(path, false);
                            }
                            self.flash(t!("git-rollback-done", count = count));
                        }
                        Err(e) => {
                            self.notify(NoticeKind::Error, t!("git-rollback-failed", error = e))
                        }
                    }
                    // 重新读打开着的文档，顺带刷新仓库状态。
                    self.check_disk();
                }
            }
        }
        self.request_redraw();
    }

    /// 换了仓库：提交视图回到初始的样子（写了一半的信息、「修改上一次提交」、勾选、正在提交都是
    /// 旧仓库的）；列表的显示方式（平铺、收起的分组）保留，旧仓库尚未交回的结果仍然收下。
    pub(in crate::app::git) fn reset_commit_view(&mut self) {
        let old = std::mem::take(&mut self.git.commit);
        self.git.commit.results = old.results;
        // 查看储藏、提交的请求序号延续下去：此前仓库仍在进行的请求结束时按序号丢弃。
        self.git.commit.peek_request = old.peek_request;
        self.git.commit.flat = old.flat;
        self.git.commit.sort = old.sort;
        self.git.commit.staging = old.staging;
        self.git.commit.other_checked = old.other_checked;
        self.git.commit.other_skipped = old.other_skipped;
        self.git.commit.other_heads = old.other_heads;
        self.git.commit.other_folds = old.other_folds;
        // 写入其他仓库暂存区的操作按仓库的路径进行，与当前是哪个仓库无关：换仓库时继续做完，
        // 界面上已经按做完的结果显示了。
        self.git.commit.other_stage_queue = old.other_stage_queue;
        self.git.commit.other_stage_running = old.other_stage_running;
        self.git.commit.collapsed = old.collapsed;
        self.git.commit.drafts = old.drafts;
        self.git.commit.generating = old.generating.carried();
        // 保留底部各组的展开状态和高度、卡片和「上一次提交」的显示比例：切换仓库后从原状态过渡。
        self.git.commit.quiet_open = old.quiet_open;
        self.git.commit.stashes = Drawer {
            motion: None,
            ..old.stashes
        };
        self.git.commit.worktrees = Drawer {
            motion: None,
            ..old.worktrees
        };
        self.git.commit.history = old.history.switched();
        self.git.commit.card = old.card;
        self.git.commit.undo = old.undo;
        self.git.commit.undo_drawn = old.undo_drawn;
        self.git.commit.sections_known = old.sections_known;
    }

    /// 在后台对打开的仓库做一件提交视图的事（提交、回滚），做完以 [`UserEvent::GitCommit`] 收
    /// 结果（[`App::spawn_git`]）；找不到 git 时 `work` 收到原因。
    pub(super) fn run_git_job(
        &mut self,
        work: impl FnOnce(Result<&Git, String>, &Path) + Send + 'static,
    ) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        self.spawn_git(UserEvent::GitCommit, move |tool| {
            work(tool.as_ref().map_err(unusable), &root);
        });
    }
}

/// 回滚确认框的标题：只有一个文件时写出文件名，否则写出个数。
fn rollback_message(paths: &[PathBuf]) -> String {
    match paths {
        [one] => {
            let name = winc_editor::display_name(one);
            t!("git-rollback-confirm-one", name = name)
        }
        many => t!("git-rollback-confirm-many", count = many.len()),
    }
}

/// 「提交并推送」「提交并同步」时把一并提交了的其他仓库 `others` 的当前分支依次推到各自的
/// 上游，没有上游时发布。只推送、不拉取。当前仓库这时已经推送了：一个仓库失败不影响其余的，
/// 最后的说明写明当前仓库已推送、哪些仓库失败及原因，由用户到那些仓库同步。
fn push_others(git: &Git, others: &[PathBuf]) -> Result<(), String> {
    let mut failed = Vec::new();
    for other in others {
        let upstream = [
            "rev-parse",
            "--abbrev-ref",
            "--symbolic-full-name",
            "@{upstream}",
        ];
        let tracked = git.operate(other, &upstream).is_ok();
        if let Err(error) = git.push(other, tracked) {
            failed.push(format!("{}: {error}", winc_editor::display_name(other)));
        }
    }
    if !failed.is_empty() {
        let failed = failed.join(t!("common-list-separator"));
        return Err(t!("git-push-others-failed", failed = failed));
    }
    Ok(())
}

/// 一次提交依次写入几个仓库时，已经提交了的：失败时的说明里写明哪些仓库已经提交，用户不会
/// 以为什么都没发生。
#[derive(Default)]
pub(super) struct CommittedIn {
    /// 第一个新提交的提交号。
    pub first: Option<String>,
    /// 已经提交了的仓库的名字。
    names: Vec<String>,
}

impl CommittedIn {
    /// 记下仓库 `root` 已经提交，新提交号是 `oid`。
    pub fn add(&mut self, root: &Path, oid: String) {
        self.first.get_or_insert(oid);
        self.names
            .push(winc_editor::display_name(root).into_owned());
    }

    /// 仓库 `root` 提交失败（原因 `error`）时的说明：写明是哪个仓库，前面已经提交了的一并写出。
    pub fn failed(&self, root: &Path, error: &str) -> String {
        let name = winc_editor::display_name(root);
        if self.names.is_empty() {
            return format!("{name}: {error}");
        }
        let done = self.names.join(t!("common-list-separator"));
        t!(
            "git-commit-partial",
            done = done,
            name = name,
            error = error
        )
    }
}

#[cfg(test)]
mod tests;
