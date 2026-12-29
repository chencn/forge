//! 启用提示与启用记录。
//!
//! 语言服务器可能运行项目中的代码。项目指定的服务器选项需由用户确认，选项改变后重新询问。
//! 启用记录持久保存，暂不启用只在本次运行中有效。

use std::path::Path;

use winc_config::{Json, LspState};

use crate::app::{NoticeAction, NoticeKind};

use super::*;

impl ServerKey {
    /// 当前项目是否已启用此命令及其项目选项。
    pub(super) fn approved(&self, policy: &LspState) -> bool {
        !policy.is_disabled(&self.root) && policy.approved.contains(&self.record())
    }

    /// 已停用的项目不自动启动；项目指定选项时仍须确认此命令及其选项。
    pub(super) fn may_auto_start(&self, policy: &LspState, auto: bool) -> bool {
        !policy.excludes(&self.root) && (auto && self.project.is_none() || self.approved(policy))
    }

    /// 编码根目录、可执行文件和参数，项目指定选项时附加摘要。
    pub(super) fn record(&self) -> String {
        let mut identity = vec![path_identity(&self.root), path_identity(&self.program)];
        identity.extend(
            self.args
                .iter()
                .map(|arg| Json::String(arg.to_string_lossy().into_owned())),
        );
        // 参数均为字符串，附加对象不会与旧记录的末尾参数混淆。
        if let Some(project) = &self.project {
            identity.push(Json::object([(
                "projectOptions",
                Json::String(project.digest.clone()),
            )]));
        }
        Json::Array(identity).compact()
    }
}

/// 取带项目选项摘要的记录中不含摘要的命令标识。
fn project_command(record: &str) -> Option<Vec<Json>> {
    let Json::Array(mut fields) = Json::parse(record)? else {
        return None;
    };
    fields.pop()?.get("projectOptions")?.as_str()?;
    Some(fields)
}

fn superseded_approvals(record: &str) -> Option<impl Fn(&str) -> bool> {
    let command = project_command(record)?;
    Some(move |old: &str| old != record && project_command(old).as_ref() == Some(&command))
}

/// 恢复此项目的自动启动许可，且同一命令只保留最近确认的项目选项摘要。
pub(super) fn remember_approval(policy: &mut LspState, root: &Path, record: &str) -> bool {
    let before = (
        policy.approved.len(),
        policy.ignored.len(),
        policy.disabled.len(),
    );
    if let Some(superseded) = superseded_approvals(record) {
        policy.approved.retain(|old| !superseded(old));
    }
    policy.ignored.retain(|path| path != root);
    policy.disabled.retain(|path| path != root);
    if !policy.approved.iter().any(|old| old == record) {
        policy.approved.push(record.to_owned());
        return true;
    }
    (
        policy.approved.len(),
        policy.ignored.len(),
        policy.disabled.len(),
    ) != before
}

pub(super) fn path_identity(path: &Path) -> Json {
    Json::String(winc_lsp::file_uri(path).unwrap_or_else(|| path.to_string_lossy().into_owned()))
}

pub(super) fn record_in_projects(record: &str, projects: &[Json]) -> bool {
    Json::parse(record).is_some_and(|value| {
        value
            .as_array()
            .and_then(|fields| fields.first())
            .is_some_and(|root| projects.contains(root))
    })
}

impl App {
    /// 分发后台查找的结果。
    pub(in crate::app) fn lsp_task(&mut self, task: Background) {
        match task {
            Background::Project(result) => self.lsp_project_loaded(result),
            Background::Probe(ticket, probe) => self.finish_lsp_lookup(ticket, probe),
            Background::Semantic(result) => self.accept_lsp_semantic(result),
            Background::Manifest(result) => self.manifest_checked(result),
            Background::Workspace(result) => self.finish_lsp_workspace(result),
            Background::Checked(checked) => self.lsp_checked(checked),
        }
    }

    /// 在本次运行中为每个项目的每个服务器给出一次启用提示。
    pub(super) fn offer_lsp(&mut self, key: ServerKey) {
        let record = key.record();
        if self.link.shared.lsp.borrow().known(&key)
            || self.lsp_project_excluded(&key.root)
            || !self.link.shared.lsp_asked.borrow_mut().insert(record)
        {
            return;
        }
        self.post_lsp_offer(key, false);
    }

