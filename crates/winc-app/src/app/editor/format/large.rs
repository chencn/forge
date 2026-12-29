//! 大文件的流式格式化、换行符与缩进转换、行尾清理。

use winc_core::Indent;

use super::*;

impl App {
    /// 在后台对大 JSON 文档执行流式美化（`compact == false`）或压缩（`compact == true`）。
    pub(in crate::app) fn format_large_json(&mut self, id: DocumentId, compact: bool) {
        if let Err(e) = self.start_large_json(id, false, compact) {
            self.task_failed(Task::Format, id, &e);
        }
    }

    /// 在后台对大文档执行流式换行符转换。
    pub(in crate::app) fn convert_large_line_ending(&mut self, id: DocumentId, eol: LineEnding) {
        self.run_large_transform(id, eol, None, move |large, cancel| {
            large.convert_line_endings(eol, &cancel)
        });
    }

    /// 在后台对大文档执行流式缩进转换（空格 ↔ 制表符）。
    pub(in crate::app) fn convert_large_indentation(
        &mut self,
        id: DocumentId,
        to_tabs: bool,
        tab_width: usize,
    ) {
        let Some(eol) = self.editor.document(id).map(|d| d.line_ending) else {
            return;
        };
        self.run_large_transform(id, eol, Some(to_tabs), move |large, cancel| {
            large.convert_indentation(to_tabs, tab_width, &cancel)
        });
    }

    /// 在后台对大文档执行流式删除行尾空白。
    pub(in crate::app) fn trim_large_trailing_whitespace(&mut self, id: DocumentId) {
        let Some(eol) = self.editor.document(id).map(|d| d.line_ending) else {
            return;
        };
        self.run_large_transform(id, eol, None, move |large, cancel| {
            large.trim_trailing_whitespace(&cancel)
        });
    }

    fn run_large_transform(
        &mut self,
        id: DocumentId,
        eol: LineEnding,
        use_indent: Option<bool>,
        work: impl FnOnce(LargeText, Cancel) -> Result<Option<LargeText>, FormatError> + Send + 'static,
    ) {
        let wrapped = move |large: LargeText, cancel: Cancel| {
            work(large, cancel).map(|out| {
                out.map(|text| {
                    let lines = text.line_count() as u64;
                    (text, lines, String::new())
                })
            })
        };
        if let Err(e) = self.start_large_transform(id, false, eol, use_indent, true, wrapped) {
            self.task_failed(Task::Format, id, &e);
        }
    }

    pub(super) fn start_large_json(
        &mut self,
        id: DocumentId,
        save: bool,
        compact: bool,
    ) -> Result<(), FormatError> {
        let Some(doc) = self.editor.document(id) else {
            return Err(FormatError::Cancelled);
        };
        let line_ending = doc.line_ending;
        let indent = match doc.indent() {
            Indent::Tabs => "\t".to_owned(),
            Indent::Spaces(n) => " ".repeat(n),
        };
        let tool = t!("format-json-builtin").to_owned();
        self.start_large_transform(id, save, line_ending, None, false, move |large, cancel| {
            large
                .format_json_with(&indent, line_ending.as_str(), compact, &cancel)
                .map(|out| out.map(|(text, lines)| (text, lines, tool)))
        })
    }

    fn start_large_transform(
        &mut self,
        id: DocumentId,
        save: bool,
        line_ending: LineEnding,
        use_indent: Option<bool>,
        transform: bool,
        work: impl FnOnce(LargeText, Cancel) -> Result<Option<(LargeText, u64, String)>, FormatError>
        + Send
        + 'static,
    ) -> Result<(), FormatError> {
        if let Some(running) = self.format.running.iter_mut().find(|r| r.id == id) {
            running.save |= save;
            return Ok(());
        }
        if let Some(planning) = self.format.planning.iter_mut().find(|p| p.0 == id) {
            planning.1 |= save;
            return Ok(());
        }
        let Some(doc) = self.editor.document(id) else {
            return Err(FormatError::Cancelled);
        };
        let large = doc
            .large_format_source()
            .map_err(FormatError::Unavailable)?;
        let revision = doc.revision;
        let cancel = Cancel::default();
        self.format.running.push(Running {
            id,
            task: Task::Format,
            organize: false,
            source: RunningSource::Large {
                revision,
                line_ending,
                use_indent,
                transform,
            },
            save,
            partial: false,
            started: Instant::now(),
            shown: false,
            cancel: cancel.clone(),
            call: None,
            lsp: None,
        });
        let sender = self.format.sender.clone();
        let proxy = self.link.proxy.clone();
        winc_editor::background::spawn_blocking(move || {
            let result = work(large, cancel).map(|out| {
                FormatOutput::Large(out.map(|(text, lines, tool)| (Box::new(text), lines, tool)))
            });
            if sender.send((id, result)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::Formatted);
            }
        });
        Ok(())
    }

    /// 用流式格式化生成的新 [`LargeText`] 替换大文档 `id` 的内容并回到顶部。
    pub(super) fn apply_formatted_large(
        &mut self,
        id: DocumentId,
        expected_revision: u64,
        formatted: LargeText,
        line_ending: LineEnding,
        use_indent: Option<bool>,
    ) -> bool {
        let tab_width = self.editor.tab_width;
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        if !doc.apply_formatted_large(expected_revision, formatted, line_ending) {
            return false;
        }
        if let Some(to_tabs) = use_indent {
            doc.use_indent(to_tabs, tab_width);
        }
        set_scroll_line(doc, 0.0);
        if self.editor.active().map(|d| d.id) == Some(id) {
            self.relayout();
            self.clamp_scroll();
            self.reset_blink();
        }
        self.request_redraw();
        true
    }
}
