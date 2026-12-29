//! 管理本机安装的插件及其在各窗口的启用状态。

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use winc_backend::fs;
use winc_config::ApprovalKey;
use winc_config::plugin::{Permission, Plugin};
use winc_editor::format::Cancel;
use winc_i18n::t;

use super::input::context_menu::{MenuTarget, menu_below};
use super::*;

mod authoring;
pub(crate) mod background;
mod binaries;
mod candidates;
mod choose;
pub(crate) mod code;
mod community;
mod confirm;
mod contributions;
pub(in crate::app) use contributions::LoadedLocalization;
pub(crate) mod dialogs;
pub(in crate::app) mod discover;
mod dock_pages;
mod docs;
mod editor_defaults;
mod file_icons;
pub(crate) mod file_pages;
mod git;
mod grants;
pub use grants::PermissionPrompt;
pub(in crate::app) mod hidden;
pub(crate) mod inputs;
mod install;
mod interface;
mod key_rows;
mod locales;
pub(crate) mod logs;
pub(crate) mod nearest;
mod official;
pub(crate) mod page_images;
pub(crate) mod page_input;
pub(crate) mod pages;
mod panel;
pub(crate) mod pickers;
mod platforms;
mod preview_pages;
pub(in crate::app) mod problems;
mod provides;
mod reads;
mod registry;
mod risks;

/// 插件命令运行记录与机密缓存（独立于插件模块开关存续）。
#[derive(Default)]
pub(crate) struct PluginRuntime {
    /// 保存与命令触发的插件运行记录。
    pub(crate) command_runs: save_commands::SaveCommands,
    /// 插件机密设置是否已保存的缓存。
    pub(crate) secrets: secrets::SecretCache,
}
pub(crate) mod requires;
pub(crate) mod running;
pub(crate) mod save_commands;
mod scaffold;
pub(crate) mod secrets;
pub(crate) mod section_pages;
mod settings;
mod shortcuts;
pub(crate) mod sidebar_pages;
mod snippet_picker;
mod snippets;
mod sources;
mod syntax;
mod updates;
mod user_snippets;

pub(in crate::app) use authoring::check_manifest;
pub(crate) use authoring::run_command;
pub(in crate::app) use candidates::CandidateMatches;
#[cfg(test)]
pub(crate) use community::CommunityError;
pub use community::CommunityOutcome;
#[cfg(test)]
pub(crate) use community::github::{authorization, scrub};
pub(crate) use community::readme::MarketDoc;
#[cfg(test)]
pub(crate) use community::readme::parse_readme;
#[cfg(test)]
pub(crate) use community::token::{Token, resolve};
pub(in crate::app) use contributions::Contributions;
pub(crate) use contributions::PluginCommand;
pub(in crate::app) use contributions::{Bins, effective_lsp_commands};
pub(crate) use discover::choice_text;
pub use docs::PluginDocEvent;
#[cfg(test)]
pub(crate) use docs::{MAX_DOC_BYTES, MAX_OVERVIEW_BYTES};
pub(crate) use docs::{confined_file, confined_path, read_doc_image};
pub(crate) use editor_defaults::rulers;
pub(crate) use git::{PluginGitForm, PluginGitOutcome};
pub(in crate::app) use inputs::ResolvedInput;
pub(crate) use install::{TEMP_PREFIX, cleanup_stale_temps};
pub(in crate::app) use platforms::{matches_platform, program_arch, program_platform};
pub(crate) use reads::ReadDirs;
#[cfg(test)]
pub(in crate::app) use registry::SAMPLE as COMMUNITY_SAMPLE;
#[cfg(test)]
pub(in crate::app) use shortcuts::PluginKey;
pub(in crate::app) use snippets::SnippetEntry;

pub use install::{InstallPlugin, PluginOperation};
pub(in crate::app) use interface::OwnedPluginTarget;
pub(crate) use interface::{
    ICON_EDGE, IconResult, LargeSelection, MORE_BUTTON, RootEntries, VisibleButton,
};
pub(in crate::app) use interface::{PickedItem, PluginTarget};
pub(crate) use official::{CatalogScope, OfficialInstalls, OfficialOutcome, native_debugger};
pub(in crate::app) use official::{official_debugger, official_debuggers};
pub use risks::RiskProceed;
pub use sources::PluginFound;
pub use updates::PluginUpdateReport;
pub use user_snippets::SnippetFiles;
pub(in crate::app) use user_snippets::SnippetPlace;

/// 不随界面语言变化的插件资源。
#[derive(Debug, Default)]
struct CatalogAssets {
    themes: Vec<winc_theme::ThemeEntry>,
    localizations: Vec<contributions::LoadedLocalization>,
    syntax: syntax::CatalogSyntax,
    snippets: snippets::CatalogSnippets,
    icons: Vec<Option<interface::Icon>>,
    /// 各页面的 SVG 图标，顺序同清单中的页面。
    page_icons: Vec<Option<interface::Icon>>,
    /// 各文件图标条目的 SVG 图标，顺序同清单中的条目。
    file_icons: Vec<Option<interface::Icon>>,
}

/// 一个安装目录及其清单读取结果。
#[derive(Debug)]
pub struct InstalledPlugin {
    folder: PathBuf,
    raw_manifest: Option<Arc<Plugin>>,
    locales: Arc<locales::LoadedLocales>,
    manifest: Result<Plugin, String>,
    assets: Arc<CatalogAssets>,
    development: bool,
    overridden: bool,
    duplicate: Option<String>,
    docs: docs::PluginDocs,
    /// 读取时读过的各目录。
    reads: Arc<ReadDirs>,
    /// 安装目录与关键入口文件的指纹，同版本覆盖更新时触发代码插件重启。
    install_stamp: u64,
}

impl InstalledPlugin {
    fn owns_values(&self) -> bool {
        !self.overridden && self.duplicate.is_none()
    }

