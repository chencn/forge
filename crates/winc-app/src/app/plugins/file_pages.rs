//! 插件的文件页面：由页面打开的文件、文件页面标签与文本标签在原位互换，以及文件改名和删除后
//! 页面标签的跟随。
//!
//! 没有页面声明 `opens` 时 [`Contributions::opens`] 为空，打开文件只多一次判空，不比较文件名。

mod menu;
pub(in crate::app) use menu::Providers;
mod settings;
mod waits;

use std::path::{Path, PathBuf};

use winc_backend::remote::Host;
use winc_config::plugin::glob_matches;
use winc_editor::DocumentId;

use super::pages::PageEvent;
use super::*;

pub(crate) use waits::PageWaits;

/// 只有主动打开文件的操作才授予页面新的权限。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum OpenOrigin {
    User,
    Plugin,
    Checked,
}

/// 一个文件页面：插件标识和页面标识。
pub(crate) type FilePage = (String, String);

/// 文件 `path` 所在的系统中文件名是否不区分大小写：Windows 本机和 Windows 远端主机上不区分。
pub(super) fn names_ignore_case(path: &Path) -> bool {
    match winc_backend::locate(path) {
        Some(at) => winc_backend::remote::host(&at.target).is_some_and(Host::is_windows),
        None => cfg!(windows) && winc_editor::wsl::locate_here(path).is_none(),
    }
}

/// 返回编辑器当前工作区的逻辑根目录及已缓存的真实根目录（无阻塞系统调用）。
pub(in crate::app::plugins) fn editor_roots(
    editor: &winc_editor::Editor,
) -> (Option<&Path>, Option<&Path>) {
    let root = editor.root();
    let real = root.and_then(|r| {
        editor
            .workspace
            .as_ref()
            .and_then(|ws| ws.links().real_of(r))
    });
    (root, real)
}

/// 若 `file` 位于编辑器工作区逻辑根或真实根之内，返回命中的根目录。
pub(in crate::app::plugins) fn editor_workspace_root_for(
    editor: &winc_editor::Editor,
    file: &Path,
) -> Option<PathBuf> {
    code::scope::match_workspace_root(file, editor_roots(editor))
}

impl App {
    /// 打开文件 `path` 的各个页面：（插件标识，页面标识，页面标题），按 [`Contributions::opens`]
    /// 的顺序。没有页面声明 `opens` 时立即返回空表。
    pub(in crate::app) fn file_pages_for(&self, path: &Path) -> Vec<(String, String, String)> {
        let Some(all) = self.contributions().filter(|all| !all.opens.is_empty()) else {
            return Vec::new();
        };
        let Some(name) = path.file_name().map(|name| name.to_string_lossy()) else {
            return Vec::new();
        };
        let ignore_case = names_ignore_case(path);
        (all.opens.iter())
            .filter_map(|(plugin, row)| {
                let page = all.code.get(plugin)?.pages.get(*row)?;
                let matches = |pattern: &String| glob_matches(pattern, &name, ignore_case);
                (page.opens.iter().any(matches))
                    .then(|| (plugin.clone(), page.id.clone(), page.title.clone()))
            })
            .collect()
    }

    /// 打开文件 `path` 的第一个页面，见 [`App::file_pages_for`]。
    pub(in crate::app) fn file_page_for(&mut self, path: &Path) -> Option<FilePage> {
        if self.contributions()?.opens.is_empty() {
            return None;
        }
        let pages = self.file_pages_for(path);
        let saved = path
            .file_name()
            .and_then(|s| s.to_str())
            .and_then(|s| self.state.file_page_default(s, names_ignore_case(path)));
        let mut pages = pages.into_iter().map(|(p, id, _)| (p, id));
        match saved {
            None => pages.next(),
            Some(None) => None,
            Some(Some((p, id))) => {
                let chosen = pages.find(|(plugin, page)| plugin == p && page == id);
                if chosen.is_none() {
                    let missing_id = p.to_owned();
                    let installed = self
                        .plugins
                        .as_ref()
                        .and_then(|plugins| plugins.catalog.as_ref())
                        .is_some_and(|catalog| {
                            catalog.plugins.iter().any(|item| {
                                item.manifest
                                    .as_ref()
                                    .is_ok_and(|manifest| manifest.id == missing_id)
                            })
                        });
                    self.notify(NoticeKind::Info, t!("plugin-view-fallback"));
                    if !installed {
                        self.update_state(move |state| state.forget_plugin_defaults(&missing_id));
                    }
                }
                chosen
            }
        }
    }

