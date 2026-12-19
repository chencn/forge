//! 插件的介绍、说明文件与更新日志：读取插件目录时查找，在只读的阅读标签中打开，并把其中的
//! 相对地址限制在插件目录之内。

use std::collections::BTreeMap;

use winc_config::plugin::{fallback_tags, parse_locale_tag};
use winc_editor::Reading;
use winc_preview::image::{self, Picture};
use winc_preview::svg;

use super::*;
use crate::app::preview::images::system_glyphs;
use crate::layout::{PluginDoc, SettingRow, plugin_doc_buttons};

/// 可以查看的说明文件和更新日志的大小上限（字节），1 MiB。
pub(crate) const MAX_DOC_BYTES: u64 = 1024 * 1024;

/// 插件介绍（`OVERVIEW.md` 或 `OVERVIEW.<语言>.md`）的大小上限（字节），64 KiB。
pub(crate) const MAX_OVERVIEW_BYTES: u64 = 64 * 1024;

/// 解析介绍文件名 `name`：`OVERVIEW.md` 返回 `Some(None)`，`OVERVIEW.<语言>.md` 返回规范化
/// 后的语言标签，例如 `OVERVIEW.zh-cn.md` 返回 `Some(Some("zh-CN"))`。
///
/// `OVERVIEW` 与 `.md` 不区分大小写。不是介绍文件名或语言标签无效时返回 `None`。
pub(crate) fn overview_tag(name: &str) -> Option<Option<String>> {
    let head = name
        .get(..8)
        .filter(|head| head.eq_ignore_ascii_case("OVERVIEW"))?;
    let rest = &name[head.len()..];
    let at = rest.len().checked_sub(3)?;
    let (stem, suffix) = (rest.get(..at)?, rest.get(at..)?);
    if !suffix.eq_ignore_ascii_case(".md") {
        return None;
    }
    if stem.is_empty() {
        return Some(None);
    }
    parse_locale_tag(stem.strip_prefix('.')?).map(Some)
}

/// 文件名 `name` 是否为插件介绍，见 [`overview_tag`]。
pub(crate) fn is_overview_name(name: &str) -> bool {
    overview_tag(name).is_some()
}

/// 从介绍候选 `candidates`（语言标签与内容，标签为 `None` 表示 `OVERVIEW.md`）中按界面语言
/// `locale` 选出一份。
///
/// 候选应已按文件名排序。优先级依次为与界面语言同一语言的带标签文件（按回退顺序），
/// 不带标签的文件，回退顺序中其余的标签（`en-US`、`en`），最后是其他带标签的文件（按标签
/// 顺序）。规范化后标签相同的文件只取排在前面的。
pub(crate) fn choose_overview<T>(
    candidates: &[(Option<String>, T)],
    locale: winc_i18n::Locale,
) -> Option<&T> {
    let mut tagged: BTreeMap<&str, &T> = BTreeMap::new();
    let mut plain = None;
    for (tag, value) in candidates {
        match tag {
            Some(tag) => {
                tagged.entry(tag.as_str()).or_insert(value);
            }
            None => {
                plain.get_or_insert(value);
            }
        }
    }
    let order = fallback_tags(tagged.keys().copied(), locale);
    let language = locale.tag().split('-').next().unwrap_or_default();
    let (same, rest): (Vec<&str>, Vec<&str>) =
        (order.iter().copied()).partition(|tag| tag.split('-').next() == Some(language));
    let others = tagged.keys().filter(|tag| !order.contains(tag));
    let sequence = (same.iter().map(|tag| tagged.get(tag).copied()))
        .chain([plain])
        .chain(rest.iter().map(|tag| tagged.get(tag).copied()))
        .chain(others.map(|tag| tagged.get(tag).copied()));
    sequence.flatten().next()
}

/// `kind` 这类文件的大小上限（字节）。
fn doc_limit(kind: PluginDoc) -> u64 {
    match kind {
        PluginDoc::Overview => MAX_OVERVIEW_BYTES,
        PluginDoc::Readme | PluginDoc::Changelog => MAX_DOC_BYTES,
    }
}

/// 插件目录顶层可以查看的介绍、说明文件和更新日志。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PluginDocs {
    /// 全部可用的介绍文件，按文件名排序，见 [`choose_overview`]。
    overviews: Vec<(Option<String>, PathBuf)>,
    readme: Option<PathBuf>,
    changelog: Option<PathBuf>,
}

