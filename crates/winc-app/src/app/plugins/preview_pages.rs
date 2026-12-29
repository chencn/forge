//! 预览保留独立的页面编号，编辑器始终持有原文档。

use super::file_pages::{FilePage, names_ignore_case};
use super::*;
use cpui_render::Rect;
use winc_config::plugin::glob_matches;
use winc_editor::{Document, DocumentId, PreviewMode};

/// 页面打开时的源文档身份。
#[derive(Clone, Debug)]
pub(super) struct Source {
    /// 源文档编号。
    pub doc: DocumentId,
    /// 匹配时的语言标识。
    pub language: &'static str,
    /// 未命名文档的路径为空。
    pub path: Option<PathBuf>,
    /// 打开页面时的源版本。
    pub revision: u64,
}

/// 只保留可见文档的预览选择。
#[derive(Default, Debug)]
pub(super) struct Previews {
    entries: BTreeMap<u64, Entry>,
}

impl Previews {
    /// 枚举各窗格显示的文档和独立预览页面。
    pub(super) fn visible<'a>(
        &'a self,
        editor: &'a Editor,
    ) -> impl Iterator<Item = DocumentId> + 'a {
        editor
            .active()
            .map(|d| d.id)
            .into_iter()
            .chain(editor.panes.others.iter().filter_map(|pane| pane.active))
            .flat_map(|doc| {
                std::iter::once(doc).chain(self.entries.get(&doc.0).and_then(|e| e.page))
            })
    }
}

#[derive(Debug)]
struct Entry {
    source: Source,
    pattern: String,
    providers: Vec<FilePage>,
    selected: Option<FilePage>,
    mode: PreviewMode,
    page: Option<DocumentId>,
    focused: bool,
}

fn eligible(d: &Document) -> bool {
    d.title.is_none()
        && (d.shows_text() || d.can_preview())
        && !d.is_large()
        && d.holds_file_text()
        && d.text()
            .rope()
            .is_some_and(|r| r.len_bytes() <= winc_editor::shell::PLUGIN_TEXT_LIMIT)
}

impl Entry {
    fn resolve(doc: &Document, all: &Contributions, state: &winc_config::State) -> Self {
        let language = doc.highlighter.language().id;
        let file = doc.path.as_deref();
        let name = file
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy());
        let ignore = file.is_some_and(names_ignore_case);
        let providers: Vec<_> = all
            .previews
            .iter()
            .filter_map(|(plugin, row)| {
                let page = all.code.get(plugin)?.pages.get(*row)?;
                let rule = page.preview.as_ref()?;
                (rule.languages.iter().any(|l| l == language)
                    || name
                        .as_ref()
                        .is_some_and(|n| rule.patterns.iter().any(|s| glob_matches(s, n, ignore))))
                .then(|| (plugin.clone(), page.id.clone()))
            })
            .collect();
        let pattern = file
            .and_then(|p| p.extension())
            .and_then(|ext| ext.to_str())
            .filter(|s| !s.is_empty() && s.len() <= 256 && !s.contains(['*', '?']))
            .map_or_else(|| format!("language:{language}"), |ext| format!("*.{ext}"));
        let mut selected = if doc.can_preview() {
            None
        } else {
            providers.first().cloned()
        };
        let mut mode = doc.preview_mode();
        if !providers.is_empty()
            && let Some((provider, saved)) = state.preview_default(&pattern)
        {
            let choice = provider.map(|(p, id)| (p.to_owned(), id.to_owned()));
            if choice
                .as_ref()
                .map_or(doc.can_preview(), |id| providers.contains(id))
            {
                selected = choice;
                mode = match saved {
                    "split" => PreviewMode::Split,
                    "preview" => PreviewMode::Preview,
                    _ => PreviewMode::Source,
                };
            }
        }
        Self {
            source: Source {
                doc: doc.id,
                revision: doc.revision,
                language,
                path: doc.path.clone(),
            },
            mode,
            pattern,
            providers,
            selected,
            page: None,
            focused: false,
        }
    }
}

impl App {
    fn placement(&self) -> Option<&Entry> {
        let entries = &self.plugins.as_ref()?.previews.entries;
        if entries.is_empty() {
            return None;
        }
        entries.get(&self.editor.active()?.id.0)
    }

    /// 当前文档是否具有内置预览或已批准的预览页面。
    pub(crate) fn can_show_preview(&self) -> bool {
        self.editor.active().is_some_and(Document::can_preview)
            || self.placement().is_some_and(|e| e.selected.is_some())
    }

    /// 由当前提供者决定的显示方式。
    pub(crate) fn display_mode(&self) -> Option<PreviewMode> {
        self.placement()
            .filter(|e| e.selected.is_some())
            .map(|e| e.mode)
            .or_else(|| self.editor.active().map(Document::preview_mode))
    }

    /// 当前文档可选的预览页面。
    pub(in crate::app) fn matches_preview(&self, plugin: &str, page: &str) -> bool {
        self.placement()
            .is_some_and(|e| e.providers.iter().any(|(p, id)| p == plugin && id == page))
    }

