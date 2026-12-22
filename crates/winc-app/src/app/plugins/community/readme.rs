//! 市场中的插件说明与仓库说明，按固定提交读取。
//!
//! 说明中的相对链接和图片不解析、不读取：标签没有对应的目录。

use winc_editor::Reading;

use super::*;
use crate::app::CommunityInlineReadme;
use crate::app::plugins::docs::{DocSource, MAX_DOC_BYTES, PluginDocEvent, doc_locales};
use crate::layout::MarketDetailTab;

/// 同仓库同提交的插件共用仓库说明，插件说明另按目录、摘要和语言区分。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum MarketDoc {
    Repository {
        repository: String,
        commit: String,
    },
    Plugin {
        repository: String,
        commit: String,
        id: String,
        path: String,
        digest: String,
        locale: winc_i18n::Locale,
    },
}

impl MarketDoc {
    fn new(entry: &Entry, tab: MarketDetailTab) -> Self {
        let repository = entry.repository.clone();
        let commit = entry.commit.clone();
        match tab {
            MarketDetailTab::Contents => Self::Repository { repository, commit },
            MarketDetailTab::Readme => Self::Plugin {
                repository,
                commit,
                id: entry.id.clone(),
                path: entry.path.clone(),
                digest: entry.digest.clone(),
                locale: crate::current_locale(),
            },
        }
    }

    pub(in crate::app::plugins) fn repository(&self) -> &str {
        match self {
            Self::Repository { repository, .. } | Self::Plugin { repository, .. } => repository,
        }
    }

    fn fetch(&self) -> Result<String, CommunityError> {
        let (repo, commit, path, locale) = match self {
            Self::Repository { repository, commit } => {
                let url = format!("https://api.github.com/repos/{repository}/readme?ref={commit}");
                return github::api_get(
                    &url,
                    &[github::RAW_MEDIA_TYPE],
                    FETCH_TIMEOUT,
                    MAX_DOC_BYTES,
                )
                .and_then(parse_readme);
            }
            Self::Plugin {
                repository,
                commit,
                path,
                locale,
                ..
            } => (repository, commit, path, locale),
        };
        let mut encoded = String::new();
        for byte in path.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~/".contains(&byte) {
                encoded.push(char::from(byte));
            } else {
                encoded.push_str(&format!("%{byte:02X}"));
            }
        }
        // 只有文件不存在时才尝试下一种语言，限流或服务异常时停止请求。
        let mut via_api = false;
        let mut fetch = |file: &str| {
            let raw = format!("https://raw.githubusercontent.com/{repo}/{commit}/{encoded}/{file}");
            let api = format!(
                "https://api.github.com/repos/{repo}/contents/{encoded}/{file}?ref={commit}"
            );
            github::raw_get(&raw, &api, FETCH_TIMEOUT, MAX_DOC_BYTES, &mut via_api)
        };
        for tag in doc_locales(*locale).into_iter().flatten() {
            match fetch(&format!("README.{tag}.md")) {
                Ok(body) => return parse_readme(body),
                Err(error) if error.failure == Failure::NotFound => continue,
                Err(error) => return Err(error.into()),
            }
        }
        fetch("README.md")
            .map_err(CommunityError::from)
            .and_then(parse_readme)
    }
}

/// 把取回的说明原文 `body` 转为文字。
///
/// # Errors
///
/// 超过 [`MAX_DOC_BYTES`] 或不是有效的 UTF-8 时返回 [`CommunityError::Other`]。
pub(crate) fn parse_readme(body: Vec<u8>) -> Result<String, CommunityError> {
    let invalid = || CommunityError::Other(Failure::Invalid.message());
    if body.len() as u64 > MAX_DOC_BYTES {
        return Err(invalid());
    }
    String::from_utf8(body).map_err(|_| invalid())
}

