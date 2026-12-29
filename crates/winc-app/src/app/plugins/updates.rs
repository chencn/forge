//! 市场插件按索引版本检查更新，手动 Git 安装的插件按仓库提交检查。
//!
//! 检查用 `git ls-remote` 读取远端默认分支的提交号，与记录的提交号不同即有更新。有新提交的仓库
//! 再不下载文件内容地浅克隆一次，读取远端的目录树和有更新的插件的清单对象号。对象号与上次读到的
//! 相同时沿用上次的版本，其余清单一次下载并读出新版本。插件位于仓库子目录且记下了树对象号时，
//! 插件目录没有变化的不算更新，记录的提交号改为远端的提交号。
//! 检查时刻与结果保存在状态文件中，多个窗口和重新启动之间共用。

use super::MAX_MANIFEST_BYTES;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use winc_config::{PluginSource, PluginUpdate, State};
use winc_editor::git::PluginTrees;

use super::*;
use crate::app::git::unusable;
use crate::app::input::context_menu::MenuLabel;
use winc_layout::{SettingRow, plugin_update_button};

mod all;

/// 插件模块载入后到第一次后台检查的等待时间（60 秒）。
const FIRST_DELAY: Duration = Duration::from_secs(60);

/// 两次后台检查之间至少相隔的系统时间（24 小时，秒）。
pub(super) const CHECK_INTERVAL: u64 = 24 * 60 * 60;

/// 打开插件页时，距上次检查超过该时间（1 小时，秒）才再次检查。
const PAGE_INTERVAL: u64 = 60 * 60;

/// 后台检查到期后复查的间隔（1 小时）：是否到期按状态文件中的系统时间判断，计时器只决定
/// 何时再看一次。
const RECHECK: Duration = Duration::from_secs(60 * 60);

/// 读取仓库地址对应的远端提交号，可在线程之间共享。
type RemoteHead = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// 在检查线程内读取仓库地址对应的远端提交号。
type ReadHead = Box<dyn Fn(&str) -> Result<String, String>>;

/// 读取仓库地址对应的远端提交号与根目录下各子目录的树对象号，可在线程之间共享。
type RemoteTrees = Arc<dyn Fn(&str) -> Result<PluginTrees, String> + Send + Sync>;

/// 读取仓库地址中给出路径的插件清单的版本，可在线程之间共享。
type RemoteVersion = Arc<dyn Fn(&str, &str) -> Option<String> + Send + Sync>;

/// 一个插件清单的查看结果：清单文件的对象号（远端提交中没有清单时为 `None`）与读到的版本。
type Read = (Option<String>, Option<String>);

/// 浅克隆远端仓库后读到的提交号与各子目录的树对象号（读不到时为 `None`），以及按给出的顺序
/// 各插件清单的查看结果。没有查看的项为 `None`。
type Inspected = (Option<PluginTrees>, Vec<Option<Read>>);

/// 浅克隆远端仓库后要查看的一个插件。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Manifest {
    /// 插件清单相对仓库根目录的路径。
    path: String,
    /// 插件位于子目录且记下了树对象号时的目录名与树对象号。
    folder: Option<(String, String)>,
    /// 上次读到的清单对象号与版本。
    cached: Option<(String, Option<String>)>,
}

/// 在检查线程内浅克隆仓库地址对应的远端，读取目录树和给出的各插件清单的版本。
type Inspect = Box<dyn Fn(&str, &[Manifest]) -> Inspected>;

/// 一个需要检查的插件。
struct Target {
    id: String,
    version: String,
    source: PluginSource,
    /// 插件目录在已记录提交中的树对象号。
    tree: Option<String>,
    /// 最近一次查看过插件清单的远端提交号。
    inspected: Option<String>,
    /// 上次读到的清单对象号与版本。
    cached: Option<(String, Option<String>)>,
}

/// 各插件标识及其远端提交号或失败原因。
type Results = Vec<(String, Result<String, String>)>;

/// 一次检查读到的内容。
#[derive(Debug, Default)]
struct Remotes {
    /// 各插件标识及其远端提交号或失败原因。
    results: Results,
    /// 仅当安装来源未被其他窗口更改时才写回状态和位置。
    registry: BTreeMap<String, (PluginSource, PluginSource)>,
    /// 远端提交变化而插件目录没有变化的插件标识，以及检查时记录的提交号。
    unchanged: Vec<(String, String)>,
    /// 插件标识、远端提交号与该提交中插件清单的查看结果。
    versions: Vec<(String, String, Read)>,
}