    /// 切换提供者的按钮占用的宽度。
    pub(crate) fn provider_width(&self) -> f32 {
        if self.placement().is_some_and(|e| {
            e.providers.len() + usize::from(self.editor.active().is_some_and(Document::can_preview))
                > 1
        }) {
            24.
        } else {
            0.
        }
    }

    /// 返回当前预览页面的编号。
    pub(crate) fn preview_page(&self) -> Option<DocumentId> {
        self.placement()?
            .page
            .filter(|_| self.preview_page_area().w > 0.)
    }

    /// 预览页面在当前窗格中的位置。
    pub(crate) fn preview_page_area(&self) -> Rect {
        if self.display_mode() == Some(PreviewMode::Split) {
            self.layout.split
        } else {
            self.layout.editor
        }
    }

    /// 预览独占窗格或最近一次点击落在预览中时接收键盘输入。
    pub(crate) fn preview_has_focus(&self) -> bool {
        self.placement().is_some_and(|e| {
            e.page.is_some()
                && self.preview_page_area().w > 0.
                && (e.focused || e.mode == PreviewMode::Preview)
        })
    }

    /// 只在编辑区内部的点击改变焦点归属。
    pub(in crate::app) fn focus_preview(&mut self, on: bool) {
        if let Some(id) = self.editor.active().map(|d| d.id)
            && let Some(e) = self
                .plugins
                .as_mut()
                .and_then(|p| p.previews.entries.get_mut(&id.0))
        {
            e.focused = on;
        }
    }

    fn close_preview(&mut self, id: u64) {
        let Some(tab) = self
            .plugins
            .as_mut()
            .and_then(|p| p.previews.entries.get_mut(&id)?.page.take())
        else {
            return;
        };
        let plugin = self.plugin_page(tab).map(|page| page.plugin.clone());
        self.forget_plugin_page(tab);
        if let Some(plugin) = plugin {
            self.follow_preview(&plugin, DocumentId(id), false);
        }
    }

    /// 声明更新后按新条件重新匹配。
    pub(super) fn reset_preview_pages(&mut self) {
        while let Some(id) = self
            .plugins
            .as_ref()
            .and_then(|p| p.previews.entries.keys().next().copied())
        {
            self.close_preview(id);
            if let Some(p) = &mut self.plugins {
                p.previews.entries.remove(&id);
            }
        }
    }

    /// 只保留可见窗格的匹配结果，切换标签时释放隐藏页面的订阅。
    pub(in crate::app) fn prepare_preview(&mut self) {
        let Some(p) = self.plugins.as_ref() else {
            return;
        };
        if p.active.previews.is_empty() {
            return;
        }
        let current = self.editor.active();
        let obsolete = p.previews.entries.iter().find_map(|(&id, e)| {
            if let Some(d) = current.filter(|d| d.id.0 == id) {
                return (!eligible(d)
                    || e.source.language != d.highlighter.language().id
                    || e.source.path != d.path)
                    .then_some(id);
            }
            if !self
                .editor
                .panes
                .others
                .iter()
                .any(|pane| pane.active == Some(DocumentId(id)))
            {
                return Some(id);
            }
            self.editor
                .document(DocumentId(id))
                .is_none_or(|d| {
                    !eligible(d)
                        || e.source.language != d.highlighter.language().id
                        || e.source.path != d.path
                })
                .then_some(id)
        });
        if let Some(id) = obsolete {
            self.close_preview(id);
            if let Some(p) = &mut self.plugins {
                p.previews.entries.remove(&id);
            }
            return self.prepare_preview();
        }
        let Some(d) = current.filter(|d| !p.previews.entries.contains_key(&d.id.0) && eligible(d))
        else {
            return;
        };
        let entry = Entry::resolve(d, &p.active, &self.state);
        let mode = if entry.selected.is_some() {
            PreviewMode::Source
        } else {
            entry.mode
        };
        if d.preview_mode() != mode
            && let Some(d) = self.editor.active_mut()
        {
            d.set_preview_mode(mode);
        }
        if let Some(p) = &mut self.plugins {
            p.previews.entries.insert(entry.source.doc.0, entry);
        }
    }

    /// 分栏空间足够时才分配页面和启动进程。
    pub(in crate::app) fn place_preview_page(&mut self) {
        let Some(e) = self.placement() else { return };
        let id = e.source.doc.0;
        let visible = self.preview_page_area().w > 0.
            || self.editor.panes.others.iter().any(|pane| {
                pane.active == Some(e.source.doc)
                    && self.panes.rects.iter().any(|r| {
                        r.id == pane.id
                            && r.editor.w > 0.
                            && (e.mode != PreviewMode::Split || self.preview_fits(r.editor))
                    })
            });
        if e.selected.is_none() || e.mode == PreviewMode::Source || !visible {
            if e.page.is_some() {
                self.close_preview(id);
            }
            return;
        }
        if e.page.is_some() {
            return;
        }
        let Some((plugin, page)) = e.selected.clone() else {
            return;
        };
        let mut source = e.source.clone();
        let Some(doc) = self.editor.active() else {
            return;
        };
        source.revision = doc.revision;
        let Some(p) = &mut self.plugins else { return };
        if p.pages.full() {
            return;
        }
        let tab = self.editor.allocate_id();
        p.pages.register_tab(tab, &plugin, &page, None);
        if let Some(open) = p.pages.get_mut(tab) {
            open.preview = Some(Box::new(source));
        }
        if let Some(entry) = p.previews.entries.get_mut(&id) {
            entry.page = Some(tab);
        }
        self.follow_preview(&plugin, DocumentId(id), true);
        self.activate_page(&plugin, tab, true);
    }

