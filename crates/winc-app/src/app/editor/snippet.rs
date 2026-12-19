//! 管理代码片段的插入、制表位导航和可选文本。

mod session;
mod variables;

use std::ops::Range;

use winc_core::{Change, EditKind, Selection, Transaction, text::Lines};
use winc_editor::DocumentId;
use winc_editor::snippet::{Snippet, Stop};
use winit::keyboard::{Key, NamedKey};

use self::session::{Fragment, Level};
use super::App;
use crate::app::Focus;
use crate::app::preview::markdown::suggest::{Hit, Kind};

/// 当前文档中尚未结束的片段。
pub(crate) struct Session {
    doc: DocumentId,
    revision: u64,
    levels: Vec<Level>,
}

impl App {
    /// 在选区或指定范围插入代码片段，并在同一事务中应用其他修改。
    pub(in crate::app) fn insert_code_snippet(
        &mut self,
        source: &str,
        span: Option<Range<usize>>,
        additional: Vec<Change>,
    ) -> Option<()> {
        self.insert_parsed_snippet(&Snippet::parse(source), span, additional)
    }

    /// 在选区或指定范围插入已解析的代码片段。
    pub(in crate::app) fn insert_parsed_snippet(
        &mut self,
        snippet: &Snippet,
        span: Option<Range<usize>>,
        additional: Vec<Change>,
    ) -> Option<()> {
        self.sync_snippet();
        let doc = self
            .editor
            .active()
            .filter(|d| d.readonly_reason().is_none())?;
        let rope = doc.text().rope()?;
        let (selections, primary) = doc.selections();
        let mut shared = variables::Shared::default();
        let root = self.editor.root();
        let mut fragments = Vec::new();
        let mut edits: Vec<_> = additional
            .into_iter()
            .rev()
            .map(|change| (change, None))
            .collect();
        for (i, &selection) in selections.iter().enumerate() {
            let span = if i == primary {
                span.clone().unwrap_or_else(|| selection.range())
            } else {
                selection.range()
            };
            let removed = rope.get_slice(span.clone())?.to_string();
            let line = rope.char_to_line(span.start);
            let indent: String = rope
                .line(line)
                .chars()
                .take_while(|ch| matches!(ch, ' ' | '\t'))
                .collect();
            let mut expansion = snippet.expand(&indent, doc.indent().unit(), |name| {
                shared.resolve(doc, selection, root, &mut self.clipboard, name)
            });
            let len = expansion.text.chars().count();
            if !expansion
                .stops
                .iter()
                .any(|s| s.number == 0 && s.transform.is_none())
            {
                expansion.stops.push(Stop {
                    number: 0,
                    range: len..len,
                    choices: Vec::new(),
                    transform: None,
                });
            }
            let fragment = Fragment {
                range: 0..len,
                stops: expansion.stops,
                primary: i == primary,
            };
            edits.push((
                Change {
                    start: span.start,
                    removed,
                    inserted: expansion.text,
                },
                Some(fragment),
            ));
        }
        edits.sort_by_key(|(edit, _)| edit.start);
        let mut end = 0;
        let mut delta = 0;
        for (change, fragment) in &mut edits {
            if change.start < end {
                return None;
            }
            let removed = change.removed.chars().count();
            let inserted = change.inserted.chars().count();
            end = change.start + removed;
            if let Some(mut fragment) = fragment.take() {
                let at = change.start.checked_add_signed(delta)?;
                fragment.range = at..at + inserted;
                for stop in &mut fragment.stops {
                    stop.range = at + stop.range.start..at + stop.range.end;
                }
                fragments.push(fragment);
            }
            delta += inserted as isize - removed as isize;
        }
        let mut level = Level {
            fragments,
            version: None,
            current: 0,
        };
        level.current = level.first();
        let (after, main) = level.selections();
        let mut transaction = Transaction::new(
            edits
                .into_iter()
                .rev()
                .map(|(edit, _)| edit)
                .filter(|edit| edit.removed != edit.inserted)
                .collect(),
            doc.selection,
            *after.get(main)?,
            EditKind::Other,
        );
        transaction.extra_before = doc.extra_selections().to_vec();
        transaction.extra_after = after
            .iter()
            .enumerate()
            .filter_map(|(i, &selected)| (i != main).then_some(selected))
            .collect();
        if self.vim.is_some() {
            self.vim_snippet_insert();
        }
        let doc = self.editor.active_mut()?;
        let revision = doc.revision;
        doc.apply_snippet_insertion(transaction);
        doc.set_selections(after, main);
        level.version = (doc.revision != revision).then(|| doc.snippet_undo_version());
        if self.snippet.is_none() && level.current == 0 {
            self.snippet_reveal();
            return Some(());
        }
        let mut session = self.snippet.take().unwrap_or_else(|| {
            doc.track_snippet_edits(true);
            Box::new(Session {
                doc: doc.id,
                revision: doc.revision,
                levels: Vec::new(),
            })
        });
        if !session.update(doc) {
            session.levels.clear();
            session.revision = doc.revision;
        }
        if level.current != 0 {
            session.levels.push(level);
        }
        self.snippet = Some(session);
        if self.snippet.as_ref().is_some_and(|s| s.levels.is_empty()) {
            self.end_snippet();
        } else {
            self.show_snippet_choices();
        }
        self.snippet_reveal();
        Some(())
    }