impl Remotes {
    fn read_registry(&mut self, targets: Vec<Target>, index: &registry::Index) {
        for Target {
            id,
            version,
            source,
            ..
        } in targets
        {
            let entry = index
                .entry(&id)
                .filter(|entry| entry.matches_source(&source));
            let mut next = source.clone();
            if let Some(record) = next.registry.as_mut() {
                record.status = index.installed_status(&id, &source.commit);
            }
            if let Some(entry) = entry {
                entry.sync_location(&version, &mut next);
            }
            let remote =
                if let Some(entry) = entry.filter(|entry| entry.newer_than(&version, &source)) {
                    self.versions.push((
                        id.clone(),
                        entry.commit.clone(),
                        (Some(entry.digest.clone()), Some(entry.version.clone())),
                    ));
                    entry.commit.clone()
                } else {
                    // 下架或版本回退时清除旧更新提示，不再查询上游 HEAD。
                    source.commit.clone()
                };
            self.registry.insert(id.clone(), (source, next));
            self.results.push((id, Ok(remote)));
        }
    }
}

/// 「全部更新」或依次安装中当前一步所处的阶段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// 正在下载并校验新版本。
    Cloning,
    /// 插件已准备好，将要显示替换确认或开始替换。
    Ready,
    /// 等待用户回答替换确认。
    Confirming,
    /// 正在替换插件目录。
    Installing,
}

/// 窗口内插件更新检查与「全部更新」的状态。
#[derive(Default)]
pub(super) struct PluginUpdateState {
    due: Option<Instant>,
    started: u64,
    running: Option<PluginJob>,
    /// 按来源分组的待更新插件。
    queue: std::collections::VecDeque<Vec<git::PluginGitUpdate>>,
    /// 已准备好、等待依次确认或安装的插件。
    pub(super) pending: std::collections::VecDeque<InstallPlugin>,
    /// 当前步骤和插件标识，批量下载时使用组内第一个插件的标识。
    current: Option<(String, Step)>,
    #[cfg(test)]
    remote: Option<RemoteHead>,
    #[cfg(test)]
    trees: Option<RemoteTrees>,
    #[cfg(test)]
    version: Option<RemoteVersion>,
}

impl std::fmt::Debug for PluginUpdateState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PluginUpdateState")
            .field("due", &self.due)
            .field("running", &self.running)
            .field("queue", &self.queue)
            .field("pending", &self.pending.len())
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

/// 后台检查的结果。
#[derive(Debug)]
pub struct PluginUpdateReport {
    job: u64,
    /// 是否由本窗口取得这次检查，其他窗口或进程已在同一时段检查时为 `false`。
    claimed: bool,
    /// 开始检查的时刻（自 Unix 纪元起的秒数）。
    checked: u64,
    /// 读到的远端提交号、未变化的插件与新版本。
    remotes: Remotes,
    market: Option<CommunityOutcome>,
}

pub(super) fn epoch_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// 测试中代替清单对象号：按路径与版本得出的 40 位十六进制数。
fn fake_blob(path: &str, version: &Option<String>) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (path, version).hash(&mut hasher);
    format!("{:040x}", hasher.finish())
}

pub(super) fn check_due(checked: Option<u64>, now: u64, interval: u64) -> bool {
    checked.is_none_or(|checked| checked > now || now - checked >= interval)
}

/// 返回插件清单相对仓库根目录的路径，`path` 是插件所在的子目录。
fn manifest_path(path: Option<&str>) -> String {
    let file = winc_config::plugin::authoring::MANIFEST_FILE;
    path.map_or_else(|| file.to_owned(), |path| format!("{path}/{file}"))
}

/// 是否需要读取清单 `manifest` 的版本。插件目录在远端目录树 `trees` 中仍是记录的树对象时不需要。
fn version_wanted(manifest: &Manifest, trees: Option<&PluginTrees>) -> bool {
    let unchanged = |(folder, tree): &(String, String)| {
        trees.is_some_and(|(_, folders)| {
            folders
                .iter()
                .any(|(name, id)| name == folder && id == tree)
        })
    };
    !manifest.folder.as_ref().is_some_and(unchanged)
}