    fn read(folder: PathBuf, development: bool, locale: winc_i18n::Locale) -> Self {
        let mut raw = read_manifest(&folder);
        let loaded_locales = if raw.is_ok() {
            locales::load_locales(&folder)
        } else {
            locales::LoadedLocales::default()
        };
        let mut assets = CatalogAssets::default();
        if let Ok(plugin) = &mut raw {
            assets.load(&folder, plugin);
        }
        let (reads, partial) = ReadDirs::of(&folder, raw.as_ref().ok());
        if let (true, Ok(plugin)) = (partial, &mut raw) {
            let limit = reads::MAX_READ_DIRS;
            (plugin.problems).push(t!("settings-plugin-watch-limit", limit = limit));
        }
        let locales = Arc::new(loaded_locales);
        let docs = docs::PluginDocs::find(&folder);
        let install_stamp = install_stamp(&folder, raw.as_ref().ok());
        let (raw_manifest, manifest) = match raw {
            Ok(plugin) => {
                let resolved = locales::resolve(&plugin, &locales, locale);
                (Some(Arc::new(plugin)), Ok(resolved))
            }
            Err(error) => (None, Err(error)),
        };
        Self {
            folder,
            raw_manifest,
            locales,
            manifest,
            assets: Arc::new(assets),
            development,
            overridden: false,
            duplicate: None,
            docs,
            reads: Arc::new(reads),
            install_stamp,
        }
    }

    fn relocalize(&self, locale: winc_i18n::Locale) -> Self {
        let manifest = match (&self.raw_manifest, &self.manifest) {
            (Some(raw), _) => Ok(locales::resolve(raw, &self.locales, locale)),
            (None, Err(error)) => Err(error.clone()),
            (None, Ok(plugin)) => Ok(plugin.clone()),
        };
        let duplicate = self.duplicate.as_ref().map(|existing| {
            manifest.as_ref().ok().map_or_else(
                || existing.clone(),
                |plugin| t!("settings-plugin-duplicate", id = plugin.id.as_str()),
            )
        });
        Self {
            folder: self.folder.clone(),
            raw_manifest: self.raw_manifest.clone(),
            locales: Arc::clone(&self.locales),
            manifest,
            assets: Arc::clone(&self.assets),
            development: self.development,
            overridden: self.overridden,
            duplicate,
            docs: self.docs.clone(),
            reads: Arc::clone(&self.reads),
            install_stamp: self.install_stamp,
        }
    }

    fn name(&self) -> &str {
        self.manifest.as_ref().map_or_else(
            |_| {
                self.folder
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
            },
            |manifest| manifest.name.as_str(),
        )
    }

    /// 返回标识为 `id` 时本插件的批准记录归属：开发插件按目录单独记录。
    fn approval_key<'a>(&'a self, id: &'a str) -> ApprovalKey<'a> {
        ApprovalKey {
            id,
            development: self.development.then_some(self.folder.as_path()),
        }
    }

    fn approval(&self) -> Option<PluginApproval> {
        let plugin =
            self.manifest.as_ref().ok().filter(|plugin| {
                plugin.compatible && !self.overridden && self.duplicate.is_none()
            })?;
        Some(PluginApproval {
            folder: self.folder.clone(),
            development: self.development,
            id: plugin.id.clone(),
            version: plugin.version.clone(),
            permissions: plugin.permissions.clone(),
            change: None,
        })
    }
}

/// 清单文件的字节数上限（1 MiB）：清单在后台和安装时整个读入并解析，实际的清单为几十 KiB。
const MAX_MANIFEST_BYTES: usize = 1 << 20;

#[allow(clippy::disallowed_methods, reason = "插件目录始终位于本机")]
fn hash_file_meta(hasher: &mut std::hash::DefaultHasher, path: &Path) {
    use std::hash::Hash;
    let Ok(meta) = std::fs::metadata(path) else {
        return;
    };
    meta.len().hash(hasher);
    if let Ok(mtime) = meta.modified()
        && let Ok(d) = mtime.duration_since(std::time::UNIX_EPOCH)
    {
        d.as_secs().hash(hasher);
        d.subsec_nanos().hash(hasher);
    }
}

#[allow(clippy::disallowed_methods, reason = "插件目录始终位于本机")]
fn install_stamp(folder: &Path, plugin: Option<&Plugin>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    install::install_epoch(folder).hash(&mut hasher);
    if let Ok(meta) = std::fs::metadata(folder) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            meta.dev().hash(&mut hasher);
            meta.ino().hash(&mut hasher);
        }
        if let Ok(mtime) = meta.modified()
            && let Ok(d) = mtime.duration_since(std::time::UNIX_EPOCH)
        {
            d.as_secs().hash(&mut hasher);
            d.subsec_nanos().hash(&mut hasher);
        }
    }
    hash_file_meta(&mut hasher, &folder.join("plugin.json"));
    binaries::installed_digest(folder).hash(&mut hasher);
    if let Some(main) = plugin.and_then(|p| p.main.as_ref()) {
        for word in winc_config::split_tool_command(&main.command, None).unwrap_or_default() {
            let expanded = word.replace("${plugin:dir}", &folder.to_string_lossy());
            let candidate = PathBuf::from(&expanded);
            let target = if candidate.is_absolute() {
                candidate.starts_with(folder).then_some(candidate)
            } else {
                Some(folder.join(candidate))
            };
            if let Some(path) = target
                && std::fs::metadata(&path).is_ok_and(|m| m.is_file())
            {
                hash_file_meta(&mut hasher, &path);
            }
        }
    }
    hasher.finish()
}

/// 读取清单文件 `path` 的文字。
///
/// # Errors
///
/// 没有这个普通文件、超过 [`MAX_MANIFEST_BYTES`] 或无法按 UTF-8 读取时返回说明。
fn manifest_text(path: &Path) -> Result<String, String> {
    let size = (fs::symlink_metadata(path).ok())
        .filter(|metadata| metadata.is_file())
        .map(|metadata| metadata.len)
        .ok_or_else(|| t!("settings-plugin-no-manifest").to_owned())?;
    if size > MAX_MANIFEST_BYTES as u64 {
        return Err(t!("settings-plugin-manifest-too-large").to_owned());
    }
    fs::read_to_string(path).map_err(|error| error.to_string())
}

fn read_manifest(folder: &Path) -> Result<Plugin, String> {
    let text = manifest_text(&folder.join("plugin.json"))?;
    let plugin = Plugin::parse(&text, winc_version::VERSION)?;
    if !plugin.compatible
        && official::is_official(&plugin.id)
        && winc_config::compare_versions(winc_version::VERSION, official::WINC).is_lt()
    {
        return Plugin::parse(&text, official::WINC);
    }
    Ok(plugin)
}

fn read_localized_manifest(folder: &Path) -> Result<Plugin, String> {
    let raw = read_manifest(folder)?;
    let loaded = locales::load_locales(folder);
    Ok(locales::resolve(&raw, &loaded, crate::current_locale()))
}

