//! 管理本机安装的插件及其在各窗口的启用状态。

use std::collections::BTreeMap;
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
mod candidates;
mod choose;
mod community;
mod confirm;
mod contributions;
pub(in crate::app) use contributions::LoadedLocalization;
pub(crate) mod dialogs;
pub(in crate::app) mod discover;
mod docs;
mod editor_defaults;
mod git;
mod grants;
pub(in crate::app) mod hidden;
pub(crate) mod inputs;
mod install;
mod interface;
mod key_rows;
mod locales;
pub(crate) mod logs;
pub(crate) mod nearest;
mod platforms;
pub(in crate::app) mod problems;
mod provides;
mod reads;
mod registry;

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
mod settings;
mod shortcuts;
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
use contributions::Contributions;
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
pub(in crate::app) use interface::PluginTarget;
pub(crate) use interface::{
    ICON_EDGE, IconResult, LargeSelection, MORE_BUTTON, RootEntries, VisibleButton,
};
pub use sources::PluginFound;
pub use updates::PluginUpdateReport;
pub use user_snippets::SnippetFiles;
pub(in crate::app) use user_snippets::SnippetPlace;

/// 不随界面语言变化的插件资源。
#[derive(Debug, Default)]
struct CatalogAssets {
    themes: Vec<crate::theme::ThemeEntry>,
    localizations: Vec<contributions::LoadedLocalization>,
    syntax: syntax::CatalogSyntax,
    snippets: snippets::CatalogSnippets,
    icons: Vec<Option<interface::Icon>>,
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
    Plugin::parse(&text, winc_version::VERSION)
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

