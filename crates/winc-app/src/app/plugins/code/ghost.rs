//! 代码插件的行内补全建议（幽灵文本）：插件用 `winc/setGhostText` 设置或清除建议，编辑器接受
//! 或取消后通知插件。

use super::editor::{offset, text_document};
use super::messages::{self, Inbound, Position, Reason};
use super::*;

/// 一条 `winc/setGhostText` 中最长的建议文字（字节）。
pub(super) const MAX_GHOST_BYTES: usize = 16 << 10;
/// 一条建议最多的显示行数。
pub(super) const MAX_GHOST_LINES: usize = 64;

/// `winc/setGhostText` 的内容。`text` 为空时清除建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GhostUpdate {
    /// 文档标识。
    pub(super) document: u64,
    /// 建议基于的文档版本。
    pub(super) revision: u64,
    /// 建议插入的位置（从 1 起的行号和列号）。
    pub(super) position: Position,
    /// 建议文字；空串或 `null` 表示清除。
    pub(super) text: String,
}

/// 读取 `winc/setGhostText` 的参数。
pub(super) fn set_ghost_text(params: &Json) -> Result<Inbound, Reason> {
    const METHOD: &str = "winc/setGhostText";
    let bad = |field| Reason::BadParams {
        method: METHOD,
        field,
    };
    let document = messages::integer(params.get("document"), 0.0, messages::MAX_INTEGER)
        .ok_or_else(|| bad("document"))?;
    let revision = messages::integer(params.get("revision"), 0.0, messages::MAX_INTEGER)
        .ok_or_else(|| bad("revision"))?;
    let position = messages::position(params.get("position")).ok_or_else(|| bad("position"))?;
    let text = match params.get("text") {
        None | Some(Json::Null) => String::new(),
        Some(Json::String(text)) => {
            if text.len() > MAX_GHOST_BYTES {
                return Err(Reason::GhostTooLarge {
                    length: text.len(),
                    limit: MAX_GHOST_BYTES,
                });
            }
            let lines = text.split('\n').count();
            if lines > MAX_GHOST_LINES {
                return Err(Reason::GhostTooManyLines {
                    lines,
                    limit: MAX_GHOST_LINES,
                });
            }
            text.clone()
        }
        Some(_) => return Err(bad("text")),
    };
    Ok(Inbound::SetGhostText(GhostUpdate {
        document,
        revision,
        position,
        text,
    }))
}

/// 返回文本 `text` 中位置 `at` 的（从 1 起的行号、列号）。
fn line_col(text: &impl winc_core::Lines, at: usize) -> (usize, usize) {
    let line = text.line_of(at);
    (line + 1, at - text.line_start(line) + 1)
}

impl App {
    /// 处理插件 `plugin` 的 `winc/setGhostText`。要求获准 `edit` 权限；文档版本不符、文档不可
    /// 编辑或位置在文本之外时忽略。
    pub(super) fn code_set_ghost_text(&mut self, plugin: &str, update: GhostUpdate) {
        if !self.code_has_permission(plugin, &Permission::Edit) {
            let text = t!("plugin-log-code-denied");
            self.code_log(plugin, text);
            return;
        }
        let id = DocumentId(update.document);
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        if !text_document(doc)
            || doc.revision != update.revision
            || doc.in_provisional()
            || doc.readonly_reason().is_some()
        {
            return;
        }
        let Some(at) = offset(doc.text(), update.position) else {
            return;
        };
        if update.text.is_empty() {
            let cleared = self
                .editor
                .document_mut(id)
                .and_then(|doc| doc.clear_ghost_text(Some(plugin)));
            if cleared.is_some() {
                self.request_redraw();
            }
            return;
        }
        let replaced = doc
            .stored_ghost()
            .filter(|ghost| ghost.plugin != plugin)
            .map(|ghost| {
                let copy = ghost.clone();
                (copy, line_col(doc.text(), ghost.at))
            });
        let applied = self
            .editor
            .document_mut(id)
            .is_some_and(|doc| doc.set_ghost_text(plugin, update.revision, at, &update.text));
        if !applied {
            return;
        }
        self.request_redraw();
        if let Some((old, position)) = replaced {
            self.ghost_notify(
                &old.plugin,
                "winc/ghostTextDismissed",
                id,
                position,
                Some("replaced"),
            );
        }
    }

    /// 接受当前可见的幽灵文本，作为一个撤销单元插入文档并移动光标到建议末尾。
    pub(super) fn accept_ghost_text(&mut self) -> bool {
        if self.focus != Focus::Editor || !self.ime.preedit.is_empty() {
            return false;
        }
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let Some(ghost) = doc.ghost().cloned() else {
            return false;
        };
        let id = doc.id;
        let position = line_col(doc.text(), ghost.at);
        let ending = doc.line_ending.as_str();
        let text = winc_editor::normalize_newlines(&ghost.text, ending).into_owned();
        let inserted = text.chars().count();
        let Some(doc) = self.editor.active_mut() else {
            return false;
        };
        doc.clear_ghost_text(None);
        if !doc.replace_text_range(
            ghost.at..ghost.at,
            text,
            Selection::point(ghost.at + inserted),
        ) {
            return false;
        }
        self.relayout();
        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
        self.ghost_notify(&ghost.plugin, "winc/ghostTextAccepted", id, position, None);
        true
    }