/// 插件目录 `root` 中没有清单引用的文件 `file` 时返回说明，用于代替系统的错误信息。
fn missing_source(root: &Path, file: &Path) -> Option<String> {
    let missing = fs::symlink_metadata(root.join(file))
        .is_err_and(|error| error.kind() == io::ErrorKind::NotFound);
    missing.then(|| {
        t!(
            "settings-plugin-file-missing",
            path = file.to_string_lossy()
        )
    })
}

fn read_plugin_source(
    root: &Path,
    file: &Path,
    too_large: impl FnOnce(usize) -> String,
) -> Result<String, String> {
    let path =
        winc_config::files::canonicalize(root.join(file)).map_err(|error| error.to_string())?;
    if !path.starts_with(root) || !fs::is_file(&path) {
        return Err(t!("settings-plugin-invalid-package").to_owned());
    }
    let limit = winc_syntax::runtime::MAX_DEFINITION_BYTES;
    let (data, _) =
        fs::read_range(&path, 0, (limit + 1) as u32).map_err(|error| error.to_string())?;
    if data.len() > limit {
        return Err(too_large(limit));
    }
    String::from_utf8(data).map_err(|error| error.to_string())
}

/// 插件目录及其已读出的清单。
#[derive(Debug)]
pub struct PluginCatalog {
    folder: PathBuf,
    locale: winc_i18n::Locale,
    plugins: Vec<InstalledPlugin>,
    problem: Option<String>,
}

impl PluginCatalog {
    fn plugin_in(&self, folder: &Path) -> Option<&InstalledPlugin> {
        self.plugins.iter().find(|plugin| plugin.folder == folder)
    }

    /// 读取 `scope` 内的插件。来自相同标识的重复目录只让第一项生效。读取插件目录期间持有其共享锁。
    pub(crate) fn load_scope(
        folder: PathBuf,
        scope: &CatalogScope,
        active: impl Fn() -> bool,
    ) -> Self {
        let _shared = install::share_plugins(&folder);
        let locale = crate::current_locale();
        let (mut plugins, problem) = match fs::read_dir(&folder) {
            Ok(entries) => (
                entries
                    .take_while(|_| active())
                    .filter_map(Result::ok)
                    .filter(|entry| entry.kind.is_dir() && install::holds_plugin(&entry.name))
                    .filter(|entry| scope.reads(&entry.path()))
                    .map(|entry| InstalledPlugin::read(entry.path(), false, locale))
                    .collect::<Vec<_>>(),
                None,
            ),
            Err(error) if fs::is_absent(&error) => (Vec::new(), None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        plugins.extend(
            (scope.dev.iter())
                .take_while(|_| active())
                .map(|path| InstalledPlugin::read(path.clone(), true, locale)),
        );
        let id = |plugin: &InstalledPlugin| plugin.manifest.as_ref().ok().map(|m| m.id.clone());
        plugins
            .sort_by_cached_key(|plugin| (id(plugin), !plugin.development, plugin.folder.clone()));
        let mut previous = None;
        for plugin in &mut plugins {
            let Some(id) = id(plugin) else { continue };
            match &previous {
                Some((old, development)) if old == &id => {
                    if *development && !plugin.development {
                        plugin.overridden = true;
                    } else {
                        plugin.duplicate = Some(t!("settings-plugin-duplicate", id = id.as_str()));
                    }
                }
                _ => previous = Some((id, plugin.development)),
            }
        }
        Self {
            folder,
            locale,
            plugins,
            problem,
        }
    }

    /// 返回读取时读过的各目录：插件目录本身和各插件读过的目录。
    pub(crate) fn reads(&self) -> ReadDirs {
        let mut dirs = ReadDirs::default();
        dirs.list(&self.folder);
        for plugin in &self.plugins {
            dirs.merge(&plugin.reads);
        }
        dirs
    }

    /// 按新的界面语言在内存中重新解析清单文本，不重新读取磁盘。
    pub(crate) fn relocalize(&self, locale: winc_i18n::Locale) -> Self {
        Self {
            folder: self.folder.clone(),
            locale,
            plugins: self
                .plugins
                .iter()
                .map(|plugin| plugin.relocalize(locale))
                .collect(),
            problem: self.problem.clone(),
        }
    }
}

/// 用户确认时所见的插件身份和权限。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginApproval {
    folder: PathBuf,
    development: bool,
    id: String,
    version: String,
    permissions: Vec<Permission>,
    change: Option<(Permission, bool)>,
}

impl PluginApproval {
    /// 返回批准记录的归属。
    fn key(&self) -> ApprovalKey<'_> {
        ApprovalKey {
            id: &self.id,
            development: self.development.then_some(self.folder.as_path()),
        }
    }

    fn project_allowed(&self) -> String {
        hidden::project_allowed(
            &self.folder,
            self.development,
            &self.version,
            &self.permissions,
        )
    }
}

/// 用户看到提示时，项目所请求的具体插件。
#[derive(Debug, PartialEq, Eq)]
pub struct ProjectPluginPrompt {
    key: PathBuf,
    plugin: PluginApproval,
}

/// 插件安装和更新检查各自持有一个任务，取消或替换时终止后台操作。
#[derive(Debug)]
struct PluginJob {
    id: u64,
    cancel: Cancel,
}

impl PluginJob {
    fn start(started: &mut u64, running: &mut Option<Self>) -> (u64, Cancel) {
        *started += 1;
        let id = *started;
        let cancel = Cancel::default();
        *running = Some(Self {
            id,
            cancel: cancel.clone(),
        });
        (id, cancel)
    }
}