    /// 文件 `file`（编辑器中的文档路径）在页面标签中打开着时返回其中最先打开的标签及其页面。
    pub(in crate::app::plugins) fn file_page_tab(
        &self,
        file: &Path,
    ) -> Option<(DocumentId, FilePage)> {
        let pages = &self.plugins.as_ref()?.pages;
        let open = pages
            .iter()
            .find(|open| open.file.as_deref() == Some(file))?;
        Some((open.doc, (open.plugin.clone(), open.page.clone())))
    }

    /// 返回当前打开的工作区逻辑根目录及已缓存的真实根目录（无阻塞系统调用）。
    pub(in crate::app::plugins) fn workspace_roots(&self) -> (Option<&Path>, Option<&Path>) {
        editor_roots(&self.editor)
    }

    /// 若 `file` 位于当前打开的工作区逻辑根或真实根之内，返回命中的根目录。
    pub(in crate::app::plugins) fn workspace_root_for(&self, file: &Path) -> Option<PathBuf> {
        editor_workspace_root_for(&self.editor, file)
    }

    /// 路径 `file` 是否位于当前打开的工作区根目录之内（兼容经符号链接打开的工作区）。
    pub(in crate::app::plugins) fn file_in_workspace(&self, file: &Path) -> bool {
        self.workspace_root_for(file).is_some()
    }

    /// 无 `AllFiles` 权限的插件不得通过工作区内的符号链接打开工作区外文件。
    pub(super) fn escapes_workspace(
        &self,
        plugin: &str,
        from_workspace: bool,
        file: &Path,
    ) -> bool {
        from_workspace
            && !self.file_in_workspace(file)
            && !self.code_has_permission(plugin, &Permission::AllFiles)
    }

    /// 无 `AllFiles` 权限的插件不得通过工作区内的符号链接打开工作区外文件。
    pub(super) fn blocks_workspace_escape(&self, plugin: &str, raw: &Path, file: &Path) -> bool {
        self.escapes_workspace(plugin, self.file_in_workspace(raw), file)
    }

    /// 配置文件与已安装/开发插件清单始终由文本编辑器打开，避免异常插件接管后无法修复。
    pub(super) fn is_protected_config_or_manifest(&self, path: &Path) -> bool {
        self.config_kind(path).is_some()
            || self.store.config_path.as_deref() == Some(path)
            || self.store.state_path.as_deref() == Some(path)
            || (crate::app::lsp::manifest::named_manifest(path) && self.manifest_location(path))
    }

    /// 文件 `path` 由插件页面打开时在页面中打开它并返回真，否则返回假，由文本编辑器打开。
    ///
    /// 文件已在某个页面标签中时切换到那个标签。没有页面标签而已在文本标签中时由文本编辑器切换
    /// 过去。`preview` 为真时新开的页面标签作为预览标签，替换原有的预览标签。目录和不存在的
    /// 文件不在页面中打开。
    pub(in crate::app) fn open_in_file_page(
        &mut self,
        path: &Path,
        preview: bool,
        origin: OpenOrigin,
    ) -> bool {
        if self.contributions().is_none_or(|c| c.opens.is_empty())
            || self.is_protected_config_or_manifest(path)
        {
            return false;
        }
        let from_workspace = self.file_in_workspace(path);
        let file = if origin == OpenOrigin::Checked {
            path.to_owned()
        } else {
            if !self.may_be_file(path) {
                return false;
            }
            self.editor.document_path(path)
        };
        if self.is_protected_config_or_manifest(&file) {
            return false;
        }
        let picked = self.file_page_for(&file);
        if picked.is_none()
            && self
                .plugins
                .as_ref()
                .is_none_or(|p| !p.pages.iter().any(|p| p.file.is_some()))
        {
            return false;
        }
        let existing = self.file_page_tab(&file);
        let already_open = existing.is_some();
        let target = match existing {
            Some((_, open)) => open,
            None if (self.editor.documents.iter()).any(|doc| doc.path.as_ref() == Some(&file)) => {
                return false;
            }
            None => match picked {
                Some(pair) => pair,
                None => return false,
            },
        };
        if self.escapes_workspace(&target.0, from_workspace, &file) {
            return false;
        }
        let target_grants = self
            .contributions()
            .and_then(|c| c.code.get(&target.0))
            .map(|c| &*c.grants)
            .unwrap_or(&[]);
        let has_all = target_grants.contains(&Permission::AllFiles);
        let has_ws = has_all || target_grants.contains(&Permission::WorkspaceFiles);
        let in_workspace = self.file_in_workspace(&file);
        if origin != OpenOrigin::User && !already_open {
            let allowed = if in_workspace { has_ws } else { has_all };
            if !allowed {
                return false;
            }
        }
        let replace = (preview.then(|| self.preview_index()).flatten())
            .map(|index| self.editor.documents[index].id);
        let before_count = self.editor.tab_count();
        let startup = self
            .startup_file_index()
            .map(|i| self.editor.documents[i].id);
        let Some((doc, _)) = self.show_file_page(&target.0, &target.1, &file, origin) else {
            return false;
        };
        let pinned = self
            .editor
            .document(doc)
            .is_some_and(winc_editor::Document::is_pinned);
        let added = self.editor.tab_count() > before_count;
        if added {
            if preview && !pinned {
                if let Some(old) = replace.or(startup).and_then(|id| self.tab_index(id))
                    && let Some(new) = self.tab_index(doc)
                {
                    self.replace_preview_tab(old, new);
                }
                self.tabs.preview = Some(doc);
            } else if let Some(old) = startup.and_then(|id| self.tab_index(id))
                && let Some(new) = self.tab_index(doc)
            {
                self.replace_preview_tab(old, new);
            }
        }
        if !preview || pinned {
            self.forget_preview_tab(doc);
        }
        self.auto_reveal_active();
        true
    }