    /// 清除当前文档的幽灵文本并通知插件。`reason` 是取消的原因。
    pub(super) fn dismiss_ghost_text(&mut self, reason: &str) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let Some(ghost) = doc.ghost().cloned() else {
            return false;
        };
        let id = doc.id;
        let position = line_col(doc.text(), ghost.at);
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        doc.clear_ghost_text(None);
        self.request_redraw();
        self.ghost_notify(
            &ghost.plugin,
            "winc/ghostTextDismissed",
            id,
            position,
            Some(reason),
        );
        true
    }

    /// 处理幽灵文本可见时的 `Tab` 接受与 `Esc` 取消，其余按键返回 `false`。Vim 模式中 `Esc` 取消
    /// 之后仍交给 Vim 层，离开插入模式。
    pub(crate) fn ghost_key(&mut self, key: &winit::keyboard::Key) -> bool {
        if self.focus != Focus::Editor
            || !self.vim_typing()
            || !self.ime.preedit.is_empty()
            || self.bars.find.open
            || self.git.changes.popup.is_some()
            || self.popup().is_some()
        {
            return false;
        }
        let modifiers = self.pointer.modifiers;
        if modifiers.shift_key()
            || modifiers.control_key()
            || modifiers.alt_key()
            || modifiers.super_key()
        {
            return false;
        }
        let visible = self
            .editor
            .active()
            .is_some_and(|doc| doc.ghost().is_some());
        if !visible {
            return false;
        }
        match key {
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Tab) => self.accept_ghost_text(),
            winit::keyboard::Key::Named(winit::keyboard::NamedKey::Escape) => {
                self.dismiss_ghost_text("escape") && self.vim.is_none()
            }
            _ => false,
        }
    }

    /// 去掉插件 `plugin`（`None` 为全部）留在文档中的幽灵文本，不通知插件。
    pub(crate) fn forget_code_ghost(&mut self, plugin: Option<&str>) {
        let mut changed = false;
        for doc in &mut self.editor.documents {
            let belongs = doc
                .stored_ghost()
                .is_some_and(|ghost| plugin.is_none_or(|name| ghost.plugin == name));
            if belongs && doc.clear_ghost_text(plugin).is_some() {
                changed = true;
            }
        }
        if changed {
            self.request_redraw();
        }
    }

    /// 在绘制或按键处理前清除已失效的幽灵文本并通知插件。
    pub(crate) fn sweep_ghost_text(&mut self) {
        let focused =
            self.focus == Focus::Editor && self.window.focused && self.ime.preedit.is_empty();
        let active = self.editor.active().map(|doc| doc.id);
        let mut cleared = Vec::new();
        for doc in &mut self.editor.documents {
            let Some(ghost) = doc.stored_ghost().cloned() else {
                continue;
            };
            if focused && active == Some(doc.id) && doc.ghost().is_some() {
                continue;
            }
            let position = line_col(doc.text(), ghost.at.min(doc.text().end_pos()));
            doc.clear_ghost_text(None);
            cleared.push((doc.id, ghost, position));
        }
        if cleared.is_empty() {
            return;
        }
        self.request_redraw();
        for (id, ghost, position) in cleared {
            self.ghost_notify(
                &ghost.plugin,
                "winc/ghostTextDismissed",
                id,
                position,
                Some("stale"),
            );
        }
    }

    fn ghost_notify(
        &mut self,
        plugin: &str,
        method: &str,
        document: DocumentId,
        position: (usize, usize),
        reason: Option<&str>,
    ) {
        let mut fields = vec![
            ("document", Json::Number(document.0 as f64)),
            (
                "position",
                Json::object([
                    ("line", Json::Number(position.0 as f64)),
                    ("column", Json::Number(position.1 as f64)),
                ]),
            ),
        ];
        if let Some(reason) = reason {
            fields.push(("reason", Json::String(reason.to_owned())));
        }
        let body = messages::notification(method, Json::object(fields));
        if let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|plugins| plugins.code.running.get_mut(plugin))
        {
            process.send(body, Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winc_config::plugin::Permission;
    use winc_core::Selection;
    use winc_editor::Document;

    fn app_with_doc() -> App {
        let mut app = App::for_test(Editor::default(), Config::default());
        app.plugins = Some(Box::default());
        app.code_fake_start("acme.a", "test");
        app.code_fake_grants("acme.a", &[Permission::Edit]);
        let mut doc = Document::from_text(DocumentId(1), "let x = 1;\n");
        doc.selection = Selection::point(10);
        app.editor.insert_document(doc);
        app
    }

    const SET: &str = r#"{"method":"winc/setGhostText","params":{"document":1,"revision":0,"position":{"line":1,"column":11},"text":"0;\nlet y = 2;"}}"#;

    #[test]
    fn ghost_message_accepts_as_one_edit_and_notifies() {
        let mut app = app_with_doc();
        app.code_message("acme.a", SET);
        assert!(app.editor.active().unwrap().ghost().is_some());
        assert_eq!(app.editor.active().unwrap().rows_of(0), 2);
        assert!(app.accept_ghost_text());
        let doc = app.editor.active().unwrap();
        assert_eq!(
            doc.text().rope().unwrap().to_string(),
            "let x = 1;0;\nlet y = 2;\n"
        );
        assert!(doc.stored_ghost().is_none());
        assert_eq!(doc.selection.head, 23);
        let sent = app.code_fake_sent("acme.a");
        assert!(sent.iter().any(|m| m.contains("winc/ghostTextAccepted")));
    }
}
