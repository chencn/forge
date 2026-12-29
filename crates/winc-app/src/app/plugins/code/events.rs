//! 发给每个运行中的进程的通知：`winc/documentSaved`、`winc/activeEditorChanged`、
//! `winc/modeChanged` 与 `winc/keymapChanged`。
//!
//! 插件不必在清单中声明。窗口中没有代码插件进程时四者都立即返回。

use std::path::{Path, PathBuf};

use winc_editor::DocumentId;
use winc_vim::{Mode, Vim, VisualKind};

use super::editor::{describe, text_document};
use super::place::file_fields;
use super::*;

/// 最近告知进程的标签、路径与语言，页面按标签编号区分。
pub(super) type Active = Option<(DocumentId, Option<PathBuf>, &'static str)>;

/// 告知过的当前文档 `sent` 是否就是 `now`。从未告知过时为假。
fn same(sent: Option<&Active>, now: Option<(DocumentId, Option<&Path>, &'static str)>) -> bool {
    match (sent, now) {
        (Some(None), None) => true,
        (Some(Some((id, path, language))), Some((now_id, now_path, now_language))) => {
            *id == now_id && path.as_deref() == now_path && *language == now_language
        }
        _ => false,
    }
}

/// 进程是否在启动中或运行中，发给它的消息会送达。
pub(super) fn live(process: &Process) -> bool {
    process.live()
}

/// Vim 层的模式、未完成的按键与正在记录的寄存器。
fn vim_state(vim: &Vim) -> Json {
    let mode = match (vim.mode(), vim.visual_kind()) {
        (Mode::Insert, _) if vim.is_replace() => "replace",
        (Mode::Insert, _) => "insert",
        (_, Some(VisualKind::Char)) => "visual",
        (_, Some(VisualKind::Line)) => "visualLine",
        (_, Some(VisualKind::Block)) => "visualBlock",
        _ if vim.is_operator_pending() => "operatorPending",
        _ => "normal",
    };
    let recording = vim.recording().map(|name| Json::String(name.to_string()));
    Json::object([
        ("mode", Json::String(mode.to_owned())),
        (
            "pending",
            Json::String(winc_vim::notation::write(vim.pending())),
        ),
        ("recording", recording.unwrap_or(Json::Null)),
    ])
}

impl App {
    /// 文档 `id` 保存成功后发出 `winc/documentSaved`。没有进程时立即返回。
    pub(in crate::app) fn code_document_saved(
        &mut self,
        id: DocumentId,
        revision: u64,
        snapshot: Option<&ropey::Rope>,
    ) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        if !plugins.code.running.values().any(live) {
            return;
        }
        let Some(index) = self.editor.index_of(id) else {
            return;
        };
        let roots = super::super::file_pages::editor_roots(&self.editor);
        let doc = &self.editor.documents[index];
        let make_saved = |shown_path: Option<&Path>| -> Arc<str> {
            let (path, remote) = file_fields(shown_path);
            let params = Json::object([
                ("document", Json::Number(id.0 as f64)),
                ("revision", Json::Number(revision as f64)),
                ("path", path),
                ("remote", remote),
                (
                    "language",
                    Json::String(doc.highlighter.language().id.to_owned()),
                ),
            ]);
            messages::notification("winc/documentSaved", params).into()
        };
        let mut full: Option<Arc<str>> = None;
        let mut redacted: Option<Arc<str>> = None;
        let active_code = &plugins.active.code;
        let code = &mut plugins.code;
        for (plugin, process) in &mut code.running {
            if !live(process) {
                continue;
            }
            let grants = active_code
                .get(plugin.as_str())
                .map_or(&[][..], |c| &c.grants);
            let visible = scope::path_visible(grants, roots, doc.path.as_deref());
            if doc.path.is_some() && visible.is_none() && !process.followed.contains_key(&id) {
                continue;
            }
            let body = if visible.is_some() {
                full.get_or_insert_with(|| make_saved(doc.path.as_deref()))
            } else {
                redacted.get_or_insert_with(|| make_saved(None))
            };
            code.documents.saved(
                plugin,
                process,
                (doc, index),
                (revision, snapshot),
                &code.source,
                Arc::clone(body),
            );
        }
    }

    /// 文档、页面、路径或语言变化时发出 `winc/activeEditorChanged`。
    /// 新启动的进程随即收到一次。没有进程时立即返回。
    pub(super) fn code_active_tick(&mut self) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        if plugins.code.running.is_empty() {
            return;
        }
        let active = self.editor.active();
        let doc = active.filter(|doc| text_document(doc));
        let pages = &plugins.pages;
        let page = active
            .filter(|d| d.reading == Some(winc_editor::Reading::Page))
            .and_then(|d| pages.get(d.id));
        let page_path = page.and_then(|p| {
            p.preview
                .as_ref()
                .and_then(|source| source.path.as_deref())
                .or(p.file.as_deref())
        });
        let roots = super::super::file_pages::editor_roots(&self.editor);
        let active_code = &plugins.active.code;
        let running = &mut plugins.code.running;
        let mut full_body: Option<Arc<str>> = None;
        let mut redacted_body: Option<Arc<str>> = None;
        for (plugin, process) in running.iter_mut().filter(|(_, p)| live(p)) {
            let grants = active_code
                .get(plugin.as_str())
                .map_or(&[][..], |c| &c.grants);
            let visible = if let Some(doc) = doc {
                scope::path_visible(grants, roots, doc.path.as_deref())
            } else if let Some(page) = page {
                if page.plugin == *plugin {
                    page_path
                } else {
                    scope::path_visible(grants, roots, page_path)
                }
            } else {
                None
            };
            let key = doc
                .map(|doc| (doc.id, visible, doc.highlighter.language().id))
                .or_else(|| page.map(|p| (p.doc, visible, "")));
            if same(process.active.as_ref(), key) {
                continue;
            }
            process.active =
                Some(key.map(|(id, path, language)| (id, path.map(Path::to_path_buf), language)));
            let is_redacted = doc.is_some_and(|d| d.path.is_some() && visible.is_none())
                || (doc.is_none() && page.is_some() && page_path.is_some() && visible.is_none());
            let make_active = |redact: bool| -> Arc<str> {
                let params = match (doc, page) {
                    (Some(doc), _) => {
                        let mut fields = describe(doc);
                        if redact {
                            fields.insert("path".into(), Json::Null);
                            fields.insert("remote".into(), Json::Null);
                            fields.insert("name".into(), Json::String(String::new()));
                        }
                        Json::Object(fields)
                    }
                    (_, Some(page)) => {
                        let mut fields = targets::page_target(page);
                        fields.insert("document".into(), Json::Null);
                        if redact {
                            fields.insert("path".into(), Json::Null);
                            fields.insert("remote".into(), Json::Null);
                        }
                        Json::Object(fields)
                    }
                    _ => Json::object([("document", Json::Null)]),
                };
                messages::notification("winc/activeEditorChanged", params).into()
            };
            let body = if is_redacted {
                redacted_body.get_or_insert_with(|| make_active(true))
            } else {
                full_body.get_or_insert_with(|| make_active(false))
            };
            process.broadcast(Arc::clone(body));
        }
    }

    /// 键位表或 Vim 映射改变之后发出 `winc/keymapChanged`。`vim_only` 为真时只在 Vim 模式的
    /// 开关、前导键或映射与上次发出时不同时发出。没有进程时立即返回。
    pub(in crate::app) fn code_keymap_changed(&mut self, vim_only: bool) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let config = &self.config;
        let vim = (
            self.vim.is_some(),
            config.vim_leader.clone(),
            config.vim_keys.clone(),
        );
        if vim_only && plugins.code.vim_keys.as_ref() == Some(&vim) {
            return;
        }
        plugins.code.vim_keys = Some(vim);
        let mut body: Option<Arc<str>> = None;
        for process in plugins.code.running.values_mut().filter(|p| live(p)) {
            let body = body.get_or_insert_with(|| {
                messages::notification("winc/keymapChanged", Json::Object(BTreeMap::new())).into()
            });
            process.broadcast(Arc::clone(body));
        }
    }

    /// 作用于当前文档的 Vim 层的状态，Vim 模式关闭或不适用时为 `null`。
    pub(super) fn code_vim(&self) -> Json {
        self.vim_engine().map_or(Json::Null, vim_state)
    }

    /// 当前文本文档或 Vim 层的状态变化时发出 `winc/modeChanged`。
    /// 新启动的进程随即收到一次。没有进程时立即返回。
    pub(super) fn code_mode_tick(&mut self) {
        if (self.plugins.as_ref()).is_none_or(|plugins| plugins.code.running.is_empty()) {
            return;
        }
        let doc = self.editor.active().filter(|doc| text_document(doc));
        let document = doc.map_or(Json::Null, |doc| Json::Number(doc.id.0 as f64));
        let vim = if doc.is_some() {
            self.code_vim()
        } else {
            Json::Null
        };
        let params = Json::object([("document", document), ("vim", vim)]);
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        let mut body: Option<Arc<str>> = None;
        for process in plugins.code.running.values_mut().filter(|p| live(p)) {
            if process.mode.as_ref() == Some(&params) {
                continue;
            }
            process.mode = Some(params.clone());
            let body = body.get_or_insert_with(|| {
                messages::notification("winc/modeChanged", params.clone()).into()
            });
            process.broadcast(Arc::clone(body));
        }
    }
}
