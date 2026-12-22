//! 插件的介绍、说明文件与更新日志：读取插件目录时查找，在只读的阅读标签中打开，并把其中的
//! 相对地址限制在插件目录之内。

use winc_config::plugin::parse_locale_tag;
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

/// 解析顶层 Markdown 文件名，保留默认文件和带语言标签的文件。
fn doc_tag(name: &str, base: &str) -> Option<Option<String>> {
    let head = name
        .get(..base.len())
        .filter(|head| head.eq_ignore_ascii_case(base))?;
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

/// 是否为插件介绍文件。
pub(crate) fn is_overview_name(name: &str) -> bool {
    doc_tag(name, "OVERVIEW").is_some()
}

/// 本地文档和官方列表中的 README 共用的语言顺序，依次为精确语言标签、纯语言标签和默认文件。
pub(crate) fn doc_locales(locale: winc_i18n::Locale) -> [Option<&'static str>; 3] {
    let tag = locale.tag();
    [
        Some(tag),
        tag.split_once('-').map(|(language, _)| language),
        None,
    ]
}

/// 按 [`doc_locales`] 从候选中选出一份，不根据文件排序推断其他地区的语言。
/// 规范化后标签相同的文件只取排在前面的。
fn choose_doc<T>(candidates: &[(Option<String>, T)], locale: winc_i18n::Locale) -> Option<&T> {
    doc_locales(locale).into_iter().find_map(|tag| {
        candidates
            .iter()
            .find(|(candidate, _)| candidate.as_deref() == tag)
            .map(|(_, value)| value)
    })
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
    /// 全部可用的介绍文件，按文件名排序，见 [`choose_doc`]。
    overviews: Vec<(Option<String>, PathBuf)>,
    readmes: Vec<(Option<String>, PathBuf)>,
    changelog: Option<PathBuf>,
}

fn doc_name(name: &str) -> Option<(PluginDoc, Option<String>)> {
    if let Some(tag) = doc_tag(name, "OVERVIEW") {
        Some((PluginDoc::Overview, tag))
    } else if let Some(tag) = doc_tag(name, "README") {
        Some((PluginDoc::Readme, tag))
    } else if name.eq_ignore_ascii_case("README") {
        Some((PluginDoc::Readme, None))
    } else if name.eq_ignore_ascii_case("CHANGELOG.md") {
        Some((PluginDoc::Changelog, None))
    } else {
        None
    }
}

/// `name` 是否为读取插件时查找的文档的文件名。
pub(super) fn is_doc_name(name: &str) -> bool {
    doc_name(name).is_some()
}

impl PluginDocs {
    /// 收集顶层介绍、说明及更新日志。只保留大小符合限制的普通文件。
    /// 介绍和说明在展示时按界面语言选择，默认说明优先使用 `README.md`。
    pub(super) fn find(folder: &Path) -> Self {
        let mut docs = Self::default();
        let Ok(entries) = fs::read_dir(folder) else {
            return docs;
        };
        let mut plain_readme = None;
        for entry in entries.filter_map(Result::ok) {
            let Some(name) = entry.name.to_str() else {
                continue;
            };
            let Some((kind, tag)) = doc_name(name) else {
                continue;
            };
            let path = entry.path();
            if !entry.kind.is_file()
                || !fs::symlink_metadata(&path)
                    .is_ok_and(|meta| meta.is_file() && meta.len <= doc_limit(kind))
            {
                continue;
            }
            match kind {
                PluginDoc::Overview => docs.overviews.push((tag, path)),
                PluginDoc::Readme if name.eq_ignore_ascii_case("README") => {
                    plain_readme = Some(path)
                }
                PluginDoc::Readme => docs.readmes.push((tag, path)),
                PluginDoc::Changelog => docs.changelog = Some(path),
            }
        }
        if let Some(path) = plain_readme
            && !docs.readmes.iter().any(|(tag, _)| tag.is_none())
        {
            docs.readmes.push((None, path));
        }
        docs.overviews.sort_by(|a, b| a.1.cmp(&b.1));
        docs.readmes.sort_by(|a, b| a.1.cmp(&b.1));
        docs
    }

    /// 返回当前界面语言对应的文档。
    pub(super) fn get(&self, kind: PluginDoc) -> Option<&Path> {
        let candidates = match kind {
            PluginDoc::Overview => &self.overviews,
            PluginDoc::Readme => &self.readmes,
            PluginDoc::Changelog => return self.changelog.as_deref(),
        };
        choose_doc(candidates, crate::current_locale()).map(PathBuf::as_path)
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
    /// 按固定提交读取，禁止访问本地相对路径。
    Community(MarketDoc),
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
    /// 市场内联文档的来源及解析结果。
    CommunityInlineReadme(
        MarketDoc,
        Result<Arc<winc_preview::markdown::Markdown>, community::CommunityError>,
    ),
    /// 在阅读标签中显示已读入内存的更新日志：标题、文字，以及是否属于「全部更新」。
    Changelog {
        title: String,
        text: Arc<str>,
        sequenced: bool,
    },
}

impl App {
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
            DocSource::Community(_) => None,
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
        let Some(DocSource::Community(doc)) = self.doc_tab_source(id).cloned() else {
            return false;
        };
        match action {
            PlaceholderAction::Retry => {
                self.editor.update_reading(id, Reading::Loading);
                self.relayout();
                self.request_redraw();
                self.fetch_community_readme(id, doc);
            }
            PlaceholderAction::OpenInBrowser => {
                self.open_community_page(&format!("https://github.com/{}", doc.repository()))
            }
            _ => {}
        }
        true
    }

    /// 为「已安装」右侧详情读取、解析并缓存本地 `README.md` 或 `OVERVIEW.md`（最多 16 条）。
    pub(in crate::app) fn ensure_local_plugin_readme(&mut self, index: usize) {
        let Some(plugin) = self.plugin_at(index) else {
            return;
        };
        let folder = plugin.folder.clone();
        if self.settings.local_readme_cache.contains_key(&folder) {
            return;
        }
        let parsed = [PluginDoc::Readme, PluginDoc::Overview]
            .into_iter()
            .find_map(|kind| read_doc_within(plugin.docs.get(kind)?, doc_limit(kind)).ok())
            .map(|text| Arc::new(winc_preview::markdown::parse(&text)));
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
            PluginDocEvent::CommunityInlineReadme(doc, result) => {
                self.community_inline_readme_loaded(doc, result);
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
            .filter_map(|name| Some((doc_tag(name, "OVERVIEW")?, name.to_owned())))
            .collect();
        choose_doc(&candidates, locale).cloned()
    }

    /// 介绍与 README 使用相同的语言顺序。
    #[test]
    fn overview_follows_the_interface_language() {
        let all = ["OVERVIEW.md", "OVERVIEW.zh-CN.md", "OVERVIEW.en.md"];
        assert_eq!(
            pick(&all, Locale::ZhCn).as_deref(),
            Some("OVERVIEW.zh-CN.md")
        );
        assert_eq!(pick(&all, Locale::EnUs).as_deref(), Some("OVERVIEW.en.md"));
        let some = ["OVERVIEW.md", "OVERVIEW.zh-CN.md"];
        assert_eq!(pick(&some, Locale::EnUs).as_deref(), Some("OVERVIEW.md"));
        let other = ["OVERVIEW.fr.md", "OVERVIEW.en.md"];
        assert_eq!(pick(&other, Locale::ZhCn), None);
        assert_eq!(pick(&["OVERVIEW.fr.md"], Locale::ZhCn), None);
        assert_eq!(
            doc_tag("overview.ZH-cn.MD", "OVERVIEW"),
            Some(Some("zh-CN".to_owned()))
        );
        assert_eq!(doc_tag("OVERVIEW.zh_CN.md", "OVERVIEW"), None);
        assert_eq!(doc_tag("OVERVIEWS.md", "OVERVIEW"), None);
    }
}
