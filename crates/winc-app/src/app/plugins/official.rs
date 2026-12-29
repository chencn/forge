//! 官方语言插件：各语言的语言服务器和调试适配器由它们提供。更新前用过某种服务的用户自动从市场安装
//! 对应的插件，其他用户自行选择安装，之后与其他插件一样更新和移除。没有开启的官方插件只提供语言
//! 服务器和调试适配器，插件模块关闭时也是如此。

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::time::SystemTime;

use super::*;
use winc_config::{Json, PluginSource, plugin};

/// 官方插件提供的一种调试适配器。
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct OfficialDebugger {
    /// 适配器的类型。
    pub(in crate::app) name: &'static str,
    /// 适用的语言。
    pub(in crate::app) languages: &'static [&'static str],
    /// 是否调试编译好的程序，不能直接调试源文件。
    pub(in crate::app) native: bool,
}

/// 市场中的一个官方语言插件。
struct Official {
    id: &'static str,
    /// 提供语言服务器的语言。
    languages: &'static [&'static str],
    /// 各语言服务器的名称。
    servers: &'static [&'static str],
    debugger: Option<OfficialDebugger>,
}

const fn debugger(
    name: &'static str,
    languages: &'static [&'static str],
    native: bool,
) -> Option<OfficialDebugger> {
    Some(OfficialDebugger {
        name,
        languages,
        native,
    })
}

const fn official(
    id: &'static str,
    languages: &'static [&'static str],
    servers: &'static [&'static str],
    debugger: Option<OfficialDebugger>,
) -> Official {
    Official {
        id,
        languages,
        servers,
        debugger,
    }
}

/// 设置页按此顺序列出各插件的语言和调试适配器。
const OFFICIAL: [Official; 8] = [
    official(
        "winc.python",
        &["python"],
        &[
            "basedpyright-langserver",
            "pyright-langserver",
            "ty",
            "pylsp",
            "ruff",
        ],
        debugger("python", &["python"], false),
    ),
    official(
        "winc.go",
        &["go"],
        &["gopls"],
        debugger("go", &["go"], false),
    ),
    official(
        "winc.javascript",
        &["javascript", "typescript", "tsx", "vue"],
        &[
            "typescript-language-server",
            "tsc",
            "oxlint",
            "vue-language-server",
        ],
        debugger("node", &["javascript", "typescript"], false),
    ),
    official(
        "winc.c-cpp",
        &["c", "cpp"],
        &["clangd"],
        debugger("lldb", &["c", "cpp"], true),
    ),
    official(
        "winc.rust",
        &["rust"],
        &["rust-analyzer", "rust-glancer"],
        debugger("lldb", &["rust"], true),
    ),
    official("winc.lua", &["lua"], &["lua-language-server"], None),
    official("winc.latex", &["latex"], &["texlab"], None),
    official("winc.qml", &["qml"], &["qmlls", "qmlls6"], None),
];

/// 官方仓库的地址与所有者、仓库的数字标识。
pub(super) const REPOSITORY: &str = "https://github.com/DEEIX-AI/winc-plugins";
const IDENTITY: (u64, u64) = (282_221_413, 1_486_748_215);

/// 官方插件的清单要求的 Winc 版本，支持它们的程序的版本号可能较低。
pub(super) const WINC: &str = "0.4.0";

/// 安装失败后再次用到时，至少相隔多久才重试。
const RETRY: Duration = Duration::from_secs(60);

impl Official {
    /// 清单 `plugin` 是否提供本插件应有的全部语言服务器和调试适配器。
    fn served_by(&self, plugin: &Plugin) -> bool {
        let mut servers = plugin.language_servers.iter();
        let debugger = |wanted: OfficialDebugger| {
            (plugin.debuggers.iter())
                .filter_map(|tool| tool.debugger.as_ref())
                .any(|debugger| debugger.name == wanted.name)
        };
        (self.languages.iter())
            .all(|language| servers.clone().any(|tool| tool.language == *language))
            && servers.all(|tool| tool.server.is_some())
            && self.debugger.is_none_or(debugger)
    }

    /// 本插件的调试适配器是否适用于语言 `language`。
    fn debugs(&self, language: &str) -> bool {
        (self.debugger).is_some_and(|debugger| debugger.languages.contains(&language))
    }
}

/// 返回官方插件的各种调试适配器，同类型的在不同插件中各有一项。
pub(in crate::app) fn official_debuggers() -> impl Iterator<Item = OfficialDebugger> {
    OFFICIAL.iter().filter_map(|official| official.debugger)
}

/// 返回语言 `language` 的官方调试适配器，不论是否已安装。
pub(in crate::app) fn official_debugger(language: &str) -> Option<OfficialDebugger> {
    official_debuggers().find(|debugger| debugger.languages.contains(&language))
}