impl Drop for PluginJob {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// 项目配置中允许使用的插件。
#[derive(Debug, Default)]
pub(crate) struct Plugins {
    catalog: Option<Arc<PluginCatalog>>,
    project: Option<ProjectPlugins>,
    on: Vec<PluginStatus>,
    active: Contributions,
    interface: interface::WindowInterface,
    syntax: Option<syntax::WindowSyntax>,
    notes: Vec<Vec<String>>,
    problems: problems::PluginProblems,
    base_themes: Option<Arc<Themes>>,
    git: git::PluginGitState,
    community: community::CommunityState,
    updates: updates::PluginUpdateState,
    docs: docs::DocTabs,
    /// 本窗口打开的插件页面。
    pages: pages::PluginPages,
    /// 终端停靠栏中的页面标签。
    dock: dock_pages::DockPages,
    previews: preview_pages::Previews,
    /// 本窗口运行着的代码插件进程。
    code: code::CodeProcesses,
    /// 插件页面中图片的槽位和后台解码。
    images: page_images::PageImages,
    timers: page_input::timers::Timers,
    user_snippets: user_snippets::UserSnippets,
    /// 本窗口当前的项目开启提示；同一路径的新一轮请求持有不同的实例。
    project_prompts: BTreeMap<PathBuf, Arc<ProjectPluginPrompt>>,
    permission_prompts: BTreeMap<PathBuf, std::sync::Weak<PermissionPrompt>>,
    deferred_permission_prompts: Vec<(PathBuf, String)>,
    /// 打开着的带 `discover` 的选项菜单及其查找。
    discover: Option<Box<discover::DiscoverMenu>>,
    /// 最近一次查找得到的 WSL 或远端主机上用户的主目录，用于把路径写短。
    discover_home: Option<(winc_editor::format::ToolPlace, String)>,
    /// 本会话已弹窗提示过阻止状态的恶意插件标识。
    risk_warned: BTreeSet<String>,
    /// 是否有举报请求正在后台提交。
    report_busy: bool,
}

impl Plugins {
    fn project_plugin_requests(&self) -> impl Iterator<Item = (PathBuf, &InstalledPlugin)> {
        self.project
            .as_ref()
            .zip(self.catalog.as_deref())
            .into_iter()
            .flat_map(move |(project, catalog)| {
                catalog
                    .plugins
                    .iter()
                    .zip(&self.on)
                    .filter_map(move |(plugin, status)| {
                        if *status != PluginStatus::ProjectPending {
                            return None;
                        }
                        let id = &plugin.manifest.as_ref().ok()?.id;
                        Some((hidden::project_switch_key(&project.root, id), plugin))
                    })
            })
    }

    pub(super) fn contributions(&self) -> &Contributions {
        &self.active
    }

    /// 安装清单已读好，有项目时项目的插件设置也已读好。
    pub(super) fn settled(&self) -> bool {
        self.catalog.is_some() && self.project.as_ref().is_none_or(|project| project.loaded)
    }
}

/// 后台读取项目的插件设置所得的结果。
#[derive(Debug)]
pub struct ProjectPlugins {
    problems: Vec<winc_config::ConfigProblem>,
    root: PathBuf,
    requested: Instant,
    active: BTreeMap<String, bool>,
    loaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PluginStatus {
    Revoked,
    On,
    Off,
    ProjectOff,
    ProjectPending,
    Incompatible,
    Overridden,
    Error,
}

impl PluginStatus {
    fn label(self) -> &'static str {
        match self {
            Self::Revoked => t!("settings-plugin-blocked-label"),
            Self::On => t!("settings-plugin-on"),
            Self::Off => t!("settings-plugin-off"),
            Self::ProjectOff => t!("settings-plugin-project-off"),
            Self::ProjectPending => t!("settings-plugin-project-pending"),
            Self::Overridden => t!("settings-plugin-overridden"),
            Self::Incompatible => t!("settings-plugin-incompatible"),
            Self::Error => t!("settings-plugin-error"),
        }
    }
}

fn status(
    plugin: &InstalledPlugin,
    state: &State,
    global: &BTreeMap<String, bool>,
    project: Option<&ProjectPlugins>,
) -> PluginStatus {
    use hidden::Blocked;
    match hidden::blocked(plugin, state, global, project) {
        None => PluginStatus::On,
        Some(Blocked::Revoked) => PluginStatus::Revoked,
        Some(Blocked::Overridden) => PluginStatus::Overridden,
        Some(Blocked::Duplicate | Blocked::Manifest) => PluginStatus::Error,
        Some(Blocked::Incompatible) => PluginStatus::Incompatible,
        Some(Blocked::NotApproved | Blocked::ProjectLoading | Blocked::Off) => PluginStatus::Off,
        Some(Blocked::ProjectOff) => PluginStatus::ProjectOff,
        Some(Blocked::ProjectPending) => PluginStatus::ProjectPending,
    }
}

impl App {
    /// 插件模块是否开启。
    pub(crate) fn plugins_enabled(&self) -> bool {
        self.config.plugins_enabled == Some(true)
    }

    pub(super) fn plugins_config_changed(&mut self) {
        self.stop_plugin_update_check();
        let catalog = (self.plugins.as_ref()).and_then(|plugins| plugins.catalog.as_deref());
        if self.plugins_used(catalog) {
            if !self.plugins_enabled() {
                self.keep_official_plugins();
            }
            if self
                .plugins
                .as_ref()
                .is_none_or(|plugins| plugins.catalog.is_none())
            {
                self.plugins.get_or_insert_with(Box::default);
                self.load_project_plugins();
            }
            self.install_used_plugins();
            self.sync_snippet_folders();
            self.refresh_plugins();
        } else {
            self.install_used_plugins();
            self.receive_plugins(None);
        }
    }

    /// 取消插件值的输入状态、关闭按插件下标定位的右键菜单，并清理重置链接命中区。
    pub(super) fn clear_plugin_ui_interaction(&mut self, cancel_editing: bool) {
        self.hits
            .reset_links
            .retain(|(setting, _)| !matches!(setting, Setting::PluginValue(..)));
        self.pointer.settings_plugin_pressed = None;
        if cancel_editing
            && self
                .settings
                .editing
                .as_ref()
                .is_some_and(|(setting, _)| matches!(setting, Setting::PluginValue(..)))
        {
            self.settings_cancel_field();
        }
        if self.overlays.context_menu.as_ref().is_some_and(|menu| {
            matches!(
                menu.target,
                MenuTarget::Plugin(_)
                    | MenuTarget::CommunityPlugin(_)
                    | MenuTarget::PluginChoice(_)
                    | MenuTarget::Snippet(_)
                    | MenuTarget::Language(_)
                    | MenuTarget::AddLanguage(_)
                    | MenuTarget::SkipOnSave
            )
        }) {
            self.overlays.context_menu = None;
            self.overlays.menu_button = None;
        }
    }