/// 把仓库 `url` 不下载文件内容地浅克隆到插件目录 `dir` 下的临时目录，读取目录树和 `manifests`
/// 中插件目录有变化的清单对象号。对象号与上次读到的相同时沿用上次的版本，其余清单一次下载并读出
/// 版本，过大或下载失败的清单记为读不出版本。没有查看的项为 `None`。
fn inspect_remote(
    git: &winc_editor::git::Git,
    dir: &Path,
    url: &str,
    manifests: &[Manifest],
    cancel: &Cancel,
) -> Inspected {
    let unknown = || vec![None; manifests.len()];
    let Ok(temp) = super::install::create_temp_dir(dir) else {
        return (None, unknown());
    };
    let clone = git::CLONE_DIR;
    let Ok(trees) = git.plugin_remote_trees(temp.path(), url, clone, cancel) else {
        return (None, unknown());
    };
    let repo = temp.path().join(clone);
    let wanted = |manifest: &Manifest| version_wanted(manifest, Some(&trees));
    let paths: Vec<String> = (manifests.iter().filter(|m| wanted(m)))
        .map(|manifest| manifest.path.clone())
        .collect();
    let Ok(blobs) = git.plugin_blobs(&repo, &paths, cancel) else {
        return (Some(trees), unknown());
    };
    let blob = |manifest: &Manifest| {
        let found = blobs.iter().find(|(path, _)| *path == manifest.path);
        found.map(|(_, oid)| oid.clone())
    };
    fn cached<'a>(manifest: &'a Manifest, oid: &str) -> Option<&'a (String, Option<String>)> {
        (manifest.cached.as_ref()).filter(|(old, _)| old == oid)
    }
    let mut fresh: Vec<String> = Vec::new();
    for manifest in manifests.iter().filter(|m| wanted(m)) {
        if let Some(oid) = blob(manifest).filter(|oid| cached(manifest, oid).is_none())
            && !fresh.contains(&oid)
        {
            fresh.push(oid);
        }
    }
    let texts = git.plugin_remote_blobs(&repo, &fresh, MAX_MANIFEST_BYTES, cancel);
    if texts.is_err() && cancel.is_cancelled() {
        return (Some(trees), unknown());
    }
    let texts = texts.unwrap_or_default();
    let versions = (manifests.iter())
        .map(|manifest| {
            if !wanted(manifest) {
                return None;
            }
            let Some(oid) = blob(manifest) else {
                return Some((None, None));
            };
            if let Some((_, version)) = cached(manifest, &oid) {
                return Some((Some(oid), version.clone()));
            }
            let text = texts.iter().find(|(read, _)| *read == oid);
            let version = text.and_then(|(_, text)| {
                winc_config::plugin::manifest_version(std::str::from_utf8(text).ok()?)
            });
            Some((Some(oid), version))
        })
        .collect();
    (Some(trees), versions)
}

