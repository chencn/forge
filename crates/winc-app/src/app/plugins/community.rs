//! 插件列表的获取、解析、内存缓存与界面交互。

use super::registry::Entry;
use winc_config::plugin::valid_git_url;
use winc_i18n::t;

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use crate::app::lifecycle::alert::AlertButton;
use crate::layout::{CommunityAction, CommunityPluginRow, CommunityView};
use crate::web::Failure;

pub(super) mod github;
pub(super) mod readme;
pub(super) mod token;

const FETCH_TIMEOUT: u64 = 15;

/// 加载插件列表失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommunityError {
    /// GitHub 接口触发速率限制。`without_token` 为真时这次接口请求没有带令牌，带上令牌可以
    /// 提高限额。
    RateLimited { without_token: bool },
    /// 无法连接网络或代理，或请求超时。
    Offline,
    /// 其他错误原因。
    Other(String),
}

impl CommunityError {
    /// 将底层网络请求错误归类为插件列表错误，`without_token` 见 [`Self::RateLimited`]。
    pub(crate) fn from_fetch(failure: Failure, without_token: bool) -> Self {
        match failure {
            Failure::RateLimited => Self::RateLimited { without_token },
            Failure::Network | Failure::Proxy | Failure::ProxyAuth | Failure::Timeout => {
                Self::Offline
            }
            other => Self::Other(other.message()),
        }
    }

    /// 返回面向用户的错误说明。
    pub(crate) fn message(&self) -> String {
        match self {
            Self::RateLimited {
                without_token: true,
            } => t!("settings-plugin-community-rate-limited-hint").to_owned(),
            Self::RateLimited {
                without_token: false,
            } => t!("settings-plugin-community-rate-limited").to_owned(),
            Self::Offline => t!("settings-plugin-community-offline").to_owned(),
            Self::Other(reason) => t!(
                "settings-plugin-community-load-failed",
                reason = reason.as_str()
            ),
        }
    }
}

pub type CommunityOutcome = Result<registry::Index, CommunityError>;

/// 窗口内缓存的插件列表状态。
#[derive(Debug, Default)]
enum CommunityStatus {
    #[default]
    Idle,
    Loading,
    Loaded(Arc<registry::Index>),
    Failed(CommunityError),
}

/// 窗口内插件列表的缓存状态。
#[derive(Debug, Default)]
pub(super) struct CommunityState {
    status: CommunityStatus,
    latest: Option<Arc<registry::Index>>,
}

impl App {
    /// 返回插件列表当前是否正在加载。
    pub(crate) fn community_loading(&self) -> bool {
        self.plugins
            .as_ref()
            .is_some_and(|plugins| matches!(plugins.community.status, CommunityStatus::Loading))
    }

    pub(in crate::app) fn community_page_opened(&mut self) {
        if self.state.community_plugins_allowed
            && self
                .plugins
                .as_ref()
                .is_none_or(|plugins| matches!(plugins.community.status, CommunityStatus::Idle))
        {
            self.refresh_community_plugins();
        } else {
            self.ensure_market_detail();
        }
    }