    /// 更新安装清单，再应用本窗口的项目设置和已批准的权限。
    pub(crate) fn receive_plugins(&mut self, catalog: Option<Arc<PluginCatalog>>) {
        let locale = crate::current_locale();
        let catalog = catalog.map(|catalog| {
            if catalog.locale == locale {
                catalog
            } else {
                Arc::new(catalog.relocalize(locale))
            }
        });
        if self.plugins_used(catalog.as_deref()) {
            let page_kept = self.plugin_page_kept(catalog.as_deref());
            self.clear_plugin_ui_interaction(!page_kept);
            let new = self.plugins.is_none();
            self.plugins.get_or_insert_with(Box::default).catalog = catalog;
            if let Some(index) = self.settings.listed.plugin_page
                && !self.settings_searching()
                && !page_kept
            {
                self.settings.selected = Setting::PluginHeader(index);
                self.settings.error = None;
            }
            self.reconcile_plugin_input();
            if new {
                self.load_project_plugins();
            }
        } else {
            self.clear_plugin_ui_interaction(true);
            self.close_plugin_module();
            if let Some(mut plugins) = self.plugins.take() {
                self.remove_plugin_problems(plugins.problems);
                if let Some(syntax) = plugins.syntax.take() {
                    syntax.clear();
                }
                if let Some(base) = plugins.base_themes.take() {
                    self.replace_themes(base);
                }
                self.plugin_contributions_changed(plugins.active);
                if let Some(pages) = plugins.pages.detached_pages() {
                    self.plugins = Some(Box::new(Plugins {
                        pages,
                        ..Plugins::default()
                    }));
                }
            }
        }
        if self.plugins.is_none() || !self.plugins_enabled() {
            self.resume_page_close();
        }
        self.update_official_plugins();
        self.carry_development_approvals();
        self.notify_deferred_permissions();
        self.forget_plugin_log_tabs();
        self.refresh_plugins();
        if self.plugins_enabled() {
            self.refresh_risk_feed(false);
            self.enforce_installed_risks();
        }
        if self.overlays.picker.open && self.picker_lists_commands() {
            self.picker_refresh();
        }
        self.resume_waiting_debug();
    }

    /// 界面语言切换后按已加载的翻译表立即刷新全部插件文案。
    pub(in crate::app) fn relocalize_plugins(&mut self) {
        let Some(catalog) = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref())
            .map(|catalog| Arc::new(catalog.relocalize(crate::current_locale())))
        else {
            self.refresh_plugin_details();
            return;
        };
        self.receive_plugins(Some(catalog));
    }