    /// 是否不经询问直接启动 `key`：模块开启，项目未设为不再询问，且用户为该项目启用过同一服务器
    /// 或设置为启动所有项目的语言服务器且项目未指定服务器选项。
    ///
    /// 由项目选定或在项目目录中找到的程序，只在用户为该项目启用过时自动启动。上次
    /// 启动失败或异常退出的服务器不再自动启动，避免每打开一个文件就重试一次。由用户启动或重新
    /// 启动时再次尝试。
    pub(super) fn auto_starts_lsp(&self, key: &ServerKey) -> bool {
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        self.lsp_enabled()
            && key.may_auto_start(
                &policy,
                self.config.lsp_auto_start == Some(true) && !self.project_lsp_program(key),
            )
            && !(self.link.shared.lsp.borrow().get(key))
                .is_some_and(|server| server.client.is_none() && server.error.is_some())
    }

    /// `key` 的程序是否由项目选定或来自项目目录。
    fn project_lsp_program(&self, key: &ServerKey) -> bool {
        self.lsp
            .probes
            .values()
            .any(|probe| probe.found_in_project(key))
    }

    /// 记下用户为该项目启用了 `key`，之后需要时直接启动。
    pub(super) fn approve_lsp(&mut self, key: &ServerKey) {
        let (root, record) = (key.root.clone(), key.record());
        if let Some(superseded) = superseded_approvals(&record) {
            self.link
                .shared
                .lsp_asked
                .borrow_mut()
                .retain(|old| !superseded(old));
        }
        self.update_lsp_policy(std::slice::from_ref(&key.root), move |policy| {
            remember_approval(policy, &root, &record)
        });
    }

    /// 先更新共享许可，再把同一个修改交给状态写入线程。
    fn update_lsp_policy(
        &mut self,
        roots: &[PathBuf],
        change: impl Fn(&mut LspState) -> bool + Clone + Send + 'static,
    ) {
        if self
            .link
            .shared
            .lsp_policy
            .change(&self.state.lsp, roots, &change)
        {
            self.update_lsp_state(roots.to_vec(), move |state| {
                change(&mut state.lsp);
            });
        }
    }

    pub(super) fn lsp_project_excluded(&self, root: &Path) -> bool {
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        policy.excludes(root)
    }

    /// 查找失败时尚无服务器根目录，按文件所在路径判断是否显示自动提示。
    pub(super) fn excluded_lsp_path(&self, path: &Path) -> bool {
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        policy.excluded_roots().any(|root| path.starts_with(root))
    }

    /// 语言服务器变为可用或不可用后更新本窗口。
    ///
    /// 不可用时不再使用各服务器，设置中写明关闭时停止全部服务器。同时收起启用
    /// 提示，并清除查找结果和本窗口服务器的已询问记录。可用时重新查找已打开的文档，无需重新打开
    /// 文件即可给出启用提示或自动启动。
    pub(in crate::app) fn lsp_module_changed(&mut self) {
        if self.lsp_enabled() {
            self.link.shared.lsp.borrow_mut().forget_exited();
            let ids: Vec<_> = self.editor.documents.iter().map(|doc| doc.id).collect();
            for id in ids {
                self.probe_lsp(id, false);
            }
            self.request_redraw();
            return;
        }
        self.close_problems_tab();
        self.lsp.projects = Default::default();
        self.lsp.manifests.fixes = Default::default();
        // 设置中写明的关闭用于全部窗口，插件可以只在本窗口的项目中关闭。
        if self.config.lsp_enabled == Some(false) {
            self.stop_all_lsp();
        } else {
            self.leave_lsp();
        }
        self.close_lsp_installs(|_| true);
        self.discard_lsp_installs();
        self.reset_lsp_settings();
        self.close_lsp_offers(|_| true);
        let mut asked = self.link.shared.lsp_asked.borrow_mut();
        for found in self.lsp.probes.values().flat_map(|probe| &probe.servers) {
            if let Some(key) = found.selected() {
                asked.remove(&key.record());
            }
            if found.guarded()
                && let Ok(own) = &found.server
            {
                asked.remove(&own.record());
            }
        }
        drop(asked);
        self.lsp.probes.clear();
        self.lsp.pending.clear();
        self.lsp.project_starts.clear();
        self.link.shared.lsp.borrow_mut().forget_exited();
        self.request_redraw();
    }

