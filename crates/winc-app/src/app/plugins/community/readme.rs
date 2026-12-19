//! 社区插件仓库的说明：经社区插件列表所用的 GitHub 接口取回原文，在只读的阅读标签中显示。
//!
//! 说明中的相对链接和图片不解析、不读取：标签没有对应的目录。

use winc_editor::Reading;

use super::*;
use crate::app::plugins::docs::{DocSource, PluginDocEvent};

/// 说明原文的长度上限（字节），1 MiB。
pub(crate) const MAX_README_BYTES: u64 = 1024 * 1024;

/// 请求说明时的 `Accept` 请求头：接口直接返回文件原文，而不是包装后的 JSON。
const RAW_MEDIA_TYPE: &str = "Accept: application/vnd.github.raw+json";

/// 把仓库全名 `full_name`（`owner/name`）拆成所有者和仓库名。
///
/// 名称不是由字母、数字、`-`、`_`、`.` 组成的两段，或某段为 `.`、`..` 时返回 `None`。
pub(crate) fn repo_parts(full_name: &str) -> Option<(&str, &str)> {
    let (owner, name) = full_name.split_once('/')?;
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && (part.bytes()).all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (valid(owner) && valid(name)).then_some((owner, name))
}

/// 返回仓库 `full_name` 的说明接口地址，名称无效时返回 `None`（见 [`repo_parts`]）。
pub(crate) fn readme_url(full_name: &str) -> Option<String> {
    let (owner, name) = repo_parts(full_name)?;
    Some(format!(
        "https://api.github.com/repos/{owner}/{name}/readme"
    ))
}

/// 返回仓库 `full_name` 经 `raw.githubusercontent.com` 直取 `README.md` 的地址（供市场右侧
/// 详情内联预览使用，走 CDN 且不消耗 GitHub REST API 限额），名称无效时返回 `None`。
pub(crate) fn raw_readme_url(full_name: &str) -> Option<String> {
    let (owner, name) = repo_parts(full_name)?;
    Some(format!(
        "https://raw.githubusercontent.com/{owner}/{name}/HEAD/README.md"
    ))
}

/// 把取回的说明原文 `body` 转为文字。
///
/// # Errors
///
/// 超过 [`MAX_README_BYTES`] 或不是有效的 UTF-8 时返回 [`CommunityError::Other`]。
pub(crate) fn parse_readme(body: Vec<u8>) -> Result<String, CommunityError> {
    let invalid = || CommunityError::Other(Failure::Invalid.message());
    if body.len() as u64 > MAX_README_BYTES {
        return Err(invalid());
    }
    String::from_utf8(body).map_err(|_| invalid())
}

fn fetch_readme(url: &str) -> Result<String, CommunityError> {
    super::github::api_get(url, &[RAW_MEDIA_TYPE], FETCH_TIMEOUT, MAX_README_BYTES)
        .and_then(parse_readme)
}

/// 经 `raw.githubusercontent.com` 拉取 `README.md`，不携带令牌也不计入 GitHub API 速率限制。
fn fetch_raw_readme(url: &str) -> Result<String, CommunityError> {
    crate::web::fetch_with(url, &[], FETCH_TIMEOUT, Some(MAX_README_BYTES))
        .map_err(|failure| CommunityError::from_fetch(failure, false))
        .and_then(parse_readme)
}

/// 返回说明未能取回时给用户看的原因：请求频率受限和无法连接时与社区插件列表的说明相同。
pub(crate) fn readme_error(error: &CommunityError) -> String {
    tab_error(error, |reason| {
        t!("settings-plugin-community-readme-failed", reason = reason)
    })
}

/// 返回阅读标签中的内容未能取回时给用户看的原因。其他原因由 `other` 写成说明，请求频率受限和
/// 无法连接时与社区插件列表的说明相同。
pub(crate) fn tab_error(error: &CommunityError, other: impl FnOnce(&str) -> String) -> String {
    match error {
        CommunityError::Other(reason) => other(reason),
        CommunityError::RateLimited { .. } | CommunityError::Offline => error.message(),
    }
}

