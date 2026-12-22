//! 从 Git 仓库安装与更新插件的对话框状态和后台克隆流程。

use std::sync::atomic::{AtomicU8, Ordering};

use winc_config::plugin::{PluginGitUrlError, validate_git_url};
use winc_editor::format::Cancel;
use winc_editor::git::{Git, PluginTrees};

use super::install::{TempDirGuard, create_temp_dir, invalid, prepare_from_git};
use super::sources::{self, Candidate, PluginChoice, PluginFound};
use super::*;
use crate::app::git::clone::NO_PROGRESS;
use crate::app::git::form::{FormDialog, FormKind, FormPlan};
use crate::app::git::unusable;
use crate::layout::DialogPart;

/// 从 Git 更新插件时记录的原插件信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginGitUpdate {
    /// 已安装插件的标识。
    pub id: String,
    /// 已记录的上次克隆提交号。
    pub commit: String,
    /// 已记录的插件在仓库中的子目录名，位于仓库根目录或没有记录时为 `None`。
    pub path: Option<String>,
}

/// 从 Git 安装或更新插件对话框的表单状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PluginGitForm {
    /// 更新时为同一仓库中要更新的已安装插件，新安装时为空。
    pub update: Vec<PluginGitUpdate>,
}

/// 正在运行的插件 Git 克隆任务，丢弃时取消底层 `git` 进程。
#[derive(Debug)]
struct PluginGitJob {
    id: u64,
    cancel: Cancel,
}

