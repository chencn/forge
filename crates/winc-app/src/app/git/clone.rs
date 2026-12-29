//! 克隆仓库：对话框中的地址、名称和位置，目标目录的检查，克隆的进度与取消。
//!
//! 目标目录是否可用由后台线程检查（远端的目录要经过网络），界面线程只读检查的结果；结果尚未
//! 取到时按可用处理，不可用时由 `git clone` 报告。

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use winc_editor::format::Cancel;
use winc_editor::git::{repository_dir_name, valid_dir_name};
use winc_i18n::t;

use super::branch::Then;
use super::form::{FormKind, FormPlan};
use crate::app::{App, TextField, UserEvent};
use winc_layout::DialogPart;

/// [`super::GitState::clone_progress`] 中表示还没有进度的值。
pub(crate) const NO_PROGRESS: u8 = u8::MAX;

/// 克隆对话框的状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CloneForm {
    /// 最近一次检查完的目标目录及其结果。
    checked: Option<(PathBuf, CloneTarget)>,
    /// 正在后台检查的目标目录。
    pending: Option<PathBuf>,
}

/// 目标目录能否用于克隆。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloneTarget {
    /// 不存在或为空，可以克隆。
    Free,
    /// 已存在且不为空：`git clone` 只接受不存在或为空的目录。
    Occupied,
    /// 存放的位置不存在。
    NoParent,
}

/// 检查目录 `dir` 能否用于克隆；会访问磁盘或网络，应在后台线程调用。
fn check_target(dir: &Path) -> CloneTarget {
    if !dir.parent().is_some_and(winc_backend::fs::is_dir) {
        return CloneTarget::NoParent;
    }
    let occupied =
        winc_backend::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_some());
    if occupied {
        CloneTarget::Occupied
    } else {
        CloneTarget::Free
    }
}

/// 返回当前用户的主目录；相应的环境变量未设置时返回 `None`。
pub(in crate::app) fn home_dir() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name).map(PathBuf::from)
}