    /// 经用户同意后请求市场索引。
    pub(crate) fn refresh_community_plugins(&mut self) {
        if !self.plugins_enabled() || self.community_loading() {
            return;
        }
        if !self.state.community_plugins_allowed {
            self.show_alert(
                t!("settings-plugin-community-consent-title"),
                t!("settings-plugin-community-consent-detail"),
                vec![
                    AlertButton::new(t!("settings-plugin-community-load")),
                    AlertButton::cancel(t!("common-cancel")),
                ],
                None,
                |index, _| (index == 0).then_some(UserEvent::CommunityPluginsAllowed),
            );
            return;
        }
        let plugins = self.plugins.get_or_insert_with(Box::default);
        plugins.community.status = CommunityStatus::Loading;
        self.settings.community_request += 1;
        let request_id = self.settings.community_request;
        self.settings.community_readme_cache.clear();
        self.settings.plugin_md_layout = None;
        self.refresh_community_view();
        self.request_redraw();
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let outcome = registry::fetch();
                let _ = proxy.send_event(UserEvent::CommunityPluginsLoaded(
                    request_id,
                    Box::new(outcome),
                ));
            });
        }
    }

    /// 浏览社区插件：尚未加载或加载失败时重新加载（首次加载前先征得同意），并滚动到社区插件
    /// 一组。
    pub(in crate::app) fn browse_community_plugins(&mut self) {
        let community = &self.settings.listed.community;
        if matches!(
            community,
            CommunityView::NotLoaded | CommunityView::Error(_)
        ) {
            self.refresh_community_plugins();
        }
        self.settings.selected = match self.settings.listed.community {
            CommunityView::NotLoaded => Setting::CommunityLoad,
            _ => Setting::CommunityRefresh,
        };
        self.show_plugin_tab(crate::layout::PluginTab::Marketplace);
    }

    pub(in crate::app) fn allow_community_plugins(&mut self) {
        if self.plugins_enabled() {
            self.update_state(|state| state.community_plugins_allowed = true);
            self.refresh_community_plugins();
        }
    }

    /// 列表、定时检查和安装共用最近一次成功读取的索引。后台检查不主动打开市场。
    pub(super) fn sync_registry(&mut self, index: registry::Index) -> Arc<registry::Index> {
        let community = &mut self.plugins.get_or_insert_with(Box::default).community;
        let index = match &community.latest {
            Some(latest) if latest.published_at > index.published_at => Arc::clone(latest),
            _ => Arc::new(index),
        };
        community.latest = Some(Arc::clone(&index));
        let listed = matches!(community.status, CommunityStatus::Loaded(_));
        if listed {
            community.status = CommunityStatus::Loaded(Arc::clone(&index));
        }
        if !self.registry_list_loaded(&index) && listed {
            self.refresh_community_view();
        }
        if listed {
            self.ensure_market_detail();
        }
        index
    }

    pub(super) fn latest_registry(&self) -> Option<&registry::Index> {
        self.plugins.as_ref()?.community.latest.as_deref()
    }

    /// 接收后台插件列表请求的结果，忽略过期或模块关闭后的结果。
    pub(in crate::app) fn community_plugins_loaded(
        &mut self,
        request_id: u64,
        outcome: CommunityOutcome,
    ) {
        if !self.plugins_enabled() {
            return;
        }
        if self.settings.community_request != request_id || !self.community_loading() {
            return;
        }
        let status = match outcome {
            Ok(list) => CommunityStatus::Loaded(self.sync_registry(list)),
            Err(error) => CommunityStatus::Failed(error),
        };
        if let Some(plugins) = &mut self.plugins {
            plugins.community.status = status;
        }
        self.refresh_community_view();
        self.settings.listed.market_detail_tab = crate::layout::MarketDetailTab::Readme;
        if self.settings.listed.plugin_tab == crate::layout::PluginTab::Marketplace {
            self.reset_plugin_detail();
            self.ensure_market_detail();
        }
        self.request_redraw();
    }

    pub(in crate::app) fn ensure_market_detail(&mut self) {
        if !self.settings.open
            || self.settings.selected.page() != SettingsPage::Plugins
            || self.settings.listed.plugin_tab != crate::layout::PluginTab::Marketplace
        {
            return;
        }
        let listed = &mut self.settings.listed;
        let CommunityView::Loaded(rows) = &listed.community else {
            return;
        };
        let selected = &mut listed.selected_community;
        if listed.plugin_filter.is_empty() {
            if *selected >= rows.len() {
                *selected = 0;
            }
        } else if !listed.community_matches.contains(selected) {
            let Some(first) = listed.community_matches.first() else {
                return;
            };
            *selected = *first;
        }
        let index = *selected;
        self.ensure_community_inline_readme(index);
    }

    /// 将当前插件列表缓存同步到设置布局数据中。
    pub(in crate::app) fn refresh_community_view(&mut self) {
        let Some(plugins) = &self.plugins else {
            self.settings.listed.community = CommunityView::NotLoaded;
            return;
        };
        let locale = crate::current_locale();
        let view = match &plugins.community.status {
            CommunityStatus::Idle => CommunityView::NotLoaded,
            CommunityStatus::Loading => CommunityView::Loading,
            CommunityStatus::Failed(error) => CommunityView::Error(error.message()),
            CommunityStatus::Loaded(index) => CommunityView::Loaded(
                index
                    .entries
                    .iter()
                    .map(|item| CommunityPluginRow {
                        id: item.id.clone(),
                        title: item.name(locale).to_owned(),
                        full_name: item.repository.clone(),
                        description: registry::notice(&item.status).map_or_else(
                            || item.description(locale).to_owned(),
                            |notice| format!("{notice} · {}", item.description(locale)),
                        ),
                        version: item.version.clone(),
                        official: item.official,
                        pushed_at: item.date.clone(),
                        action: self.community_action(item),
                    })
                    .collect(),
            ),
        };
        self.settings.listed.community = view;
        self.settings.listed.refresh_plugin_filter();
        let selected = self.settings.selected;
        let community_selected = matches!(
            selected,
            Setting::CommunityLoad | Setting::CommunityRetry | Setting::CommunityPlugin(_)
        );
        if self.settings.open {
            if selected.page() == SettingsPage::Plugins
                && self.settings.listed.plugin_page.is_none()
                && !self.settings_searching()
                && (community_selected || self.settings.scroll > 0.0)
            {
                let layout = self.settings_layout();
                self.settings.scroll = self.settings.scroll.min(layout.max_scroll());
                if community_selected && layout.row(selected).is_none() {
                    self.settings.selected = Setting::CommunityRefresh;
                }
            }
            self.settings.cache = None;
            self.settings.scroll_base = None;
        }
    }

    fn community_plugin_at(&self, index: usize) -> Option<&Entry> {
        let CommunityStatus::Loaded(items) = &self.plugins.as_ref()?.community.status else {
            return None;
        };
        items.entries.get(index)
    }

    /// 同 ID 的本地或手动 Git 插件只能显式替换，不能借用市场的更新按钮。
    fn community_action(&self, item: &Entry) -> CommunityAction {
        let Some(catalog) = self.plugins.as_ref().and_then(|p| p.catalog.as_ref()) else {
            return CommunityAction::Install;
        };
        let Some((index, plugin)) = catalog.plugins.iter().enumerate().find(|(_, plugin)| {
            !plugin.development
                && plugin.owns_values()
                && plugin
                    .manifest
                    .as_ref()
                    .is_ok_and(|manifest| manifest.id == item.id)
        }) else {
            return CommunityAction::Install;
        };
        if !self
            .state
            .plugin_source(&item.id)
            .is_some_and(|source| item.matches_source(source))
        {
            CommunityAction::Replace
        } else if self.plugin_update_hint(plugin).0 {
            CommunityAction::Update(index)
        } else {
            CommunityAction::Open(index)
        }
    }

    /// 在浏览器中打开第 `index` 个社区插件的仓库主页。
    pub(in crate::app) fn open_community_plugin_url(&mut self, index: usize) {
        if let Some(url) = self.community_plugin_at(index).map(Entry::url) {
            self.open_community_page(&url);
        }
    }

    /// 只安装所选插件在索引中固定的版本。
    pub(in crate::app) fn install_community_plugin(&mut self, index: usize) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        if self.community_action(item).can_install() {
            if let Some(message) = registry::notice(&item.status) {
                let id = item.id.clone();
                let commit = item.commit.clone();
                let name = item.name(crate::current_locale()).to_owned();
                self.show_confirm(
                    &message,
                    &name,
                    t!("settings-plugin-community-install"),
                    move |ok| ok.then(|| UserEvent::InstallDeprecated(id.clone(), commit.clone())),
                );
            } else {
                self.install_registry_plugin(item.clone());
            }
        }
    }

    pub(in crate::app) fn install_deprecated(&mut self, id: &str, commit: &str) {
        if let Some(CommunityStatus::Loaded(entries)) =
            self.plugins.as_ref().map(|p| &p.community.status)
            && let Some(item) = entries.entry(id)
            && item.commit == commit
            && self.community_action(item).can_install()
        {
            self.install_registry_plugin(item.clone());
        }
    }

    /// 执行前重新检查来源，避免插件目录刷新后沿用旧的安装序号。
    pub(in crate::app) fn run_community_plugin_button(&mut self, index: usize) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        let plugin = match self.community_action(item) {
            CommunityAction::Install | CommunityAction::Replace => {
                return self.install_community_plugin(index);
            }
            CommunityAction::Update(plugin) => return self.update_plugin_at(plugin),
            CommunityAction::Open(plugin) => plugin,
        };
        self.settings.listed.selected_installed = plugin;
        self.settings.listed.installed_detail_tab = if self
            .settings
            .listed
            .plugin_values
            .get(plugin)
            .is_some_and(|v| !v.is_empty())
            || self.settings.listed.plugin_has_inputs(plugin)
        {
            crate::layout::InstalledDetailTab::Settings
        } else {
            crate::layout::InstalledDetailTab::Overview
        };
        self.show_plugin_tab(crate::layout::PluginTab::Installed);
    }

    /// 返回第 `index` 个社区插件行的菜单项。
    pub(in crate::app) fn community_plugin_menu_entries(&self, index: usize) -> Vec<MenuEntry> {
        let Some(item) = self.community_plugin_at(index) else {
            return Vec::new();
        };
        let can_install = self.community_action(item).can_install();
        vec![
            MenuEntry::Item(MenuCommand::InstallCommunityPlugin, can_install),
            MenuEntry::Item(MenuCommand::OpenCommunityPluginUrl, true),
            MenuEntry::Item(MenuCommand::ViewCommunityReadme, true),
            MenuEntry::Item(MenuCommand::ViewCommunityOverview, true),
        ]
    }

    /// 在第 `index` 个社区插件行的「⋯」按钮下方弹出菜单。
    pub(in crate::app) fn open_community_plugin_menu(&mut self, index: usize) {
        if self.community_plugin_at(index).is_none() {
            return;
        }
        let target = MenuTarget::CommunityPlugin(index);
        if let Some(anchor) = self
            .settings_layout()
            .plugin_split
            .as_ref()
            .and_then(|split| split.action_rect(SettingsPart::CommunityMenu(index)))
        {
            self.open_context_menu(target, menu_below(anchor));
        }
    }

    #[cfg(test)]
    pub(crate) fn load_community_body_for_test(&mut self, body: &str) {
        self.finish_community_request_for_test(registry::parse_index(body.as_bytes()));
    }

    #[cfg(test)]
    pub(crate) fn fail_community_for_test(&mut self, error: CommunityError) {
        self.finish_community_request_for_test(Err(error));
    }

    #[cfg(test)]
    fn finish_community_request_for_test(&mut self, outcome: CommunityOutcome) {
        self.plugins
            .get_or_insert_with(Box::default)
            .community
            .status = CommunityStatus::Loading;
        self.community_plugins_loaded(self.settings.community_request, outcome);
    }
}
