//! 社区插件列表的获取、解析、内存缓存与界面交互。

use winc_config::Json;
use winc_config::plugin::valid_git_url;
use winc_i18n::{Locale, t};

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use crate::app::lifecycle::alert::AlertButton;
use crate::layout::{CommunityPluginRow, CommunityView};
use crate::web::Failure;

pub(super) mod github;
pub(super) mod localized;
pub(super) mod overview;
pub(super) mod readme;
pub(super) mod token;

pub use localized::Localized;

/// 搜索带有 `winc-plugin` 标签的 GitHub 仓库接口地址。
pub(crate) const SEARCH_URL: &str = "https://api.github.com/search/repositories?q=topic:winc-plugin+fork:false+archived:false&sort=stars&order=desc&per_page=100";

/// 请求社区插件列表的等待上限（秒）。
const FETCH_TIMEOUT: u64 = 15;

/// 响应体的长度上限（字节），2 MiB。
pub(crate) const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// 仓库名称的最大字符数。
const MAX_NAME_CHARS: usize = 120;

/// 仓库简介的最大字符数。
pub(crate) const MAX_DESCRIPTION_CHARS: usize = 160;

/// 社区插件列表中的一条仓库记录。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommunityPlugin {
    /// 仓库全名（`owner/name`）。
    pub full_name: String,
    /// 清理控制字符并截断后的仓库简介。
    pub description: String,
    /// 仓库的星标数量。
    pub stars: u64,
    /// 最近推送日期（`YYYY-MM-DD`），未知时为空。
    pub pushed_at: String,
    /// 最近推送的完整时间标识，格式异常时为空。用作缓存键，空时不缓存。
    pub pushed_stamp: String,
    /// 仓库主页地址（`https://`）。
    pub html_url: String,
    /// 仓库克隆地址（`https://`）。
    pub clone_url: String,
    /// 仓库只含一个插件时，按界面语言解析出的插件名称与简介。
    pub localized: Option<Localized>,
}

/// 加载社区插件列表失败的原因。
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
    /// 将底层网络请求错误归类为社区插件列表错误，`without_token` 见 [`Self::RateLimited`]。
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

/// 后台获取并解析社区插件列表的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommunityOutcome {
    /// 获取并解析成功。
    Loaded(Vec<CommunityPlugin>),
    /// 已按新的界面语言重新解析名称与简介的列表。
    Relocalized(Vec<CommunityPlugin>),
    /// 获取或解析失败。
    Failed(CommunityError),
}

/// 窗口内缓存的社区插件列表状态。
#[derive(Debug, Default)]
enum CommunityStatus {
    #[default]
    Idle,
    Loading,
    Loaded(Vec<CommunityPlugin>),
    Failed(CommunityError),
}

/// 窗口内社区插件列表的缓存状态。
#[derive(Debug, Default)]
pub(super) struct CommunityState {
    status: CommunityStatus,
    /// 列表中名称与简介所用的界面语言。
    locale: Option<Locale>,
}

fn is_bidi_control(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn sanitize_plain_text(raw: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(raw.len().min(max_chars * 4));
    let mut pending_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t' | ' ') {
            if !cleaned.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if ch.is_control() || is_bidi_control(ch) {
            continue;
        }
        if pending_space {
            cleaned.push(' ');
            pending_space = false;
        }
        cleaned.push(ch);
    }
    let mut chars = cleaned.chars();
    let mut out = String::new();
    for _ in 0..max_chars {
        if let Some(ch) = chars.next() {
            out.push(ch);
        } else {
            return out;
        }
    }
    if chars.next().is_some() {
        out = out.trim_end().to_owned();
        out.push('…');
    }
    out
}

