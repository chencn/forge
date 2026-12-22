//! 本地片段的缩写展开与补全列表共用同一套前缀和替换范围。

use super::*;
use crate::app::Focus;

impl App {
    /// 普通 Tab 缩进前查询当前文档，唯一命中时直接展开，同名缩写交给补全列表选择。
    pub(in crate::app) fn expand_snippet_prefix(&mut self) -> bool {
        if !self.pointer.modifiers.is_empty()
            || self.snippet.is_some()
            || self.lsp_renaming()
            || !self.preedit_at(Focus::Editor).is_empty()
        {
            return false;
        }
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let language = doc.highlighter.language().id;
        if !self.snippets_for_language(language)
            || (self.lsp.completion.dismissed
                && self.lsp.completion.seen == Some(completion_position(doc)))
        {
            return false;
        }
        let Some(cursor) = self.completion_cursor() else {
            return false;
        };
        let Some(rope) = doc.text().rope() else {
            return false;
        };
        if cursor.start == cursor.head || !cursor.snippet_boundary(rope) {
            return false;
        }
        let entry = {
            let prefix = rope.slice(cursor.start..cursor.head).to_string();
            let query = prefix.to_lowercase();
            let mut matches = self.exact_snippets(language, &query, &prefix);
            let Some(first) = matches.next() else {
                return false;
            };
            matches.next().is_none().then(|| Arc::clone(first))
        };
        self.dismiss_lsp_completion();
        if let Some(entry) = entry {
            self.apply_completion_snippet(cursor, &entry);
        } else {
            self.lsp.completion.seen = Some((cursor.doc, cursor.revision, cursor.head));
            self.open_snippet_completion(cursor);
        }
        true
    }

    /// 在限制行数前取出所有完整匹配，再按已有顺序补足普通候选。
    pub(super) fn completion_snippets(
        &self,
        language: &str,
        prefix: &str,
        query: &str,
    ) -> (Vec<(String, Arc<SnippetEntry>)>, usize) {
        let mut matches = Vec::new();
        if self.snippet.is_none() && !prefix.is_empty() {
            matches.extend(
                self.exact_snippets(language, query, prefix)
                    .take(MATCHES)
                    .map(|entry| (prefix.to_owned(), Arc::clone(entry))),
            );
        }
        let exact = matches.len();
        matches.extend(
            self.snippet_completions(language, query)
                .filter(|(label, _)| exact == 0 || *label != prefix)
                .take(MATCHES - exact)
                .map(|(label, entry)| (label.to_owned(), Arc::clone(entry))),
        );
        (matches, exact)
    }

    pub(super) fn apply_completion_snippet(&mut self, cursor: Cursor, snippet: &SnippetEntry) {
        self.insert_parsed_snippet(snippet.body(), Some(cursor.start..cursor.head), Vec::new());
        self.lsp.completion.seen = self.editor.active().map(completion_position);
    }
}