impl Drop for PluginGitJob {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// 窗口内插件 Git 克隆的状态。
#[derive(Debug)]
pub(super) struct PluginGitState {
    started: u64,
    running: Option<PluginGitJob>,
    progress: Arc<AtomicU8>,
    #[cfg(test)]
    local: Option<Git>,
}

impl PluginGitState {
    /// 是否有正在进行的克隆。
    pub(super) fn cloning(&self) -> bool {
        self.running.is_some()
    }
}

impl Default for PluginGitState {
    fn default() -> Self {
        Self {
            started: 0,
            running: None,
            progress: Arc::new(AtomicU8::new(NO_PROGRESS)),
            #[cfg(test)]
            local: None,
        }
    }
}

/// 后台克隆并校验插件仓库的结果。
#[derive(Debug)]
pub enum PluginGitOutcome {
    /// 克隆与清单校验成功，等待安装或替换确认。
    Prepared(Box<InstallPlugin>),
    /// 新安装的仓库中有多个插件，等待用户选择。
    Choose(Box<PluginChoice>),
    /// 同一仓库中多个插件的更新，各自为准备好的安装或失败的原因。
    Batch(Vec<Result<InstallPlugin, String>>),
    /// 远端 `HEAD` 与已记录提交一致，无需更新。
    UpToDate,
    /// 用户取消了克隆。
    Cancelled,
    /// 克隆或校验失败的原因。
    Failed(String),
}

/// 在克隆的仓库中找到标识为 `target.id` 的插件，返回插件目录和它在仓库中的子目录名。
///
/// 先看记录的子目录（没有记录时为仓库根目录），标识不同时再查找仓库根目录和第一层子目录。
fn find_cloned_plugin(
    repo: &Path,
    target: &PluginGitUpdate,
) -> Result<(PathBuf, Option<String>), String> {
    let matches = |dir: &Path| read_manifest(dir).is_ok_and(|plugin| plugin.id == target.id);
    let recorded = target
        .path
        .as_ref()
        .map_or_else(|| repo.to_path_buf(), |path| repo.join(path));
    if matches(&recorded) {
        return Ok((recorded, target.path.clone()));
    }
    let mut dirs = vec![repo.to_path_buf()];
    dirs.extend(sources::plugin_subfolders(repo)?);
    let dir = dirs
        .into_iter()
        .find(|dir| matches(dir))
        .ok_or_else(|| t!("settings-plugin-git-missing", id = target.id.as_str()))?;
    let path = repo_path(repo, &dir);
    Ok((dir, path))
}

/// 返回插件目录 `dir` 在仓库 `repo` 中的子目录名，位于仓库根目录时为 `None`。
fn repo_path(repo: &Path, dir: &Path) -> Option<String> {
    (dir != repo)
        .then(|| dir.file_name()?.to_str().map(str::to_owned))
        .flatten()
}

/// 准备新安装的仓库中的插件：只有一个插件时与原有流程相同，有多个时等待用户选择。
fn prepare_cloned(
    repo: &Path,
    root: &Path,
    url: &str,
    (commit, trees): &PluginTrees,
    temp: &Arc<TempDirGuard>,
) -> PluginGitOutcome {
    let folders = match sources::plugin_folders(repo) {
        Ok(folders) if folders.is_empty() => return PluginGitOutcome::Failed(invalid()),
        Ok(folders) => folders,
        Err(error) => return PluginGitOutcome::Failed(error),
    };
    let items = folders
        .into_iter()
        .map(|dir| {
            let path = repo_path(repo, &dir);
            Candidate {
                folder: path.clone().unwrap_or_else(|| url.to_owned()),
                plugin: prepare_from_git(dir, root, url, commit, path, trees, temp),
            }
        })
        .collect();
    match sources::found(url.to_owned(), items) {
        Ok(PluginFound::One(prepared)) => PluginGitOutcome::Prepared(prepared),
        Ok(PluginFound::Several(choice)) => PluginGitOutcome::Choose(choice),
        Err(error) => PluginGitOutcome::Failed(error),
    }
}

/// 临时目录内克隆仓库使用的子目录名。
pub(super) const CLONE_DIR: &str = "repo";

/// 官方插件仓库的地址。
const OFFICIAL_PLUGINS_URL: &str = "https://github.com/DEEIX-AI/winc-plugins";

/// 仓库地址 `url` 是否为官方插件仓库。
pub(super) fn official_plugins(url: &str) -> bool {
    let source = winc_config::PluginSource {
        registry: None,
        url: url.to_owned(),
        commit: String::new(),
        path: None,
    };
    source.same_repository(OFFICIAL_PLUGINS_URL)
}

/// 克隆得到的提交号加上该提交中各子目录的树对象号。读不出树对象号时不记录，照常安装。
fn with_trees(git: &Git, temp: &Path, commit: String, cancel: &Cancel) -> PluginTrees {
    let trees = git.plugin_trees(&temp.join(CLONE_DIR), cancel);
    (commit, trees.unwrap_or_default())
}

fn clone_and_prepare(
    root: PathBuf,
    url: &str,
    update: Vec<PluginGitUpdate>,
    cancel: &Cancel,
    clone: impl FnOnce(&Path, &Cancel) -> Result<PluginTrees, String>,
) -> PluginGitOutcome {
    let temp = match create_temp_dir(&root) {
        Ok(temp) => temp,
        Err(error) => return PluginGitOutcome::Failed(error),
    };
    let cloned = match clone(temp.path(), cancel) {
        Ok(cloned) => cloned,
        Err(_) if cancel.is_cancelled() => return PluginGitOutcome::Cancelled,
        Err(error) => return PluginGitOutcome::Failed(error),
    };
    if cancel.is_cancelled() {
        return PluginGitOutcome::Cancelled;
    }
    let repo = temp.path().join(CLONE_DIR);
    if update.is_empty() {
        return prepare_cloned(&repo, &root, url, &cloned, &temp);
    }
    let (commit, trees) = &cloned;
    let mut results: Vec<_> = update
        .iter()
        .filter(|known| known.commit != *commit)
        .map(|target| {
            let (dir, path) = find_cloned_plugin(&repo, target)?;
            let mut prepared = prepare_from_git(dir, &root, url, commit, path, trees, &temp)?;
            prepared.check_unchanged();
            Ok(prepared)
        })
        .collect();
    if results.len() > 1 {
        return PluginGitOutcome::Batch(results);
    }
    match results.pop() {
        None => PluginGitOutcome::UpToDate,
        Some(Ok(prepared)) => PluginGitOutcome::Prepared(Box::new(prepared)),
        Some(Err(error)) => PluginGitOutcome::Failed(error),
    }
}

impl App {
    /// 打开「从 Git 地址安装插件」对话框。
    pub(in crate::app) fn open_plugin_git_dialog(&mut self) {
        if !self.plugins_enabled() || self.overlays.form_dialog.is_some() {
            return;
        }
        let kind = FormKind::PluginGit(PluginGitForm::default());
        self.show_form_dialog(kind, TextField::default(), DialogPart::Branch);
    }

