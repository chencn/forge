//! 导航关联保存在 `NavigationOrigin` 中，不随查找结果失效。`Probe` 只缓存本次使用的服务器。

use std::path::Path;
use std::sync::Arc;

use winc_editor::format::ToolPlace;

use super::*;

/// 生成位置时已核对的服务器身份，重启后仍可辨识同一项目、命令与主机。
#[derive(Debug, Clone)]
pub(crate) struct LspSource(pub(super) Arc<ServerKey>);

#[derive(Debug, Clone)]
enum OriginSource {
    /// 当前会话中从已运行服务器跳转而来，已知精确的 `ServerKey`。
    Server(Arc<ServerKey>),
    /// 从会话恢复而来，只知道来源工作区根目录。
    Root(PathBuf),
}

impl OriginSource {
    fn root(&self) -> &Path {
        match self {
            Self::Server(key) => &key.root,
            Self::Root(root) => root,
        }
    }
}

#[derive(Debug)]
pub(super) struct NavigationOrigin {
    pub(super) path: PathBuf,
    source: OriginSource,
    phase: Phase,
    opened: u64,
    /// 仅当目标自身的查找结果只是无项目/仓库标记的父目录回退时才接管（用于重绑已打开标签）。
    only_if_fallback: bool,
    /// 初次查找时已可用的其他进程，按各条项目命令保留，不再另选。
    retained: Vec<(ServerKey, Arc<ServerKey>)>,
}

#[derive(Debug, Clone)]
enum Phase {
    Pending,
    Borrowed(Arc<ServerKey>),
    /// 来源工作区根目录尚无运行中的兼容服务器，等待其就绪后再借用。
    WaitingRoot,
    /// 不借用来源，仍可使用初次查找时已经运行的项目服务器。
    ExistingOnly,
}

impl NavigationOrigin {
    fn detach_project(&mut self) {
        self.phase = Phase::ExistingOnly;
        self.retained.clear();
    }

    /// 仍可导航时，另一标签启动不相关的服务器不取代现有来源。
    fn accepts_project_server(&self, found: &Found) -> bool {
        match &self.phase {
            Phase::ExistingOnly => true,
            Phase::Borrowed(key) => found.compatible_origin(key),
            Phase::Pending | Phase::WaitingRoot => match &self.source {
                OriginSource::Server(key) => found.compatible_origin(key),
                OriginSource::Root(root) => {
                    !found.paired
                        && found.server.as_ref().is_ok_and(|own| {
                            !companion::hosts_plugin(own)
                                && ToolPlace::of(&own.root).same(&ToolPlace::of(root))
                        })
                }
            },
        }
    }

    pub(super) fn borrowed_source(&self) -> Option<&Arc<ServerKey>> {
        match &self.phase {
            Phase::Borrowed(key) => Some(key),
            _ => None,
        }
    }

    /// 停止进程后不为此文档另选服务器。返回选择是否已改变。
    fn server_stopped(&mut self, key: &ServerKey) -> bool {
        let lost_source = matches!(&self.phase, Phase::Borrowed(borrowed) if **borrowed == *key);
        if lost_source {
            self.phase = Phase::ExistingOnly;
        }
        let before = self.retained.len();
        self.retained.retain(|(_, selected)| **selected != *key);
        lost_source || before != self.retained.len()
    }