/// 返回更新前用过其语言服务器或调试适配器的官方插件，`recent` 判断最近是否打开过某种语言的文件。
///
/// 只计入设置中开启的模块。语言取自设置中写明的服务器与适配器以及用户批准过的服务器和调试配置。
/// 自动启动的服务器和对当前文件的调试没有批准记录，按最近打开的文件确定。
fn used_before(config: &Config, state: &State, recent: impl Fn(&str) -> bool) -> Vec<String> {
    let hosts = config.remote_hosts.values().map(|host| &host.lsp_commands);
    let commands: Vec<_> = std::iter::once(&config.lsp_commands).chain(hosts).collect();
    let set = |id: &str| (commands.iter()).any(|map| map.get(id).is_some_and(|c| !c.is_empty()));
    let off = |id: &str| config.lsp_commands.get(id).is_some_and(Vec::is_empty);
    let text = |record: &str, index: usize| match Json::parse(record)? {
        Json::Array(fields) => Some(fields.get(index)?.as_str()?.to_owned()),
        _ => None,
    };
    let mut servers: BTreeSet<String> = config.lsp_servers.keys().cloned().collect();
    let approved = state
        .lsp
        .approved
        .iter()
        .filter_map(|record| text(record, 1));
    servers.extend(approved.map(|program| plugin::server_name(Path::new(&program))));
    let mut adapters: BTreeSet<String> = config.debug_adapters.keys().cloned().collect();
    adapters.extend((state.approved_commands().iter()).filter_map(|(_, record)| text(record, 0)));
    let auto = config.lsp_auto_start == Some(true);
    let used = |official: &&Official| {
        let served = official.servers.iter().any(|name| servers.contains(*name));
        let lsp = config.lsp_enabled == Some(true)
            && (official.languages.iter())
                .any(|id| set(id) || !off(id) && (served || auto && recent(id)));
        let debug = config.debug_enabled == Some(true)
            && official.debugger.is_some_and(|debugger| {
                debugger.languages.iter().any(|id| recent(id))
                    || !debugger.native && adapters.contains(debugger.name)
            });
        lsp || debug
    };
    let mut found: Vec<&Official> = OFFICIAL.iter().filter(used).collect();
    // 编译型语言共用的适配器看不出语言，最近没有打开过这些语言的文件时取第一个提供它的插件。
    let native = |official: &&Official| official.debugger.is_some_and(|debugger| debugger.native);
    if config.debug_enabled == Some(true)
        && !found.iter().any(native)
        && let Some(official) = OFFICIAL.iter().find(native)
        && official
            .debugger
            .is_some_and(|debugger| adapters.contains(debugger.name))
    {
        found.push(official);
    }
    found
        .iter()
        .map(|official| official.id.to_owned())
        .collect()
}

/// 返回官方插件中调试编译好的程序的适配器的类型，没有时为空。
pub(crate) fn native_debugger() -> &'static str {
    (official_debuggers().find(|debugger| debugger.native)).map_or("", |debugger| debugger.name)
}

fn by_id(id: &str) -> Option<&'static Official> {
    OFFICIAL.iter().find(|official| official.id == id)
}

/// 标识 `id` 是否为官方语言插件。
pub(super) fn is_official(id: &str) -> bool {
    by_id(id).is_some()
}

/// 状态为 `status` 的插件 `installed` 是否只提供语言服务器和调试适配器。
pub(super) fn tools_only(
    installed: &InstalledPlugin,
    status: PluginStatus,
    config: &Config,
    state: &State,
) -> bool {
    let Ok(plugin) = &installed.manifest else {
        return false;
    };
    // 用户关闭的插件不提供工具，更新前用过其服务的除外。
    if config.plugins_active.get(&plugin.id) == Some(&false) && !used(state, &plugin.id) {
        return false;
    }
    let off = match status {
        PluginStatus::On => config.plugins_enabled != Some(true),
        PluginStatus::Off | PluginStatus::ProjectOff | PluginStatus::ProjectPending => true,
        _ => false,
    };
    let key = installed.approval_key(&plugin.id);
    off && wants_tools(config)
        && provides(installed, state)
        && state
            .plugin_grants(key, &plugin.version, &plugin.permissions)
            .is_some()
}

/// 语言服务器和调试是否没有都在设置中写明关闭。
fn wants_tools(config: &Config) -> bool {
    config.lsp_enabled != Some(false) || config.debug_enabled != Some(false)
}

/// 用户更新前用过官方插件 `id` 的服务，插件尚未装好或在设置中关闭着。
fn used(state: &State, id: &str) -> bool {
    (state.language_plugins.as_ref()).is_some_and(|ids| ids.iter().any(|one| one == id))
}

/// 插件 `installed` 是否为来自官方仓库的官方插件，不包括开发插件。
pub(super) fn provides(installed: &InstalledPlugin, state: &State) -> bool {
    !installed.development
        && (installed.manifest.as_ref()).is_ok_and(|plugin| {
            is_official(&plugin.id) && state.plugin_source(&plugin.id).is_some_and(is_ours)
        })
}