    /// 通过 Git 安装流程从官方插件仓库选择插件安装。
    pub(in crate::app) fn install_official_plugins(&mut self) {
        self.install_plugin_from_git_url(OFFICIAL_PLUGINS_URL);
    }

    /// 预填 Git 地址并立即运行已有的 Git 安装流程。
    pub(in crate::app) fn install_plugin_from_git_url(&mut self, url: &str) {
        if !self.plugins_enabled() || self.overlays.form_dialog.is_some() {
            return;
        }
        if validate_git_url(url).is_err() {
            return;
        }
        let mut field = TextField::default();
        field.insert(url);
        let kind = FormKind::PluginGit(PluginGitForm::default());
        self.show_form_dialog(kind, field, DialogPart::Branch);
        self.submit_form_dialog();
    }

    /// 使用已记录的 Git 地址更新 `path` 处的插件。
    pub(in crate::app) fn update_plugin_from_git(&mut self, path: &Path) {
        let Some((id, source)) = self.plugin_git_source_at(path) else {
            return;
        };
        let target = PluginGitUpdate {
            id,
            commit: source.commit,
            path: source.path,
        };
        self.update_plugins_from_git(&source.url, vec![target]);
    }

    /// 克隆一次仓库 `url`，更新从它安装的插件 `targets`。
    pub(in crate::app) fn update_plugins_from_git(
        &mut self,
        url: &str,
        targets: Vec<PluginGitUpdate>,
    ) {
        if !self.plugins_enabled() || self.overlays.form_dialog.is_some() || targets.is_empty() {
            return;
        }
        let mut field = TextField::default();
        field.insert(url);
        let kind = FormKind::PluginGit(PluginGitForm { update: targets });
        self.show_form_dialog(kind, field, DialogPart::Branch);
        self.submit_form_dialog();
    }

    /// 返回 `path` 处已安装插件的标识和已记录的 Git 来源。
    pub(super) fn plugin_git_source_at(
        &self,
        path: &Path,
    ) -> Option<(String, winc_config::PluginSource)> {
        let plugin = self
            .plugins
            .as_ref()?
            .catalog
            .as_ref()?
            .plugins
            .iter()
            .find(|plugin| plugin.folder == path)?;
        if plugin.development || plugin.duplicate.is_some() {
            return None;
        }
        let manifest = plugin.manifest.as_ref().ok()?;
        let source = self.state.plugin_source(&manifest.id)?.clone();
        Some((manifest.id.clone(), source))
    }

    /// 按对话框当前输入的 Git 地址校验是否可以安装。
    pub(in crate::app) fn plugin_git_plan(&self, dialog: &FormDialog) -> FormPlan {
        let url = dialog.name.text().trim();
        let problem = if url.is_empty() || self.local_plugin_git_url(url) {
            None
        } else {
            match validate_git_url(url) {
                Ok(()) => None,
                Err(PluginGitUrlError::HttpsRequired) => Some(t!("settings-plugin-git-https-only")),
                Err(PluginGitUrlError::UserInfoForbidden) => {
                    Some(t!("settings-plugin-git-no-credentials"))
                }
            }
        };
        FormPlan {
            enabled: !url.is_empty() && problem.is_none(),
            problem: problem.map(str::to_owned),
            problem_in: None,
            confirm: t!("settings-plugin-git-install-button"),
            ..FormPlan::default()
        }
    }