    pub(super) fn load_project_plugins(&mut self) {
        self.clear_plugin_problems_if_project_changed();
        self.sync_snippet_folders();
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            plugins.project = None;
            self.refresh_plugins();
            self.reconcile_plugin_input();
            return;
        };
        let requested = Instant::now();
        if plugins
            .project
            .as_ref()
            .is_none_or(|project| project.root != root)
        {
            plugins.project = Some(ProjectPlugins {
                problems: Vec::new(),
                root: root.clone(),
                requested,
                active: BTreeMap::new(),
                loaded: false,
            });
            self.refresh_plugins();
            self.reconcile_plugin_input();
        } else if let Some(plugins) = &mut self.plugins
            && let Some(project) = &mut plugins.project
        {
            project.requested = requested;
        }
        let load = move || {
            let (active, problems) = Config::load_project_plugins(&root);
            ProjectPlugins {
                problems,
                root,
                requested,
                active,
                loaded: true,
            }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::ProjectPlugins(Box::new(load())));
            });
        } else {
            self.project_plugins_loaded(load());
        }
    }

    pub(super) fn project_plugins_loaded(&mut self, mut project: ProjectPlugins) {
        if let Some(plugins) = &mut self.plugins
            && plugins
                .project
                .as_ref()
                .is_some_and(|old| old.root == project.root && old.requested == project.requested)
        {
            let problems = std::mem::take(&mut project.problems);
            let root = project.root.clone();
            plugins.project = Some(project);
            self.project_problems(&root, &problems);
            self.refresh_plugins();
            self.resume_waiting_debug();
        }
    }

    pub(crate) fn refresh_plugins(&mut self) {
        let platform = self
            .plugins
            .as_ref()
            .and_then(|_| program_platform(self.plugin_folder()));
        let config = settings::project::config(&self.config, &self.state, self.editor.root());
        if let Some(plugins) = &mut self.plugins {
            plugins.on.clear();
            if let Some(catalog) = &plugins.catalog {
                plugins.on.extend(catalog.plugins.iter().map(|plugin| {
                    status(
                        plugin,
                        &self.state,
                        &self.config.plugins_active,
                        plugins.project.as_ref(),
                    )
                }));
            }
            let (mut active, notes, syntax) =
                Contributions::collect(plugins, &config, &self.state, platform);
            syntax::WindowSyntax::apply(
                &mut plugins.syntax,
                syntax,
                &mut active.files,
                self.link.proxy.as_ref(),
            );
            let layers = &plugins.user_snippets.layers;
            active
                .snippets
                .apply_user(layers, |id| active.files.by_id(id));
            plugins.notes = notes;
            if plugins.active != active {
                let old = std::mem::replace(&mut plugins.active, active);
                self.plugin_contributions_changed(old);
            }
            self.refresh_plugin_details();
            self.refresh_community_view();
            self.refresh_format_on_save_note();
            self.ask_about_project_plugins();
        } else {
            self.settings.listed.plugins = 0;
            self.settings.listed.plugin_details.clear();
            self.settings.listed.plugin_detail_text.clear();
            self.settings.listed.plugin_provides.clear();
            self.settings.listed.plugin_runs.clear();
            self.settings.listed.plugin_shown.clear();
            self.settings.listed.plugin_shown_note = None;
            self.settings.listed.plugin_file_pages.clear();
            self.settings.listed.plugin_details_page.clear();
            self.settings.listed.plugin_values.clear();
            self.settings.listed.plugin_inputs.clear();
            self.settings.listed.plugin_keys.clear();
            self.settings.listed.community = Default::default();
            self.settings.local_readme_cache.clear();
            self.settings.plugin_md_layout = None;
            self.sync_plugin_page();
        }
        self.refresh_config_languages();
        self.settle_settings_selection();
        if self.settings.open {
            self.settings.cache = None;
            self.settings.scroll_base = None;
            self.settings.hover = self.settings.hover.filter(|part| {
                !matches!(
                    part,
                    SettingsPart::PluginMenu(_)
                        | SettingsPart::PluginSearchHit(_)
                        | SettingsPart::Switch(Setting::Plugin(_) | Setting::PluginHeader(_))
                )
            });
            self.request_redraw();
        }
        self.code_settled();
        self.settle_page_waits();
    }

    /// 只接受仍属于本轮项目请求的提示。历史保留的旧实例不能批准后来重新提交的请求。
    pub(in crate::app) fn accept_project_plugin_prompt(
        &mut self,
        prompt: Arc<ProjectPluginPrompt>,
    ) {
        let current = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.project_prompts.get(&prompt.key));
        if current.is_some_and(|current| Arc::ptr_eq(current, &prompt)) {
            self.allow_project_plugin(
                prompt.key.clone(),
                prompt.plugin.project_allowed(),
                prompt.plugin.folder.clone(),
                true,
            );
        }
    }

    /// 记录项目许可；只有用户主动切换设置时才可覆盖已有决定。
    fn allow_project_plugin(
        &mut self,
        key: PathBuf,
        choice: String,
        folder: PathBuf,
        from_notice: bool,
    ) {
        self.update_state(move |state| {
            if !from_notice
                || !state
                    .approved_commands()
                    .iter()
                    .any(|(path, value)| path == &key && (value == "off" || value == &choice))
            {
                state.approve_command_only(&key, &choice);
            }
        });
        self.refresh_plugins();
        self.notify_pending_permissions(&folder);
        self.request_redraw();
    }

    /// 项目请求开启用户已关闭的插件、且用户没有对此做过决定时提示一次。
    fn ask_about_project_plugins(&mut self) {
        if !self.plugins_enabled() {
            return;
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let decided = |key: &Path| self.state.command_approved(key, "off");
        let pending: BTreeMap<_, _> = plugins
            .project_plugin_requests()
            .filter(|(key, _)| !decided(key))
            .filter_map(|(key, plugin)| Some((key, (plugin.approval()?, plugin.name().to_owned()))))
            .collect();
        plugins.project_prompts.retain(|key, prompt| {
            pending
                .get(key)
                .is_some_and(|(plugin, _)| *plugin == prompt.plugin)
        });
        let mut notices = Vec::new();
        for (key, (plugin, name)) in pending {
            if let std::collections::btree_map::Entry::Vacant(entry) =
                plugins.project_prompts.entry(key.clone())
            {
                let prompt = Arc::new(ProjectPluginPrompt { key, plugin });
                entry.insert(prompt.clone());
                let message = t!("settings-plugin-project-request", name = name);
                notices.push((message, NoticeAction::AllowProjectPlugin(prompt)));
            }
        }
        for (message, action) in notices {
            self.notify_with(NoticeKind::Warning, message, action);
        }
    }

    fn plugin_in(&self, folder: &Path) -> Option<&InstalledPlugin> {
        self.plugins.as_ref()?.catalog.as_ref()?.plugin_in(folder)
    }

    fn plugin_at(&self, index: usize) -> Option<&InstalledPlugin> {
        self.plugins.as_ref()?.catalog.as_ref()?.plugins.get(index)
    }

    fn plugin_details(&self, index: usize) -> Option<(String, String, winc_layout::PluginPageRow)> {
        let plugin = self.plugin_at(index)?;
        let current = *self.plugins.as_ref()?.on.get(index)?;
        let label = match self.plugin_tools_only(index) {
            true => t!("settings-plugin-tools-only"),
            false => current.label(),
        };
        let mut summary = vec![label.to_owned()];
        let mut details = Vec::new();
        let (update, check) = self.plugin_update_hint(plugin);
        let mut page = winc_layout::PluginPageRow {
            update,
            name: plugin.name().to_owned(),
            status: label.to_owned(),
            on: current == PluginStatus::On,
            docs: plugin.docs.kinds(),
            ..Default::default()
        };
        match &plugin.manifest {
            Ok(manifest) => {
                summary.extend(platforms::platform_status(manifest.platforms));
                let newer = check
                    .filter(|result| update && result.inspected == result.remote)
                    .and_then(|result| result.version.as_deref())
                    .filter(|version| {
                        winc_config::compare_versions(version, &manifest.version).is_gt()
                    });
                let version = match newer {
                    Some(new) => t!(
                        "settings-plugin-version-update",
                        old = manifest.version.as_str(),
                        new = new
                    ),
                    None => manifest.version.clone(),
                };
                summary.extend([version.clone(), manifest.id.clone()]);
                page.version = Some(version);
                page.id = Some(manifest.id.clone());
                page.categories.clone_from(&manifest.categories);
                if !plugin.development
                    && let Some(notice) = self
                        .state
                        .plugin_source(&manifest.id)
                        .and_then(winc_config::PluginSource::registry_status)
                        .and_then(registry::notice)
                {
                    details.push(notice.clone());
                    page.problems.push(notice);
                }
                if !plugin.development
                    && let Some(risk) =
                        risks::match_installed(&manifest.id, self.state.plugin_source(&manifest.id))
                {
                    let notice = t!("settings-plugin-risk-detail", reason = risk.reason.as_str());
                    details.push(notice.clone());
                    page.problems.push(notice);
                }
                if plugin.owns_values() {
                    page.own = self.own_plugin_values(&manifest.id).is_some();
                    page.changed = self.plugin_settings_changed(manifest);
                }
                page.description.clone_from(&manifest.description);
                if !manifest.description.is_empty() {
                    details.push(manifest.description.clone());
                }
                if !plugin.development
                    && plugin.owns_values()
                    && let Some(source) = self.state.plugin_source(&manifest.id)
                {
                    details.push(t!(
                        "settings-plugin-consent-source",
                        url = source.url.as_str()
                    ));
                }
                let secret_titles: Vec<&str> = (manifest.settings.iter())
                    .filter(|setting| setting.is_secret())
                    .map(|setting| setting.title.as_str())
                    .collect();
                if !secret_titles.is_empty() {
                    let settings = secret_titles.join(t!("settings-list-separator"));
                    details.push(t!("settings-plugin-secrets", settings = settings));
                }
                if let Some(duplicate) = &plugin.duplicate {
                    page.problems.push(duplicate.clone());
                }
                if current == PluginStatus::Incompatible {
                    page.problems.push(t!(
                        "settings-plugin-requires-winc",
                        version = manifest.winc.as_str()
                    ));
                }
                page.problems.extend(manifest.problems.iter().cloned());
            }
            Err(error) => {
                summary.push(error.clone());
                page.problems.push(error.clone());
            }
        }
        if plugin.development {
            details.push(t!("settings-plugin-development").to_owned());
            details.push(plugin.folder.display().to_string());
        }
        if let Some(reason) = check.and_then(|result| result.error.as_deref()) {
            details.push(t!("settings-plugin-update-failed", reason = reason));
        }
        if let Some(notes) = self.plugins.as_ref()?.notes.get(index) {
            page.problems.extend(notes.iter().cloned());
        }
        if let Some(syntax) = &self.plugins.as_ref()?.syntax {
            page.problems.extend(syntax.problems(index));
        }
        Some((summary.join(" · "), details.join(" · "), page))
    }

    pub(super) fn refresh_plugin_details(&mut self) {
        let count = self.plugins.as_ref().map_or(0, |plugins| plugins.on.len());
        let mut summaries = Vec::with_capacity(count);
        let mut details = Vec::with_capacity(count);
        let mut pages = Vec::with_capacity(count);
        for index in 0..count {
            if let Some((summary, detail, page)) = self.plugin_details(index) {
                summaries.push(summary);
                details.push(detail);
                pages.push(page);
            }
        }
        let identity = |row: &winc_layout::PluginPageRow| (row.name.clone(), row.id.clone());
        let listed = &mut self.settings.listed;
        // 插件增减时重新排列，只有开关状态改变时保持原有顺序。
        let changed =
            !(listed.plugin_details_page.iter().map(identity)).eq(pages.iter().map(identity));
        listed.plugins = count;
        listed.plugin_details = summaries;
        listed.plugin_detail_text = details;
        listed.plugin_details_page = pages;
        if changed {
            listed.sort_installed();
            self.settings.local_readme_cache.clear();
            self.settings.plugin_md_layout = None;
        }
        self.refresh_plugin_values();
        self.refresh_plugin_provides();
        self.refresh_plugin_runs();
    }

    /// 返回插件行的名称及其状态是否需要留意。
    pub(crate) fn plugin_row(&self, index: usize) -> Option<(&str, bool)> {
        let plugin = self.plugin_at(index)?;
        let current = *self.plugins.as_ref()?.on.get(index)?;
        Some((
            plugin.name(),
            matches!(
                current,
                PluginStatus::Error
                    | PluginStatus::Revoked
                    | PluginStatus::Incompatible
                    | PluginStatus::ProjectOff
                    | PluginStatus::Overridden
            ) || plugin.manifest.as_ref().is_ok_and(|manifest| {
                !manifest
                    .platforms
                    .contains(winc_config::plugin::Platform::LOCAL)
            }),
        ))
    }

    /// 返回无法读取插件目录时的错误。
    pub(crate) fn plugin_catalog_problem(&self) -> Option<&str> {
        self.plugins.as_ref()?.catalog.as_ref()?.problem.as_deref()
    }

    pub(super) fn set_plugin(&mut self, index: usize, on: bool) {
        if on {
            let revoked =
                self.plugins.as_ref().and_then(|p| p.on.get(index)) == Some(&PluginStatus::Revoked);
            let risk = self.plugin_at(index).and_then(|plugin| {
                if plugin.development {
                    return None;
                }
                let manifest = plugin.manifest.as_ref().ok()?;
                let hit =
                    risks::match_installed(&manifest.id, self.state.plugin_source(&manifest.id))?;
                Some((
                    manifest.id.clone(),
                    plugin.name().to_owned(),
                    plugin.folder.clone(),
                    hit,
                ))
            });
            if let Some((id, name, folder, hit)) = risk {
                if hit.action == risks::RiskAction::Block {
                    self.show_risk_blocked_installed(&name, &hit.reason, folder);
                    return;
                }
                if !revoked {
                    self.show_risk_warning_dialog(
                        &name,
                        &hit.reason,
                        false,
                        false,
                        RiskProceed::EnableInstalled { index, id },
                    );
                    return;
                }
            }
            if revoked {
                self.notify(NoticeKind::Warning, t!("settings-plugin-blocked"));
                return;
            }
        }
        let Some(plugin) = self.plugin_at(index) else {
            return;
        };
        let Some(approval) = plugin.approval() else {
            return;
        };
        if !on {
            let id = approval.id.clone();
            self.after_page_messages(Some(&approval.id), None, move |app| {
                if app
                    .plugin_at(index)
                    .and_then(|p| p.approval())
                    .is_some_and(|a| a.id == id)
                {
                    app.apply_plugin_switch(index, false);
                }
            });
            return;
        }
        self.apply_plugin_switch(index, true);
    }

    fn apply_plugin_switch(&mut self, index: usize, on: bool) {
        let Some(plugin) = self.plugin_at(index) else {
            return;
        };
        let Some(approval) = plugin.approval() else {
            return;
        };
        // 项目请求开启本插件时，开关记录用户对此项目的决定。
        let requested = self.plugins.as_ref().and_then(|plugins| {
            let project = plugins.project.as_ref()?;
            (project.active.get(&approval.id) == Some(&true))
                .then(|| hidden::project_switch_key(&project.root, &approval.id))
        });
        if !on {
            if self.keep_editing_pages_anywhere(Some(&approval.id)) {
                return;
            }
            self.forget_used_plugin(&approval.id);
            if let Some(key) = &requested {
                let key = key.clone();
                self.update_state(move |state| state.approve_command_only(&key, "off"));
            }
            self.config.plugins_active.insert(approval.id, false);
            self.refresh_plugins();
            self.save_config();
            return;
        }
        // 官方插件自动安装时的批准只用于其工具，首次开启时仍须确认权限。
        let approved = !(official::provides(plugin, &self.state)
            && !self.config.plugins_active.contains_key(&approval.id))
            && self
                .state
                .plugin_grants(approval.key(), &approval.version, &approval.permissions)
                .is_some();
        if approved && let Some(key) = requested {
            self.allow_project_plugin(
                key,
                approval.project_allowed(),
                approval.folder.clone(),
                false,
            );
            return;
        }
        if approved {
            let folder = approval.folder.clone();
            self.approve_plugin(approval);
            self.notify_pending_permissions(&folder);
            return;
        }
        if plugin.development {
            if approval.permissions.is_empty() {
                self.approve_plugin(approval);
                return;
            }
            let message = t!("settings-plugin-enable", name = plugin.name());
            let labels = approval
                .permissions
                .iter()
                .map(Permission::label)
                .collect::<Vec<_>>();
            let detail = format!(
                "{}\n\n{}",
                t!("settings-plugin-permission-detail"),
                labels.join("\n")
            );
            self.show_confirm(
                &message,
                &detail,
                t!("settings-plugin-enable-button"),
                move |ok| ok.then(|| UserEvent::PluginApproved(Box::new(approval.clone()))),
            );
            return;
        }
        let source = self.state.plugin_source(&approval.id);
        let message = match source.is_some_and(official::is_ours) {
            true => t!("settings-plugin-enable", name = plugin.name()),
            false => t!("settings-plugin-consent-title", name = plugin.name()),
        };
        let (lines, programs) = self.plugin_provides_parts(plugin);
        // 启动程序的插件须勾选确认才能开启，只提供声明式内容的插件直接确认。
        let runs = provides::runs_programs(&approval.permissions);
        let detail = provides::consent_detail(runs, source, (&programs, &lines));
        let buttons = vec![
            AlertButton::new(t!("settings-plugin-consent-button")),
            AlertButton::cancel(t!("common-cancel")),
        ];
        let checkbox = runs.then(|| (t!("settings-plugin-consent-checkbox"), false));
        self.show_in_app_alert(
            &message,
            &detail,
            buttons,
            checkbox,
            runs,
            move |index, checked| {
                (index == 0 && (checked || !runs))
                    .then(|| UserEvent::PluginApproved(Box::new(approval.clone())))
            },
        );
    }

    pub(super) fn approve_plugin(&mut self, mut approval: PluginApproval) {
        let Some(catalog) = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref())
        else {
            return;
        };
        let change = approval.change.take();
        let plugin = (catalog.plugins.iter())
            .find(|plugin| plugin.approval().as_ref() == Some(&approval))
            .and_then(|plugin| plugin.manifest.as_ref().ok());
        let Some(plugin) = plugin else {
            return;
        };
        let servers = !plugin.language_servers.is_empty();
        let debuggers = !plugin.debuggers.is_empty();
        let id = approval.id.clone();
        let enabling = change.is_none();
        self.update_state(move |state| {
            if let Some((permission, grant)) = &change {
                state.set_plugin_grant(
                    approval.key(),
                    &approval.version,
                    &approval.permissions,
                    permission,
                    *grant,
                );
            } else if state
                .plugin_grants(approval.key(), &approval.version, &approval.permissions)
                .is_none()
            {
                state.approve_plugin(approval.key(), &approval.version, &approval.permissions);
            }
        });
        if enabling {
            self.forget_used_plugin(&id);
            self.config.plugins_active.insert(id, true);
            self.save_config();
            self.allow_tools(servers, debuggers);
        }
        self.link
            .shared
            .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
        self.refresh_plugins();
        self.request_redraw();
    }

    pub(super) fn open_plugin_menu(&mut self, index: usize) {
        let Some(plugin) = self.plugin_at(index) else {
            return;
        };
        let target = MenuTarget::Plugin(plugin.folder.clone());
        let layout = self.settings_layout();
        let anchor = if let Some(row) = layout.row(Setting::PluginHeader(index)) {
            winc_layout::plugin_header_menu_rect(row)
        } else if let Some(rect) = layout
            .plugin_split
            .as_ref()
            .and_then(|split| split.action_rect(SettingsPart::PluginMenu(index)))
        {
            rect
        } else if let Some(row) = layout.row(Setting::Plugin(index)) {
            winc_layout::plugin_row_menu_rect(row)
        } else {
            return;
        };
        self.open_button_menu(MenuButton::PluginMenu(index), target, menu_below(anchor));
    }
}

