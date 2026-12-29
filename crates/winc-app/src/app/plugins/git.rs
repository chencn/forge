//! 官方列表和手动 Git 安装共用的后台任务、取消与替换确认。

use std::sync::atomic::{AtomicU8, Ordering};

use winc_config::plugin::{PluginGitUrlError, validate_git_url};
use winc_editor::git::{Git, PluginTrees};

use super::install::{TempDirGuard, create_temp_dir, invalid, prepare_from_git};
use super::sources::{self, Candidate, PluginChoice, PluginFound};
use super::*;
use crate::app::git::clone::NO_PROGRESS;
use crate::app::git::form::{FormDialog, FormKind, FormPlan};
use crate::app::git::unusable;
use winc_layout::DialogPart;

/// 从 Git 更新插件时记录的原插件信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PluginGitUpdate {
    /// 已安装插件的标识。
    pub id: String,
    pub version: String,
    pub source: winc_config::PluginSource,
}

/// 从 Git 安装或更新插件对话框的表单状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PluginGitForm {
    /// 新安装的市场条目，固定在用户选择时看到的版本。
    entry: Option<Box<registry::Entry>>,
    /// 更新时按来源分组，手动 Git 每个仓库一组，市场共用一份索引。
    pub update: Vec<PluginGitUpdate>,
    /// 用户已在市场安装前的风险警告弹窗中确认继续。
    pub(super) risk_confirmed: bool,
}

impl PluginGitForm {
    pub(crate) fn is_registry(&self) -> bool {
        self.entry.is_some()
            || self
                .update
                .first()
                .is_some_and(|target| target.source.registry.is_some())
    }