    /// 恢复文件原来的打开方式前，核对插件仍然可用且匹配当前文件名。
    fn matching_file_page(&self, path: &Path, page: FilePage) -> Option<FilePage> {
        self.file_pages_for(path)
            .into_iter()
            .map(|(plugin, id, _)| (plugin, id))
            .find(|open| *open == page)
    }

    /// 原页面不可用时与恢复现场一样，保留文本编辑器作为后备。
    pub(in crate::app) fn reopen_file_page(&mut self, path: &Path, page: FilePage) {
        let file = self.editor.document_path(path);
        if self.is_protected_config_or_manifest(path) || self.is_protected_config_or_manifest(&file)
        {
            self.open_text_path(&file);
            return;
        }
        let target = match self.file_page_tab(&file) {
            Some((_, open)) => Some(open),
            None if self
                .editor
                .documents
                .iter()
                .any(|doc| doc.path.as_ref() == Some(&file)) =>
            {
                None
            }
            None => self.matching_file_page(&file, page),
        };
        if let Some((plugin, page)) = target
            && !self.blocks_workspace_escape(&plugin, path, &file)
            && self
                .show_file_page(&plugin, &page, &file, OpenOrigin::User)
                .is_some()
        {
            self.auto_reveal_active();
        } else {
            self.open_text_path(&file);
        }
    }

    /// 页面激活后才登记本次操作，插件发起的跳转不授予权限。
    fn show_file_page(
        &mut self,
        plugin: &str,
        page: &str,
        file: &Path,
        origin: OpenOrigin,
    ) -> Option<(DocumentId, bool)> {
        let shown = self.show_code_page(plugin, page, Some(file))?;
        if origin == OpenOrigin::User && !self.plugin_page(shown.0).is_some_and(|p| p.detached()) {
            self.code_interacted(plugin);
        }
        Some(shown)
    }

    /// 前台标签 `old` 当前是否无未保存修改、无挂起保存或输入法组字，可以原位替换。
    pub(super) fn can_replace_in_place(&self, old: DocumentId) -> bool {
        let Some(to) = self.tab_index(old) else {
            return false;
        };
        !self.editor.documents[to].is_dirty()
            && !self.page_request_pending(old)
            && !(self.page_composing() && self.keyboard_page() == Some(old))
            && self.composing_page() != Some(old)
            && !self.awaiting_text_commit(old)
    }