impl App {
    /// 打开克隆仓库的对话框：地址、名称和位置三行，键盘焦点在地址上。
    pub(in crate::app) fn open_clone_dialog(&mut self) {
        if self.overlays.form_dialog.is_some() {
            return;
        }
        let kind = FormKind::Clone(CloneForm::default());
        self.show_form_dialog(kind, TextField::default(), DialogPart::Branch);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.second = TextField::default();
        }
        self.refresh_clone_check();
    }

    /// 返回克隆默认存放的目录：当前目录的上一级，没有打开目录时是主目录。
    fn default_clone_parent(&self) -> Option<PathBuf> {
        (self.editor.root().and_then(Path::parent))
            .map(Path::to_path_buf)
            .or_else(home_dir)
    }

    /// 返回对话框当前的目标：存放的位置，以及能确定目录名时的目标目录。
    ///
    /// 名称一栏为空时目录名取自地址（[`repository_dir_name`]）。
    fn clone_target(&self) -> (Option<PathBuf>, Option<PathBuf>) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return (None, None);
        };
        let parent = (dialog.folder.clone()).or_else(|| self.default_clone_parent());
        let typed = dialog.second.text().trim();
        let name = if typed.is_empty() {
            repository_dir_name(dialog.name.text())
        } else {
            valid_dir_name(typed).then(|| typed.to_owned())
        };
        let dir = (parent.as_ref())
            .zip(name)
            .map(|(parent, name)| parent.join(name));
        (parent, dir)
    }

    /// 返回名称一栏为空时显示的提示：取自地址的目录名，地址还得不出目录名时是说明。
    pub(crate) fn clone_name_hint(&self) -> String {
        let url = (self.overlays.form_dialog.as_ref()).map_or("", |d| d.name.text());
        repository_dir_name(url).unwrap_or_else(|| t!("git-clone-name-placeholder").to_owned())
    }

    /// 按对话框当前填写的内容，说明克隆的结果。
    ///
    /// 能确定目录名时 [`FormPlan::dir`] 是目标目录，否则是存放的位置。目标目录是否可用取后台
    /// 检查的结果（[`App::refresh_clone_check`]），尚未取到时不提示。
    pub(super) fn clone_plan(&self, form: &CloneForm) -> FormPlan {
        let Some(dialog) = &self.overlays.form_dialog else {
            return FormPlan::default();
        };
        let url = dialog.name.text().trim();
        let typed = dialog.second.text().trim();
        let (parent, dir) = self.clone_target();
        let checked = (form.checked.as_ref())
            .filter(|(at, _)| dir.as_ref() == Some(at))
            .map(|&(_, target)| target);
        // 与目录名有关的原因写在名称一栏，在那里修改；其余写在地址一栏。
        let name = Some(DialogPart::Second);
        let (problem, problem_in) = if url.is_empty() {
            (None, None)
        } else if url.starts_with('-') || typed.is_empty() && repository_dir_name(url).is_none() {
            (Some(t!("git-clone-invalid-url")), None)
        } else if !typed.is_empty() && !valid_dir_name(typed) {
            (Some(t!("git-clone-invalid-name")), name)
        } else if parent.is_none() || checked == Some(CloneTarget::NoParent) {
            (Some(t!("git-clone-no-parent")), None)
        } else if checked == Some(CloneTarget::Occupied) {
            (Some(t!("git-clone-occupied")), name)
        } else {
            (None, None)
        };
        FormPlan {
            enabled: !url.is_empty() && problem.is_none() && dir.is_some(),
            problem: problem.map(str::to_owned),
            problem_in,
            confirm: t!("git-clone-button"),
            dir: dir.or(parent),
            ..FormPlan::default()
        }
    }

    /// 目标目录改变后在后台检查它能否用于克隆，结果由 [`App::take_clone_check`] 收下；目标没变、
    /// 还不能确定目标时不检查。
    pub(in crate::app) fn refresh_clone_check(&mut self) {
        let (_, Some(dir)) = self.clone_target() else {
            return;
        };
        let Some(FormKind::Clone(form)) = self.overlays.form_dialog.as_mut().map(|d| &mut d.kind)
        else {
            return;
        };
        // 改回已检查过的目录时直接用原来的结果，不再等其他目录的检查。
        if form.checked.as_ref().is_some_and(|(at, _)| *at == dir) {
            form.pending = None;
            return;
        }
        if form.pending.as_ref() == Some(&dir) {
            return;
        }
        form.pending = Some(dir.clone());
        let slot = Arc::clone(&self.git.clone_check);
        let job = move || {
            let target = check_target(&dir);
            (slot.lock().unwrap_or_else(PoisonError::into_inner)).push((dir, target));
        };
        // 远端的目录要等待网络，耗时没有上限，不占用线程池。
        let remote = form.pending.as_deref().is_some_and(winc_backend::is_remote);
        if remote {
            self.spawn_blocking_then(UserEvent::GitStatus, job);
        } else {
            self.spawn_then(UserEvent::GitStatus, job);
        }
    }

    /// 收下 [`App::refresh_clone_check`] 的结果，只用对话框正在等的目录的那一个：先发起的检查
    /// 可能后完成。
    pub(in crate::app) fn take_clone_check(&mut self) {
        let checked = {
            let mut slot = (self.git.clone_check.lock()).unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut *slot)
        };
        let Some(FormKind::Clone(form)) = self.overlays.form_dialog.as_mut().map(|d| &mut d.kind)
        else {
            return;
        };
        let Some(pending) = form.pending.clone() else {
            return;
        };
        if let Some((dir, target)) = checked.into_iter().find(|(dir, _)| *dir == pending) {
            form.pending = None;
            form.checked = Some((dir, target));
            self.request_redraw();
        }
    }

    /// 执行克隆，成功后打开新仓库：已打开目录时在新窗口中打开。
    ///
    /// 总进度写入 [`super::GitState::clone_progress`]，显示在主按钮上；关闭对话框即取消克隆
    /// （[`App::cancel_clone`]）。
    pub(super) fn submit_clone(&mut self) {
        let Some(dialog) = &self.overlays.form_dialog else {
            return;
        };
        let url = dialog.name.text().trim().to_owned();
        let Some(dir) = self.clone_target().1 else {
            return;
        };
        let Some(parent) = dir.parent().map(Path::to_path_buf) else {
            return;
        };
        // `git` 在 `parent` 中运行，目标只需目录名：`parent` 可能与当前仓库不在同一系统中，
        // 绝对路径的写法取决于 `git` 在哪一侧运行。
        let Some(target) = dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return;
        };
        let new_window = self.editor.root().is_some();
        let name = winc_editor::display_name(&dir).into_owned();
        let cancel = Cancel::default();
        let report = self.clone_reporter();
        let started = self.git.branch.started;
        let running = cancel.clone();
        self.git_operate_in(
            parent,
            t!("git-op-clone", name = name.as_str()),
            move |git, parent| {
                git.clone_repository(parent, &url, &target, &running, report)
                    .map(|summary| (summary, Then::Open(dir, new_window)))
            },
        );
        // 上一个操作尚未完成时没有发起克隆。
        if self.git.branch.started != started {
            self.git.branch.cancel = Some((self.git.branch.started, cancel));
        }
    }

    /// 返回把克隆的总进度写入 [`super::GitState::clone_progress`] 并唤醒界面的函数。总进度以
    /// 百分点计，每次克隆至多变化 101 次，不必限制唤醒的频率。
    fn clone_reporter(&mut self) -> impl Fn(u8) + Send + Sync + 'static {
        let slot = Arc::clone(&self.git.clone_progress);
        slot.store(NO_PROGRESS, Ordering::Relaxed);
        let wake = self.link.proxy.clone();
        move |percent: u8| {
            slot.store(percent, Ordering::Relaxed);
            if let Some(proxy) = &wake {
                let _ = proxy.send_event(UserEvent::GitProgress);
            }
        }
    }

    /// 返回正在进行的克隆的总进度（0 到 100）；还没有进度时为 `None`。
    pub(crate) fn clone_progress(&self) -> Option<u8> {
        let percent = self.git.clone_progress.load(Ordering::Relaxed);
        (percent != NO_PROGRESS).then_some(percent)
    }

    /// 克隆报告了新的进度：对话框还在等克隆完成时重新绘制。
    pub(in crate::app) fn clone_progressed(&mut self) {
        let dialog = self.overlays.form_dialog.as_ref();
        if dialog.is_some_and(|d| {
            d.running.is_some() && matches!(d.kind, FormKind::Clone(_) | FormKind::PluginGit(_))
        }) {
            self.request_redraw();
        }
    }

    /// 取消正在进行的克隆：终止 `git`，删除写了一部分的目录，结束时只提示已取消。
    pub(in crate::app) fn cancel_clone(&mut self) {
        let branch = &mut self.git.branch;
        let Some((id, cancel)) = branch.cancel.take() else {
            return;
        };
        if id == branch.started && branch.running.is_some() {
            branch.declined.store(true, Ordering::Relaxed);
            cancel.cancel();
        }
    }
}