/// 顶层文件名 `name` 对应的说明文件种类，以及同类文件并存时是否优先采用。介绍文件由
/// [`choose_overview`] 按界面语言选择，不使用这里的优先标记。
fn doc_name(name: &str) -> Option<(PluginDoc, bool)> {
    if is_overview_name(name) {
        Some((PluginDoc::Overview, true))
    } else if name.eq_ignore_ascii_case("README.md") {
        Some((PluginDoc::Readme, true))
    } else if name.eq_ignore_ascii_case("README") {
        Some((PluginDoc::Readme, false))
    } else if name.eq_ignore_ascii_case("CHANGELOG.md") {
        Some((PluginDoc::Changelog, true))
    } else {
        None
    }
}

/// `name` 是否为读取插件时查找的文档的文件名。
pub(super) fn is_doc_name(name: &str) -> bool {
    doc_name(name).is_some()
}

impl PluginDocs {
    /// 查找 `folder` 顶层的介绍（`OVERVIEW.md` 与 `OVERVIEW.<语言>.md`）、`README.md`（或
    /// `README`）与 `CHANGELOG.md`，文件名不区分大小写。
    ///
    /// 在后台读取插件目录时与清单一同调用。符号链接、特殊文件和超过大小上限的文件不算：介绍为
    /// [`MAX_OVERVIEW_BYTES`]，其余为 [`MAX_DOC_BYTES`]。`README.md` 与 `README` 并存时取前者。
    /// 全部可用的介绍都保留，使用时按界面语言选择。
    pub(super) fn find(folder: &Path) -> Self {
        let mut docs = Self::default();
        let Ok(entries) = fs::read_dir(folder) else {
            return docs;
        };
        let mut preferred = [false; 2];
        let mut overviews: Vec<(String, PathBuf)> = Vec::new();
        for entry in entries.filter_map(Result::ok) {
            let Some((kind, best)) = entry.name.to_str().and_then(doc_name) else {
                continue;
            };
            let path = entry.path();
            let fits = entry.kind.is_file()
                && fs::symlink_metadata(&path)
                    .is_ok_and(|meta| meta.is_file() && meta.len <= doc_limit(kind));
            let (slot, chosen) = match kind {
                PluginDoc::Overview => {
                    if fits && let Some(name) = entry.name.to_str() {
                        overviews.push((name.to_owned(), path));
                    }
                    continue;
                }
                PluginDoc::Readme => (&mut docs.readme, &mut preferred[0]),
                PluginDoc::Changelog => (&mut docs.changelog, &mut preferred[1]),
            };
            if fits && (slot.is_none() || best && !*chosen) {
                *slot = Some(path);
                *chosen = best;
            }
        }
        overviews.sort();
        docs.overviews = (overviews.into_iter())
            .filter_map(|(name, path)| Some((overview_tag(&name)?, path)))
            .collect();
        docs
    }

    /// 返回 `kind` 这类文件的路径，没有时返回 `None`。介绍按当前界面语言选择。
    pub(super) fn get(&self, kind: PluginDoc) -> Option<&Path> {
        match kind {
            PluginDoc::Overview => {
                choose_overview(&self.overviews, crate::current_locale()).map(PathBuf::as_path)
            }
            PluginDoc::Readme => self.readme.as_deref(),
            PluginDoc::Changelog => self.changelog.as_deref(),
        }
    }

    /// 返回存在的文件种类，按菜单和按钮中的顺序。
    pub(super) fn kinds(&self) -> Vec<PluginDoc> {
        [PluginDoc::Overview, PluginDoc::Readme, PluginDoc::Changelog]
            .into_iter()
            .filter(|&kind| self.get(kind).is_some())
            .collect()
    }
}

/// 读取说明文件 `path` 的文字：打开时它须仍是普通文件，且不超过 [`MAX_DOC_BYTES`]。
pub(super) fn read_doc(path: &Path) -> Result<String, String> {
    read_doc_within(path, MAX_DOC_BYTES)
}