fn parse_pushed_date(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() >= 10
        && bytes[0..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
    {
        return raw[..10].to_owned();
    }
    String::new()
}

/// 解析 GitHub 仓库搜索接口的 JSON 响应体，返回经过校验与清理的社区插件列表。
///
/// 响应体超过 [`MAX_RESPONSE_BYTES`]、不是有效 UTF-8、不是 JSON 对象或缺少 `items` 数组时
/// 返回错误。单条记录缺少必需字段或网址无效时跳过该条。
///
/// # Errors
///
/// 响应体超出大小上限或格式不符合搜索结果列表时返回 [`CommunityError::Other`]。
pub(crate) fn parse_search_response(body: &[u8]) -> Result<Vec<CommunityPlugin>, CommunityError> {
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(CommunityError::Other(Failure::Invalid.message()));
    }
    let text =
        std::str::from_utf8(body).map_err(|_| CommunityError::Other(Failure::Invalid.message()))?;
    let root =
        Json::parse(text).ok_or_else(|| CommunityError::Other(Failure::Invalid.message()))?;
    let items = root
        .get("items")
        .and_then(Json::as_array)
        .ok_or_else(|| CommunityError::Other(Failure::Invalid.message()))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(full_name) = item
            .get("full_name")
            .and_then(Json::as_str)
            .map(|text| sanitize_plain_text(text, MAX_NAME_CHARS))
            .filter(|text| !text.is_empty())
        else {
            continue;
        };
        let Some(html_url) = item
            .get("html_url")
            .and_then(Json::as_str)
            .filter(|url| valid_git_url(url))
            .map(str::to_owned)
        else {
            continue;
        };
        let Some(clone_url) = item
            .get("clone_url")
            .and_then(Json::as_str)
            .filter(|url| valid_git_url(url))
            .map(str::to_owned)
        else {
            continue;
        };
        let description = item
            .get("description")
            .and_then(Json::as_str)
            .map(|text| sanitize_plain_text(text, MAX_DESCRIPTION_CHARS))
            .unwrap_or_default();
        let stars = item
            .get("stargazers_count")
            .and_then(Json::as_number)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .map_or(0, |value| value as u64);
        let pushed = item.get("pushed_at").and_then(Json::as_str);
        let pushed_at = pushed.map(parse_pushed_date).unwrap_or_default();
        let pushed_stamp = pushed.map(localized::clean_stamp).unwrap_or_default();
        out.push(CommunityPlugin {
            full_name,
            description,
            stars,
            pushed_at,
            pushed_stamp,
            html_url,
            clone_url,
            localized: None,
        });
    }
    Ok(out)
}

fn fetch_community_plugins(locale: Locale) -> CommunityOutcome {
    let limit = MAX_RESPONSE_BYTES as u64;
    match github::api_get(SEARCH_URL, &[], FETCH_TIMEOUT, limit)
        .and_then(|body| parse_search_response(&body))
    {
        Ok(plugins) => CommunityOutcome::Loaded(localized::enrich(plugins, locale)),
        Err(error) => CommunityOutcome::Failed(error),
    }
}

