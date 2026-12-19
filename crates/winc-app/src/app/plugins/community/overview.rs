//! 社区插件仓库中各插件的介绍（`OVERVIEW.md` 与 `OVERVIEW.zh-CN.md` 这类按语言区分的文件）：
//! 只在用户打开时取回，在只读的阅读标签中显示。
//!
//! 一次接口请求读取默认分支的完整目录树（`git/trees/HEAD?recursive=1`），按安装时的规则找出
//! 插件目录及其中的介绍：根目录有 `plugin.json` 时整个仓库是一个插件，否则是第一层子目录中各个
//! 含有 `plugin.json` 的目录。每个插件优先取与界面语言一致的介绍，没有时取 `OVERVIEW.md`。
//! 介绍经 `raw.githubusercontent.com` 取回，这类请求不计入接口的限额，也从不带令牌。介绍中的
//! 相对链接和图片不解析、不读取。
//!
//! 目录树的解析结果同时列出各插件的清单路径和 `locales/` 中的语言文件，供社区插件列表按界面
//! 语言显示插件名称与简介。

use winc_config::plugin::{MAX_LOCALE_BYTES, locale_tag_from_file_name};
use winc_editor::Reading;

use super::readme::{repo_parts, tab_error};
use super::*;
use crate::app::plugins::docs::{
    DocSource, MAX_OVERVIEW_BYTES, PluginDocEvent, choose_overview, overview_tag,
};
use crate::app::plugins::locales::sort_and_limit;
use crate::app::plugins::sources::{plugin_dir_name, within_limit};

/// 目录树响应体的长度上限（字节），8 MiB。接口截断目录树之前的响应不超过这个大小。
pub(super) const MAX_TREE_BYTES: u64 = 8 * 1024 * 1024;

/// 插件清单的文件名。
const MANIFEST: &str = "plugin.json";

/// 仓库中的一个插件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OverviewSlot {
    /// 插件所在的第一层目录名，插件位于仓库根目录时为空。
    pub(crate) folder: String,
    /// 全部介绍文件，包含语言标签（`OVERVIEW.md` 没有标签）与在仓库中的路径，按路径排序。
    /// 超过 [`MAX_OVERVIEW_BYTES`] 的文件不在其中。
    pub(crate) overviews: Vec<(Option<String>, String)>,
    /// `locales/` 中的语言文件，包含规范化的语言标签与在仓库中的路径。数量上限、重复标签与
    /// 大小的取舍和读取已安装插件时相同。
    pub(crate) locales: Vec<(String, String)>,
}

impl OverviewSlot {
    /// 返回插件清单在仓库中的路径。
    pub(crate) fn manifest_path(&self) -> String {
        match self.folder.as_str() {
            "" => MANIFEST.to_owned(),
            folder => format!("{folder}/{MANIFEST}"),
        }
    }

    /// 返回界面语言 `locale` 应显示的介绍在仓库中的路径，没有介绍时为 `None`。
    pub(crate) fn overview(&self, locale: winc_i18n::Locale) -> Option<&str> {
        choose_overview(&self.overviews, locale).map(String::as_str)
    }
}

/// 返回仓库 `full_name` 默认分支完整目录树的接口地址，名称无效时返回 `None`。
pub(crate) fn tree_url(full_name: &str) -> Option<String> {
    let (owner, name) = repo_parts(full_name)?;
    Some(format!(
        "https://api.github.com/repos/{owner}/{name}/git/trees/HEAD?recursive=1"
    ))
}

/// 返回仓库 `full_name` 默认分支中文件 `path` 的原文地址，路径的每一段按网址的规则转义。
pub(crate) fn raw_url(full_name: &str, path: &str) -> Option<String> {
    let (owner, name) = repo_parts(full_name)?;
    let mut url = format!("https://raw.githubusercontent.com/{owner}/{name}/HEAD");
    for part in path.split('/') {
        url.push('/');
        for byte in part.bytes() {
            if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
                url.push(char::from(byte));
            } else {
                url.push_str(&format!("%{byte:02X}"));
            }
        }
    }
    Some(url)
}