/// 读取 `path` 的文字：打开时它须仍是普通文件，且不超过 `limit` 字节。
fn read_doc_within(path: &Path, limit: u64) -> Result<String, String> {
    let unavailable = || {
        let size = if limit.is_multiple_of(1024 * 1024) {
            format!("{} MiB", limit >> 20)
        } else {
            format!("{} KiB", limit >> 10)
        };
        t!("settings-plugin-doc-unavailable", size = size)
    };
    if !fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && meta.len <= limit) {
        return Err(unavailable());
    }
    let (data, _) = fs::read_range(path, 0, limit as u32 + 1).map_err(|error| error.to_string())?;
    if data.len() as u64 > limit {
        return Err(unavailable());
    }
    Ok(String::from_utf8_lossy(&data).into_owned())
}

/// 把说明文件中的相对地址 `url` 解析为插件目录 `root` 之内的路径，只检查文字，不读磁盘。
///
/// 去掉 `#…`、`?…` 并还原 `%xx` 转义。网址、带协议或盘符的地址、绝对路径、含反斜杠的路径
/// 和经 `..` 离开 `root` 的路径返回 `None`。
pub(crate) fn confined_path(root: &Path, url: &str) -> Option<PathBuf> {
    let path = url.split(['#', '?']).next().unwrap_or_default();
    let path = crate::app::preview::markdown::percent_decode(path);
    if path.starts_with('/') || path.contains(['\\', ':', '\0']) {
        return None;
    }
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(
        parts
            .into_iter()
            .fold(root.to_path_buf(), |path, part| path.join(part)),
    )
}

/// `path` 是否在 `root` 之内，且从 `root` 起途经的每一级都存在、都不是符号链接。
fn inside_without_links(root: &Path, path: &Path) -> bool {
    let Ok(rest) = path.strip_prefix(root) else {
        return false;
    };
    let mut at = root.to_path_buf();
    for part in rest.components() {
        let std::path::Component::Normal(part) = part else {
            return false;
        };
        at.push(part);
        if !fs::symlink_metadata(&at).is_ok_and(|meta| !meta.is_symlink()) {
            return false;
        }
    }
    at != root
}

/// 返回说明文件中相对地址 `url` 指向的插件目录 `root` 之内的普通文件，见 [`confined_path`]。
///
/// 途经符号链接或不是普通文件时返回 `None`。
pub(crate) fn confined_file(root: &Path, url: &str) -> Option<PathBuf> {
    let path = confined_path(root, url)?;
    (inside_without_links(root, &path) && fs::is_file(&path)).then_some(path)
}

/// 在后台读取并解码说明文件中的本地图片 `path`：须在插件目录 `root` 之内且不经过符号链接。
///
/// SVG 中引用的其他文件不读取。
pub(crate) fn read_doc_image(root: &Path, path: &Path) -> Result<Picture, String> {
    if !inside_without_links(root, path) {
        return Err(t!("preview-markdown-link-file-not-found").to_owned());
    }
    if image::is_svg(path) {
        let text = fs::read_to_string(path).map_err(|error| error.to_string())?;
        return svg::load(&text, None, Some(system_glyphs()));
    }
    image::load(path)
}

/// 阅读标签中显示的说明的来源。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DocSource {
    /// 插件目录 `folder` 中的说明文件或更新日志，相对地址在该目录之内解析。
    Plugin { folder: PathBuf, kind: PluginDoc },
    /// 社区插件仓库的说明，从 GitHub 取回，相对地址不解析。
    Community { full_name: String, html_url: String },
    /// 社区插件仓库中各插件的介绍，从 GitHub 取回，相对地址不解析。
    CommunityOverview { full_name: String, html_url: String },
}

/// 窗口中打开的说明标签及其来源。
#[derive(Debug, Default)]
pub(super) struct DocTabs {
    tabs: Vec<(DocumentId, DocSource)>,
}

