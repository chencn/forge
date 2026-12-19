//! 将配置诊断关联到当前文档版本，只在用户选择操作后修改文本。

use super::*;
use crate::app::NoticeAction;
use winc_config::{ConfigFile, ConfigProblem};

pub(super) struct Fixes {
    revision: u64,
    problems: Vec<ConfigProblem>,
}

impl App {
    pub(in crate::app) fn set_config_fixes(
        &mut self,
        id: DocumentId,
        revision: u64,
        problems: &[ConfigProblem],
    ) {
        if !self.lsp_enabled() {
            return;
        }
        let fixes = &mut self.lsp.manifests.fixes;
        let problems: Vec<_> = problems
            .iter()
            .filter(|p| p.move_server.is_some())
            .cloned()
            .collect();
        if problems.is_empty() {
            fixes.remove(&id);
        } else {
            fixes.insert(id, Fixes { revision, problems });
            if self.editor.active().is_some_and(|doc| doc.id == id) {
                self.lsp.actions = Default::default();
            }
        }
    }

    pub(super) fn config_fix_at(&self, id: DocumentId, at: usize) -> Option<&str> {
        if !self.lsp_enabled() {
            return None;
        }
        let fixes = self.lsp.manifests.fixes.get(&id)?;
        let doc = self.editor.document(id)?;
        if doc.revision != fixes.revision || doc.readonly_reason().is_some() {
            return None;
        }
        let rope = doc.text().rope()?;
        let line = rope.try_char_to_line(at).ok()?;
        let column = at - rope.line_to_char(line) + 1;
        fixes
            .problems
            .iter()
            .find(|p| {
                Some(&p.path) == doc.path.as_ref()
                    && p.line == line + 1
                    && (p.column..p.end_column).contains(&column)
            })?
            .move_server
            .as_deref()
    }

    pub(super) fn active_config_fix(&self) -> Option<&str> {
        let doc = self.editor.active()?;
        self.config_fix_at(doc.id, doc.selection.range().start)
    }

    pub(in crate::app) fn fix_config_notice(&mut self, id: u64) {
        let Some(NoticeAction::OpenConfig(path, line, column, Some(server))) =
            self.notices.take_action(id)
        else {
            return;
        };
        self.open_config_problem(&path, line, column, Some(server));
    }

    pub(in crate::app) fn open_config_problem(
        &mut self,
        path: &std::path::Path,
        line: usize,
        column: usize,
        fix: Option<String>,
    ) {
        let target = self.editor.document_path(path);
        self.open_path_then(path, move |app| {
            if app.editor.active().is_some_and(|d| {
                d.path.as_ref() == Some(&target) && (fix.is_none() || !d.is_dirty())
            }) {
                app.go_to(line.saturating_sub(1), column.saturating_sub(1), 0);
                if let Some(server) = fix {
                    app.move_options(&server);
                }
            }
        });
    }

    pub(super) fn move_options(&mut self, server: &str) {
        if self.editor.all_locked() {
            return;
        }
        let Some(doc) = self
            .editor
            .active()
            .filter(|d| d.readonly_reason().is_none() && !d.in_provisional())
        else {
            return;
        };
        let Some(kind @ (ConfigFile::User | ConfigFile::Project)) = doc
            .path
            .as_deref()
            .and_then(|p| self.config_document_kind(p))
        else {
            return;
        };
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let text = rope.to_string();
        let changes: Vec<_> =
            winc_config::move_server_options(&text, server, kind == ConfigFile::Project)
                .into_iter()
                .map(|(span, inserted)| winc_core::Change {
                    start: rope.byte_to_char(span.start),
                    removed: text[span].to_owned(),
                    inserted,
                })
                .collect();
        if changes.is_empty() {
            return;
        }
        let id = doc.id;
        super::workspace::apply(self.editor.document_mut(id).unwrap(), changes);
        self.lsp.manifests.fixes.remove(&id);
        self.lsp_documents_changed();
        self.relayout();
        self.request_redraw();
    }
}