    /// 为已验证的导航选定现有进程；不兼容时也不为目标另起服务器。
    ///
    /// 来源为会话恢复的工作区根目录且尚无运行中的兼容进程时，返回待启动或待提示的来源服务器键。
    fn resolve(
        &mut self,
        probe: &Probe,
        hub: &mut Hub,
        owner: Owner,
        policy: &winc_config::LspState,
        revoked: u64,
    ) -> Vec<ServerKey> {
        if revoked > self.opened {
            self.detach_project();
            return Vec::new();
        }
        if matches!(self.phase, Phase::ExistingOnly) {
            return Vec::new();
        }
        let allowed = probe
            .project_root()
            .is_some_and(|root| !policy.excludes(root));
        if let Phase::Borrowed(borrowed) = &self.phase {
            let still_ok = probe
                .servers
                .iter()
                .any(|found| allowed && found.compatible_origin(borrowed));
            if !still_ok {
                self.phase = Phase::ExistingOnly;
            }
            return Vec::new();
        }
        let ignore_fallback = self.only_if_fallback && probe.fallback_root;
        self.retained = if ignore_fallback {
            Vec::new()
        } else {
            probe
                .servers
                .iter()
                .filter_map(|found| {
                    let selected = hub.running_key(found.selected()?)?;
                    Some((found.server.as_ref().ok()?.clone(), selected))
                })
                .collect()
        };
        match &self.source {
            OriginSource::Server(key) => {
                let available = hub.navigation_available(key, owner);
                // 已运行的同类项目进程优先，但不会因此允许其他命令自行启动；
                // 重绑无项目标记的回退目录标签时，不让孤立回退进程阻止借用来源服务器。
                let borrow = available
                    && probe.servers.iter().any(|found| {
                        allowed
                            && found.compatible_origin(key)
                            && (ignore_fallback
                                || !found
                                    .selected()
                                    .is_some_and(|k| hub.get(k).is_some_and(Server::live)))
                    });
                self.phase = if borrow {
                    Phase::Borrowed(Arc::clone(key))
                } else {
                    Phase::ExistingOnly
                };
                Vec::new()
            }
            OriginSource::Root(root) => {
                if !allowed || policy.excludes(root) || policy.is_disabled(root) {
                    self.phase = Phase::ExistingOnly;
                    return Vec::new();
                }
                let mut candidates = Vec::new();
                for found in &probe.servers {
                    if found
                        .selected()
                        .is_some_and(|k| hub.get(k).is_some_and(Server::live))
                    {
                        continue;
                    }
                    if let Some(running) =
                        hub.navigation_for_root(root, |k| found.compatible_origin(k), owner)
                    {
                        hub.join(&running, owner);
                        self.phase = Phase::Borrowed(running);
                        return Vec::new();
                    }
                    if let Some(own) = found.resolved() {
                        let mut candidate = own.clone();
                        candidate.root = root.clone();
                        if found.compatible_origin(&candidate) && !candidates.contains(&candidate) {
                            candidates.push(candidate);
                        }
                    }
                }
                if candidates.is_empty() {
                    self.phase = Phase::ExistingOnly;
                } else {
                    self.phase = Phase::WaitingRoot;
                }
                candidates
            }
        }
    }
}

pub(super) enum Startup {
    Automatic,
    /// 本次不启动，也不发出启用提示。
    Silent,
    Manual,
    /// 会话恢复的外部导航标签尚无运行中的来源服务器，按来源工作区根目录尝试自动启动或提示启用。
    Origin(Vec<ServerKey>),
}

#[derive(Debug)]
pub(super) enum Reuse {
    Containing(Arc<ServerKey>),
    /// 导航已选用的服务器；为空时不另起进程，仍保留项目自己的查找结果。
    Navigation(Option<Arc<ServerKey>>),
}

impl ServerKey {
    pub(super) fn same_command(&self, other: &Self) -> bool {
        self.same_invocation(other) && self.user_options == other.user_options
    }

    fn same_invocation(&self, other: &Self) -> bool {
        self.program == other.program && self.args == other.args && self.env == other.env
    }

    pub(super) fn same_host(&self, other: &Self) -> bool {
        ToolPlace::of(&self.root).same(&ToolPlace::of(&other.root))
    }
}

impl Found {
    pub(super) fn resolved(&self) -> Option<&ServerKey> {
        self.server.as_ref().ok()
    }

    pub(super) fn selected(&self) -> Option<&ServerKey> {
        match &self.reuse {
            Some(Reuse::Containing(key)) => Some(key),
            Some(Reuse::Navigation(key)) => key.as_deref(),
            None => self.resolved(),
        }
    }