#[cfg(test)]
#[test]
fn a_declarative_grant_does_not_activate_a_new_main_process() {
    use winc_config::plugin::Permission;

    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("test.activation");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("plugin.json");
    let old = r#"{"id":"test.activation","name":"Fixture","version":"1.0.0","winc":">=0.2.0","permissions":[{"kind":"process","command":"fixture-tool"}]}"#;
    std::fs::write(&path, old).unwrap();
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.config.plugins_enabled = Some(true);
    app.config
        .plugins_active
        .insert("test.activation".into(), true);
    app.state.approve_plugin(
        "test.activation",
        "1.0.0",
        &[Permission::Program("fixture-tool".into())],
    );
    let catalog = || Arc::new(PluginCatalog::load(dir.path().to_path_buf(), &[], || true));
    app.receive_plugins(Some(catalog()));
    assert!(app.plugin_on(0));
    let next = format!(
        r#"{},"main":{{"command":"fixture-tool","documents":["rust"]}}}}"#,
        old.strip_suffix('}').unwrap()
    );
    std::fs::write(path, next).unwrap();
    let loaded = catalog();
    app.receive_plugins(Some(loaded.clone()));
    assert!(app.plugins.as_ref().unwrap().active.code.is_empty());

    let approval = loaded.plugins[0].approval().unwrap();
    app.state
        .approve_plugin(approval.key(), &approval.version, &approval.permissions);
    app.receive_plugins(Some(loaded));
    assert!(app.plugins.as_ref().unwrap().active.code["test.activation"].follows("rust", None));
}