/// 后台取回说明或用户在替换确认中选择查看更新日志之后要处理的事件。
#[derive(Debug)]
pub enum PluginDocEvent {
    /// 社区插件仓库的说明已取回：标签的文档标识与取回的结果。
    CommunityReadme(DocumentId, Result<String, community::CommunityError>),
    /// 市场右侧详情的内联 README 已取回并解析：仓库全名与结果。
    CommunityInlineReadme(
        String,
        Result<Arc<winc_preview::markdown::Markdown>, community::CommunityError>,
    ),
    /// 市场右侧详情的「包含插件」已取回并解析：仓库全名与结果。
    CommunityInlineOverview(
        String,
        Result<Arc<winc_preview::markdown::Markdown>, community::CommunityError>,
    ),
    /// 社区插件仓库中各插件的介绍已取回：标签的文档标识与写成 Markdown 的结果。
    CommunityOverview(DocumentId, Result<String, community::CommunityError>),
    /// 在阅读标签中显示已读入内存的更新日志：标题、文字，以及是否属于「全部更新」。
    Changelog {
        title: String,
        text: Arc<str>,
        sequenced: bool,
    },
}

impl App {
    /// 返回目录为 `folder` 的已安装插件。
    fn plugin_in(&self, folder: &Path) -> Option<&InstalledPlugin> {
        let catalog = self.plugins.as_ref()?.catalog.as_ref()?;
        catalog
            .plugins
            .iter()
            .find(|plugin| plugin.folder == folder)
    }

    /// 返回标签 `id` 所显示说明的来源，不是说明标签时返回 `None`。
    pub(super) fn doc_tab_source(&self, id: DocumentId) -> Option<&DocSource> {
        let tabs = &self.plugins.as_ref()?.docs.tabs;
        tabs.iter()
            .find(|(tab, _)| *tab == id)
            .map(|(_, source)| source)
    }

    /// 当前标签是插件目录中的说明文件时返回该插件目录，其中的相对地址只在此目录之内解析。
    pub(in crate::app) fn plugin_doc_root(&self) -> Option<PathBuf> {
        let id = self.editor.active()?.id;
        match self.doc_tab_source(id)? {
            DocSource::Plugin { folder, .. } => Some(folder.clone()),
            DocSource::Community { .. } | DocSource::CommunityOverview { .. } => None,
        }
    }

    /// 已有显示 `source` 的阅读标签时关闭设置并切换到该标签，返回是否切换了。
    pub(super) fn focus_doc_tab(&mut self, source: &DocSource) -> bool {
        let Some(id) = self.plugins.as_ref().and_then(|plugins| {
            let tabs = &plugins.docs.tabs;
            tabs.iter().find(|(_, s)| s == source).map(|(id, _)| *id)
        }) else {
            return false;
        };
        let Some(index) =
            (self.editor.documents.iter()).position(|doc| doc.id == id && doc.reading.is_some())
        else {
            return false;
        };
        self.close_settings();
        self.activate_tab(index);
        true
    }

    /// 关闭设置，在标题为 `title` 的阅读标签中显示 `reading` 并切换过去，记下标签的来源
    /// `source`，返回标签的文档标识。
    ///
    /// 不再存在的标签同时从记录中去掉。
    pub(super) fn show_doc_tab(
        &mut self,
        title: &str,
        reading: Reading,
        source: Option<DocSource>,
    ) -> DocumentId {
        self.close_settings();
        let index = self.editor.show_reading(title, reading);
        let id = self.editor.documents[index].id;
        let documents = &self.editor.documents;
        if let Some(plugins) = &mut self.plugins {
            let tabs = &mut plugins.docs.tabs;
            tabs.retain(|(tab, _)| *tab != id && documents.iter().any(|doc| doc.id == *tab));
            tabs.extend(source.map(|source| (id, source)));
        }
        self.set_focus(Focus::Editor);
        self.relayout();
        self.request_redraw();
        id
    }

    /// 在只读的阅读标签中打开插件目录 `folder` 中的 `kind` 文件，已打开时切换到该标签。
    ///
    /// 文件只在本机，打开时再确认一次它仍是普通文件且不超过这类文件的大小上限。
    pub(crate) fn open_plugin_doc(&mut self, folder: &Path, kind: PluginDoc) {
        if self.is_settings_window() {
            self.hand_to_editor(crate::winc::EditorRequest::PluginDoc(
                folder.to_path_buf(),
                kind,
            ));
            return;
        }
        let Some(plugin) = self.plugin_in(folder) else {
            return;
        };
        let Some(path) = plugin.docs.get(kind).map(Path::to_path_buf) else {
            return;
        };
        let title = match kind {
            PluginDoc::Overview => t!("settings-plugin-overview-title", name = plugin.name()),
            PluginDoc::Readme => t!("settings-plugin-readme-title", name = plugin.name()),
            PluginDoc::Changelog => t!("settings-plugin-changelog-title", name = plugin.name()),
        };
        let source = DocSource::Plugin {
            folder: folder.to_path_buf(),
            kind,
        };
        if self.focus_doc_tab(&source) {
            return;
        }
        match read_doc_within(&path, doc_limit(kind)) {
            Ok(text) => {
                self.show_doc_tab(&title, Reading::Ready(text.into()), Some(source));
            }
            Err(reason) => self.notify(
                NoticeKind::Error,
                t!("settings-plugin-doc-open-failed", reason = reason),
            ),
        }
    }