    pub(crate) fn registry_label(&self) -> Option<String> {
        if let Some(entry) = &self.entry {
            return Some(format!("{}  {}", entry.id, entry.version));
        }
        self.is_registry().then(|| {
            self.update
                .iter()
                .map(|target| target.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

/// 窗口内插件 Git 克隆的状态。
#[derive(Debug)]
pub(super) struct PluginGitState {
    started: u64,
    running: Option<PluginJob>,
    /// 无弹窗内联下载社区市场插件时记录的任务编号和表单。
    pending_registry: Option<(u64, PluginGitForm)>,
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
            pending_registry: None,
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
/// 在与安装时相同的插件候选中，先看记录的目录，再按标识查找。只读取发现的普通目录，
/// 不跟随上游用符号链接替换的插件目录。
fn find_cloned_plugin(
    repo: &Path,
    target: &PluginGitUpdate,
) -> Result<(PathBuf, Option<String>), String> {
    let matches = |dir: &Path| read_manifest(dir).is_ok_and(|plugin| plugin.id == target.id);
    let recorded = target
        .source
        .path
        .as_ref()
        .map_or_else(|| repo.to_path_buf(), |path| repo.join(path));
    let mut dirs = sources::plugin_folders(repo)?;
    if let Some(position) = dirs.iter().position(|dir| *dir == recorded) {
        dirs.swap(0, position);
    }
    let dir = dirs
        .into_iter()
        .find(|dir| matches(dir))
        .ok_or_else(|| t!("settings-plugin-git-missing", id = target.id.as_str()))?;
    let path = repo_path(repo, &dir);
    Ok((dir, path))
}

/// 返回插件目录 `dir` 相对仓库 `repo` 的路径，以 `/` 分隔，位于根目录时为 `None`。
fn repo_path(repo: &Path, dir: &Path) -> Option<String> {
    let path = dir.strip_prefix(repo).ok()?;
    (!path.as_os_str().is_empty()).then(|| path.to_string_lossy().replace('\\', "/"))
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

/// 仓库地址 `url` 是否为官方插件仓库。
pub(super) fn official_plugins(url: &str) -> bool {
    let source = winc_config::PluginSource {
        registry: None,
        url: url.to_owned(),
        commit: String::new(),
        path: None,
    };
    source.same_repository(official::REPOSITORY)
}

/// 克隆得到的提交号加上该提交中各插件目录的树对象号。读不出树对象号时不记录，照常安装。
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
    let results: Vec<_> = update
        .iter()
        .filter(|known| known.source.commit != *commit)
        .map(|target| {
            let (dir, path) = find_cloned_plugin(&repo, target)?;
            let mut prepared = prepare_from_git(dir, &root, url, commit, path, trees, &temp)?;
            prepared.updating = true;
            prepared.check_unchanged();
            Ok(prepared)
        })
        .collect();
    prepared_outcome(results)
}

fn prepared_outcome(mut results: Vec<Result<InstallPlugin, String>>) -> PluginGitOutcome {
    if results.len() > 1 {
        return PluginGitOutcome::Batch(results);
    }
    match results.pop() {
        None => PluginGitOutcome::UpToDate,
        Some(Ok(prepared)) => PluginGitOutcome::Prepared(Box::new(prepared)),
        Some(Err(error)) => PluginGitOutcome::Failed(error),
    }
}

fn registry_install(
    index: &registry::Index,
    form: PluginGitForm,
    root: &Path,
    cancel: &Cancel,
) -> PluginGitOutcome {
    let mut selected = Vec::new();
    let mut results = Vec::new();
    let updating = form.entry.is_none();
    let risk_confirmed = form.risk_confirmed;
    if let Some(chosen) = form.entry {
        // 只允许安装用户选择时看到的条目。
        let Some(entry) = index.entry(&chosen.id).filter(|item| **item == *chosen) else {
            return PluginGitOutcome::Failed(t!("settings-plugin-registry-changed").to_owned());
        };
        selected.push(entry);
    } else {
        for target in form.update {
            match index
                .entry(&target.id)
                .filter(|entry| entry.matches_source(&target.source))
            {
                Some(entry) if entry.newer_than(&target.version, &target.source) => {
                    selected.push(entry)
                }
                Some(_) => {}
                None if index.installed_status(&target.id, &target.source.commit)
                    == winc_config::RegistryStatus::Blocked =>
                {
                    results.push(Err(t!("settings-plugin-blocked").to_owned()));
                }
                None => results.push(Err(t!(
                    "settings-plugin-registry-missing",
                    id = target.id.as_str()
                ))),
            }
        }
    }
    // 同一提交的多个插件只下载一次，同时只保留一份归档。
    selected.sort_by_key(|entry| (&entry.repository, &entry.commit));
    for group in selected.chunk_by(|a, b| a.repository == b.repository && a.commit == b.commit) {
        if cancel.is_cancelled() {
            return PluginGitOutcome::Cancelled;
        }
        let archive = registry::download(group[0]);
        for entry in group {
            if cancel.is_cancelled() {
                return PluginGitOutcome::Cancelled;
            }
            results.push(match &archive {
                Ok(bytes) => registry::prepare(entry, root, bytes, cancel).map(|mut prepared| {
                    prepared.updating = updating;
                    prepared.risk_confirmed = risk_confirmed;
                    prepared
                }),
                Err(error) => Err(error.clone()),
            });
        }
    }
    if cancel.is_cancelled() {
        PluginGitOutcome::Cancelled
    } else {
        prepared_outcome(results)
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

    /// 返回当前正在无弹窗内联下载的社区插件标识。
    pub(crate) fn downloading_registry_plugin(&self) -> Option<&str> {
        self.plugins
            .as_ref()
            .and_then(|p| p.git.pending_registry.as_ref())
            .and_then(|(_, form)| form.entry.as_deref().map(|e| e.id.as_str()))
    }

    /// 测试用：返回当前正在无弹窗内联下载的社区插件任务编号。
    #[cfg(test)]
    pub(in crate::app) fn downloading_registry_job(&self) -> Option<u64> {
        self.plugins
            .as_ref()
            .and_then(|p| p.git.pending_registry.as_ref())
            .map(|(id, _)| *id)
    }

    /// 社区市场点「安装」后直接在后台拉取索引并下载，不弹下载模态框；复用后续安装与确认流程。
    pub(super) fn install_registry_plugin(&mut self, entry: registry::Entry) {
        self.install_registry_plugin_with_risk(entry, false);
    }

    /// 同 [`Self::install_registry_plugin`]，用户已确认该条目的风险警告。
    pub(super) fn install_registry_plugin_confirmed(&mut self, entry: registry::Entry) {
        self.install_registry_plugin_with_risk(entry, true);
    }

    fn install_registry_plugin_with_risk(&mut self, entry: registry::Entry, risk_confirmed: bool) {
        if !self.plugins_enabled()
            || self.overlays.form_dialog.is_some()
            || self.plugins.as_ref().is_some_and(|p| p.git.cloning())
        {
            return;
        }
        let form = PluginGitForm {
            entry: Some(Box::new(entry)),
            risk_confirmed,
            ..Default::default()
        };
        let (id, _, _) = self.start_plugin_git_job();
        self.plugins
            .get_or_insert_with(Box::default)
            .git
            .pending_registry = Some((id, form));
        self.refresh_community_view();
        self.fetch_registry_for_job(id);
    }

    fn fetch_registry_for_job(&mut self, id: u64) {
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let outcome = registry::fetch();
                let _ = proxy.send_event(UserEvent::PluginRegistryLoaded(id, Box::new(outcome)));
            });
        } else {
            // 无事件循环的测试直接派发索引结果。
            #[cfg(not(test))]
            self.plugin_registry_loaded(id, registry::fetch());
        }
    }

    /// 按记录的安装来源更新 `path` 处的插件。
    pub(in crate::app) fn update_plugin_from_git(&mut self, path: &Path) {
        if let Some(target) = self
            .plugin_in(path)
            .and_then(|plugin| self.plugin_git_update(plugin))
        {
            if self.keep_editing_pages_anywhere(Some(&target.id)) {
                return;
            }
            self.update_plugin_group(vec![target]);
        }
    }

    /// 同组插件共用一份索引或一个 Git 仓库。
    pub(super) fn update_plugin_group(&mut self, targets: Vec<PluginGitUpdate>) {
        if !self.plugins_enabled() || self.overlays.form_dialog.is_some() {
            return;
        }
        let Some(first) = targets.first() else { return };
        let mut field = TextField::default();
        if first.source.registry.is_none() {
            field.insert(&first.source.url);
        }
        let form = PluginGitForm {
            update: targets,
            ..Default::default()
        };
        let focus = if form.is_registry() {
            DialogPart::Confirm
        } else {
            DialogPart::Branch
        };
        self.show_form_dialog(FormKind::PluginGit(form), field, focus);
        self.submit_form_dialog();
    }

    pub(super) fn plugin_git_update(&self, plugin: &InstalledPlugin) -> Option<PluginGitUpdate> {
        if plugin.development || plugin.duplicate.is_some() {
            return None;
        }
        let manifest = plugin.manifest.as_ref().ok()?;
        let source = self.state.plugin_source(&manifest.id)?.clone();
        Some(PluginGitUpdate {
            id: manifest.id.clone(),
            version: manifest.version.clone(),
            source,
        })
    }

    /// 按对话框当前输入的 Git 地址校验是否可以安装。
    pub(in crate::app) fn plugin_git_plan(&self, dialog: &FormDialog) -> FormPlan {
        if let FormKind::PluginGit(form) = &dialog.kind
            && form.is_registry()
        {
            return FormPlan {
                enabled: true,
                confirm: if form.update.is_empty() {
                    t!("settings-plugin-community-install")
                } else {
                    t!("settings-plugin-update")
                },
                ..FormPlan::default()
            };
        }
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
        let Some((url, form)) = self.overlays.form_dialog.as_ref().and_then(|dialog| {
            let FormKind::PluginGit(form) = &dialog.kind else {
                return None;
            };
            Some((dialog.name.text().trim().to_owned(), form.clone()))
        }) else {
            return;
        };
        if !form.is_registry()
            && validate_git_url(&url).is_err()
            && !self.local_plugin_git_url(&url)
        {
            return;
        }
        let Some(root) = self.plugins_root() else {
            return;
        };
        let (id, cancel, report) = self.start_plugin_git_job();
        if form.is_registry() {
            self.fetch_registry_for_job(id);
            return;
        }
        let (tool, shell) = (self.git.tool.clone(), self.format.formatter.shell().clone());
        let program = self.config.git_path.clone();
        #[cfg(test)]
        let local = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.git.local.clone());
        self.run_plugin_git_job(id, move || {
            let update = form.update;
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
        });
    }

    pub(in crate::app) fn plugin_registry_loaded(&mut self, id: u64, outcome: CommunityOutcome) {
        if !self.plugins_enabled() {
            return;
        }
        let index = match outcome {
            Ok(index) => self.sync_registry(index),
            Err(error) => {
                self.plugin_git_finished(id, PluginGitOutcome::Failed(error.message()));
                return;
            }
        };
        // 用户可能在等待索引时取消；已收到的封禁仍然生效。
        let Some(job) = self
            .plugins
            .as_ref()
            .and_then(|p| p.git.running.as_ref())
            .filter(|job| job.id == id)
        else {
            return;
        };
        let inline_form = self
            .plugins
            .as_ref()
            .and_then(|p| p.git.pending_registry.as_ref())
            .filter(|(job_id, _)| *job_id == id)
            .map(|(_, form)| form.clone());
        let form = if let Some(form) = inline_form {
            form
        } else {
            let Some(dialog) = self
                .overlays
                .form_dialog
                .as_ref()
                .filter(|d| d.running == Some(id))
            else {
                return;
            };
            let FormKind::PluginGit(form) = &dialog.kind else {
                return;
            };
            form.clone()
        };
        let Some(root) = self.plugins_root() else {
            self.plugin_git_finished(id, PluginGitOutcome::Failed(invalid()));
            return;
        };
        let cancel = job.cancel.clone();
        self.run_plugin_git_job(id, move || registry_install(&index, form, &root, &cancel));
    }

    fn run_plugin_git_job(
        &mut self,
        id: u64,
        work: impl FnOnce() -> PluginGitOutcome + Send + 'static,
    ) {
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
        let git = &mut plugins.git;
        let (id, cancel) = PluginJob::start(&mut git.started, &mut git.running);
        // 新的任务取代了进行中的市场下载：该插件的按钮恢复为安装。
        let replaced = git.pending_registry.take().is_some();
        let slot = Arc::clone(&git.progress);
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
        if replaced {
            self.refresh_community_view();
        }
        self.request_redraw();
        (id, cancel, report)
    }

    /// 处理后台插件 Git 克隆任务的结果。
    pub(in crate::app) fn plugin_git_finished(&mut self, id: u64, outcome: PluginGitOutcome) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        if plugins.git.running.as_ref().map(|job| job.id) != Some(id) {
            return;
        }
        plugins.git.running = None;
        let mut inline_ended = false;
        if plugins
            .git
            .pending_registry
            .as_ref()
            .is_some_and(|(job_id, _)| *job_id == id)
        {
            plugins.git.pending_registry = None;
            inline_ended = true;
        }
        if inline_ended {
            self.refresh_community_view();
        }
        self.request_redraw();
        if !self.plugins_enabled() {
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
                let (mut prepared, mut errors) = (Vec::new(), Vec::new());
                for result in results {
                    match result {
                        Ok(plugin) => prepared.push(plugin),
                        Err(error) => errors.push(error),
                    }
                }
                if self.plugin_install_failed(errors, !prepared.is_empty()) {
                    if let Some(plugins) = &mut self.plugins {
                        plugins.updates.pending.extend(prepared);
                    }
                    return;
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
                    dialog.focus = if matches!(&dialog.kind, FormKind::PluginGit(form) if form.is_registry())
                    {
                        DialogPart::Confirm
                    } else {
                        DialogPart::Branch
                    };
                    self.request_redraw();
                } else if self.plugin_install_failed(vec![error], false) {
                    return;
                }
            }
        }
        self.plugin_update_clone_ended();
    }

    /// 取消正在进行的插件 Git 克隆或内联市场下载。「全部更新」中取消克隆时停止全部更新，不再开始其余的仓库。
    pub(in crate::app) fn cancel_plugin_git(&mut self) {
        let had_inline = self.plugins.as_mut().is_some_and(|plugins| {
            plugins.git.running = None;
            plugins.git.pending_registry.take().is_some()
        });
        if had_inline {
            self.refresh_community_view();
        }
        if self.plugin_update_cloning() {
            self.stop_plugin_update_all();
        }
        self.request_redraw();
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