/// 读取各插件仓库的远端提交号，同一仓库只读取一次，结果用于从它安装的每个插件。
///
/// 有插件的远端提交号与记录不同时，用 `inspect` 把该仓库浅克隆一次，读取目录树和这些插件在该
/// 提交中尚未查看的清单。插件位于仓库子目录且记下了树对象号时，插件目录的树对象号没有变化的插件另外
/// 列出，附带检查时记录的提交号。读不到目录树时按提交号判断。
fn read_remotes(
    targets: Vec<Target>,
    cancel: &Cancel,
    read: impl Fn(&str) -> Result<String, String>,
    inspect: impl Fn(&str, &[Manifest]) -> Inspected,
) -> Remotes {
    let mut heads: Vec<(String, Result<String, String>)> = Vec::new();
    let mut read_targets = Vec::with_capacity(targets.len());
    for target in targets {
        let Target {
            id,
            source,
            tree,
            inspected,
            cached,
            ..
        } = target;
        if cancel.is_cancelled() {
            break;
        }
        let repository = source.repository();
        let result = match heads.iter().find(|(seen, _)| *seen == repository) {
            Some((_, result)) => result.clone(),
            None => {
                let result = read(&source.url);
                heads.push((repository.clone(), result.clone()));
                result
            }
        };
        let changed = result.as_ref().is_ok_and(|remote| *remote != source.commit);
        // 已查看过这个远端提交中的清单时，上次检查已经判断过插件目录有变化。
        let wanted = changed && result.as_ref().ok() != inspected.as_ref();
        let manifest = Manifest {
            path: manifest_path(source.path.as_deref()),
            folder: source.path.clone().zip(tree),
            cached,
        };
        read_targets.push((id, source, manifest, repository, result, (changed, wanted)));
    }
    // 每个有新提交的仓库及其中需要查看的插件。
    let mut changed: Vec<(String, String, Vec<Manifest>)> = Vec::new();
    for (_, source, manifest, repository, _, _) in read_targets.iter().filter(|target| target.5.1) {
        let manifest = manifest.clone();
        match changed.iter_mut().find(|(seen, _, _)| seen == repository) {
            Some((_, _, manifests)) if manifests.contains(&manifest) => {}
            Some((_, _, manifests)) => manifests.push(manifest),
            None => changed.push((repository.clone(), source.url.clone(), vec![manifest])),
        }
    }
    let mut inspected = Vec::with_capacity(changed.len());
    for (repository, url, manifests) in changed {
        if cancel.is_cancelled() {
            break;
        }
        let found = inspect(&url, &manifests);
        inspected.push((repository, manifests, found));
    }
    let mut out = Remotes::default();
    for (id, source, manifest, repository, mut result, (changed, _)) in read_targets {
        let found = inspected.iter().find(|(seen, _, _)| *seen == repository);
        if let Some((_, manifests, (trees, versions))) = found.filter(|_| changed) {
            if let (Some((path, tree)), Some((commit, folders))) = (&manifest.folder, trees) {
                if folders.iter().any(|(name, id)| name == path && id == tree) {
                    out.unchanged.push((id.clone(), source.commit.clone()));
                }
                result = Ok(commit.clone());
            }
            let read = (manifests.iter().position(|item| item.path == manifest.path))
                .and_then(|index| versions.get(index)?.clone());
            if let (Ok(remote), Some(read)) = (&result, read) {
                out.versions.push((id.clone(), remote.clone(), read));
            }
        }
        out.results.push((id, result));
    }
    out
}

impl App {
    /// 插件模块开启且用户没有关闭「检查插件更新」。
    pub(in crate::app) fn plugin_updates_on(&self) -> bool {
        self.plugins_enabled() && self.config.plugins_check_updates != Some(false)
    }

    /// 后台检查的计时：插件目录载入 60 秒后第一次检查，之后每小时按状态文件中的检查时刻
    /// 判断是否已满 24 小时。返回下一次唤醒的时刻。
    pub(in crate::app) fn plugin_update_tick(&mut self, now: Instant) -> Option<Instant> {
        self.plugin_update_tick_at(now, SystemTime::now())
    }

    /// 与 [`App::plugin_update_tick`] 相同，系统时间由 `wall` 给出。
    pub(in crate::app) fn plugin_update_tick_at(
        &mut self,
        now: Instant,
        wall: SystemTime,
    ) -> Option<Instant> {
        let on = self.plugin_updates_on();
        let plugins = self.plugins.as_mut()?;
        if !on || plugins.catalog.is_none() {
            plugins.updates.due = None;
            return None;
        }
        let due = *plugins.updates.due.get_or_insert(now + FIRST_DELAY);
        if now < due {
            return Some(due);
        }
        plugins.updates.due = Some(now + RECHECK);
        self.check_plugin_updates(wall, CHECK_INTERVAL);
        Some(now + RECHECK)
    }

    /// 检查已关闭时丢弃正在进行的检查，其中的 `git` 随之终止，结果不再记录。
    pub(super) fn stop_plugin_update_check(&mut self) {
        let on = self.plugin_updates_on();
        if let Some(plugins) = self.plugins.as_mut().filter(|_| !on) {
            plugins.updates.running = None;
            plugins.updates.due = None;
        }
    }

    /// 打开插件页时距上次检查已超过 1 小时则检查。
    pub(in crate::app) fn plugin_updates_page_opened(&mut self) {
        self.plugin_updates_page_opened_at(SystemTime::now());
    }

    /// 与 [`App::plugin_updates_page_opened`] 相同，系统时间由 `wall` 给出。
    pub(in crate::app) fn plugin_updates_page_opened_at(&mut self, wall: SystemTime) {
        self.refresh_risk_feed(false);
        self.check_plugin_updates(wall, PAGE_INTERVAL);
    }