    /// 互相配合的两个服务器必须留在同一项目。
    fn compatible_origin(&self, origin: &ServerKey) -> bool {
        !self.paired
            && self.server.as_ref().is_ok_and(|own| {
                !companion::hosts_plugin(own)
                    // 已验证的来源继续使用自己的项目选项；目标没有选项不代表来源失效。
                    && (own.same_command(origin)
                        || own.project.is_none()
                            && origin.project.is_some()
                            && own.same_invocation(origin))
                    && own.options == origin.options
                    && own.same_host(origin)
            })
    }

    pub(super) fn guarded(&self) -> bool {
        matches!(self.reuse, Some(Reuse::Navigation(_)))
    }
}

impl Probe {
    pub(super) fn project_root(&self) -> Option<&Path> {
        self.servers
            .iter()
            .find_map(|found| found.server.as_ref().ok())
            .map(|key| key.root.as_path())
    }

    /// 从长期导航选择更新查找缓存；释放选择时只清除导航建立的关联。
    fn refresh_navigation(&mut self, navigation: Option<&NavigationOrigin>) {
        let mut source = navigation.and_then(NavigationOrigin::borrowed_source);
        for found in &mut self.servers {
            let Some(origin) = navigation else {
                if found.guarded() {
                    found.reuse = None;
                }
                continue;
            };
            let running = origin
                .retained
                .iter()
                .find(|(own, _)| found.server.as_ref().ok() == Some(own));
            let selected = if let Some((_, key)) = running {
                Some(Arc::clone(key))
            } else if let Some(key) = source.filter(|key| found.compatible_origin(key)) {
                source = None;
                Some(Arc::clone(key))
            } else {
                None
            };
            found.reuse = Some(Reuse::Navigation(selected));
        }
    }
}

impl Manager {
    pub(super) fn navigation_origin(&self, id: DocumentId) -> Option<&NavigationOrigin> {
        let probe = self.probes.get(&id)?;
        self.origins
            .get(&id)
            .filter(|origin| origin.path == probe.path)
    }

    /// 返回需要随会话持久化的外部导航来源映射（文件路径 -> 来源工作区根目录）。
    pub(in crate::app) fn session_origins(
        &self,
        editor: &winc_editor::Editor,
    ) -> Vec<(PathBuf, PathBuf)> {
        editor
            .documents
            .iter()
            .filter_map(|doc| {
                let path = doc.path.as_ref()?;
                let origin = self.origins.get(&doc.id)?;
                if origin.path != *path || matches!(origin.phase, Phase::ExistingOnly) {
                    return None;
                }
                let root = origin.source.root();
                (!path.starts_with(root)).then(|| (path.clone(), root.to_path_buf()))
            })
            .collect()
    }

    /// 导航目标的启动和停用只涉及它自己的项目，不涉及借用的服务器。
    pub(super) fn project_servers(&self, id: DocumentId) -> impl Iterator<Item = &ServerKey> {
        let select: fn(&Found) -> Option<&ServerKey> = if self.navigation_origin(id).is_some() {
            Found::resolved
        } else {
            Found::selected
        };
        self.probes
            .get(&id)
            .into_iter()
            .flat_map(move |probe| probe.keys_for(select))
    }

    pub(super) fn automatic_servers(&self, id: DocumentId) -> impl Iterator<Item = &ServerKey> {
        let ordinary = self.navigation_origin(id).is_none();
        self.keys(id).filter(move |_| ordinary)
    }