    /// 展开片段以供补全说明卡片预览，不读取剪贴板。
    pub(in crate::app) fn preview_snippet(&self, snippet: &Snippet) -> String {
        let Some(doc) = self
            .editor
            .active()
            .filter(|doc| doc.text().rope().is_some())
        else {
            return snippet
                .expand("", "    ", |_| winc_editor::snippet::Variable::Unavailable)
                .text;
        };
        let mut shared = variables::Shared::default();
        let root = self.editor.root();
        let selection = doc.selection;
        snippet
            .expand("", doc.indent().unit(), |name| {
                shared.resolve_preview(doc, selection, root, name)
            })
            .text
    }

    /// 跟随文档编辑并检查当前选区是否仍处于片段中。
    pub(in crate::app) fn sync_snippet(&mut self) {
        let Some(session) = self.snippet.as_mut() else {
            return;
        };
        let valid = self
            .editor
            .active_mut()
            .filter(|doc| doc.id == session.doc && self.focus == Focus::Editor)
            .is_some_and(|doc| {
                if !session.update(doc)
                    || !session
                        .levels
                        .iter()
                        .any(|level| level.contains(doc.selection))
                {
                    return false;
                }
                if !doc.has_cursors()
                    && let Some((mirrors, primary)) = session
                        .levels
                        .last()
                        .and_then(|level| level.mirrors(doc.selection))
                {
                    doc.set_selections(mirrors, primary);
                }
                true
            });
        if !valid {
            self.end_snippet();
        }
    }

    /// 向前或向后移动制表位，或结束当前片段。
    pub(in crate::app) fn snippet_key(&mut self, key: &Key) -> bool {
        self.sync_snippet();
        if self.snippet.is_none() || !self.preedit_at(Focus::Editor).is_empty() {
            return false;
        }
        let mods = self.pointer.modifiers;
        if mods.alt_key() || mods.control_key() || mods.super_key() {
            return false;
        }
        match key {
            Key::Named(NamedKey::Tab) if self.preview.markdown.suggest.at.is_none() => {
                self.step_snippet(mods.shift_key());
                true
            }
            Key::Named(NamedKey::Escape)
                if !mods.shift_key()
                    && self
                        .preview
                        .markdown
                        .suggest
                        .at
                        .is_none_or(|(_, _, kind)| kind == Kind::SnippetChoice) =>
            {
                self.end_snippet();
                if self.vim_mode() == Some(winc_vim::Mode::Insert) {
                    self.vim_press(winc_vim::Key::named(winc_vim::Named::Esc));
                }
                true
            }
            _ => false,
        }
    }

    fn step_snippet(&mut self, back: bool) {
        let Some(mut session) = self.snippet.take() else {
            return;
        };
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        while let Some(level) = session.levels.last() {
            let next = level.next(back);
            if next == level.current {
                break;
            }
            let changes = level.transforms(doc);
            if !changes.is_empty() {
                let before = doc.selection;
                let after = winc_core::edit::shift_selection(before, &changes);
                doc.apply(Transaction::new(changes, before, after, EditKind::Other));
                session.update(doc);
            }
            let Some(level) = session.levels.last_mut() else {
                break;
            };
            level.current = next;
            let (selections, primary) = level.selections();
            doc.set_selections(selections, primary);
            if next != 0 {
                break;
            }
            session.levels.pop();
        }
        let done = session.levels.is_empty();
        self.snippet = Some(session);
        if done {
            self.end_snippet();
        } else {
            self.show_snippet_choices();
        }
        self.snippet_reveal();
    }