#[cfg(test)]
#[test]
fn changing_a_file_or_preview_rule_requires_new_activation_consent() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("test.activation");
    std::fs::create_dir(&folder).unwrap();
    let path = folder.join("plugin.json");
    let source = r#"{
      "id":"test.activation","name":"Fixture","version":"1.0.0","winc":">=0.2.0",
      "permissions":[{"kind":"process","command":"fixture-tool"}],
      "main":{"command":"fixture-tool"},
      "contributes":{"pages":[
        {"id":"file","title":"File","opens":["*.txt"]},
        {"id":"preview","title":"Preview","where":"preview","preview":{"languages":["rust"]}}
      ]}
    }"#;
    std::fs::write(&path, source).unwrap();
    let catalog = || Arc::new(PluginCatalog::load(dir.path().to_path_buf(), &[], || true));
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    app.config.plugins_enabled = Some(true);
    app.config
        .plugins_active
        .insert("test.activation".into(), true);
    let catalog_before = catalog();
    let approval = catalog_before.plugins[0].approval().unwrap();
    app.state
        .approve_plugin(approval.key(), &approval.version, &approval.permissions);
    app.receive_plugins(Some(catalog_before));
    assert!(app.file_page_for(&dir.path().join("sample.txt")).is_some());
    assert_eq!(app.plugins.as_ref().unwrap().active.previews.len(), 1);
    for (prior, next) in [("*.txt", "*.rs"), ("\"rust\"", "\"python\"")] {
        std::fs::write(&path, source.replace(prior, next)).unwrap();
        app.receive_plugins(Some(catalog()));
        assert!(!app.plugin_on(0));
        assert!(app.file_page_for(&dir.path().join("sample.rs")).is_none());
        assert!(app.plugins.as_ref().unwrap().active.previews.is_empty());
    }
}