    fn use_own_project(&mut self, keys: &[ServerKey], epoch: u64, requested: Option<DocumentId>) {
        for key in keys {
            if self
                .origins
                .values()
                .any(|origin| origin.path.starts_with(&key.root))
            {
                self.project_starts.insert(key.clone(), epoch);
            }
        }
        self.origins.retain(|id, origin| {
            let Some(probe) = self.probes.get_mut(id) else {
                return true;
            };
            if origin.path != probe.path {
                return true;
            }
            let starting: Vec<_> = probe
                .servers
                .iter()
                .filter_map(|found| {
                    let key = found.resolved()?;
                    ((requested == Some(*id) || origin.accepts_project_server(found))
                        && keys.contains(key))
                    .then_some(key)
                })
                .collect();
            if starting.is_empty() {
                return true;
            }
            if let Some(source) = origin.borrowed_source()
                && probe.servers.iter().any(|found| {
                    found.selected() == Some(source.as_ref())
                        && !found.resolved().is_some_and(|key| starting.contains(&key))
                })
            {
                // 只切换这次获准启动的命令；另一条命令仍在确认时保留已经借用的进程。
                for key in starting {
                    origin.retained.retain(|(own, _)| own != key);
                    origin.retained.push((key.clone(), Arc::new(key.clone())));
                }
                probe.refresh_navigation(Some(origin));
                return true;
            }
            probe.refresh_navigation(None);
            false
        });
        self.trim_project_starts();
    }

    pub(super) fn trim_project_starts(&mut self) {
        self.project_starts.retain(|key, epoch| {
            self.origins
                .values()
                .any(|origin| origin.opened < *epoch && origin.path.starts_with(&key.root))
        });
    }

    /// 停止时更新长期选择后刷新缓存，显式重启仍保留同一服务器。
    pub(super) fn server_stopped(&mut self, key: &ServerKey, restart: bool) {
        if !restart {
            for (&id, origin) in &mut self.origins {
                if origin.server_stopped(key)
                    && let Some(probe) = self.probes.get_mut(&id)
                    && probe.path == origin.path
                {
                    probe.refresh_navigation(Some(origin));
                }
            }
        }
        for found in self
            .probes
            .values_mut()
            .flat_map(|probe| &mut probe.servers)
        {
            if matches!(&found.reuse, Some(Reuse::Containing(other)) if **other == *key) {
                found.reuse = None;
            }
        }
    }

    pub(super) fn disable_projects(&mut self, roots: &[PathBuf]) {
        self.project_starts
            .retain(|key, _| !roots.contains(&key.root));
        for (&id, origin) in &mut self.origins {
            if let Some(probe) = self.probes.get_mut(&id)
                && probe.path == origin.path
                && probe
                    .project_root()
                    .is_some_and(|root| roots.iter().any(|path| path == root))
            {
                origin.detach_project();
                probe.refresh_navigation(Some(origin));
            }
        }
    }
}

impl App {
    /// 捕获本窗口收到的结果的来源，供之后打开该位置时使用。
    pub(super) fn lsp_source(&self, wake: u64) -> Option<LspSource> {
        self.link
            .shared
            .lsp
            .borrow()
            .navigation_source(wake, self.lsp_owner())
            .map(LspSource)
    }

    fn build_lsp_origin(
        &self,
        id: DocumentId,
        source: LspSource,
        only_if_fallback: bool,
    ) -> Option<NavigationOrigin> {
        if !self.lsp_enabled() {
            return None;
        }
        let doc = self.editor.document(id)?;
        let path = doc.path.as_ref()?;
        let LspSource(key) = source;
        if path.starts_with(&key.root) || (!doc.is_pending() && !doc.supports_lsp()) {
            return None;
        }
        let opened = self.link.shared.lsp.borrow().project_epoch();
        Some(NavigationOrigin {
            path: path.clone(),
            source: OriginSource::Server(key),
            phase: Phase::Pending,
            opened,
            only_if_fallback,
            retained: Vec::new(),
        })
    }

    /// 记录新建导航标签的来源。根目录内的文件按通常方式关联。
    pub(in crate::app) fn record_lsp_origin(&mut self, id: DocumentId, source: LspSource) {
        if self.lsp.origins.contains_key(&id) {
            return;
        }
        if let Some(origin) = self.build_lsp_origin(id, source, false) {
            self.lsp.origins.insert(id, origin);
        }
    }