    fn snippet_reveal(&mut self) {
        self.relayout();
        self.ensure_caret_visible();
        self.request_redraw();
    }

    fn end_snippet(&mut self) {
        if let Some(session) = self.snippet.take() {
            if let Some(doc) = self.editor.document_mut(session.doc) {
                doc.track_snippet_edits(false);
            }
            self.close_snippet_choices();
            self.request_redraw();
        }
    }

    fn close_snippet_choices(&mut self) {
        let suggest = &mut self.preview.markdown.suggest;
        if matches!(suggest.at, Some((_, _, Kind::SnippetChoice))) {
            suggest.at = None;
            suggest.hits.clear();
            self.hits.suggest_card = None;
        }
    }

    fn show_snippet_choices(&mut self) {
        self.close_snippet_choices();
        let Some(session) = &self.snippet else { return };
        let Some(stop) = session
            .levels
            .last()
            .and_then(|level| level.stops().find(|s| !s.choices.is_empty()))
        else {
            return;
        };
        let suggest = &mut self.preview.markdown.suggest;
        suggest.at = Some((session.doc, stop.range.start, Kind::SnippetChoice));
        suggest.hits = stop
            .choices
            .iter()
            .cloned()
            .map(Hit::SnippetChoice)
            .collect();
        suggest.selected = 0;
        suggest.first = 0;
    }

    /// 用选中的可选文本替换活动制表位中的全部镜像。
    pub(in crate::app) fn accept_snippet_choice(&mut self, text: String) {
        self.sync_snippet();
        self.close_snippet_choices();
        let Some(level) = self.snippet.as_ref().and_then(|s| s.levels.last()) else {
            return;
        };
        let (selections, primary) = level.selections();
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        doc.set_selections(selections, primary);
        let (selections, primary) = doc.selections();
        let mut after = Vec::new();
        let mut delta = 0;
        let mut changes = Vec::new();
        let len = text.chars().count();
        for selection in selections {
            let range = selection.range();
            let removed = doc.text().substring(range.start, range.end);
            after.push(Selection::point(
                (range.start + len).saturating_add_signed(delta),
            ));
            delta += len as isize - range.len() as isize;
            if removed != text {
                changes.push(Change {
                    start: range.start,
                    removed,
                    inserted: text.clone(),
                });
            }
        }
        changes.reverse();
        let mut transaction =
            Transaction::new(changes, doc.selection, after[primary], EditKind::Other);
        transaction.extra_before = doc.extra_selections().to_vec();
        transaction.extra_after = after
            .iter()
            .enumerate()
            .filter_map(|(i, &s)| (i != primary).then_some(s))
            .collect();
        doc.apply(transaction);
        doc.set_selections(after, primary);
        self.snippet_reveal();
    }

    /// 文档 `id` 是否正在填写片段的制表位。
    pub(in crate::app) fn snippet_active(&self, id: DocumentId) -> bool {
        self.snippet
            .as_ref()
            .is_some_and(|session| session.doc == id)
    }

    /// 返回当前绘制文档的活动制表位范围。
    pub(crate) fn snippet_highlights(&self, id: DocumentId) -> impl Iterator<Item = &Range<usize>> {
        self.snippet
            .as_ref()
            .filter(|session| session.doc == id)
            .and_then(|session| session.levels.last())
            .into_iter()
            .flat_map(Level::stops)
            .map(|stop| &stop.range)
    }
}

impl Session {
    fn update(&mut self, doc: &mut winc_editor::Document) -> bool {
        let edits = doc.take_snippet_edits();
        if self.revision != doc.revision && edits.is_empty() {
            return false;
        }
        self.revision = doc.revision;
        let version = doc.snippet_undo_version();
        for level in &mut self.levels {
            if level.version.is_some_and(|inserted| version < inserted)
                || edits.iter().any(|&edit| !level.edit(edit))
            {
                return false;
            }
        }
        true
    }
}