    /// 返回有 Git 来源、需要检查的插件标识、来源与树对象号。开发插件和重复的插件不检查。
    fn plugin_update_targets(&self) -> Vec<Target> {
        let Some(catalog) = self.plugins.as_ref().and_then(|p| p.catalog.as_ref()) else {
            return Vec::new();
        };
        catalog
            .plugins
            .iter()
            .filter(|plugin| !plugin.development && plugin.owns_values())
            .filter_map(|plugin| {
                let manifest = plugin.manifest.as_ref().ok()?;
                let id = &manifest.id;
                let source = self.state.plugin_source(id)?;
                let tree = self.state.plugin_source_tree(id).map(str::to_owned);
                let update = self.state.plugin_update(id);
                let inspected = update.and_then(|update| update.inspected.clone());
                let cached = update
                    .and_then(|update| Some((update.manifest.clone()?, update.version.clone())));
                Some(Target {
                    version: manifest.version.clone(),
                    id: id.clone(),
                    source: source.clone(),
                    tree,
                    inspected,
                    cached,
                })
            })
            .collect()
    }

    /// 距上次检查已满 `interval` 秒时在后台逐个仓库检查插件。
    ///
    /// 先按内存中的状态判断，再在后台读改写状态文件时取得这次检查：其他窗口或进程已在
    /// 这段时间内检查过时放弃。
    fn check_plugin_updates(&mut self, wall: SystemTime, interval: u64) {
        if !self.plugin_updates_on()
            || self
                .plugins
                .as_ref()
                .is_none_or(|plugins| plugins.updates.running.is_some())
        {
            return;
        }
        self.refresh_risk_feed(false);
        let now = epoch_seconds(wall);
        if !check_due(self.state.plugin_updates_checked(), now, interval) {
            return;
        }
        let mut targets = self.plugin_update_targets();
        // 列表请求结束后将用同一份索引检查版本，手动安装的 Git 插件照常检查。
        if self.community_loading() {
            targets.retain(|target| target.source.registry.is_none());
        }
        let Some(dir) = self.plugins_root().filter(|_| !targets.is_empty()) else {
            return;
        };
        let path = self.store.state_path.clone();
        if path.is_none() && !self.state.claim_plugin_update_check(now, interval) {
            return;
        }
        let current = self.state.clone();
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let updates = &mut plugins.updates;
        let (job, cancel) = PluginJob::start(&mut updates.started, &mut updates.running);
        #[cfg(test)]
        let (fake, fake_trees, fake_version) = (
            plugins.updates.remote.clone(),
            plugins.updates.trees.clone(),
            plugins.updates.version.clone(),
        );
        #[cfg(not(test))]
        let (fake, fake_trees, fake_version): (
            Option<RemoteHead>,
            Option<RemoteTrees>,
            Option<RemoteVersion>,
        ) = (None, None, None);
        let (tool, shell) = (self.git.tool.clone(), self.format.formatter.shell().clone());
        let program = self.config.git_path.clone();
        let work = move || {
            let claimed = path.is_none_or(|path| {
                let mut claimed = false;
                let _ = State::update(&path, &current, |state| {
                    claimed = state.claim_plugin_update_check(now, interval);
                });
                claimed
            });
            let mut market = None;
            let remotes = if claimed {
                let total = targets.len();
                targets.retain(|target| target.source.registry.is_none());
                let check_registry = targets.len() != total;
                let out = if targets.is_empty() {
                    Remotes::default()
                } else {
                    let (read, inspect): (ReadHead, Inspect) = match fake {
                        Some(fake) => (
                            Box::new(move |url| fake(url)),
                            Box::new(move |url, manifests| {
                                let trees = fake_trees.as_ref().and_then(|trees| trees(url).ok());
                                let versions = (manifests.iter())
                                    .map(|manifest| {
                                        let read = fake_version.as_ref()?;
                                        if !version_wanted(manifest, trees.as_ref()) {
                                            return None;
                                        }
                                        let version = read(url, &manifest.path);
                                        Some((Some(fake_blob(&manifest.path, &version)), version))
                                    })
                                    .collect();
                                (trees, versions)
                            }),
                        ),
                        None => match tool.resolve(&shell, program.as_deref()) {
                            Ok(git) => {
                                let (head, head_dir, head_cancel) =
                                    (git.clone(), dir.clone(), cancel.clone());
                                let cancel = cancel.clone();
                                (
                                    Box::new(move |url| {
                                        head.plugin_remote_head(&head_dir, url, &head_cancel)
                                    }),
                                    Box::new(move |url, manifests| {
                                        inspect_remote(&git, &dir, url, manifests, &cancel)
                                    }),
                                )
                            }
                            Err(error) => {
                                let reason = unusable(&error);
                                (
                                    Box::new(move |_| Err(reason.clone())),
                                    Box::new(|_, manifests| (None, vec![None; manifests.len()])),
                                )
                            }
                        },
                    };
                    read_remotes(targets, &cancel, read, inspect)
                };
                if check_registry && !cancel.is_cancelled() {
                    market = Some(registry::fetch());
                }
                out
            } else {
                Remotes::default()
            };
            PluginUpdateReport {
                job,
                claimed,
                checked: now,
                market,
                remotes,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let report = work();
                let _ = proxy.send_event(UserEvent::PluginUpdatesChecked(Box::new(report)));
            });
        } else {
            let report = work();
            self.plugin_updates_checked(report);
        }
    }

    /// 处理后台检查的结果：保存到状态文件，发现此前未提示过的远端提交时提示一次。
    pub(in crate::app) fn plugin_updates_checked(&mut self, report: PluginUpdateReport) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        if plugins.updates.running.as_ref().map(|job| job.id) != Some(report.job) {
            return;
        }
        plugins.updates.running = None;
        if !report.claimed {
            self.reload_state();
            return;
        }
        let mut remotes = report.remotes;
        match report.market {
            Some(Ok(index)) => {
                self.sync_registry(index);
            }
            Some(Err(error)) => {
                for target in self
                    .plugin_update_targets()
                    .into_iter()
                    .filter(|t| t.source.registry.is_some())
                {
                    remotes.results.push((target.id, Err(error.message())));
                }
            }
            None => {}
        }
        if !remotes.results.is_empty() {
            self.apply_plugin_updates(Some(report.checked), remotes);
        }
    }

    /// 同步状态与更新提示，返回是否已刷新插件视图。
    pub(super) fn registry_list_loaded(&mut self, entries: &registry::Index) -> bool {
        let mut targets = self.plugin_update_targets();
        let total = targets.len();
        targets.retain(|target| target.source.registry.is_some());
        if targets.is_empty() {
            return false;
        }
        let checked = (self.plugin_updates_on() && total == targets.len())
            .then(|| epoch_seconds(SystemTime::now()));
        let mut remotes = Remotes::default();
        remotes.read_registry(targets, entries);
        self.apply_plugin_updates(checked, remotes);
        true
    }

    fn apply_plugin_updates(&mut self, checked: Option<u64>, remotes: Remotes) {
        let fresh = remotes.results.iter().any(|(id, result)| {
            let Ok(remote) = result else {
                return false;
            };
            let installed = self.state.plugin_source(id).map(|source| &source.commit);
            let known = self.state.plugin_update(id).and_then(|u| u.remote.as_ref());
            let same = (remotes.unchanged.iter()).any(|(unchanged, _)| unchanged == id);
            installed.is_some_and(|commit| commit != remote) && known != Some(remote) && !same
        });
        let Remotes {
            results,
            unchanged,
            versions,
            registry,
        } = remotes;
        let warnings = registry
            .iter()
            .filter_map(|(id, (prior, next))| {
                if self.state.plugin_source(id) != Some(prior)
                    || prior.registry_status() == next.registry_status()
                {
                    return None;
                }
                registry::notice(next.registry_status()?).map(|message| format!("{id} · {message}"))
            })
            .collect::<Vec<_>>();
        let updates_on = self.plugin_updates_on();
        self.update_state(move |state| {
            if let Some(checked) = checked
                && state
                    .plugin_updates_checked()
                    .is_none_or(|old| old < checked)
            {
                state.claim_plugin_update_check(checked, 0);
            }
            for (id, result) in &results {
                if let Some((prior, next)) = registry.get(id) {
                    if state.plugin_source(id) != Some(prior) {
                        continue;
                    }
                    if prior != next {
                        state.record_plugin_source(id, next.clone());
                    }
                } else if state
                    .plugin_source(id)
                    .is_some_and(|source| source.registry.is_some())
                    && result.is_ok()
                {
                    // 手动 Git 检查期间已切换到市场来源。
                    continue;
                }
                if updates_on {
                    state.record_plugin_update(id, result.as_deref().map_err(String::as_str));
                }
            }
            if !updates_on {
                return;
            }
            for (id, from) in &unchanged {
                let remote = results.iter().find(|(known, _)| known == id);
                if let Some((_, Ok(to))) = remote {
                    state.advance_plugin_source(id, from, to);
                }
            }
            for (id, remote, (manifest, version)) in &versions {
                let Some(source) = state.plugin_source(id) else {
                    continue;
                };
                if source.registry.is_some() != registry.contains_key(id) {
                    continue;
                }
                let (manifest, version) = (manifest.as_deref(), version.as_deref());
                state.set_plugin_update_manifest(id, remote, manifest, version);
            }
        });
        self.refresh_plugins();
        let count = self.settings.listed.plugin_update_count();
        if !warnings.is_empty() {
            self.notify(NoticeKind::Warning, warnings.join("\n"));
        } else if fresh && count > 0 {
            self.notify_with(
                NoticeKind::Info,
                t!("settings-plugin-updates-available", count = count),
                NoticeAction::ShowSetting(Setting::PluginUpdateAll),
            );
        }
    }

    /// 返回插件是否有可用更新，以及最近一次检查结果。
    pub(super) fn plugin_update_hint(
        &self,
        plugin: &InstalledPlugin,
    ) -> (bool, Option<&PluginUpdate>) {
        if !self.plugin_updates_on() || plugin.development || !plugin.owns_values() {
            return (false, None);
        }
        let Some(id) = plugin.manifest.as_ref().ok().map(|manifest| &manifest.id) else {
            return (false, None);
        };
        let (Some(source), Some(update)) =
            (self.state.plugin_source(id), self.state.plugin_update(id))
        else {
            return (false, None);
        };
        let available = update
            .remote
            .as_ref()
            .is_some_and(|remote| *remote != source.commit);
        (available, Some(update))
    }

    /// 返回插件列表行 `row` 中「更新」按钮的矩形，第 `index` 个插件没有可用更新时为 `None`。
    ///
    /// 按钮位于开关左侧，宽度按 `measure` 量出的文字宽度计算，绘制和点击共用这份几何。
    pub(crate) fn plugin_update_rect(
        &self,
        row: &SettingRow,
        index: usize,
        measure: impl FnOnce(&str) -> f32,
    ) -> Option<Rect> {
        let info = self.settings.listed.plugin_details_page.get(index)?;
        if !info.update {
            return None;
        }
        let text_w = measure(t!("settings-plugin-update"));
        Some(plugin_update_button(
            row.control,
            row.control.x - 8.0,
            text_w,
        ))
    }

    /// 返回插件列表行 `row` 中 `(x, y)` 处是否为第 `index` 个插件的「更新」按钮。
    pub(in crate::app) fn plugin_update_at(
        &self,
        row: &SettingRow,
        index: usize,
        x: f32,
        y: f32,
    ) -> bool {
        let renderer = self.frame.renderer.as_ref();
        let font = cpui_render::Font::ui(self.fonts.ui);
        let measure = |text: &str| renderer.map_or(0.0, |r| r.font_system().measure(font, text));
        (self.plugin_update_rect(row, index, measure)).is_some_and(|rect| rect.contains(x, y))
    }

    /// 从记录的 Git 地址更新安装列表中第 `index` 个插件。
    pub(in crate::app) fn update_plugin_at(&mut self, index: usize) {
        if let Some(folder) = self.plugin_at(index).map(|plugin| plugin.folder.clone()) {
            self.update_plugin_from_git(&folder);
        }
    }

    /// 返回插件菜单「从 Git 更新」的文字，有可用更新时在下方注明。
    pub(in crate::app) fn plugin_update_menu_label(&self, title: &str) -> MenuLabel {
        let available = match self.overlays.context_menu.as_ref().map(|menu| &menu.target) {
            Some(MenuTarget::Plugin(path)) => self
                .plugin_in(path)
                .is_some_and(|plugin| self.plugin_update_hint(plugin).0),
            _ => false,
        };
        MenuLabel {
            subtitle: available.then(|| t!("settings-plugin-update-available").to_owned()),
            ..MenuLabel::plain(title)
        }
    }

    /// 插件安装或移除后清除它的更新检查结果。
    pub(super) fn forget_plugin_update(&mut self, id: &str) {
        if self.state.plugin_update(id).is_none() {
            return;
        }
        let id = id.to_owned();
        self.update_state(move |state| state.forget_plugin_update(&id));
    }

    #[cfg(test)]
    pub(crate) fn set_plugin_remote_head_for_test(
        &mut self,
        read: impl Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    ) {
        self.plugins.get_or_insert_with(Box::default).updates.remote = Some(Arc::new(read));
    }
}