    /// 打开安装列表中第 `index` 个插件的 `kind` 文件，见 [`App::open_plugin_doc`]。
    pub(in crate::app) fn open_plugin_doc_at(&mut self, index: usize, kind: PluginDoc) {
        if let Some(folder) = self.plugin_at(index).map(|plugin| plugin.folder.clone()) {
            self.open_plugin_doc(&folder, kind);
        }
    }

    /// 返回插件目录 `folder` 中存在的说明文件种类。
    pub(in crate::app) fn plugin_doc_kinds(&self, folder: &Path) -> Vec<PluginDoc> {
        self.plugin_in(folder)
            .map_or_else(Vec::new, |plugin| plugin.docs.kinds())
    }

    /// 返回插件设置页标题行中说明按钮的右缘。
    pub(crate) fn plugin_doc_right(&self, row: &SettingRow) -> f32 {
        row.control.x - 8.0
    }

    /// 返回插件设置页标题行 `row` 中 `(x, y)` 处的说明按钮。
    pub(in crate::app) fn plugin_doc_at(
        &self,
        row: &SettingRow,
        index: usize,
        x: f32,
        y: f32,
    ) -> Option<PluginDoc> {
        let docs = &self.settings.listed.plugin_details_page.get(index)?.docs;
        if docs.is_empty() {
            return None;
        }
        let renderer = self.frame.renderer.as_ref();
        let font = cpui_render::Font::ui(self.fonts.ui);
        let measure = |text: &str| renderer.map_or(0.0, |r| r.font_system().measure(font, text));
        let right = self.plugin_doc_right(row);
        (plugin_doc_buttons(row.row, right, docs, measure).into_iter())
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(doc, _)| doc)
    }

    /// 执行说明标签中未能取回时的按钮，返回第 `index` 个标签是否为说明标签。
    pub(in crate::app) fn run_doc_tab_action(
        &mut self,
        index: usize,
        action: PlaceholderAction,
    ) -> bool {
        let Some(id) = self.editor.documents.get(index).map(|doc| doc.id) else {
            return false;
        };
        let (full_name, html_url, overview) = match self.doc_tab_source(id).cloned() {
            Some(DocSource::Community {
                full_name,
                html_url,
            }) => (full_name, html_url, false),
            Some(DocSource::CommunityOverview {
                full_name,
                html_url,
            }) => (full_name, html_url, true),
            _ => return false,
        };
        match action {
            PlaceholderAction::Retry => {
                self.editor.update_reading(id, Reading::Loading);
                self.relayout();
                self.request_redraw();
                if overview {
                    self.fetch_community_overview(id, &full_name);
                } else {
                    self.fetch_community_readme(id, &full_name);
                }
            }
            PlaceholderAction::OpenInBrowser => self.open_community_page(&html_url),
            _ => {}
        }
        true
    }

    /// 为「已安装」右侧详情读取、解析并缓存本地 `OVERVIEW.md` 或 `README.md`（上限 64 KiB，最多 16 条）。
    pub(in crate::app) fn ensure_local_plugin_readme(&mut self, index: usize) {
        let Some(plugin) = self.plugin_at(index) else {
            return;
        };
        let folder = plugin.folder.clone();
        if self.settings.local_readme_cache.contains_key(&folder) {
            return;
        }
        let path = plugin
            .docs
            .get(PluginDoc::Overview)
            .or_else(|| plugin.docs.get(PluginDoc::Readme))
            .map(Path::to_path_buf);
        let parsed = path.and_then(|file| {
            let meta = winc_backend::fs::metadata(&file).ok()?;
            if meta.len > MAX_OVERVIEW_BYTES {
                return None;
            }
            let raw = winc_backend::fs::read_to_string(&file).ok()?;
            Some(Arc::new(winc_preview::markdown::parse(&raw)))
        });
        if self.settings.local_readme_cache.len() >= 16 {
            self.settings.local_readme_cache.clear();
        }
        self.settings.local_readme_cache.insert(folder, parsed);
    }

    /// 返回已安装插件 `index` 的本地内联解析结果（若已缓存）。
    pub(crate) fn local_plugin_readme(
        &self,
        index: usize,
    ) -> Option<&Arc<winc_preview::markdown::Markdown>> {
        let plugin = self.plugin_at(index)?;
        self.settings
            .local_readme_cache
            .get(&plugin.folder)?
            .as_ref()
    }

    /// 处理说明相关的事件。
    pub(in crate::app) fn plugin_doc_event(&mut self, event: PluginDocEvent) {
        match event {
            PluginDocEvent::CommunityReadme(id, result) => self.community_readme_loaded(id, result),
            PluginDocEvent::CommunityInlineReadme(full_name, result) => {
                self.community_inline_readme_loaded(full_name, result);
            }
            PluginDocEvent::CommunityInlineOverview(full_name, result) => {
                self.community_inline_overview_loaded(full_name, result);
            }
            PluginDocEvent::CommunityOverview(id, result) => {
                self.community_overview_loaded(id, result);
            }
            PluginDocEvent::Changelog {
                title,
                text,
                sequenced,
            } => {
                // 阅读期间不再弹出其余插件的替换确认，用户读完后可以重新更新。
                if sequenced {
                    self.stop_plugin_update_all();
                    self.refresh_plugins();
                }
                if self.is_settings_window() {
                    self.hand_to_editor(crate::winc::EditorRequest::Changelog(title, text));
                } else {
                    self.show_changelog_tab(&title, text);
                }
            }
        }
    }

    /// 在阅读标签中显示已读入内存的更新日志 `text`，标签没有对应的来源。
    pub(in crate::app) fn show_changelog_tab(&mut self, title: &str, text: Arc<str>) {
        self.show_doc_tab(title, Reading::Ready(text), None);
    }
}