/// 返回说明未能取回时给用户看的原因：请求频率受限和无法连接时与插件列表的说明相同。
fn readme_error(error: CommunityError) -> String {
    match error {
        CommunityError::Other(reason) => t!(
            "settings-plugin-community-readme-failed",
            reason = reason.as_str()
        ),
        other => other.message(),
    }
}

impl App {
    pub(in crate::app) fn open_market_doc(&mut self, index: usize, tab: MarketDetailTab) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        let doc = MarketDoc::new(item, tab);
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::CommunityReadme(doc));
        } else {
            self.open_community_readme_of(doc);
        }
    }

    pub(in crate::app) fn open_community_readme_of(&mut self, doc: MarketDoc) {
        let title = match &doc {
            MarketDoc::Repository { repository, .. } => t!(
                "settings-plugin-community-overview-title",
                repo = repository.as_str()
            ),
            MarketDoc::Plugin { id, .. } => {
                t!("settings-plugin-community-readme-title", repo = id.as_str())
            }
        };
        let source = DocSource::Community(doc.clone());
        if self.focus_doc_tab(&source) {
            return;
        }
        let id = self.show_doc_tab(&title, Reading::Loading, Some(source));
        self.fetch_community_readme(id, doc);
    }

    pub(in crate::app) fn fetch_community_readme(&mut self, id: DocumentId, doc: MarketDoc) {
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        winc_editor::background::spawn_blocking(move || {
            let event = PluginDocEvent::CommunityReadme(id, doc.fetch());
            let _ = proxy.send_event(UserEvent::PluginDoc(Box::new(event)));
        });
    }

    fn market_doc(&self, index: usize) -> Option<MarketDoc> {
        Some(MarketDoc::new(
            self.community_plugin_at(index)?,
            self.settings.listed.market_detail_tab,
        ))
    }

    pub(crate) fn market_readme(&self, index: usize) -> Option<&CommunityInlineReadme> {
        self.settings
            .community_readme_cache
            .get(&self.market_doc(index)?)
    }

    pub(in crate::app) fn ensure_community_inline_readme(&mut self, index: usize) {
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        let Some(doc) = self.market_doc(index) else {
            return;
        };
        let cache = &mut self.settings.community_readme_cache;
        if cache.contains_key(&doc) {
            return;
        }
        if cache.len() >= 32 {
            cache.clear();
        }
        cache.insert(doc.clone(), CommunityInlineReadme::Loading);
        winc_editor::background::spawn_blocking(move || {
            let parsed = doc
                .fetch()
                .map(|text| Arc::new(winc_preview::markdown::parse(&text)));
            let event = PluginDocEvent::CommunityInlineReadme(doc, parsed);
            let _ = proxy.send_event(UserEvent::PluginDoc(Box::new(event)));
        });
    }

    pub(in crate::app) fn community_inline_readme_loaded(
        &mut self,
        doc: MarketDoc,
        result: Result<Arc<winc_preview::markdown::Markdown>, CommunityError>,
    ) {
        let Some(entry) = self.settings.community_readme_cache.get_mut(&doc) else {
            return;
        };
        *entry = match result {
            Ok(doc) => CommunityInlineReadme::Ready(doc),
            Err(_) => CommunityInlineReadme::Failed,
        };
        if self
            .market_doc(self.settings.listed.selected_community)
            .as_ref()
            == Some(&doc)
        {
            self.settings.plugin_body_fade = self.clock(crate::app::animation::DETAILS_FADE);
            self.request_redraw();
        }
    }

    /// 把取回的说明换入标签 `id`，未能取回时标签中说明并提示原因。标签已经关闭时不再打开。
    pub(in crate::app) fn community_readme_loaded(
        &mut self,
        id: DocumentId,
        result: Result<String, CommunityError>,
    ) {
        let (reading, error) = match result {
            Ok(text) => (Reading::Ready(text.into()), None),
            Err(error) => (Reading::Failed, Some(readme_error(error))),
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