/// 目录树中的一项。
struct Entry<'a> {
    path: &'a str,
    kind: &'a str,
    mode: &'a str,
    size: Option<f64>,
}

impl Entry<'_> {
    /// 是否为普通文件。符号链接（`120000`）和子模块不算。
    fn regular(&self) -> bool {
        self.kind == "blob" && matches!(self.mode, "100644" | "100755")
    }

    /// 是否为普通目录。
    fn folder(&self) -> bool {
        self.kind == "tree" && self.mode == "040000"
    }
}

/// 在 `entries` 中找出目录前缀 `prefix`（以 `/` 结尾，根目录为空）下的全部介绍文件，按路径
/// 排序。超过 [`MAX_OVERVIEW_BYTES`] 的不算。
fn find_overviews(entries: &[Entry<'_>], prefix: &str) -> Vec<(Option<String>, String)> {
    let mut found: Vec<(Option<String>, String)> = (entries.iter())
        .filter(|entry| entry.regular())
        .filter(|entry| {
            entry
                .size
                .is_some_and(|size| size <= MAX_OVERVIEW_BYTES as f64)
        })
        .filter_map(|entry| {
            let name = entry.path.strip_prefix(prefix)?;
            let tag = overview_tag(name).filter(|_| !name.contains('/'))?;
            Some((tag, entry.path.to_owned()))
        })
        .collect();
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found
}

/// 在 `entries` 中找出目录前缀 `prefix` 下 `locales/` 中的语言文件。数量上限和重复标签的
/// 取舍与读取已安装插件时相同，非普通文件和超过 [`MAX_LOCALE_BYTES`] 的文件不算。
fn find_locales(entries: &[Entry<'_>], prefix: &str) -> Vec<(String, String)> {
    let dir = format!("{prefix}locales/");
    let mut found: Vec<(String, String, &Entry<'_>)> = (entries.iter())
        .filter(|entry| entry.kind == "blob")
        .filter_map(|entry| {
            let name = entry.path.strip_prefix(&dir)?;
            Some((name.to_owned(), locale_tag_from_file_name(name)?, entry))
        })
        .collect();
    sort_and_limit(&mut found, |found| (&found.1, &found.0));
    let mut seen = std::collections::BTreeSet::new();
    (found.into_iter())
        .filter(|(_, _, entry)| {
            entry.regular() && (entry.size).is_some_and(|size| size <= MAX_LOCALE_BYTES as f64)
        })
        .filter(|(_, tag, _)| seen.insert(tag.clone()))
        .map(|(_, tag, entry)| (tag, entry.path.to_owned()))
        .collect()
}

/// 解析目录树接口的响应体，按安装时的规则返回仓库中的插件，按目录名排序。
///
/// 没有找到插件时返回空列表。
///
/// # Errors
///
/// 响应体不是目录树，目录树被截断而根目录没有 `plugin.json`，或插件超过数量上限时返回原因。
pub(crate) fn parse_tree(body: &[u8]) -> Result<Vec<OverviewSlot>, CommunityError> {
    let invalid = || CommunityError::Other(Failure::Invalid.message());
    let text = std::str::from_utf8(body).map_err(|_| invalid())?;
    let root = Json::parse(text).ok_or_else(invalid)?;
    let items = root
        .get("tree")
        .and_then(Json::as_array)
        .ok_or_else(invalid)?;
    let entries: Vec<Entry<'_>> = items
        .iter()
        .filter_map(|item| {
            Some(Entry {
                path: item.get("path")?.as_str()?,
                kind: item.get("type")?.as_str()?,
                mode: item.get("mode")?.as_str()?,
                size: item.get("size").and_then(Json::as_number),
            })
        })
        .collect();
    if entries
        .iter()
        .any(|entry| entry.path == MANIFEST && entry.regular())
    {
        return Ok(vec![OverviewSlot {
            folder: String::new(),
            overviews: find_overviews(&entries, ""),
            locales: find_locales(&entries, ""),
        }]);
    }
    // 截断的目录树可能缺少某些插件目录中的清单，无法按安装的规则确定插件。
    if root.get("truncated").and_then(Json::as_bool) == Some(true) {
        return Err(invalid());
    }
    let mut folders: Vec<&str> = entries
        .iter()
        .filter(|entry| entry.folder() && plugin_dir_name(entry.path))
        .map(|entry| entry.path)
        .filter(|folder| {
            let manifest = format!("{folder}/{MANIFEST}");
            (entries.iter()).any(|entry| entry.path == manifest && entry.regular())
        })
        .collect();
    folders.sort_unstable();
    let folders = within_limit(folders).map_err(CommunityError::Other)?;
    Ok(folders
        .into_iter()
        .map(|folder| OverviewSlot {
            overviews: find_overviews(&entries, &format!("{folder}/")),
            locales: find_locales(&entries, &format!("{folder}/")),
            folder: folder.to_owned(),
        })
        .collect())
}

/// 把取回的介绍原文 `body` 转为文字，超过 [`MAX_OVERVIEW_BYTES`] 或不是有效的 UTF-8 时返回
/// `None`，按没有介绍处理。
pub(crate) fn parse_overview(body: Vec<u8>) -> Option<String> {
    (body.len() as u64 <= MAX_OVERVIEW_BYTES)
        .then(|| String::from_utf8(body).ok())
        .flatten()
}

/// 在 Markdown 中原样显示 `text`：每个 ASCII 标点前加反斜杠。
fn escape_markdown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// 把各插件的介绍 `items`（目录名与介绍文字）写成阅读标签中的 Markdown。
///
/// 只有一个插件时为它的介绍本身。有多个插件时每个插件以目录名为标题，其后是它的介绍，没有
/// 介绍时为一行强调的「没有介绍」。所有插件都没有介绍时只说明仓库没有介绍。
pub(crate) fn overview_text(items: &[(String, Option<String>)]) -> String {
    if items.iter().all(|(_, text)| text.is_none()) {
        return t!("settings-plugin-community-overview-none").to_owned();
    }
    if let [(_, Some(text))] = items {
        return text.clone();
    }
    let mut out = String::new();
    for (folder, text) in items {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str("# ");
        out.push_str(&escape_markdown(folder));
        out.push_str("\n\n");
        match text {
            Some(text) => out.push_str(text.trim_end()),
            None => {
                out.push('*');
                out.push_str(&escape_markdown(t!(
                    "settings-plugin-community-overview-missing"
                )));
                out.push('*');
            }
        }
    }
    out.push('\n');
    out
}

/// 读取仓库 `full_name` 默认分支的完整目录树，返回其中的插件，见 [`parse_tree`]。这是一次
/// 接口请求。
///
/// # Errors
///
/// 名称无效、请求失败或目录树不合规时返回原因。
pub(super) fn read_tree(full_name: &str) -> Result<Vec<OverviewSlot>, CommunityError> {
    let invalid = || CommunityError::Other(Failure::Invalid.message());
    let url = tree_url(full_name).ok_or_else(invalid)?;
    let accept = "Accept: application/vnd.github+json";
    let body = super::github::api_get(&url, &[accept], FETCH_TIMEOUT, MAX_TREE_BYTES)?;
    parse_tree(&body)
}

/// 取回仓库 `full_name` 中各插件在界面语言 `locale` 下的介绍并写成 Markdown。
///
/// # Errors
///
/// 名称无效、目录树或某个介绍未能取回时返回原因。
fn fetch_overview(full_name: &str, locale: winc_i18n::Locale) -> Result<String, CommunityError> {
    let invalid = || CommunityError::Other(Failure::Invalid.message());
    let mut items = Vec::new();
    for slot in read_tree(full_name)? {
        let text = match slot.overview(locale) {
            Some(path) => {
                let url = raw_url(full_name, path).ok_or_else(invalid)?;
                let body = super::github::raw_get(&url, FETCH_TIMEOUT, MAX_OVERVIEW_BYTES)?;
                parse_overview(body)
            }
            None => None,
        };
        items.push((slot.folder, text));
    }
    Ok(overview_text(&items))
}

impl App {
    /// 在只读的阅读标签中打开第 `index` 个社区插件仓库中各插件的介绍，已打开时切换到该标签。
    ///
    /// 独立设置窗口把仓库交给编辑窗口打开，社区列表的序号只在本窗口中有效。
    pub(in crate::app) fn open_community_overview(&mut self, index: usize) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        let (full_name, html_url) = (item.full_name.clone(), item.html_url.clone());
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::CommunityOverview(
                full_name, html_url,
            ));
        } else {
            self.open_community_overview_of(full_name, html_url);
        }
    }

    /// 在只读的阅读标签中打开仓库 `full_name`（主页地址 `html_url`）中各插件的介绍，已打开时
    /// 切换到该标签。
    ///
    /// 标签先显示正在读取，内容在后台取回。
    pub(in crate::app) fn open_community_overview_of(
        &mut self,
        full_name: String,
        html_url: String,
    ) {
        if tree_url(&full_name).is_none() {
            return;
        }
        let title = t!(
            "settings-plugin-community-overview-title",
            repo = full_name.as_str()
        );
        let source = DocSource::CommunityOverview {
            full_name: full_name.clone(),
            html_url,
        };
        if self.focus_doc_tab(&source) {
            return;
        }
        let id = self.show_doc_tab(&title, Reading::Loading, Some(source));
        self.fetch_community_overview(id, &full_name);
    }

    /// 在后台取回仓库 `full_name` 中各插件的介绍，结果送回标签 `id`。介绍的语言取调用时的界面
    /// 语言。
    ///
    /// 没有事件循环（测试）时不请求网络。
    pub(in crate::app) fn fetch_community_overview(&mut self, id: DocumentId, full_name: &str) {
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        let full_name = full_name.to_owned();
        let locale = crate::current_locale();
        winc_editor::background::spawn_blocking(move || {
            let event = PluginDocEvent::CommunityOverview(id, fetch_overview(&full_name, locale));
            let _ = proxy.send_event(UserEvent::PluginDoc(Box::new(event)));
        });
    }

    /// 仅在用户点击「包含插件」子标签时按需拉取并后台解析仓库内各插件的介绍（上限 12 条缓存）。
    pub(in crate::app) fn ensure_community_inline_overview(&mut self, index: usize) {
        let Some(item) = self.community_plugin_at(index) else {
            return;
        };
        let full_name = item.full_name.clone();
        if self
            .settings
            .community_overview_cache
            .contains_key(&full_name)
        {
            return;
        }
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        if self.settings.community_overview_cache.len() >= 12 {
            self.settings.community_overview_cache.clear();
        }
        self.settings.community_overview_cache.insert(
            full_name.clone(),
            crate::app::settings::CommunityInlineReadme::Loading,
        );
        let locale = crate::current_locale();
        winc_editor::background::spawn_blocking(move || {
            let parsed = fetch_overview(&full_name, locale)
                .map(|text| Arc::new(winc_preview::markdown::parse(&text)));
            let event = PluginDocEvent::CommunityInlineOverview(full_name, parsed);
            let _ = proxy.send_event(UserEvent::PluginDoc(Box::new(event)));
        });
    }

    /// 市场右侧详情的「包含插件」取回并解析后写入缓存并刷新界面。
    pub(in crate::app) fn community_inline_overview_loaded(
        &mut self,
        full_name: String,
        result: Result<Arc<winc_preview::markdown::Markdown>, CommunityError>,
    ) {
        let entry = match result {
            Ok(doc) => crate::app::settings::CommunityInlineReadme::Ready(doc),
            Err(_) => crate::app::settings::CommunityInlineReadme::Failed,
        };
        self.settings
            .community_overview_cache
            .insert(full_name, entry);
        self.start_plugin_body_fade();
        self.request_redraw();
    }

    /// 把取回的介绍换入标签 `id`，未能取回时标签中说明并提示原因。标签已经关闭时不再打开。
    pub(in crate::app) fn community_overview_loaded(
        &mut self,
        id: DocumentId,
        result: Result<String, CommunityError>,
    ) {
        let result = result.map_err(|error| {
            tab_error(&error, |reason| {
                t!("settings-plugin-community-overview-failed", reason = reason)
            })
        });
        self.community_tab_loaded(id, result);
    }
}