impl App {
    /// 在只读的阅读标签中打开第 `index` 个社区插件仓库的说明，已打开时切换到该标签。
    ///
    /// 独立设置窗口把仓库交给编辑窗口打开，社区列表的序号只在本窗口中有效。
    pub(in crate::app) fn open_community_readme(&mut self, index: usize) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        let (full_name, html_url) = (item.full_name.clone(), item.html_url.clone());
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::CommunityReadme(
                full_name, html_url,
            ));
        } else {
            self.open_community_readme_of(full_name, html_url);
        }
    }

    /// 在只读的阅读标签中打开仓库 `full_name`（主页地址 `html_url`）的说明，已打开时切换到
    /// 该标签。
    ///
    /// 标签先显示正在读取，原文在后台取回。
    pub(in crate::app) fn open_community_readme_of(&mut self, full_name: String, html_url: String) {
        if readme_url(&full_name).is_none() {
            return;
        }
        let title = t!(
            "settings-plugin-community-readme-title",
            repo = full_name.as_str()
        );
        let source = DocSource::Community {
            full_name: full_name.clone(),
            html_url,
        };
        if self.focus_doc_tab(&source) {
            return;
        }
        let id = self.show_doc_tab(&title, Reading::Loading, Some(source));
        self.fetch_community_readme(id, &full_name);
    }

    /// 在后台取回仓库 `full_name` 的说明，结果送回标签 `id`。
    ///
    /// 没有事件循环（测试）时不请求网络。
    pub(in crate::app) fn fetch_community_readme(&mut self, id: DocumentId, full_name: &str) {
        let (Some(url), Some(proxy)) = (readme_url(full_name), self.link.proxy.clone()) else {
            return;
        };
        winc_editor::background::spawn_blocking(move || {
            let event = PluginDocEvent::CommunityReadme(id, fetch_readme(&url));
            let _ = proxy.send_event(UserEvent::PluginDoc(Box::new(event)));
        });
    }

    /// 为市场右侧详情按需在后台经 `raw.githubusercontent.com` 加载并解析第 `index` 个社区插件的
    /// `README.md`（不消耗 GitHub API 限额，后台解析减少主线程卡顿，带 16 条内存缓存上限）。
    pub(in crate::app) fn ensure_community_inline_readme(&mut self, index: usize) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        let full_name = item.full_name.clone();
        if self
            .settings
            .community_readme_cache
            .contains_key(&full_name)
        {
            return;
        }
        let (Some(url), Some(proxy)) = (raw_readme_url(&full_name), self.link.proxy.clone()) else {
            return;
        };
        if self.settings.community_readme_cache.len() >= 16 {
            self.settings.community_readme_cache.clear();
        }
        self.settings.community_readme_cache.insert(
            full_name.clone(),
            crate::app::settings::CommunityInlineReadme::Loading,
        );
        winc_editor::background::spawn_blocking(move || {
            let parsed =
                fetch_raw_readme(&url).map(|text| Arc::new(winc_preview::markdown::parse(&text)));
            let event = PluginDocEvent::CommunityInlineReadme(full_name, parsed);
            let _ = proxy.send_event(UserEvent::PluginDoc(Box::new(event)));
        });
    }

    /// 市场右侧详情的内联 README 取回并解析后写入缓存并刷新界面。
    pub(in crate::app) fn community_inline_readme_loaded(
        &mut self,
        full_name: String,
        result: Result<Arc<winc_preview::markdown::Markdown>, CommunityError>,
    ) {
        let entry = match result {
            Ok(doc) => crate::app::settings::CommunityInlineReadme::Ready(doc),
            Err(_) => crate::app::settings::CommunityInlineReadme::Failed,
        };
        self.settings
            .community_readme_cache
            .insert(full_name, entry);
        self.start_plugin_body_fade();
        self.request_redraw();
    }

    /// 把取回的说明换入标签 `id`，未能取回时标签中说明并提示原因。标签已经关闭时不再打开。
    pub(in crate::app) fn community_readme_loaded(
        &mut self,
        id: DocumentId,
        result: Result<String, CommunityError>,
    ) {
        self.community_tab_loaded(id, result.map_err(|error| readme_error(&error)));
    }

    /// 把取回的文字换入阅读标签 `id`，未能取回时标签中说明并提示原因 `error`。标签已经关闭时
    /// 不再打开。
    pub(in crate::app) fn community_tab_loaded(
        &mut self,
        id: DocumentId,
        result: Result<String, String>,
    ) {
        let (reading, error) = match result {
            Ok(text) => (Reading::Ready(text.into()), None),
            Err(error) => (Reading::Failed, Some(error)),
        };
        if !self.editor.update_reading(id, reading) {
            return;
        }
        if let Some(error) = error {
            self.notify(NoticeKind::Error, error);
        }
        self.relayout();
        self.request_redraw();
    }

    /// 在浏览器中打开仓库主页 `url`，不是有效的 `https://` 地址时不打开。
    pub(in crate::app) fn open_community_page(&mut self, url: &str) {
        if !valid_git_url(url) {
            return;
        }
        if let Err(error) = crate::system::open_url(url) {
            self.notify(
                NoticeKind::Error,
                t!("settings-link-open-failed", error = error.to_string()),
            );
        }
    }
}
