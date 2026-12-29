//! 插件菜单中的权限撤销与恢复，以及开发中的插件改变权限声明后的批准。

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use winc_layout::PluginDoc;

/// 一轮待批准权限。提示历史可能保留副本，但一个目录只接受当前提示一次。
#[derive(Debug, PartialEq)]
pub struct PermissionPrompt {
    approval: PluginApproval,
    added: Vec<Permission>,
}

impl App {
    pub(super) fn approval_at(&self, path: &Path) -> Option<PluginApproval> {
        self.plugin_in(path)?.approval()
    }

    pub(in crate::app) fn plugin_menu_entries(&self, path: &Path) -> Vec<MenuEntry> {
        let mut entries = vec![MenuEntry::Item(MenuCommand::OpenPluginFolder, true)];
        let Some(plugin) = self.plugin_in(path) else {
            return entries;
        };
        entries.extend(plugin.docs.kinds().into_iter().map(|kind| {
            let command = match kind {
                PluginDoc::Overview => MenuCommand::ViewPluginOverview,
                PluginDoc::Readme => MenuCommand::ViewPluginReadme,
                PluginDoc::Changelog => MenuCommand::ViewPluginChangelog,
            };
            MenuEntry::Item(command, true)
        }));
        if self.plugin_git_update(plugin).is_some() {
            entries.push(MenuEntry::Item(MenuCommand::UpdatePluginFromGit, true));
        }
        if self.code_plugin_at(path).is_some() {
            entries.push(MenuEntry::Item(MenuCommand::RestartPluginProcess, true));
            entries.push(MenuEntry::Item(MenuCommand::ShowPluginProcessLog, true));
        }
        entries.push(MenuEntry::Item(MenuCommand::RemovePlugin, true));
        if let Some(approval) = plugin.approval()
            && let Some(grants) =
                self.state
                    .plugin_grants(approval.key(), &approval.version, &approval.permissions)
        {
            entries.extend(
                approval
                    .permissions
                    .iter()
                    .enumerate()
                    .map(|(index, permission)| {
                        MenuEntry::Item(
                            MenuCommand::PluginGrant(index, !grants.contains(permission)),
                            true,
                        )
                    }),
            );
        }
        if super::risks::report_target_for_installed(plugin, &self.state).is_some() {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Item(MenuCommand::ReportPlugin, true));
        }
        entries
    }

    pub(in crate::app) fn plugin_grant_label(&self, index: usize, grant: bool) -> String {
        let Some(MenuTarget::Plugin(path)) =
            self.overlays.context_menu.as_ref().map(|menu| &menu.target)
        else {
            return String::new();
        };
        let Some(label) = self
            .approval_at(path)
            .and_then(|approval| approval.permissions.get(index).map(Permission::label))
        else {
            return String::new();
        };
        if grant {
            t!("settings-plugin-grant", permission = label)
        } else {
            t!("settings-plugin-revoke", permission = label)
        }
    }

    pub(in crate::app) fn change_plugin_permission(
        &mut self,
        path: &Path,
        index: usize,
        grant: bool,
    ) {
        let Some(mut approval) = self.approval_at(path) else {
            return;
        };
        let Some(permission) = approval.permissions.get(index).cloned() else {
            return;
        };
        let Some(grants) =
            self.state
                .plugin_grants(approval.key(), &approval.version, &approval.permissions)
        else {
            return;
        };
        if grants.contains(&permission) == grant {
            return;
        }
        let label = permission.label();
        approval.change = Some((permission, grant));
        if grant {
            let message = t!("settings-plugin-grant", permission = label);
            self.show_confirm(
                &message,
                t!("settings-plugin-permission-detail"),
                t!("settings-plugin-grant-button"),
                move |ok| ok.then(|| UserEvent::PluginApproved(Box::new(approval.clone()))),
            );
        } else {
            if self.keep_editing_pages_anywhere(Some(&approval.id)) {
                return;
            }
            self.approve_plugin(approval);
        }
    }

    /// 开发中的插件改了版本或权限声明后沿用原有的批准，插件不因此关闭。
    ///
    /// 新声明的权限不授予，记为等待允许。插件开启着时，每个插件用一条提示请用户允许全部等待
    /// 允许的权限。
    pub(super) fn carry_development_approvals(&mut self) {
        let Some(catalog) = (self.plugins.as_ref()).and_then(|plugins| plugins.catalog.clone())
        else {
            return;
        };
        let mut carried = Vec::new();
        for plugin in catalog.plugins.iter().filter(|plugin| plugin.development) {
            let Some(approval) = plugin.approval() else {
                continue;
            };
            let (key, version, declared) =
                (approval.key(), &approval.version, &approval.permissions);
            if self.state.plugin_grants(key, version, declared).is_some() {
                continue;
            }
            if self
                .state
                .carry_plugin_approval(key, version, declared)
                .is_some()
            {
                carried.push(approval);
            }
        }
        if carried.is_empty() {
            return;
        }
        let folders: Vec<PathBuf> = carried.iter().map(|a| a.folder.clone()).collect();
        self.update_state(move |state| {
            for approval in &carried {
                let (key, version) = (approval.key(), &approval.version);
                state.carry_plugin_approval(key, version, &approval.permissions);
            }
        });
        self.link
            .shared
            .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
        for folder in folders {
            self.notify_pending_permissions(&folder);
        }
    }

    /// 提示文件不再被占用的插件等待允许的权限。
    pub(super) fn notify_deferred_permissions(&mut self) {
        let mut deferred = Vec::new();
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.deferred_permission_prompts.retain(|(folder, id)| {
                if self.link.shared.is_plugin_fs_locked(id) {
                    true
                } else {
                    deferred.push(folder.clone());
                    false
                }
            });
        }
        for folder in deferred {
            self.notify_pending_permissions(&folder);
        }
    }

    /// 目录 `folder` 中的插件开启着且有等待允许的权限时，用一条提示列出全部这些权限。
    pub(super) fn notify_pending_permissions(&mut self, folder: &Path) {
        if let Some(plugins) = self.plugins.as_mut() {
            plugins
                .permission_prompts
                .retain(|_, prompt| prompt.strong_count() != 0);
            plugins.permission_prompts.remove(folder);
        }
        if !self.plugins_enabled() {
            return;
        }
        let Some(plugins) = self.plugins.as_ref() else {
            return;
        };
        let Some(plugin) = self.plugin_in(folder) else {
            return;
        };
        let Some(approval) = plugin.approval() else {
            return;
        };
        let (key, version) = (approval.key(), &approval.version);
        let Some(pending) = (self
            .state
            .plugin_pending(key, version, &approval.permissions))
        .filter(|pending| !pending.is_empty())
        .map(<[Permission]>::to_vec) else {
            return;
        };
        let active = &self.config.plugins_active;
        if status(plugin, &self.state, active, plugins.project.as_ref()) != PluginStatus::On {
            return;
        }
        let name = plugin.name().to_owned();
        self.notify_plugin_permissions(&name, approval, pending);
    }

    /// 用一条提示列出插件等待允许的权限，点「允许」即可授予全部这些权限。
    pub(super) fn notify_plugin_permissions(
        &mut self,
        name: &str,
        approval: PluginApproval,
        pending: Vec<Permission>,
    ) {
        let labels: Vec<String> = pending.iter().map(Permission::label).collect();
        let message = t!(
            "settings-plugin-new-permissions",
            name = name,
            permissions = labels.join(t!("settings-list-separator"))
        );
        let folder = approval.folder.clone();
        let request = Arc::new(PermissionPrompt {
            approval,
            added: pending,
        });
        if let Some(plugins) = self.plugins.as_mut() {
            plugins
                .permission_prompts
                .retain(|_, prompt| prompt.strong_count() != 0);
            plugins
                .permission_prompts
                .insert(folder, Arc::downgrade(&request));
        }
        let action = NoticeAction::GrantPluginPermissions(request);
        self.notify_with(NoticeKind::Warning, message, action);
    }

    /// 只接受当前一轮的提示，且只批准在写状态时仍等待允许的权限。
    pub(in crate::app) fn grant_plugin_permissions(&mut self, prompt: Arc<PermissionPrompt>) {
        let approval = &prompt.approval;
        if !self.plugins_enabled() {
            return;
        }
        let Some(plugins) = self.plugins.as_ref() else {
            return;
        };
        if !plugins
            .permission_prompts
            .get(&approval.folder)
            .is_some_and(|p| p.ptr_eq(&Arc::downgrade(&prompt)))
        {
            return;
        }
        let enabled = plugins.catalog.as_ref().and_then(|catalog| {
            let index = catalog
                .plugins
                .iter()
                .position(|plugin| plugin.folder == approval.folder)?;
            Some(plugins.on.get(index) == Some(&PluginStatus::On))
        });
        if let Some(plugins) = self.plugins.as_mut() {
            plugins.permission_prompts.remove(&approval.folder);
        }
        if enabled != Some(true) {
            return;
        }
        if self.approval_at(&approval.folder).as_ref() != Some(approval) {
            self.notify_pending_permissions(&approval.folder);
            return;
        }
        self.update_state(move |state| {
            let approval = &prompt.approval;
            let (key, version) = (approval.key(), &approval.version);
            for permission in &prompt.added {
                if state
                    .plugin_pending(key, version, &approval.permissions)
                    .is_some_and(|pending| pending.contains(permission))
                {
                    state.set_plugin_grant(key, version, &approval.permissions, permission, true);
                }
            }
        });
        self.link
            .shared
            .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
        self.refresh_plugins();
        self.request_redraw();
    }
}