    /// 把标签 `new` 移到标签 `old` 的位置并关闭 `old`，`old` 固定时 `new` 也固定。`old` 有未保存
    /// 的修改、不在前台窗格中或就是 `new` 时不移动也不关闭。
    fn put_in_place(&mut self, old: DocumentId, new: DocumentId) {
        if old == new || self.tab_index(new).is_none() || !self.can_replace_in_place(old) {
            return;
        }
        if self.plugins.is_some() && self.page_messages_pending(old) {
            let pane = self.editor.panes.focused;
            let owner = self.plugin_page(old).map(|p| p.plugin.clone());
            self.after_page_messages(owner.as_deref(), Some(old), move |app| {
                if app.editor.panes.focused == pane {
                    app.put_in_place_now(old, new);
                    app.request_redraw();
                }
            });
            return;
        }
        self.put_in_place_now(old, new);
    }

    fn put_in_place_now(&mut self, old: DocumentId, new: DocumentId) {
        self.flush_page_inputs();
        if old == new
            || self.page_messages_pending(old)
            || !self.can_replace_in_place(old)
            || self.tab_index(new).is_none()
        {
            return;
        }
        if self.editor.panes.elsewhere(old) {
            self.leave_other_panes(&[old]);
            self.forget_closed_panes();
        }
        let (Some(from), Some(to)) = (self.tab_index(new), self.tab_index(old)) else {
            return;
        };
        if self.editor.documents[to].is_pinned() && !self.editor.documents[from].is_pinned() {
            self.editor.pin_tab(from, true);
        }
        let (Some(from), Some(to)) = (self.tab_index(new), self.tab_index(old)) else {
            return;
        };
        if self.tabs.preview == Some(old) {
            self.tabs.preview = Some(new);
        }
        self.replace_preview_tab(to, from);
        self.relayout();
        self.remember_session();
    }

    /// 路径变化前交付本地改动，可编辑页面只更新位置，保留原来的编辑会话。
    pub(in crate::app) fn page_files_moved(&mut self, from: &Path, to: &Path) {
        let any = (self.plugins.as_ref()).is_some_and(|p| p.pages.iter().any(|o| o.file.is_some()));
        if !any {
            return;
        }
        // 页面所示的文件是文档路径的写法，`from` 和 `to` 换成同一写法后再做前缀比较。
        let (from, to) = (
            self.editor.document_path(from),
            self.editor.document_path(to),
        );
        if from == to {
            return;
        }
        self.flush_page_inputs();
        self.cancel_saves_under(std::slice::from_ref(&from), false);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let mut moved = Vec::new();
        for open in plugins.pages.iter_mut() {
            let Some(before) = open.file.as_deref() else {
                continue;
            };
            let Ok(rest) = before.strip_prefix(&from) else {
                continue;
            };
            let file = match rest.as_os_str().is_empty() {
                true => to.clone(),
                false => to.join(rest),
            };
            plugins.code.page_path_changed(before, &file);
            open.file = Some(file);
            moved.push((open.doc, open.plugin.clone(), open.page.clone()));
        }
        if !moved.is_empty() {
            plugins.pages.index_files();
        }
        for (doc, plugin, page) in moved {
            self.note_page_size(doc);
            if let Some(open) = self.plugin_page(doc).filter(|p| !p.detached()) {
                if self.editable_page(doc) {
                    self.code_send(&plugin, "winc/pageMoved", code::opened_params(open));
                } else {
                    self.page_tab_event(&plugin, &page, Some(doc), PageEvent::Closed);
                    self.code_page_reopened(doc);
                }
            }
            let file = self.plugin_page_file(doc).map(Path::to_path_buf);
            let title = self.code_page_title(&plugin, &page, file.as_deref());
            if let Some(doc) = self.editor.document_mut(doc) {
                doc.title = Some(title);
            }
        }
    }

    /// 测试用：登记插件 `plugin` 可用，它的页面 `page` 打开文件名符合 `opens` 的文件。
    #[cfg(test)]
    pub(in crate::app) fn code_fake_file_page(&mut self, plugin: &str, page: &str, opens: &[&str]) {
        if let Some(code) = self.code_fake_plugin(plugin) {
            let row = code.pages.len();
            code.pages.push(code::CodePage {
                id: page.to_owned(),
                title: page.to_owned(),
                opens: opens.iter().map(|&each| each.to_owned()).collect(),
                preview: None,
                sidebar: false,
                section: false,
                panel: false,
                dock: false,
                icon: None,
            });
            if let Some(plugins) = self.plugins.as_mut() {
                plugins.active.opens.push((plugin.to_owned(), row));
            }
        }
    }