    /// 记录选择并将插件预览的源文档保持在文本模式。
    pub(in crate::app) fn set_plugin_preview_mode(&mut self, mode: PreviewMode) -> bool {
        let Some(e) = self.placement().filter(|e| !e.providers.is_empty()) else {
            return false;
        };
        let pattern = e.pattern.clone();
        let provider = e.selected.clone();
        let plugin = provider.is_some();
        let id = e.source.doc;
        let saved = match mode {
            PreviewMode::Source => "source",
            PreviewMode::Split => "split",
            PreviewMode::Preview => "preview",
        };
        self.update_state(move |s| s.set_preview_default(pattern, provider, saved));
        if let Some(e) = self
            .plugins
            .as_mut()
            .and_then(|p| p.previews.entries.get_mut(&id.0))
        {
            e.mode = mode;
            e.focused = false;
        }
        if plugin {
            self.preview.markdown.focused = false;
            self.preview.table_layout.focused = false;
            if let Some(doc) = self.editor.active_mut()
                && doc.preview_mode() != PreviewMode::Source
            {
                doc.set_preview_mode(PreviewMode::Source);
            }
            self.set_focus(Focus::Editor);
            self.relayout();
            self.request_redraw();
        } else {
            self.set_preview_mode(mode);
        }
        true
    }

    /// 切换到菜单打开时指定的提供者，匹配条件变化后不再执行。
    pub(in crate::app) fn choose_plugin_preview(&mut self, choice: Option<(&str, &str)>) {
        if !choice.map_or_else(
            || self.editor.active().is_some_and(Document::can_preview),
            |(p, id)| self.matches_preview(p, id),
        ) {
            return;
        }
        let Some(e) = self.placement() else { return };
        let id = e.source.doc.0;
        let mode = match self.display_mode() {
            Some(PreviewMode::Preview) => PreviewMode::Preview,
            _ => PreviewMode::Split,
        };
        self.close_preview(id);
        if let Some(e) = self
            .plugins
            .as_mut()
            .and_then(|p| p.previews.entries.get_mut(&id))
        {
            e.selected = choice.map(|(p, id)| (p.to_owned(), id.to_owned()));
        }
        self.choose_preview_mode(mode);
        if let Some((plugin, _)) = choice {
            self.code_interacted(plugin);
        }
    }

    /// 同一菜单中列出内置预览和匹配的插件。
    pub(in crate::app) fn preview_menu(&mut self) {
        let Some(e) = self.placement() else { return };
        let mut items = Vec::new();
        if self.editor.active().is_some_and(Document::can_preview) {
            items.push((None, t!("cmd-preview-builtin").to_owned()));
        }
        for (plugin, id) in &e.providers {
            let title = self.code_page_title(plugin, id, None);
            items.push((Some((plugin.clone(), id.clone())), title));
        }
        let selected = items.iter().position(|(choice, _)| choice == &e.selected);
        self.open_context_menu(
            MenuTarget::PreviewProviders(e.source.doc, items.into(), selected),
            menu_below(self.layout.preview),
        );
    }
}

#[cfg(test)]
#[test]
fn a_focused_plugin_preview_does_not_replace_in_the_source() {
    use winc_keymap::Action;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fixture.rs");
    std::fs::write(&file, "needle\n").unwrap();
    let mut app = App::for_test(Editor::default(), winc_config::Config::default());
    app.config.plugins_enabled = Some(true);
    app.open_path(&file);
    app.open_search(false);
    app.bars.search.query = "needle".into();
    app.bars.search.replacement = "different".into();
    app.search_changed();
    let doc = app.editor.active().unwrap();
    let source = Source {
        doc: doc.id,
        language: doc.highlighter.language().id,
        path: doc.path.clone(),
        revision: doc.revision,
    };
    let page = app.editor.allocate_id();
    app.plugins = Some(Box::default());
    let plugins = app.plugins.as_mut().unwrap();
    plugins.pages.register_tab(page, "fixture", "preview", None);
    plugins.pages.get_mut(page).unwrap().preview = Some(Box::new(source.clone()));
    plugins.previews.entries.insert(
        source.doc.0,
        Entry {
            source,
            pattern: "*.rs".into(),
            providers: vec![("fixture".into(), "preview".into())],
            selected: Some(("fixture".into(), "preview".into())),
            mode: PreviewMode::Preview,
            page: Some(page),
            focused: true,
        },
    );
    app.layout.editor.w = 400.;
    assert!(app.preview_has_focus());
    assert!(app.run_action(Action::ReplaceAll));
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.text().substring(0, doc.text().end_pos()), "needle\n");
}
