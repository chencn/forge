//! 行内补全建议（幽灵文本）：由插件在光标位置给出、显示为淡色的建议文字，接受后作为普通编辑
//! 插入文档。建议不进入文档文本和索引，文本变化或光标离开锚点时失效。

use super::*;

/// 一条幽灵文本建议。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhostText {
    /// 建议插入的位置（文档字符偏移）。
    pub at: usize,
    /// 建议文字，换行统一为 `\n`，至少有一个字符。
    pub text: String,
    /// 建议对应的文档版本号。
    pub revision: u64,
    /// 提供建议的插件标识。
    pub plugin: String,
}

fn normalize_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

impl GhostText {
    /// 按行遍历建议文字。
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.text.split('\n')
    }

    /// 建议在锚点行之后额外占据的显示行数（多行建议的续行数，不含首行）。
    pub fn extra_rows(&self) -> usize {
        self.lines().count().saturating_sub(1)
    }

    /// 建议的首行文字。
    pub fn first_line(&self) -> &str {
        self.text.split('\n').next().unwrap_or("")
    }
}

impl Document {
    /// 在光标位置设置幽灵文本建议。文档版本必须是 `revision`，位置 `at` 必须在文本范围内，
    /// 文字不能为空；换行统一为 `\n`。返回是否设置成功。
    ///
    /// 已有的建议被替换。建议是否显示还取决于光标是否位于 `at`（见 [`Document::ghost`]）。
    pub fn set_ghost_text(&mut self, plugin: &str, revision: u64, at: usize, text: &str) -> bool {
        if revision != self.revision || at > self.text.end_pos() || text.is_empty() {
            return false;
        }
        let text = normalize_lf(text);
        let line = self.text.line_of(at);
        // 超长行只绘制其中一段，没有显示建议的位置。
        if self.folds.is_hidden(line) || self.text.line_len(line) > winc_core::text::MAX_LINE_CHARS
        {
            return false;
        }
        let ghost = GhostText {
            at,
            text,
            revision,
            plugin: plugin.to_owned(),
        };
        let extra = ghost.extra_rows();
        self.ghost = Some(ghost);
        self.folds.set_ghost((extra > 0).then_some((line, extra)));
        self.inlay_epoch += 1;
        true
    }

    /// 清除幽灵文本建议。`plugin` 不为 `None` 时只清除该插件给出的建议。返回被清除的建议。
    pub fn clear_ghost_text(&mut self, plugin: Option<&str>) -> Option<GhostText> {
        let matches = self
            .ghost
            .as_ref()
            .is_some_and(|ghost| plugin.is_none_or(|name| ghost.plugin == name));
        if !matches {
            return None;
        }
        let ghost = self.ghost.take()?;
        self.folds.set_ghost(None);
        self.inlay_epoch += 1;
        Some(ghost)
    }

    /// 返回已保存的幽灵文本建议，不论当前是否可见。
    pub fn stored_ghost(&self) -> Option<&GhostText> {
        self.ghost.as_ref()
    }

    /// 返回当前可见的幽灵文本建议：锚点仍在当前光标处、没有选区或其他光标、文档可编辑，
    /// 锚点行未折叠，且文档没有按列对齐显示。
    pub fn ghost(&self) -> Option<&GhostText> {
        let ghost = self.ghost.as_ref()?;
        let aligned = matches!(self.columns, Some((_, Some(_))));
        (ghost.revision == self.revision
            && !aligned
            && self.selection.is_empty()
            && self.selection.head == ghost.at
            && self.extra_selections().is_empty()
            && self.readonly_reason().is_none()
            && !self.in_provisional()
            && !self.folds.is_hidden(self.text.line_of(ghost.at)))
        .then_some(ghost)
    }

    /// 文本变化后更新建议：仅当本次为锚点处的单处纯插入且键入文字与建议开头相同时去掉这一部分，
    /// 其余修改（含替换、多处编辑或整文重载）使建议失效，由 [`Document::clear_ghost_text`] 清除。
    pub(crate) fn follow_ghost(&mut self, inserted: Option<std::ops::Range<usize>>) {
        let Some(mut ghost) = self.ghost.take() else {
            return;
        };
        self.folds.set_ghost(None);
        self.inlay_epoch += 1;
        let inserted = inserted.filter(|span| {
            span.start == ghost.at && (1..=2 * ghost.text.len()).contains(&span.len())
        });
        if let Some(span) = inserted {
            let text = normalize_lf(&self.text.substring(span.start, span.end));
            if let Some(rest) = ghost.text.strip_prefix(&text).filter(|r| !r.is_empty()) {
                ghost.text = rest.to_owned();
                ghost.at = span.end;
                ghost.revision = self.revision;
                let line = self.text.line_of(ghost.at);
                self.folds.set_ghost(Some((line, ghost.extra_rows())));
            }
        }
        self.ghost = Some(ghost);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_the_suggested_text_keeps_the_rest() {
        let mut doc = Document::from_text(DocumentId(1), "one\ntwo\n");
        doc.selection = Selection::point(3);
        assert!(doc.set_ghost_text("p", doc.revision, 3, "a\nb\nc"));
        assert_eq!((doc.rows_of(0), doc.row_of(1)), (3, 3));
        assert!(doc.replace_text_range(3..3, "a\nb".into(), Selection::point(6)));
        assert_eq!(doc.ghost().map(|ghost| ghost.text.as_str()), Some("\nc"));
        assert_eq!((doc.rows_of(0), doc.rows_of(1), doc.row_of(2)), (1, 2, 3));
        assert!(doc.replace_text_range(6..6, "x".into(), Selection::point(7)));
        assert!(doc.ghost().is_none());
        assert_eq!(doc.rows_of(1), 1);

        // 替换已有字符而非纯插入时，即使开头与建议一致也不应误保留建议。
        doc.selection = Selection::point(0);
        assert!(doc.set_ghost_text("p", doc.revision, 0, "onexyz"));
        assert!(doc.replace_text_range(0..1, "one".into(), Selection::point(3)));
        assert!(doc.ghost().is_none());
    }
}