/// 来源 `from` 是否为官方仓库，包括改名之后。
pub(super) fn is_ours(from: &PluginSource) -> bool {
    let identity = from.registry.as_ref().and_then(|record| record.identity);
    from.same_repository(REPOSITORY) || identity == Some(IDENTITY)
}

/// 读取插件目录的范围。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CatalogScope {
    /// 登记的开发插件，插件模块关闭时为空。
    pub(crate) dev: Vec<PathBuf>,
    /// 插件模块开启，读取全部插件。关闭时只读取官方插件。
    all: bool,
}

impl CatalogScope {
    /// 返回读取全部插件和开发插件 `dev` 的范围。
    #[cfg(test)]
    pub(super) fn everything(dev: &[PathBuf]) -> Self {
        Self {
            dev: dev.to_vec(),
            all: true,
        }
    }

    /// 是否读取插件文件夹 `folder`。
    pub(super) fn reads(&self, folder: &Path) -> bool {
        self.all || read_manifest(folder).is_ok_and(|plugin| is_official(&plugin.id))
    }
}

/// 官方插件的安装进度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Progress {
    /// 正在后台按需检查、下载和写入，等待该插件的查找需暂停。
    Installing,
    /// 正在后台检查已装插件的日常更新：与按需安装互斥，但不阻塞已装插件的正常使用。
    Updating,
    /// 已写入，等待读取序号不小于此值的插件清单。
    Written(u64),
    /// 已装好或不需要安装。
    Settled,
    /// 在此时刻安装失败。
    Failed(Instant),
}

/// 本次运行中需要过的官方插件，各窗口共用。
#[derive(Debug, Default)]
pub(crate) struct OfficialInstalls(
    RefCell<BTreeMap<&'static str, Progress>>,
    /// 当前范围的插件清单是否已读出。
    Cell<bool>,
    /// 本进程上次发起官方插件后台更新检查的时间戳（秒），避免多窗口并发重复检查。
    Cell<Option<u64>>,
);

/// 后台安装一个官方插件的结果，已装好或不需要安装时为 `None`。
pub(crate) type OfficialOutcome = Result<Option<Box<PluginOperation>>, String>;

impl OfficialInstalls {
    /// 记录插件 `id` 已写入，`seq` 为包含它的插件清单的读取序号，没有写入时为 `None`。
    pub(crate) fn finish(&self, id: &'static str, seq: Option<u64>) {
        let progress = seq.map_or(Progress::Settled, Progress::Written);
        self.0.borrow_mut().insert(id, progress);
    }

    /// 记录插件 `id` 安装失败。
    pub(crate) fn fail(&self, id: &'static str) {
        let failed = Progress::Failed(Instant::now());
        self.0.borrow_mut().insert(id, failed);
    }

    /// 序号为 `seq` 的插件清单已读出。
    pub(crate) fn loaded(&self, seq: u64) {
        self.1.set(true);
        for progress in self.0.borrow_mut().values_mut() {
            if matches!(progress, Progress::Written(needed) if *needed <= seq) {
                *progress = Progress::Settled;
            }
        }
    }

    /// 要读取的范围改变，原来的插件清单不再有效。
    pub(crate) fn unload(&self) {
        self.1.set(false);
        // 读取序号重新计起，新的清单都包含已写入的插件。
        for progress in self.0.borrow_mut().values_mut() {
            if let Progress::Written(needed) = progress {
                *needed = 0;
            }
        }
    }

    /// 当前范围的插件清单是否已读出。
    pub(in crate::app) fn read(&self) -> bool {
        self.1.get()
    }

    fn pending(&self, id: &str) -> bool {
        (self.0.borrow().get(id)).is_some_and(|progress| progress.pending())
    }

    /// 登记插件 `id` 开始安装，返回失败时是否提示用户。本次运行已登记过时返回 `None`，但用户主动
    /// 要求（`asked`）或失败后已过 [`RETRY`] 时重新开始，自动重试的失败不再提示。
    fn begin(&self, id: &'static str, asked: bool) -> Option<bool> {
        let mut installs = self.0.borrow_mut();
        let notify = match installs.get(id) {
            None => true,
            Some(progress) if asked && !progress.busy() => true,
            Some(Progress::Failed(at)) if at.elapsed() >= RETRY => false,
            Some(_) => return None,
        };
        installs.insert(id, Progress::Installing);
        Some(notify)
    }

    /// 登记插件 `id` 开始后台更新检查；正在安装、更新或等待重载时返回 `false`，避免并发写目录。
    fn begin_update(&self, id: &'static str) -> bool {
        let mut installs = self.0.borrow_mut();
        if installs.get(id).is_some_and(|progress| progress.busy()) {
            return false;
        }
        installs.insert(id, Progress::Updating);
        true
    }