    /// 文件已删除：关闭仍未修改的页面，判定前等本轮已入队的消息。
    pub(in crate::app) fn close_deleted_pages(&mut self, deleted: &[PathBuf]) {
        let any = (self.plugins.as_ref()).is_some_and(|p| p.pages.iter().any(|o| o.file.is_some()));
        if !any {
            return;
        }
        let deleted: Vec<PathBuf> = deleted
            .iter()
            .map(|path| self.editor.document_path(path))
            .collect();
        self.flush_page_inputs();
        self.cancel_saves_under(&deleted, true);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let pages: Vec<_> = plugins
            .pages
            .iter_mut()
            .filter_map(|open| {
                let file = open.file.as_deref()?;
                let depth = deleted
                    .iter()
                    .find_map(|gone| Some(file.strip_prefix(gone).ok()?.components().count()))?;
                // 旧读取仍持有原版本的引用，不能重新建立删除后的版本。
                open.disk = Some(std::sync::Arc::new(std::sync::Mutex::new(
                    pages::FileBasis::removed(depth),
                )));
                Some((open.doc, file.to_owned()))
            })
            .collect();
        for (doc, file) in pages {
            self.close_deleted_page(doc, file);
        }
    }

    pub(super) fn close_deleted_page(&mut self, doc: DocumentId, file: PathBuf) {
        if self.plugin_page_file(doc) != Some(file.as_path()) || !self.can_close_deleted_page(doc) {
            return;
        }
        if self.page_messages_pending(doc) {
            let plugin = self.plugin_page(doc).map(|page| page.plugin.clone());
            self.after_page_messages(plugin.as_deref(), Some(doc), move |app| {
                app.flush_page_inputs();
                if app.plugin_page_file(doc) == Some(file.as_path())
                    && app.can_close_deleted_page(doc)
                {
                    app.close_documents(&[doc]);
                }
            });
        } else {
            self.close_documents(&[doc]);
        }
    }

    fn can_close_deleted_page(&self, doc: DocumentId) -> bool {
        self.composing_page() != Some(doc)
            && !self.page_request_pending(doc)
            && self.editor.document(doc).is_some_and(|d| !d.is_dirty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_and_plugin_manifests_are_protected_from_file_pages() {
        let mut app = App::for_test(winc_editor::Editor::default(), Config::default());
        app.plugins = Some(Box::default());
        app.code_fake_file_page("acme.json", "view", &["*.json"]);
        let dir = tempfile::tempdir().unwrap();
        let config_path = dir.path().join("config.json");
        std::fs::write(&config_path, "{}").unwrap();
        app.store.config_path = Some(config_path.clone());
        let dev_dir = dir.path().join("dev-plugin");
        std::fs::create_dir(&dev_dir).unwrap();
        let manifest_path = dev_dir.join(winc_config::plugin::authoring::MANIFEST_FILE);
        std::fs::write(&manifest_path, "{}").unwrap();
        app.config.plugins_dev.push(dev_dir);

        assert!(!app.open_in_file_page(&config_path, false, OpenOrigin::User));
        assert!(!app.open_in_file_page(&manifest_path, false, OpenOrigin::User));

        app.reopen_file_page(&config_path, ("acme.json".into(), "view".into()));
        assert!(app.file_page_tab(&config_path).is_none());
        app.reopen_file_page(&manifest_path, ("acme.json".into(), "view".into()));
        assert!(app.file_page_tab(&manifest_path).is_none());

        let mut app2 = App::for_test(winc_editor::Editor::default(), Config::default());
        app2.plugins = Some(Box::default());
        app2.code_fake_file_page("acme.json", "view", &["*.json"]);
        app2.store.config_path = Some(config_path.clone());
        let mut doc = winc_editor::Document::from_text(winc_editor::DocumentId(99), "{}");
        doc.path = Some(config_path.clone());
        app2.editor.insert_document(doc);
        let target_path = dir.path().join("target.json");
        let mut symlink_doc = winc_editor::Document::from_text(winc_editor::DocumentId(100), "{}");
        symlink_doc.path = Some(target_path.clone());
        symlink_doc.opened_path = Some(config_path.clone());
        app2.editor.insert_document(symlink_doc);
        app2.wait_for_pages([
            (winc_editor::DocumentId(99), None),
            (winc_editor::DocumentId(100), None),
        ]);
        app2.settle_page_waits();
        assert!(app2.file_page_tab(&config_path).is_none());
        assert!(app2.file_page_tab(&target_path).is_none());
    }
}