    pub(in crate::app) fn plugin_lsp_changed(&mut self, languages: &[&str]) {
        if !self.lsp_enabled() {
            return;
        }
        let ids: Vec<_> = self
            .editor
            .documents
            .iter()
            .filter_map(|doc| {
                let language = doc.highlighter.language().id;
                let stale = self.lsp.probes.get(&doc.id).is_some_and(|probe| {
                    probe.language != language || languages.contains(&probe.language)
                });
                (stale || languages.contains(&language)).then_some(doc.id)
            })
            .collect();
        self.reprobe_lsp_documents(ids);
    }

    /// 只清除指定文档的查找结果，保留其他文档共用的服务器。
    pub(super) fn reprobe_lsp_documents(&mut self, ids: Vec<DocumentId>) {
        let mut unused = std::collections::HashSet::new();
        let mut waiting = Vec::new();
        for &id in &ids {
            if let Some(probe) = self.lsp.probes.remove(&id) {
                unused.extend(probe.keys().cloned());
            }
            let lookup = self.lsp.pending.remove(&id).filter(|lookup| lookup.waiting);
            waiting.extend(lookup.map(|lookup| (id, lookup.request)));
        }
        self.sync_lsp_documents();
        self.release_unused_lsp(unused);
        // 等待官方插件的查找保留用户启动服务器的要求。
        for (id, request) in waiting {
            self.probe_lsp_requested(id, request);
        }
        for id in ids {
            self.probe_lsp(id, false);
        }
    }

    /// 退出已失去最后一个关联文档的服务器，收起相应提示并清除工作区符号。
    pub(super) fn release_unused_lsp(&mut self, mut unused: std::collections::HashSet<ServerKey>) {
        for key in self.lsp.probes.values().flat_map(Probe::keys) {
            unused.remove(key);
        }
        self.close_lsp_offers(|key| unused.contains(key));
        let owner = self.lsp_owner();
        let hub = self.lsp_hub();
        for key in &unused {
            self.workspace_symbols_detached(key);
            hub.borrow_mut().leave_server(key, owner);
        }
    }

    /// 收起符合条件的服务器启用提示。
    pub(super) fn close_lsp_offers(&mut self, offered: impl Fn(&ServerKey) -> bool) {
        let ids: Vec<_> = self
            .notices
            .cards()
            .iter()
            .filter_map(|notice| match &notice.action {
                Some(NoticeAction::EnableLsp(key)) if offered(key) => Some(notice.id),
                _ => None,
            })
            .collect();
        for id in ids {
            self.close_notice(id);
        }
    }

    /// 打开「启动所有项目的语言服务器」时，为窗口中已找到服务器的文档启动服务器，并收起这些
    /// 服务器的启用提示。
    pub(in crate::app) fn auto_start_lsp(&mut self) {
        let mut keys: Vec<(ServerKey, DocumentId)> = Vec::new();
        for doc in self
            .editor
            .documents
            .iter()
            .filter(|doc| doc.supports_lsp())
        {
            for key in self.lsp.automatic_servers(doc.id) {
                if self.auto_starts_lsp(key) && !keys.iter().any(|(found, _)| found == key) {
                    keys.push((key.clone(), doc.id));
                }
            }
        }
        self.close_lsp_offers(|offered| keys.iter().any(|(key, _)| key == offered));
        for (key, id) in keys {
            self.start_lsp(key, Some(id));
        }
    }

    /// 点击状态栏时，为文档尚未启动的服务器重新给出启用提示。
    ///
    /// 不受本次会话已询问和本项目不再询问的限制。提示已在显示时不重复添加。没有可启动的服务器时
    /// 返回 `false`，由调用方改为弹出状态菜单。
    pub(in crate::app) fn reoffer_lsp(&mut self, id: DocumentId) -> bool {
        let hub = self.lsp_hub();
        let keys: Vec<ServerKey> = (self.lsp.automatic_servers(id))
            .filter(|key| !hub.borrow().known(key))
            .cloned()
            .collect();
        if keys.is_empty() {
            return false;
        }
        for key in keys {
            let showing = self.notices.cards().iter().any(|notice| {
                matches!(&notice.action, Some(NoticeAction::EnableLsp(offered)) if *offered == key)
            });
            if !showing {
                self.post_lsp_offer(key, true);
            }
        }
        true
    }