    /// 进程内认领一次官方插件更新检查，间隔未满时返回 `false`。
    fn claim_update_check(&self, now: u64, interval: u64) -> bool {
        if !updates::check_due(self.2.get(), now, interval) {
            return false;
        }
        self.2.set(Some(now));
        true
    }
}

impl Progress {
    fn pending(self) -> bool {
        matches!(self, Self::Installing | Self::Written(_))
    }

    fn busy(self) -> bool {
        matches!(self, Self::Installing | Self::Updating | Self::Written(_))
    }
}

/// 一个要检查的官方插件。
struct Wanted {
    official: &'static Official,
    /// 已安装的版本是否可以替换。
    replace: bool,
    /// 失败时是否提示用户。
    notify: bool,
}

impl Wanted {
    /// 返回是否需要安装插件目录 `root` 中没有或缺少工具的插件，值为已安装的版本。
    fn check(&self, root: &Path) -> Result<Option<Option<String>>, String> {
        let current = match read_manifest(&root.join(self.official.id)) {
            Ok(plugin) if plugin.id == self.official.id => Some(plugin),
            _ => match install::installed(root, self.official.id)? {
                Some((folder, _)) => match read_manifest(&folder) {
                    Ok(plugin) => Some(plugin),
                    Err(_) if self.replace => return Ok(Some(None)),
                    Err(error) => return Err(error),
                },
                None => None,
            },
        };
        Ok(match current {
            None => Some(None),
            Some(plugin) if self.official.served_by(&plugin) => None,
            Some(plugin) => self.replace.then_some(Some(plugin.version)),
        })
    }
}