#[cfg(test)]
mod tests {
    use winc_i18n::Locale;

    use super::*;

    fn pick(names: &[&str], locale: Locale) -> Option<String> {
        let mut names = names.to_vec();
        names.sort_unstable();
        let candidates: Vec<(Option<String>, String)> = (names.into_iter())
            .filter_map(|name| Some((overview_tag(name)?, name.to_owned())))
            .collect();
        choose_overview(&candidates, locale).cloned()
    }

    /// 介绍按界面语言选择：同一语言的文件优先于 `OVERVIEW.md`，其后才是英文和其他语言。
    #[test]
    fn overview_follows_the_interface_language() {
        let all = ["OVERVIEW.md", "OVERVIEW.zh-CN.md", "OVERVIEW.en.md"];
        assert_eq!(
            pick(&all, Locale::ZhCn).as_deref(),
            Some("OVERVIEW.zh-CN.md")
        );
        assert_eq!(
            pick(&all, Locale::ZhHant).as_deref(),
            Some("OVERVIEW.zh-CN.md")
        );
        assert_eq!(pick(&all, Locale::EnUs).as_deref(), Some("OVERVIEW.en.md"));
        let some = ["OVERVIEW.md", "OVERVIEW.zh-CN.md"];
        assert_eq!(pick(&some, Locale::EnUs).as_deref(), Some("OVERVIEW.md"));
        let other = ["OVERVIEW.fr.md", "OVERVIEW.en.md"];
        assert_eq!(
            pick(&other, Locale::ZhCn).as_deref(),
            Some("OVERVIEW.en.md")
        );
        assert_eq!(
            pick(&["OVERVIEW.fr.md"], Locale::ZhCn).as_deref(),
            Some("OVERVIEW.fr.md")
        );
        assert_eq!(
            overview_tag("overview.ZH-cn.MD"),
            Some(Some("zh-CN".to_owned()))
        );
        assert_eq!(overview_tag("OVERVIEW.zh_CN.md"), None);
        assert_eq!(overview_tag("OVERVIEWS.md"), None);
    }
}