    /// 跳转到已打开的外部标签时，若其尚无导航来源且仅落入无标记父目录回退，重绑到本次来源。
    pub(in crate::app) fn rebind_lsp_origin(&mut self, id: DocumentId, source: LspSource) {
        if self.lsp.origins.contains_key(&id) {
            return;
        }
        let Some(origin) = self.build_lsp_origin(id, source, true) else {
            return;
        };
        if let Some(probe) = self.lsp.probes.get(&id) {
            if !probe.fallback_root || probe.path != origin.path {
                return;
            }
            let revoked = probe.project_root().map_or(0, |root| {
                self.link.shared.lsp.borrow().project_revocation(root)
            });
            self.lsp.origins.insert(id, origin);
            let owner = self.lsp_owner();
            if let Some(origin) = self.lsp.origins.get_mut(&id)
                && let Some(probe) = self.lsp.probes.get_mut(&id)
            {
                probe.navigated = true;
                let mut hub = self.link.shared.lsp.borrow_mut();
                let _ = origin.resolve(
                    probe,
                    &mut hub,
                    owner,
                    &self.link.shared.lsp_policy(&self.state).borrow(),
                    revoked,
                );
                probe.refresh_navigation(Some(origin));
            }
            self.sync_lsp_documents();
            self.request_redraw();
        } else {
            self.lsp.origins.insert(id, origin);
        }
    }

    /// 从会话恢复外部标签的来源工作区根目录。
    pub(in crate::app) fn restore_lsp_origins(&mut self, origins: &[(PathBuf, PathBuf)]) {
        if origins.is_empty() {
            return;
        }
        let opened = self.link.shared.lsp.borrow().project_epoch();
        for doc in &self.editor.documents {
            let Some(path) = &doc.path else { continue };
            let Some((_, root)) = origins
                .iter()
                .find(|(file, root)| file == path && !path.starts_with(root))
            else {
                continue;
            };
            self.lsp
                .origins
                .entry(doc.id)
                .or_insert_with(|| NavigationOrigin {
                    path: path.clone(),
                    source: OriginSource::Root(root.clone()),
                    phase: Phase::Pending,
                    opened,
                    only_if_fallback: false,
                    retained: Vec::new(),
                });
        }
    }

    /// 来源工作区的服务器就绪后，将等待中的外部恢复标签完成借用关联。
    pub(super) fn resolve_waiting_lsp_origins(&mut self, key: &ServerKey) -> bool {
        let owner = self.lsp_owner();
        let hub = self.link.shared.lsp.borrow();
        if !hub.navigation_available(key, owner) {
            return false;
        }
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        let mut resolved = false;
        for (&id, origin) in &mut self.lsp.origins {
            if !matches!(origin.phase, Phase::WaitingRoot) || origin.source.root() != key.root {
                continue;
            }
            if let Some(probe) = self.lsp.probes.get_mut(&id)
                && probe.path == origin.path
                && probe
                    .project_root()
                    .is_some_and(|root| !policy.excludes(root))
                && probe.servers.iter().any(|f| f.compatible_origin(key))
            {
                origin.phase = Phase::Borrowed(Arc::new(key.clone()));
                probe.refresh_navigation(Some(origin));
                resolved = true;
            }
        }
        resolved
    }

    /// 响应用户的启动或启用操作，记下授权并让匹配的导航文档接入本项目。
    pub(super) fn start_project_servers(
        &mut self,
        keys: &[ServerKey],
        requested: Option<DocumentId>,
    ) {
        if keys.is_empty() {
            return;
        }
        if !self.lsp.origins.is_empty() {
            let epoch = self.link.shared.lsp.borrow_mut().next_project_epoch();
            self.lsp.use_own_project(keys, epoch, requested);
        }
        for key in keys {
            self.approve_lsp(key);
        }
        self.start_lsp_servers(keys, requested);
    }