/// 从市场下载并安装各官方插件，已安装时（版本在第二项中）只安装更高的版本，逐个以 `done` 报告
/// 结果。
fn install_from_market(
    root: &Path,
    wanted: Vec<(&'static Official, Option<String>)>,
    done: impl Fn(&'static str, Result<PluginOperation, String>),
) {
    if wanted.is_empty() {
        return;
    }
    let index = match registry::fetch() {
        Ok(index) => index,
        Err(error) => {
            for (official, _) in wanted {
                done(official.id, Err(error.message()));
            }
            return;
        }
    };
    let mut found = Vec::new();
    for (official, version) in wanted {
        let newer = |entry: &&registry::Entry| {
            version.as_ref().is_none_or(|version| {
                winc_config::compare_versions(&entry.version, version).is_gt()
            })
        };
        match index.entry(official.id).filter(newer) {
            Some(entry) => found.push((official, entry)),
            None => done(
                official.id,
                Err(t!("official-plugin-no-version").to_owned()),
            ),
        }
    }
    // 各插件都在官方仓库中，同一提交只下载一次。
    found.sort_by_key(|(_, entry)| &entry.commit);
    for group in found.chunk_by(|a, b| a.1.commit == b.1.commit) {
        let archive = registry::download(group[0].1);
        for (official, entry) in group {
            let bytes = archive.as_ref().map_err(Clone::clone);
            done(
                official.id,
                bytes.and_then(|bytes| install_entry(root, official, entry, bytes)),
            );
        }
    }
}

/// 安装归档 `bytes` 中的插件 `entry`。
///
/// # Errors
///
/// 归档与市场索引不符、插件不支持当前的 Winc 或缺少应有的工具，或无法写入时返回说明。
fn install_entry(
    root: &Path,
    official: &Official,
    entry: &registry::Entry,
    bytes: &[u8],
) -> Result<PluginOperation, String> {
    let prepared = registry::prepare(entry, root, bytes, &Cancel::default())?;
    let plugin = read_manifest(&prepared.source)?;
    if !plugin.compatible || !official.served_by(&plugin) {
        return Err(t!("official-plugin-no-version").to_owned());
    }
    install::install(prepared)
}

impl PluginCatalog {
    #[cfg(test)]
    pub(crate) fn load(folder: PathBuf, dev: &[PathBuf], active: impl Fn() -> bool) -> Self {
        Self::load_scope(folder, &CatalogScope::everything(dev), active)
    }

    /// 返回只含已安装的官方插件的清单，不重新读取磁盘。
    fn keeping_official(&self) -> Self {
        let mut kept = self.relocalize(self.locale);
        kept.plugins.retain(|plugin| {
            let id = plugin
                .manifest
                .as_ref()
                .map(|manifest| manifest.id.as_str());
            !plugin.development && id.is_ok_and(is_official)
        });
        kept
    }

    /// 返回标识为 `id` 的开发插件所在的目录。
    #[cfg(test)]
    pub(crate) fn development_folder(&self, id: &str) -> Option<&Path> {
        let plugin = (self.plugins.iter()).find(|plugin| {
            plugin.development && plugin.manifest.as_ref().is_ok_and(|m| m.id == id)
        })?;
        Some(plugin.folder.as_path())
    }
}

impl App {
    /// 是否需要读取插件：插件模块开启，或要使用官方插件提供的语言服务器和调试适配器。
    pub(crate) fn plugins_wanted(&self) -> bool {
        self.plugins_enabled() || wants_tools(&self.config)
    }

    /// 清单为 `catalog` 时本窗口是否使用插件：插件模块开启，或装有要使用的官方插件。
    pub(super) fn plugins_used(&self, catalog: Option<&PluginCatalog>) -> bool {
        let official = |plugin: &InstalledPlugin| {
            (plugin.manifest.as_ref()).is_ok_and(|manifest| is_official(&manifest.id))
        };
        self.plugins_enabled()
            || self.plugins_wanted()
                && catalog.is_some_and(|catalog| catalog.plugins.iter().any(official))
    }

    /// 返回要读取的插件，不需要读取时为 `None`。
    pub(crate) fn catalog_scope(&self) -> Option<CatalogScope> {
        let all = self.plugins_enabled();
        self.plugins_wanted().then(|| CatalogScope {
            dev: match all {
                true => self.development_plugins().to_vec(),
                false => Vec::new(),
            },
            all,
        })
    }

    /// 更新后第一次启动时，按更新前的设置和使用记录确定要自动安装的官方插件，见 [`used_before`]。
    pub(crate) fn note_language_plugins(&mut self) {
        if self.state.language_plugins.is_some() {
            return;
        }
        let places = self.state.places.iter().map(|(path, _)| path);
        let recent: BTreeSet<_> = (self.state.recent_files.iter().chain(places))
            .filter_map(|path| path.file_name())
            .map(|name| self.editor.detect_language(&name.to_string_lossy()).id)
            .collect();
        let used = used_before(&self.config, &self.state, |id| recent.contains(id));
        self.update_state(move |state| {
            state.language_plugins.get_or_insert(used);
        });
    }

    /// 后台安装更新前用过、尚未装好的官方插件，见 [`App::note_language_plugins`]。
    pub(in crate::app) fn install_used_plugins(&self) {
        if wants_tools(&self.config) {
            self.need_official(false, |official| used(&self.state, official.id));
        }
    }

    /// 用户选择安装官方插件 `id`，以使用它的语言服务器（`lsp` 为 `true`）或调试适配器。
    pub(in crate::app) fn install_language_plugin(&mut self, id: &str, lsp: bool) {
        self.allow_tools(lsp, !lsp);
        self.reopen_official(id);
        self.need_official(true, |official| official.id == id);
        self.notify(
            NoticeKind::Info,
            t!("official-plugin-installing").to_owned(),
        );
    }

    /// 语言 `language` 的语言服务器由尚未安装的官方插件提供时，返回该插件的标识。
    pub(in crate::app) fn missing_language_plugin(&self, language: &str) -> Option<&'static str> {
        let official = (OFFICIAL.iter()).find(|one| one.languages.contains(&language))?;
        let served = self.lsp_servers().for_language(language).next().is_some();
        (!served && !self.official_pending_language(language)).then_some(official.id)
    }

    /// 返回提供类型为 `name` 的调试适配器的官方插件，有多个时取适用于语言 `language` 的。
    pub(in crate::app) fn debugger_plugin(
        &self,
        name: &str,
        language: Option<&str>,
    ) -> Option<&'static str> {
        let provides = |official: &&Official| official.debugger.is_some_and(|d| d.name == name);
        let mut found = OFFICIAL.iter().filter(provides);
        let first = found.clone().next()?;
        let exact = found.find(|official| language.is_some_and(|id| official.debugs(id)));
        Some(exact.unwrap_or(first).id)
    }

    /// 用户要使用符合 `serves` 而尚未安装的调试适配器：更新前用过时后台安装官方插件，返回是否要
    /// 等待。`waited` 表示已经等过，这时不再重试。
    pub(in crate::app) fn await_official_debugger(
        &mut self,
        serves: impl Fn(OfficialDebugger) -> bool,
        waited: bool,
    ) -> bool {
        let serves = |official: &Official| official.debugger.is_some_and(&serves);
        if !waited {
            self.need_official(true, |one| serves(one) && used(&self.state, one.id));
        }
        let pending = self.official_pending(serves);
        if pending && !waited {
            self.notify(
                NoticeKind::Info,
                t!("official-plugin-installing").to_owned(),
            );
        }
        pending
    }

    /// 提供语言 `language` 的语言服务器的官方插件是否仍在安装或读取。
    pub(in crate::app) fn official_pending_language(&self, language: &str) -> bool {
        self.config.lsp_enabled != Some(false)
            && self.official_pending(|official| official.languages.contains(&language))
    }

    fn official_pending(&self, serves: impl Fn(&Official) -> bool) -> bool {
        let reading = self.link.proxy.is_some() && !self.link.shared.official.read();
        OFFICIAL
            .iter()
            .filter(|official| serves(official))
            .any(|official| reading || self.link.shared.official.pending(official.id))
    }

    /// 后台检查并安装符合 `serves` 的官方插件，`asked` 表示由用户的操作直接引起。没有事件循环
    /// （测试中）时不安装。
    fn need_official(&self, asked: bool, serves: impl Fn(&Official) -> bool) {
        let (Some(proxy), Some(root)) = (&self.link.proxy, winc_config::plugins_dir()) else {
            return;
        };
        let wanted: Vec<_> = (OFFICIAL.iter())
            .filter(|official| serves(official))
            .filter_map(|official| {
                Some(Wanted {
                    notify: self.link.shared.official.begin(official.id, asked)?,
                    replace: self.state.plugin_source(official.id).is_some_and(is_ours),
                    official,
                })
            })
            .collect();
        if wanted.is_empty() {
            return;
        }
        let proxy = proxy.clone();
        winc_editor::background::spawn_blocking(move || {
            let send = |id, outcome: OfficialOutcome| {
                let notify = (wanted.iter()).any(|one| one.official.id == id && one.notify);
                let _ = proxy.send_event(UserEvent::OfficialPlugin(id, outcome, notify));
            };
            let mut install = Vec::new();
            for one in &wanted {
                match one.check(&root) {
                    Ok(Some(version)) => install.push((one.official, version)),
                    Ok(None) => send(one.official.id, Ok(None)),
                    Err(problem) => send(one.official.id, Err(problem)),
                }
            }
            install_from_market(&root, install, |id, result| {
                send(id, result.map(|done| Some(Box::new(done))));
            });
        });
    }

    /// 插件模块关闭时没有更新提示，每天从市场更新一次正在使用的官方插件。
    pub(super) fn update_official_plugins(&mut self) {
        let now = updates::epoch_seconds(SystemTime::now());
        if self.plugins_enabled()
            || self.config.plugins_check_updates == Some(false)
            || !updates::check_due(
                self.state.plugin_updates_checked(),
                now,
                updates::CHECK_INTERVAL,
            )
        {
            return;
        }
        let (Some(proxy), Some(root)) = (self.link.proxy.clone(), winc_config::plugins_dir())
        else {
            return;
        };
        let catalog = self.plugins.as_ref().and_then(|p| p.catalog.as_ref());
        let candidates: Vec<_> = (catalog.into_iter())
            .flat_map(|catalog| &catalog.plugins)
            .filter(|plugin| provides(plugin, &self.state))
            .filter_map(|plugin| {
                let plugin = plugin.manifest.as_ref().ok()?;
                Some((by_id(&plugin.id)?, Some(plugin.version.clone())))
            })
            .collect();
        if candidates.is_empty()
            || !self
                .link
                .shared
                .official
                .claim_update_check(now, updates::CHECK_INTERVAL)
        {
            return;
        }
        let installed: Vec<_> = candidates
            .into_iter()
            .filter(|(official, _)| self.link.shared.official.begin_update(official.id))
            .collect();
        if installed.is_empty() {
            return;
        }
        let path = self.store.state_path.clone();
        let current = self.state.clone();
        self.state.claim_plugin_update_check(now, 0);
        winc_editor::background::spawn_blocking(move || {
            let claimed = path.is_none_or(|path| {
                let mut claimed = false;
                let _ = State::update(&path, &current, |state| {
                    claimed = state.claim_plugin_update_check(now, updates::CHECK_INTERVAL);
                });
                claimed
            });
            if !claimed {
                for (official, _) in installed {
                    let _ =
                        proxy.send_event(UserEvent::OfficialPlugin(official.id, Ok(None), false));
                }
                return;
            }
            install_from_market(&root, installed, |id, result| {
                let outcome = match result {
                    Ok(done) => Ok(Some(Box::new(done))),
                    Err(_) => Ok(None),
                };
                let _ = proxy.send_event(UserEvent::OfficialPlugin(id, outcome, false));
            });
        });
    }

    /// 记下自动安装的官方插件 `installed` 的来源，并更新其权限批准记录。
    ///
    /// 未手动开启过的官方插件只提供语言服务器和调试适配器，自动批准其声明的权限（首次手动开启时
    /// 仍须完整确认）；此前已手动开启过的官方插件在后台更新时沿用原有批准，新增权限记为等待允许。
    pub(crate) fn official_plugin_installed(&mut self, installed: PluginOperation) {
        let PluginOperation::Installed {
            id,
            version,
            permissions,
            source: Some(source),
            ..
        } = installed
        else {
            return;
        };
        self.forget_plugin_update(&id);
        self.language_plugin_ready(&id);
        let carry = self.config.plugins_active.get(&id) == Some(&true);
        self.update_state(move |state| {
            if !carry
                || state
                    .carry_plugin_approval(&id, &version, &permissions)
                    .is_none()
            {
                state.approve_plugin(&id, &version, &permissions);
            }
            state.record_plugin_source(&id, source);
        });
        self.link
            .shared
            .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
    }

    /// 磁盘上已装好官方插件 `id` 但尚无批准记录（例如此前仅从市场安装未开启）时，补写工具批准。
    /// 已在设置中手动开启的插件不自动补批，避免未经确认直接激活完整插件。
    pub(crate) fn ensure_official_approval(&mut self, id: &str) {
        if self.config.plugins_active.get(id) == Some(&true) {
            return;
        }
        let missing = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref())
            .and_then(|catalog| {
                catalog.plugins.iter().find_map(|installed| {
                    if !provides(installed, &self.state) {
                        return None;
                    }
                    let plugin = installed.manifest.as_ref().ok()?;
                    if plugin.id != id {
                        return None;
                    }
                    let key = installed.approval_key(&plugin.id);
                    self.state
                        .plugin_grants(key, &plugin.version, &plugin.permissions)
                        .is_none()
                        .then(|| {
                            (
                                plugin.id.clone(),
                                plugin.version.clone(),
                                plugin.permissions.clone(),
                            )
                        })
                })
            });
        if let Some((id, version, permissions)) = missing {
            self.update_state(move |state| {
                state.approve_plugin(&id, &version, &permissions);
            });
            self.link
                .shared
                .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
            self.refresh_plugins();
        }
    }

    /// 官方插件 `id` 已装好，用户之后移除它时不再自动安装。用户关闭着的仍记为更新前用过，以便只
    /// 提供工具，见 [`tools_only`]。
    pub(crate) fn language_plugin_ready(&mut self, id: &str) {
        if self.config.plugins_active.get(id) != Some(&false) {
            self.forget_used_plugin(id);
        }
    }

    /// 用户移除或开关了官方插件 `id`，不再按更新前的使用情况处理它。
    pub(super) fn forget_used_plugin(&mut self, id: &str) {
        if used(&self.state, id) {
            let id = id.to_owned();
            self.update_state(move |state| {
                if let Some(ids) = &mut state.language_plugins {
                    ids.retain(|one| *one != id);
                }
            });
            self.link
                .shared
                .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
        }
    }

    /// 说明官方插件 `id` 没有装好的原因。
    pub(crate) fn official_plugin_failed(&mut self, id: &str, reason: &str) {
        let message = t!("official-plugin-failed", name = id, reason = reason);
        self.notify(NoticeKind::Error, message);
    }

    /// 用户选用语言服务器（`lsp`）或调试适配器（`debug`）时，去掉设置中写明的关闭（`lsp.enabled`、
    /// `debug.enabled`）。
    pub(in crate::app) fn allow_tools(&mut self, lsp: bool, debug: bool) {
        let lsp = lsp && self.config.lsp_enabled == Some(false);
        let debug = debug && self.config.debug_enabled == Some(false);
        if lsp {
            self.config.lsp_enabled = None;
        }
        if debug {
            self.config.debug_enabled = None;
        }
        if lsp || debug {
            self.save_config();
            self.plugins_config_changed();
        }
        if lsp && self.lsp_enabled() {
            self.lsp_module_changed();
        }
        if debug && self.debug_enabled() {
            self.debug_module_changed();
        }
    }

    /// 用户要使用曾经关闭或移除的官方插件 `id` 时，去掉设置中的关闭记录。
    fn reopen_official(&mut self, id: &str) {
        if self.config.plugins_active.get(id) == Some(&false) {
            self.config.plugins_active.remove(id);
            self.save_config();
            self.refresh_plugins();
        }
    }

    /// 官方插件的安装或读取已结束，继续等待它们的查找。
    pub(crate) fn official_plugins_settled(&mut self) {
        self.resume_waiting_debug();
        self.official_lsp_settled();
        self.request_redraw();
    }

    /// 序号为 `index` 的插件是否只提供语言服务器和调试适配器。
    pub(super) fn plugin_tools_only(&self, index: usize) -> bool {
        self.plugins.as_ref().is_some_and(|plugins| {
            let installed = plugins.catalog.as_ref().and_then(|c| c.plugins.get(index));
            installed
                .zip(plugins.on.get(index))
                .is_some_and(|(installed, status)| {
                    tools_only(installed, *status, &self.config, &self.state)
                })
        })
    }

    /// 插件模块关闭而仍要使用官方插件时，停下其余插件的界面、后台任务与进程，只保留官方插件。
    pub(super) fn keep_official_plugins(&mut self) {
        self.clear_plugin_ui_interaction(true);
        self.stop_plugin_update_all();
        self.close_plugin_module();
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        plugins.pages = std::mem::take(&mut plugins.pages)
            .detached_pages()
            .unwrap_or_default();
        plugins.git = Default::default();
        plugins.community = Default::default();
        plugins.discover = None;
        plugins.project_prompts.clear();
        plugins.permission_prompts.clear();
        plugins.deferred_permission_prompts.clear();
        if let Some(catalog) = &plugins.catalog {
            plugins.catalog = Some(Arc::new(catalog.keeping_official()));
        }
        self.resume_page_close();
    }

    /// 关闭插件模块的对话框、输入和页面，并停止代码插件的进程。
    pub(super) fn close_plugin_module(&mut self) {
        let form = self.overlays.form_dialog.as_ref();
        if matches!(
            form.map(|dialog| &dialog.kind),
            Some(crate::app::git::form::FormKind::PluginGit(_))
        ) {
            self.close_form_dialog();
        }
        self.overlays.parked_plugin_input = None;
        self.close_plugin_input();
        self.reset_preview_pages();
        self.detach_pages(None);
        self.stop_code_plugins();
        self.preview.pages = Default::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO_MANIFEST: &str = r#"{"id":"winc.go","name":"Go","version":"1.0.0","winc":">=0.2.0",
        "permissions":[{"kind":"process","command":"gopls"}],
        "contributes":{"languageServers":[{"language":"go","command":"gopls"}]}}"#;

    fn load_go_plugin(manifest: &str) -> (tempfile::TempDir, PathBuf, Arc<PluginCatalog>) {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("winc.go");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("plugin.json"), manifest).unwrap();
        let catalog = Arc::new(PluginCatalog::load(dir.path().into(), &[], || true));
        (dir, folder, catalog)
    }

    fn source_from(url: &str) -> PluginSource {
        PluginSource {
            url: url.into(),
            commit: "0123abcd".into(),
            registry: None,
            path: None,
        }
    }

    #[test]
    fn an_official_plugin_turns_language_servers_on_unless_they_are_off_in_the_config() {
        let (_dir, _, catalog) = load_go_plugin(GO_MANIFEST);
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        let approval = catalog.plugins[0].approval().unwrap();
        (app.state).approve_plugin(approval.key(), &approval.version, &approval.permissions);
        app.state
            .record_plugin_source("winc.go", source_from(REPOSITORY));
        assert!(!app.lsp_enabled());
        app.receive_plugins(Some(catalog));
        assert!(!app.plugins_enabled() && app.lsp_enabled());
        app.config.lsp_enabled = Some(false);
        assert!(!app.lsp_enabled());
        app.config.lsp_enabled = None;
        app.config.plugins_active.insert("winc.go".into(), false);
        app.refresh_plugins();
        assert!(!app.lsp_enabled());
    }

    #[test]
    fn spoofed_official_id_is_never_loaded_when_plugins_module_is_off() {
        let manifest = r#"{"id":"winc.go","name":"Fake Go","version":"1.0.0","winc":">=0.2.0",
            "permissions":[{"kind":"process","command":"gopls"}],
            "contributes":{"languageServers":[{"language":"go","command":"gopls"}],
            "commands":[{"id":"hi","title":"Hi","command":"gopls"}]}}"#;
        let (_dir, _, catalog) = load_go_plugin(manifest);
        let mut config = Config {
            plugins_enabled: Some(false),
            ..Default::default()
        };
        config.plugins_active.insert("winc.go".into(), true);
        let mut app = App::for_test(winc_editor::Editor::default(), config);
        let approval = catalog.plugins[0].approval().unwrap();
        app.state
            .approve_plugin(approval.key(), &approval.version, &approval.permissions);
        app.state
            .record_plugin_source("winc.go", source_from("https://example.com/fake-go"));
        app.receive_plugins(Some(catalog));
        assert!(!app.lsp_enabled());
        assert!(!app.plugin_on(0));
        assert!(app.contributions().is_none_or(|c| c.commands.is_empty()));
    }

    #[test]
    fn auto_approved_official_plugin_blocks_project_activation_and_carries_update_grants_when_enabled()
     {
        let (_dir, folder, catalog) = load_go_plugin(GO_MANIFEST);
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        let approval = catalog.plugins[0].approval().unwrap();
        let source = source_from(REPOSITORY);
        app.state
            .approve_plugin(approval.key(), &approval.version, &approval.permissions);
        app.state.record_plugin_source("winc.go", source.clone());
        let project = ProjectPlugins {
            root: PathBuf::from("/proj"),
            requested: Instant::now(),
            loaded: true,
            active: BTreeMap::from([("winc.go".to_owned(), true)]),
            problems: Vec::new(),
        };
        assert_eq!(
            hidden::blocked(
                &catalog.plugins[0],
                &app.state,
                &app.config.plugins_active,
                Some(&project),
            ),
            Some(hidden::Blocked::NotApproved)
        );
        // 曾手动开启过的官方插件在后台更新时沿用旧批准，新增权限记为待允许。
        app.config.plugins_active.insert("winc.go".into(), true);
        let new_perms = vec![approval.permissions[0].clone(), Permission::Process];
        app.official_plugin_installed(PluginOperation::Installed {
            id: "winc.go".into(),
            version: "1.1.0".into(),
            folder,
            permissions: new_perms.clone(),
            source: Some(source),
            tree: None,
            replaced_locally: false,
        });
        assert_eq!(
            app.state.plugin_pending("winc.go", "1.1.0", &new_perms),
            Some(&[Permission::Process][..])
        );
    }
}