    /// 在提示栈中给出启用服务器的选择，说明一行写明服务器可能运行项目中的代码。
    ///
    /// 关闭提示或提示到期即为暂不启用。
    pub(super) fn post_lsp_offer(&mut self, key: ServerKey, requested: bool) {
        if self.link.shared.lsp.borrow().known(&key)
            || (!requested && self.lsp_project_excluded(&key.root))
            || self.lsp_offer_target(&key).is_none()
        {
            return;
        }
        let project = winc_editor::file_name(&key.root)
            .unwrap_or_else(|| winc_editor::display_path(&key.root, None).into());
        let text = t!("lsp-offer", server = key.name(), project = project.as_ref());
        let trust = if key.project.is_some() {
            t!("lsp-offer-project-options")
        } else {
            t!("lsp-offer-trust")
        };
        self.notify_detailed(NoticeKind::Info, text, trust, NoticeAction::EnableLsp(key));
    }

    /// 项目是否已允许自动启动此文档查找到的服务器。
    pub(super) fn lsp_approved(&self, id: DocumentId) -> bool {
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        self.lsp.own_keys(id).any(|key| key.approved(&policy))
    }

    /// 停用对应的项目，清除许可；全局自动启动不能覆盖此选择。
    pub(super) fn revoke_lsp(&mut self, id: DocumentId) {
        let mut roots: Vec<_> = self.lsp.own_keys(id).map(|key| key.root.clone()).collect();
        roots.sort_unstable();
        roots.dedup();
        self.exclude_lsp_projects(roots, true);
    }

    /// 不再为此项目自动启动或询问，不撤销已保存的许可。
    pub(super) fn silence_lsp(&mut self, key: ServerKey) {
        if !self.lsp_project_excluded(&key.root) {
            self.exclude_lsp_projects(vec![key.root], false);
        }
    }

    fn exclude_lsp_projects(&mut self, roots: Vec<PathBuf>, disable: bool) {
        if roots.is_empty() {
            return;
        }
        let projects: Vec<_> = roots.iter().map(|root| path_identity(root)).collect();
        let excluded = roots.clone();
        self.update_lsp_policy(&roots, move |policy| {
            let before = (
                policy.approved.len(),
                policy.ignored.len(),
                policy.disabled.len(),
            );
            if disable {
                policy
                    .approved
                    .retain(|record| !record_in_projects(record, &projects));
                policy.ignored.retain(|root| !excluded.contains(root));
                for root in &excluded {
                    if !policy.is_disabled(root) {
                        policy.disabled.push(root.clone());
                    }
                }
            } else {
                for root in &excluded {
                    if !policy.excludes(root) {
                        policy.ignored.push(root.clone());
                    }
                }
            }
            (
                policy.approved.len(),
                policy.ignored.len(),
                policy.disabled.len(),
            ) != before
        });
        self.apply_lsp_project_exclusions(roots);
    }

    fn disabled_projects(&self, roots: &[PathBuf]) -> Vec<PathBuf> {
        let policy = self.link.shared.lsp_policy(&self.state).borrow();
        roots
            .iter()
            .filter(|root| policy.is_disabled(root))
            .cloned()
            .collect()
    }

    /// 令较早的启动请求失效；只有明确停用才关闭运行中的进程。
    pub(super) fn apply_lsp_project_exclusions(&mut self, roots: Vec<PathBuf>) {
        let disabled = self.disabled_projects(&roots);
        {
            let mut hub = self.link.shared.lsp.borrow_mut();
            for root in &roots {
                hub.record_project_revocation(root);
            }
            if !disabled.is_empty() {
                let keys: Vec<_> = hub
                    .servers()
                    .filter(|(key, _)| disabled.contains(&key.root))
                    .map(|(key, _)| key.clone())
                    .collect();
                for key in &keys {
                    hub.revoke(key, self.lsp_owner());
                }
            }
        }
        if !disabled.is_empty() {
            let projects: Vec<_> = disabled.iter().map(|root| path_identity(root)).collect();
            self.link
                .shared
                .lsp_asked
                .borrow_mut()
                .retain(|record| !record_in_projects(record, &projects));
        }
        self.receive_lsp_project_exclusions(&roots);
        self.link
            .shared
            .request(crate::winc::Request::LspProjectsExcluded(
                self.link.key,
                roots,
            ));
    }

    /// 免提示只收起提示，停用还需解除此项目的导航关联。
    pub(crate) fn receive_lsp_project_exclusions(&mut self, roots: &[PathBuf]) {
        self.close_lsp_offers(|key| roots.contains(&key.root));
        let disabled = self.disabled_projects(roots);
        if !disabled.is_empty() {
            self.lsp.disable_projects(&disabled);
            if self.link.shared.lsp.borrow().has_mail(self.lsp_owner()) {
                self.receive_lsp();
            } else {
                self.sync_lsp_documents();
            }
        }
        self.request_redraw();
    }
}