    pub(super) fn install_lsp_probe(&mut self, mut probe: Probe) -> Startup {
        let id = probe.id;
        if self.lsp.origins.get(&id).is_some_and(|origin| {
            origin.path == probe.path && origin.only_if_fallback && !probe.fallback_root
        }) {
            self.lsp.origins.remove(&id);
            self.lsp.trim_project_starts();
        }
        let origin = self
            .lsp
            .origins
            .get(&id)
            .filter(|origin| origin.path == probe.path);
        let revoked = probe.project_root().map_or(0, |root| {
            self.link.shared.lsp.borrow().project_revocation(root)
        });
        let stale = probe.epoch < revoked;
        let start = probe.start;
        let project = origin.is_some() && start && !stale;
        let adopted = origin.is_some_and(|origin| {
            probe.servers.iter().any(|found| {
                if !origin.accepts_project_server(found) {
                    return false;
                }
                found
                    .server
                    .as_ref()
                    .ok()
                    .and_then(|key| self.lsp.project_starts.get(key))
                    .is_some_and(|epoch| *epoch > origin.opened && *epoch > revoked)
            })
        });
        probe.navigated = origin.is_some();
        let link = origin.is_none_or(|origin| matches!(origin.phase, Phase::Pending));
        if project && !adopted {
            // 确认之前保留导航选择；手动启动仍只从文档所属项目取服务器。
            probe.refresh_navigation(origin);
        }
        if adopted {
            self.lsp.origins.remove(&id);
            self.lsp.trim_project_starts();
        }
        self.lsp.probes.insert(id, probe);
        if project {
            // 明确启动导航目标自己的命令，不先选上级项目的进程。
            return Startup::Manual;
        }
        if link || adopted {
            self.link_lsp_probes();
        }
        let owner = self.lsp_owner();
        if let Some(origin) = self.lsp.origins.get_mut(&id)
            && let Some(probe) = self.lsp.probes.get_mut(&id)
        {
            if origin.path == probe.path {
                let mut hub = self.link.shared.lsp.borrow_mut();
                let candidates = origin.resolve(
                    probe,
                    &mut hub,
                    owner,
                    &self.link.shared.lsp_policy(&self.state).borrow(),
                    revoked,
                );
                probe.refresh_navigation(Some(origin));
                return if candidates.is_empty() {
                    Startup::Silent
                } else {
                    Startup::Origin(candidates)
                };
            }
            probe.refresh_navigation(None);
            self.lsp.origins.remove(&id);
            self.lsp.trim_project_starts();
        }
        if stale || adopted {
            Startup::Silent
        } else if start {
            Startup::Manual
        } else {
            Startup::Automatic
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(root: &str) -> ServerKey {
        ServerKey {
            root: root.into(),
            program: "server".into(),
            args: Vec::new(),
            options: None,
            user_options: None,
            env: Vec::new(),
            overrides: Vec::new(),
            plugin_env: false,
            project: None,
        }
    }

    fn probe() -> Probe {
        let root = if cfg!(windows) {
            r"C:\dependency"
        } else {
            "/dependency"
        };
        Probe {
            id: DocumentId(1),
            path: Path::new(root).join("lib.rs"),
            language: "rust",
            folder: None,
            configured: None,
            plugin: false,
            platform: None,
            epoch: 0,
            start: false,
            navigated: false,
            fallback_root: true,
            selection_warning: None,
            servers: vec![Found {
                server: Ok(server(root)),
                project: false,
                paired: false,
                reuse: None,
                install: None,
            }],
            missing: None,
        }
    }

    fn pending_navigation() -> (App, Probe) {
        let target = probe();
        let mut doc = Document::empty(target.id);
        doc.path = Some(target.path.clone());
        doc.set_language("lib.rs");
        let mut editor = winc_editor::Editor::default();
        editor.insert_document(doc);
        let mut app = App::for_test(editor, winc_config::Config::default());
        app.config.lsp_enabled = Some(true);
        app.record_lsp_origin(target.id, LspSource(Arc::new(server("source"))));
        (app, target)
    }

    #[test]
    fn a_navigation_without_its_source_does_not_offer_another_server() {
        let (mut app, mut target) = pending_navigation();
        target.servers.push(Found {
            server: Err("missing executable".into()),
            paired: false,
            reuse: None,
            project: false,
            install: None,
        });
        let id = target.id;
        app.lsp_probed(target);
        assert!(app.lsp.keys(id).next().is_none());
        assert!(app.lsp.own_keys(id).next().is_some());
        assert!(app.notices.is_empty());
    }

    #[test]
    fn an_in_flight_start_cannot_bypass_project_disablement() {
        let (mut app, mut target) = pending_navigation();
        app.lsp_probed(probe());
        let key = app.lsp.own_keys(target.id).next().unwrap().clone();
        app.approve_lsp(&key);

        let mut sibling = probe();
        sibling.id = DocumentId(2);
        sibling.path = key.root.join("sibling.rs");
        sibling.start = true;
        let mut doc = Document::empty(sibling.id);
        doc.path = Some(sibling.path.clone());
        doc.set_language("sibling.rs");
        app.editor.insert_document(doc);

        app.revoke_lsp(target.id);
        target.start = true;
        let id = target.id;
        app.lsp_probed(target);
        app.lsp_probed(sibling);
        assert!(app.lsp.keys(id).next().is_none());
        assert!(app.state.lsp.approved.is_empty());
        assert!(!app.lsp_running());
    }

    #[test]
    fn lsp_navigation_outside_workspace_is_not_queued_as_recent_file() {
        let (mut app, target) = pending_navigation();
        let index = app.tab_index(target.id).unwrap();
        app.queue_recent_file(index);
        assert!(app.history.pending_recent.is_empty());
    }

    #[test]
    fn restored_lsp_origin_requests_origin_root_instead_of_fallback_server() {
        let target = probe();
        let mut doc = Document::empty(target.id);
        doc.path = Some(target.path.clone());
        doc.set_language("lib.rs");
        let mut editor = winc_editor::Editor::default();
        editor.insert_document(doc);
        let mut app = App::for_test(editor, winc_config::Config::default());
        app.config.lsp_enabled = Some(true);
        let origin_root = PathBuf::from(if cfg!(windows) {
            r"C:\workspace"
        } else {
            "/workspace"
        });
        app.restore_lsp_origins(&[(target.path.clone(), origin_root.clone())]);

        let startup = app.install_lsp_probe(target);
        match startup {
            Startup::Origin(keys) => {
                assert_eq!(keys.len(), 1);
                assert_eq!(keys[0].root, origin_root);
            }
            _ => panic!("expected Startup::Origin for restored external navigation tab"),
        }
        assert!(app.lsp.keys(DocumentId(1)).next().is_none());
        assert_eq!(
            app.lsp.session_origins(&app.editor),
            vec![(
                app.editor
                    .document(DocumentId(1))
                    .unwrap()
                    .path
                    .clone()
                    .unwrap(),
                origin_root
            )]
        );
    }

    #[test]
    fn rebind_lsp_origin_only_replaces_fallback_root_probes() {
        let mut target = probe();
        target.fallback_root = false;
        let mut doc = Document::empty(target.id);
        doc.path = Some(target.path.clone());
        doc.set_language("lib.rs");
        let mut editor = winc_editor::Editor::default();
        editor.insert_document(doc);
        let mut app = App::for_test(editor, winc_config::Config::default());
        app.config.lsp_enabled = Some(true);
        let id = target.id;
        app.install_lsp_probe(target);

        app.rebind_lsp_origin(id, LspSource(Arc::new(server("source"))));
        assert!(!app.lsp.origins.contains_key(&id));

        app.lsp.probes.get_mut(&id).unwrap().fallback_root = true;
        app.rebind_lsp_origin(id, LspSource(Arc::new(server("source"))));
        assert!(app.lsp.origins.contains_key(&id));
    }
}