impl App {
    /// 返回社区插件列表当前是否正在加载。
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
        }
    }

    /// 经用户同意后向 GitHub 请求社区插件列表。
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
        let locale = crate::current_locale();
        plugins.community.locale = Some(locale);
        self.settings.community_request += 1;
        let request_id = self.settings.community_request;
        self.settings.community_readme_cache.clear();
        self.settings.community_overview_cache.clear();
        self.settings.plugin_md_layout = None;
        self.refresh_community_view();
        self.start_plugin_detail_fade();
        self.request_redraw();
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let outcome = fetch_community_plugins(locale);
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
        self.settings_scroll_into_view();
        self.request_redraw();
    }

    pub(in crate::app) fn allow_community_plugins(&mut self) {
        if self.plugins_enabled() {
            self.update_state(|state| state.community_plugins_allowed = true);
            self.refresh_community_plugins();
        }
    }

    /// 界面语言改变后在后台按新语言重新解析列表中的名称与简介，只用缓存的目录树，不请求
    /// 接口。结果送回前列表保持原样，列表尚未加载完成时在加载完成后再解析。
    pub(in crate::app) fn relocalize_community(&mut self) {
        let locale = crate::current_locale();
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let CommunityStatus::Loaded(items) = &plugins.community.status else {
            return;
        };
        if plugins.community.locale == Some(locale) {
            return;
        }
        let items = items.clone();
        plugins.community.locale = Some(locale);
        self.settings.community_request += 1;
        let request_id = self.settings.community_request;
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let list = localized::relocalize(items, locale);
                let outcome = CommunityOutcome::Relocalized(list);
                let _ = proxy.send_event(UserEvent::CommunityPluginsLoaded(
                    request_id,
                    Box::new(outcome),
                ));
            });
        }
    }

    /// 接收后台社区插件列表请求的结果，忽略过期或模块关闭后的结果。
    pub(in crate::app) fn community_plugins_loaded(
        &mut self,
        request_id: u64,
        outcome: CommunityOutcome,
    ) {
        if !self.plugins_enabled() {
            return;
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        if self.settings.community_request != request_id {
            return;
        }
        let status = &mut plugins.community.status;
        match outcome {
            CommunityOutcome::Relocalized(list) if matches!(status, CommunityStatus::Loaded(_)) => {
                *status = CommunityStatus::Loaded(list);
            }
            CommunityOutcome::Loaded(list) if matches!(status, CommunityStatus::Loading) => {
                *status = CommunityStatus::Loaded(list);
            }
            CommunityOutcome::Failed(error) if matches!(status, CommunityStatus::Loading) => {
                *status = CommunityStatus::Failed(error);
            }
            _ => return,
        }
        self.refresh_community_view();
        self.start_plugin_detail_fade();
        self.ensure_community_inline_readme(self.settings.listed.selected_community);
        self.request_redraw();
        // 加载期间界面语言又变了时，列表按加载开始时的语言解析，补做一次。
        self.relocalize_community();
    }

    /// 将当前社区插件列表缓存同步到设置布局数据中。
    pub(in crate::app) fn refresh_community_view(&mut self) {
        let Some(plugins) = &self.plugins else {
            self.settings.listed.community = CommunityView::NotLoaded;
            return;
        };
        let view = match &plugins.community.status {
            CommunityStatus::Idle => CommunityView::NotLoaded,
            CommunityStatus::Loading => CommunityView::Loading,
            CommunityStatus::Failed(error) => CommunityView::Error(error.message()),
            CommunityStatus::Loaded(items) => CommunityView::Loaded(
                items
                    .iter()
                    .map(|item| {
                        let installed = self.community_repo_plugin(&item.clone_url);
                        let plugin = installed.and_then(|index| self.plugin_at(index));
                        let found = item.localized.as_ref();
                        let title = plugin
                            .map(InstalledPlugin::name)
                            .or_else(|| found.and_then(|found| found.name.as_deref()));
                        let description = found.and_then(|found| found.description.as_deref());
                        CommunityPluginRow {
                            title: title.unwrap_or(&item.full_name).into(),
                            full_name: item.full_name.clone(),
                            description: description.unwrap_or(&item.description).to_owned(),
                            stars: item.stars,
                            pushed_at: item.pushed_at.clone(),
                            installed,
                            update: plugin.is_some_and(|plugin| self.plugin_update_hint(plugin).0),
                        }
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

    fn community_plugin_at(&self, index: usize) -> Option<&CommunityPlugin> {
        let CommunityStatus::Loaded(items) = &self.plugins.as_ref()?.community.status else {
            return None;
        };
        items.get(index)
    }

    /// 返回从仓库 `url` 的根目录安装的插件在安装列表中的序号。含有多个插件的仓库总是可以
    /// 再次安装，选择对话框中注明已安装的插件。
    fn community_repo_plugin(&self, url: &str) -> Option<usize> {
        let catalog = self.plugins.as_ref()?.catalog.as_ref()?;
        catalog.plugins.iter().position(|plugin| {
            !plugin.development
                && (plugin.manifest.as_ref().ok())
                    .and_then(|manifest| self.state.plugin_source(&manifest.id))
                    .is_some_and(|source| source.path.is_none() && source.same_repository(url))
        })
    }

    /// 在浏览器中打开第 `index` 个社区插件的仓库主页。
    pub(in crate::app) fn open_community_plugin_url(&mut self, index: usize) {
        if let Some(url) = self
            .community_plugin_at(index)
            .map(|item| item.html_url.clone())
        {
            self.open_community_page(&url);
        }
    }

    /// 通过已有的 Git 安装流程安装第 `index` 个社区插件。
    pub(in crate::app) fn install_community_plugin(&mut self, index: usize) {
        let Some(url) = self
            .community_plugin_at(index)
            .map(|item| item.clone_url.clone())
        else {
            return;
        };
        if self.community_repo_plugin(&url).is_some() {
            return;
        }
        self.install_plugin_from_git_url(&url);
    }

    /// 执行第 `index` 个社区插件行的按钮：未安装时安装，已安装的插件有可用更新时更新，否则
    /// 打开它的设置页。
    pub(in crate::app) fn run_community_plugin_button(&mut self, index: usize) {
        let installed = (self.community_plugin_at(index))
            .and_then(|item| self.community_repo_plugin(&item.clone_url));
        let Some(plugin) = installed else {
            return self.install_community_plugin(index);
        };
        let update = (self.plugin_at(plugin)).is_some_and(|entry| self.plugin_update_hint(entry).0);
        if update {
            self.update_plugin_at(plugin);
        } else {
            let prev = self.settings.listed.plugin_tab;
            self.settings.listed.plugin_tab = crate::layout::PluginTab::Installed;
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
            self.settings.scroll = 0.0;
            self.settings.plugin_detail_scroll = 0.0;
            if prev != crate::layout::PluginTab::Installed && self.animations_on() {
                self.settings.plugin_tab_slide = Some((
                    prev,
                    crate::app::animation::Clock::new(crate::app::animation::DETAILS_FADE),
                ));
            }
            self.prepare_installed_plugin_detail(plugin);
            self.start_plugin_detail_fade();
            self.request_redraw();
        }
    }

    /// 返回第 `index` 个社区插件行的菜单项。
    pub(in crate::app) fn community_plugin_menu_entries(&self, index: usize) -> Vec<MenuEntry> {
        let Some(item) = self.community_plugin_at(index) else {
            return Vec::new();
        };
        let installed = self.community_repo_plugin(&item.clone_url).is_some();
        vec![
            MenuEntry::Item(MenuCommand::InstallCommunityPlugin, !installed),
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
        if let Some(row) = self.settings_layout().row(Setting::CommunityPlugin(index)) {
            let anchor = crate::layout::plugin_menu_rect(row.control);
            self.open_context_menu(target, menu_below(anchor));
        }
    }

    #[cfg(test)]
    pub(crate) fn load_community_body_for_test(&mut self, body: &[u8]) {
        let outcome = match parse_search_response(body) {
            Ok(list) => CommunityOutcome::Loaded(list),
            Err(error) => CommunityOutcome::Failed(error),
        };
        self.finish_community_request_for_test(outcome);
    }

    #[cfg(test)]
    pub(crate) fn fail_community_for_test(&mut self, error: CommunityError) {
        self.finish_community_request_for_test(CommunityOutcome::Failed(error));
    }

    #[cfg(test)]
    fn finish_community_request_for_test(&mut self, outcome: CommunityOutcome) {
        self.plugins
            .get_or_insert_with(Box::default)
            .community
            .status = CommunityStatus::Loading;
        self.community_plugins_loaded(self.settings.community_request, outcome);
    }

    #[cfg(test)]
    pub(crate) fn community_fetch_count_for_test(&self) -> u64 {
        self.settings.community_request
    }
}