    /// 提交插件 Git 安装或更新对话框，在后台克隆并校验仓库。
    pub(in crate::app) fn submit_plugin_git(&mut self) {
        if !self.plugins_enabled() {
            return;
        }
        let Some((url, update)) = self.overlays.form_dialog.as_ref().and_then(|dialog| {
            let FormKind::PluginGit(form) = &dialog.kind else {
                return None;
            };
            Some((dialog.name.text().trim().to_owned(), form.update.clone()))
        }) else {
            return;
        };
        if validate_git_url(&url).is_err() && !self.local_plugin_git_url(&url) {
            return;
        }
        let Some(root) = self.plugins_root() else {
            return;
        };
        let (id, cancel, report) = self.start_plugin_git_job();
        let (tool, shell) = (self.git.tool.clone(), self.format.formatter.shell().clone());
        let program = self.config.git_path.clone();
        #[cfg(test)]
        let local = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.git.local.clone());
        let work = move || {
            #[cfg(test)]
            if let Some(git) = local {
                return clone_and_prepare(root, &url, update, &cancel, |temp, cancel| {
                    let commit =
                        git.clone_plugin_allowing_file(temp, &url, CLONE_DIR, cancel, report)?;
                    Ok(with_trees(&git, temp, commit, cancel))
                });
            }
            match tool.resolve(&shell, program.as_deref()) {
                Ok(git) => clone_and_prepare(root, &url, update, &cancel, |temp, cancel| {
                    let commit = git.clone_plugin(temp, &url, CLONE_DIR, cancel, report)?;
                    Ok(with_trees(&git, temp, commit, cancel))
                }),
                Err(error) => PluginGitOutcome::Failed(unusable(&error)),
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let outcome = work();
                let _ = proxy.send_event(UserEvent::PluginGitFinished(id, Box::new(outcome)));
            });
        } else {
            let outcome = work();
            self.plugin_git_finished(id, outcome);
        }
    }

    fn start_plugin_git_job(&mut self) -> (u64, Cancel, impl Fn(u8) + Send + Sync + 'static) {
        let plugins = self.plugins.get_or_insert_with(Box::default);
        plugins.git.started += 1;
        let id = plugins.git.started;
        let cancel = Cancel::default();
        plugins.git.running = Some(PluginGitJob {
            id,
            cancel: cancel.clone(),
        });
        let slot = Arc::clone(&plugins.git.progress);
        slot.store(NO_PROGRESS, Ordering::Relaxed);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.running = Some(id);
            dialog.error = None;
        }
        let wake = self.link.proxy.clone();
        let report = move |percent: u8| {
            slot.store(percent, Ordering::Relaxed);
            if let Some(proxy) = &wake {
                let _ = proxy.send_event(UserEvent::GitProgress);
            }
        };
        self.request_redraw();
        (id, cancel, report)
    }

    /// 处理后台插件 Git 克隆任务的结果。
    pub(in crate::app) fn plugin_git_finished(&mut self, id: u64, outcome: PluginGitOutcome) {
        let active = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.git.running.as_ref())
            .is_some_and(|job| job.id == id);
        if active && let Some(plugins) = &mut self.plugins {
            plugins.git.running = None;
        }
        if !active || !self.plugins_enabled() {
            return;
        }
        let matching_dialog = self.overlays.form_dialog.as_ref().is_some_and(|dialog| {
            dialog.running == Some(id) && matches!(dialog.kind, FormKind::PluginGit(_))
        });
        let sequenced = self.plugin_update_all_running();
        // 单独安装或更新失败时把原因留在对话框中，其余结果都关闭对话框。
        let keep_dialog = match &outcome {
            PluginGitOutcome::Cancelled => true,
            PluginGitOutcome::Failed(_) => !sequenced,
            _ => false,
        };
        if matching_dialog && !keep_dialog {
            if let Some(dialog) = &mut self.overlays.form_dialog {
                dialog.running = None;
            }
            self.close_form_dialog();
        }
        match outcome {
            PluginGitOutcome::Cancelled => {}
            PluginGitOutcome::UpToDate => {
                self.notify(NoticeKind::Info, t!("settings-plugin-git-up-to-date"));
            }
            // 「全部更新」中先排入队列，由克隆结束后开始的下一步显示替换确认。
            PluginGitOutcome::Prepared(prepared) if sequenced => {
                self.queue_plugin_installs([*prepared]);
            }
            PluginGitOutcome::Prepared(prepared) => self.plugin_prepared(Ok(*prepared)),
            PluginGitOutcome::Choose(choice) => self.choose_plugins(*choice),
            PluginGitOutcome::Batch(results) => {
                let mut prepared = Vec::new();
                for result in results {
                    match result {
                        Ok(plugin) => prepared.push(plugin),
                        Err(error) => self.notify(NoticeKind::Error, error),
                    }
                }
                self.queue_plugin_installs(prepared);
            }
            PluginGitOutcome::Failed(error) => {
                if matching_dialog
                    && keep_dialog
                    && let Some(dialog) = &mut self.overlays.form_dialog
                {
                    dialog.running = None;
                    dialog.error = Some(error);
                    dialog.focus = DialogPart::Branch;
                    self.request_redraw();
                } else {
                    self.notify(NoticeKind::Error, error);
                }
            }
        }
        self.plugin_update_clone_ended();
    }

    /// 取消正在进行的插件 Git 克隆。「全部更新」中取消克隆时停止全部更新，不再开始其余的仓库。
    pub(in crate::app) fn cancel_plugin_git(&mut self) {
        if let Some(plugins) = &mut self.plugins {
            plugins.git.running = None;
        }
        if self.plugin_update_cloning() {
            self.stop_plugin_update_all();
            self.request_redraw();
        }
    }

    /// 返回正在进行的插件 Git 克隆进度（0 到 100），尚未上报时返回 `None`。
    pub(crate) fn plugin_git_progress(&self) -> Option<u8> {
        let percent = self.plugins.as_ref()?.git.progress.load(Ordering::Relaxed);
        (percent != NO_PROGRESS).then_some(percent)
    }

    /// 测试中使用本机 `git` 时额外接受 `file://` 地址。
    #[cfg(test)]
    fn local_plugin_git_url(&self, url: &str) -> bool {
        url.starts_with("file://")
            && self
                .plugins
                .as_ref()
                .is_some_and(|plugins| plugins.git.local.is_some())
    }

    #[cfg(not(test))]
    fn local_plugin_git_url(&self, _url: &str) -> bool {
        false
    }

    #[cfg(test)]
    pub(crate) fn use_local_plugin_git_for_test(&mut self, git: Git) {
        self.plugins.get_or_insert_with(Box::default).git.local = Some(git);
    }

    #[cfg(test)]
    pub(crate) fn run_plugin_git_local_for_test(
        &mut self,
        git: &Git,
        url: &str,
        update: Option<PluginGitUpdate>,
        cancel: Cancel,
    ) {
        let root = self.plugins_root().unwrap();
        let (id, job_cancel, report) = self.start_plugin_git_job();
        if cancel.is_cancelled() {
            job_cancel.cancel();
        }
        let update = update.into_iter().collect();
        let outcome = clone_and_prepare(root, url, update, &job_cancel, |temp, cancel| {
            let commit = git.clone_plugin_allowing_file(temp, url, CLONE_DIR, cancel, report)?;
            Ok(with_trees(git, temp, commit, cancel))
        });
        self.plugin_git_finished(id, outcome);
    }
}