    /// 读取已安装的插件。来自相同标识的重复目录只让第一项生效。读取插件目录期间持有其共享锁。
    pub(crate) fn load(folder: PathBuf, dev: &[PathBuf], active: impl Fn() -> bool) -> Self {
        let _shared = install::share_plugins(&folder);
        let locale = crate::current_locale();
        let (mut plugins, problem) = match fs::read_dir(&folder) {
            Ok(entries) => (
                entries
                    .take_while(|_| active())
                    .filter_map(Result::ok)
                    .filter(|entry| entry.kind.is_dir() && install::holds_plugin(&entry.name))
                    .map(|entry| InstalledPlugin::read(entry.path(), false, locale))
                    .collect::<Vec<_>>(),
                None,
            ),
            Err(error) if fs::is_absent(&error) => (Vec::new(), None),
            Err(error) => (Vec::new(), Some(error.to_string())),
        };
        plugins.extend(
            dev.iter()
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

    /// 返回标识为 `id` 的开发插件所在的目录。
    #[cfg(test)]
    pub(crate) fn development_folder(&self, id: &str) -> Option<&Path> {
        let plugin = (self.plugins.iter()).find(|plugin| {
            plugin.development && plugin.manifest.as_ref().is_ok_and(|m| m.id == id)
        })?;
        Some(plugin.folder.as_path())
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
    user_snippets: user_snippets::UserSnippets,
    /// 本窗口中用户为各语言切换的自动换行，键为语言标识。
    wraps: BTreeMap<&'static str, bool>,
    /// 本窗口已经提示过的项目开启请求，见 [`hidden::project_switch_key`]。
    asked: std::collections::BTreeSet<PathBuf>,
    /// 打开着的带 `discover` 的选项菜单及其查找。
    discover: Option<Box<discover::DiscoverMenu>>,
    /// 最近一次查找得到的 WSL 或远端主机上用户的主目录，用于把路径写短。
    discover_home: Option<(winc_editor::format::ToolPlace, String)>,
}

impl Plugins {
    pub(super) fn contributions(&self) -> &Contributions {
        &self.active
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
        if self.plugins_enabled() {
            if self.plugins.is_none() {
                self.plugins = Some(Box::default());
                self.load_project_plugins();
            }
            self.refresh_plugins();
        } else {
            self.receive_plugins(None);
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
        self.hits
            .reset_links
            .retain(|(setting, _)| !matches!(setting, Setting::PluginValue(..)));
        self.pointer.settings_plugin_pressed = None;
        if self.plugins_enabled() {
            let page_kept = self.plugin_page_kept(catalog.as_deref());
            if !page_kept
                && self
                    .settings
                    .editing
                    .as_ref()
                    .is_some_and(|(setting, _)| matches!(setting, Setting::PluginValue(..)))
            {
                self.settings_cancel_field();
            }
            let new = self.plugins.is_none();
            if self.overlays.context_menu.as_ref().is_some_and(|menu| {
                matches!(
                    menu.target,
                    MenuTarget::Plugin(_)
                        | MenuTarget::CommunityPlugin(_)
                        | MenuTarget::PluginChoice(_)
                        | MenuTarget::Snippet(_)
                        | MenuTarget::Language(_)
                        | MenuTarget::AddLanguage(_)
                        | MenuTarget::AddLspLanguage
                        | MenuTarget::SkipOnSave
                )
            }) {
                self.overlays.context_menu = None;
                self.overlays.menu_button = None;
            }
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
            if matches!(
                self.overlays
                    .form_dialog
                    .as_ref()
                    .map(|dialog| &dialog.kind),
                Some(crate::app::git::form::FormKind::PluginGit(_))
            ) {
                self.close_form_dialog();
            }
            self.overlays.parked_plugin_input = None;
            self.close_plugin_input();
            if let Some(mut plugins) = self.plugins.take() {
                self.remove_plugin_problems(plugins.problems);
                if let Some(syntax) = plugins.syntax.take() {
                    syntax.clear();
                }
                if let Some(base) = plugins.base_themes.take() {
                    self.replace_themes(base);
                }
                self.plugin_contributions_changed(plugins.active);
            }
        }
        self.carry_development_approvals();
        self.forget_plugin_log_tabs();
        self.refresh_plugins();
        if self.overlays.picker.open && self.picker_lists_commands() {
            self.picker_refresh();
        }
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
        }
    }

    pub(super) fn refresh_plugins(&mut self) {
        let platform = self
            .plugins
            .as_ref()
            .and_then(|_| program_platform(self.plugin_folder()));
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
                Contributions::collect(plugins, &self.config, &self.state, platform);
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
            self.settings.listed.plugin_details_page.clear();
            self.settings.listed.plugin_values.clear();
            self.settings.listed.plugin_inputs.clear();
            self.settings.listed.plugin_keys.clear();
            self.settings.listed.community = Default::default();
            self.settings.local_readme_cache.clear();
            self.settings.plugin_md_layout = None;
            self.sync_plugin_page();
        }
        let selected = self.settings.selected;
        let missing = match selected {
            Setting::Plugin(index) => index >= self.settings.listed.plugins,
            Setting::PluginValue(..) => self.settings.listed.plugin_value(selected).is_none(),
            Setting::PluginRememberedEmpty(index)
            | Setting::PluginRememberedValue(index, _)
            | Setting::PluginEditInputs(index)
            | Setting::PluginForgetInputs(index) => !self.settings.listed.plugin_has_inputs(index),
            Setting::PluginUpdateAll => self.settings.listed.plugin_update_count() == 0,
            Setting::PluginRun(index, run) => self.settings.listed.plugin_run(index, run).is_none(),
            setting if setting.page() == SettingsPage::Plugins => !self.plugins_enabled(),
            _ => false,
        };
        if missing {
            self.settings.selected = if self.plugins_enabled() {
                Setting::PluginSearch
            } else {
                if self.focus == Focus::PluginSearch {
                    self.set_focus(Focus::Settings);
                }
                Setting::PluginsModule
            };
        }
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
    }

    /// 允许项目开启插件，`key` 来自 [`hidden::project_switch_key`]。只对该项目生效。
    pub(in crate::app) fn allow_project_plugin(&mut self, key: PathBuf) {
        self.update_state(move |state| {
            state.approve_command_only(&key, hidden::PROJECT_ALLOWED);
        });
        self.refresh_plugins();
        self.request_redraw();
    }

    /// 项目请求开启用户已关闭的插件、且用户没有对此做过决定时提示一次。
    fn ask_about_project_plugins(&mut self) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let (Some(project), Some(catalog)) = (&plugins.project, &plugins.catalog) else {
            return;
        };
        let decided =
            |key: &Path| (self.state.approved_commands().iter()).any(|(path, _)| path == key);
        let pending: Vec<(PathBuf, String)> = (catalog.plugins.iter().zip(&plugins.on))
            .filter(|(_, status)| **status == PluginStatus::ProjectPending)
            .filter_map(|(plugin, _)| {
                let id = &plugin.manifest.as_ref().ok()?.id;
                let key = hidden::project_switch_key(&project.root, id);
                (!decided(&key)).then(|| (key, plugin.name().to_owned()))
            })
            .collect();
        let mut notices = Vec::new();
        for (key, name) in pending {
            if plugins.asked.insert(key.clone()) {
                let message = t!("settings-plugin-project-request", name = name);
                let action = NoticeAction::AllowProjectPlugin(key);
                notices.push((message, action));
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

    pub(super) fn plugin_on(&self, index: usize) -> bool {
        self.plugins
            .as_ref()
            .and_then(|plugins| plugins.on.get(index))
            == Some(&PluginStatus::On)
    }

    fn plugin_details(
        &self,
        index: usize,
    ) -> Option<(String, String, crate::layout::PluginPageRow)> {
        let plugin = self.plugin_at(index)?;
        let current = *self.plugins.as_ref()?.on.get(index)?;
        let mut summary = vec![current.label().to_owned()];
        let mut details = Vec::new();
        let (update, check) = self.plugin_update_hint(plugin);
        let mut page = crate::layout::PluginPageRow {
            update,
            name: plugin.name().to_owned(),
            status: current.label().to_owned(),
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
                if plugin.owns_values() {
                    let saved = self.config.plugins_settings.get(&manifest.id);
                    page.changed = manifest.settings.iter().any(|setting| {
                        if setting.is_secret() {
                            let state = self.plugin_secret_state(&manifest.id, &setting.key);
                            return state == secrets::SecretState::Set;
                        }
                        setting.value(saved) != &setting.default
                    });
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
        let identity = |row: &crate::layout::PluginPageRow| (row.name.clone(), row.id.clone());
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
        if on && self.plugins.as_ref().and_then(|p| p.on.get(index)) == Some(&PluginStatus::Revoked)
        {
            self.notify(NoticeKind::Warning, t!("settings-plugin-blocked"));
            return;
        }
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
            if let Some(key) = &requested {
                let key = key.clone();
                self.update_state(move |state| state.approve_command_only(&key, "off"));
            }
            self.config.plugins_active.insert(approval.id, false);
            self.refresh_plugins();
            self.save_config();
            return;
        }
        let approved = self
            .state
            .plugin_grants(approval.key(), &approval.version, &approval.permissions)
            .is_some();
        if approved && let Some(key) = requested {
            self.allow_project_plugin(key);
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
        let message = t!("settings-plugin-consent-title", name = plugin.name());
        let source = self.state.plugin_source(&approval.id);
        let source = source.map(|source| source.url.as_str());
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
        if !catalog
            .plugins
            .iter()
            .any(|plugin| plugin.approval().as_ref() == Some(&approval))
        {
            return;
        }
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
            self.config.plugins_active.insert(id, true);
            self.save_config();
        }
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
            crate::layout::plugin_header_menu_rect(row)
        } else if let Some(rect) = layout
            .plugin_split
            .as_ref()
            .and_then(|split| split.action_rect(SettingsPart::PluginMenu(index)))
        {
            rect
        } else if let Some(row) = layout.row(Setting::Plugin(index)) {
            crate::layout::plugin_row_menu_rect(row)
        } else {
            return;
        };
        self.open_button_menu(MenuButton::PluginMenu(index), target, menu_below(anchor));
    }
}
