//! Markdown 预览中的点击、拖拽选区、右键目标与源码定位。

use super::*;

impl App {
    /// 处理预览上的鼠标按下：获取焦点并从该处开始选择文字；双击选中一个词，按住 ⇧ 时扩展选区。
    ///
    /// 可编辑的预览中改为放置文档的光标，见 [`App::click_live`]。
    pub(in crate::app) fn click_markdown(&mut self, x: f32, y: f32) {
        self.set_focus(crate::app::Focus::Editor);
        // 内容一栏两侧的空白：分栏时将键盘焦点交给预览，但不放置光标、不开始选择，保留已有选区。
        if !crate::app::preview::markdown::laid::in_content(self, x, y) {
            if !self.markdown_live() {
                self.preview.markdown.focused = true;
                self.request_redraw();
            }
            return;
        }
        if self.markdown_live() {
            self.click_live(x, y);
            return;
        }
        self.preview.markdown.focused = true;
        self.request_redraw();
        let Some(at) = crate::app::preview::markdown::laid::offset_at(self, x, y) else {
            self.preview.markdown.selection = None;
            return;
        };
        let count = self.click_count(x, y);
        let shift = self.pointer.modifiers.shift_key();
        let unit = self.markdown_unit(at, count);
        self.preview.markdown.drag_unit = unit.map(|range| (count, range));
        self.preview.markdown.selection = match self.preview.markdown.selection {
            _ if count >= 2 => unit,
            Some((anchor, _)) if shift => Some((anchor, at)),
            _ => Some((at, at)),
        };
        self.pointer.drag = crate::app::Drag::MarkdownText;
        // 分栏时源代码的光标移到点中的字上。随后输入的文字插入此处，焦点回到源代码。只看
        // 预览时光标不可见，不移动。
        if count == 1
            && !shift
            && shown_area(self).is_some_and(|a| a != self.layout.editor)
            && let Some(source) = self.current_source_at(x, y)
        {
            self.place_caret_at_source(source);
            // 预览不随左侧滚动：点中的字保持在鼠标下方。
            self.preview.markdown.synced = self.markdown_sync_position();
        }
    }

    /// 文字光标在原文中的位置（字节偏移）；解析结果不是当前版本时为 `None`。
    pub(crate) fn markdown_caret_source(&self) -> Option<usize> {
        let doc = self.editor.active()?;
        if self.preview.markdown.checked != Some(doc.revision) {
            return None;
        }
        let rope = doc.text().rope()?;
        Some(rope.char_to_byte(doc.selection.head.min(rope.len_chars())))
    }

    /// 返回预览上 `(x, y)` 处的字在原文中的位置（字节偏移）；解析结果不是当前版本时为 `None`
    /// （刚输入的文字尚未解析，位置可能已错开）。
    fn current_source_at(&self, x: f32, y: f32) -> Option<usize> {
        let doc = self.editor.active()?;
        // docx、LaTeX 的预览由转换得到，位置不对应文档中的文字。
        let converted = doc.unsupported.is_some() || self.preview.markdown.lines.is_some();
        if converted || self.preview.markdown.checked != Some(doc.revision) {
            return None;
        }
        crate::app::preview::markdown::laid::source_at(self, x, y)
    }

    /// 将文字光标放到原文第 `source` 个字节处；光标所在行不可见时滚动到距顶部三分之一处。
    fn place_caret_at_source(&mut self, source: usize) {
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let pos = rope.byte_to_char(source.min(rope.len_bytes()));
        doc.goal_cell = None;
        doc.record_cursors();
        doc.collapse_selections();
        doc.selection = winc_core::Selection::point(pos);
        let line = doc.text().pos_to_line_col(pos).0;
        self.scroll_to_line(line, 1.0 / 3.0, true);
        self.request_redraw();
    }

    /// 执行「在源代码中显示」：将光标放到右键点中的字在原文中的位置，键盘焦点回到文字；
    /// 只看预览时改为分栏，预览保留在旁边。
    pub(in crate::app) fn reveal_markdown_source(&mut self) {
        let Some(source) = self.preview.markdown.menu_source.take() else {
            return;
        };
        if self.editor.active().map(|d| d.preview_mode()) == Some(PreviewMode::Preview) {
            self.set_preview_mode(PreviewMode::Split);
        }
        self.preview.markdown.focused = false;
        self.set_focus(crate::app::Focus::Editor);
        self.place_caret_at_source(source);
    }

    /// 处理预览上的右键点击，返回是否弹出预览菜单。
    ///
    /// 预览获得焦点，点击位置在选区外时取消选区。可编辑的预览中改为将文档的光标移到该处
    /// （点在文档的选区内时不移动）。
    pub(in crate::app) fn markdown_context_target(&mut self, x: f32, y: f32) -> bool {
        let pictures = &self.hits.markdown_pictures;
        let picture = (pictures.iter().rev()).find(|(r, _)| r.contains(x, y));
        self.preview.markdown.menu_picture = picture.map(|(_, path)| path.clone());
        let on_control = self
            .markdown_link_at(x, y)
            .is_some_and(|i| self.markdown_link_is_control(i));
        if !self.preview.markdown.area.contains(x, y) || (on_control && picture.is_none()) {
            return false;
        }
        self.set_focus(crate::app::Focus::Editor);
        if self.markdown_live() {
            self.preview.markdown.menu_image = self.image_at(x, y);
            self.preview.markdown.menu_source =
                crate::app::preview::markdown::laid::source_at(self, x, y);
            if let Some(source) = self.preview.markdown.menu_source
                && let Some(doc) = self.editor.active_mut()
                && let Some(rope) = doc.text().rope()
            {
                let pos = rope.byte_to_char(source.min(rope.len_bytes()));
                let inside =
                    (doc.selections().0.iter()).any(|s| (s.from()..=s.to()).contains(&pos));
                if !inside {
                    doc.selection = winc_core::Selection::point(pos);
                    doc.goal_cell = None;
                }
            }
            self.request_redraw();
            return true;
        }
        self.preview.markdown.focused = true;
        self.preview.markdown.menu_source = self.current_source_at(x, y);
        let at = crate::app::preview::markdown::laid::offset_at(self, x, y);
        let inside = self
            .preview
            .markdown
            .selection
            .zip(at)
            .is_some_and(|((a, b), at)| (a.min(b)..=a.max(b)).contains(&at));
        if !inside {
            self.preview.markdown.selection = None;
        }
        self.request_redraw();
        true
    }

    /// 返回连击 `count` 次时第 `at` 个字符处选中的范围：双击为词，三击为行；单击时为 `None`。
    fn markdown_unit(&self, at: usize, count: u8) -> Option<(usize, usize)> {
        match count {
            2 => self.markdown_word(at),
            3 => self.preview.markdown.layout.as_ref()?.line_range(at),
            _ => None,
        }
    }

    /// 返回双击处的词：连续的字母数字、连续的中日韩文字，或单个其他字符。
    fn markdown_word(&self, at: usize) -> Option<(usize, usize)> {
        let laid = self.preview.markdown.layout.as_ref()?;
        const REACH: usize = 64;
        let from = at.saturating_sub(REACH);
        let text: Vec<char> = laid
            .text(from, (at + REACH).min(laid.chars()))
            .chars()
            .collect();
        let i = at - from;
        let class = |c: char| {
            if c.is_alphanumeric() && (c as u32) < 0x2E80 || c == '_' {
                1
            } else if c.is_alphanumeric() {
                2
            } else {
                0
            }
        };
        let kind = class(*text.get(i)?);
        if kind == 0 {
            return Some((at, at + 1));
        }
        let start = text[..i]
            .iter()
            .rposition(|&c| class(c) != kind)
            .map_or(0, |p| p + 1);
        let end = text[i..]
            .iter()
            .position(|&c| class(c) != kind)
            .map_or(text.len(), |p| i + p);
        Some((from + start, from + end))
    }

    /// 处理拖动选择文字：拖出上下边缘时随之滚动。
    pub(in crate::app) fn drag_markdown(&mut self, x: f32, y: f32) {
        let area = self.preview.markdown.area;
        if y < area.y {
            self.scroll_markdown((area.y - y).min(60.0));
        } else if y > area.bottom() {
            self.scroll_markdown(-(y - area.bottom()).min(60.0));
        }
        let y = y.clamp(area.y, (area.bottom() - 1.0).max(area.y));
        if self.markdown_live() {
            self.drag_live(x, y);
            self.request_redraw();
            return;
        }
        if let Some(at) = crate::app::preview::markdown::laid::offset_at(self, x, y)
            && let Some((anchor, _)) = self.preview.markdown.selection
        {
            self.preview.markdown.selection = Some(match self.preview.markdown.drag_unit {
                Some((count, (start, end))) => {
                    let here = self.markdown_unit(at, count).unwrap_or((at, at));
                    if here.0 < start {
                        (end, here.0)
                    } else {
                        (start, here.1.max(end))
                    }
                }
                None => (anchor, at),
            });
        }
        self.request_redraw();
    }

    /// 返回预览中选中的文字；没有选中时返回 `None`。
    pub(crate) fn markdown_selected_text(&self) -> Option<String> {
        let (a, b) = self.preview.markdown.selection?;
        let text = self
            .preview
            .markdown
            .layout
            .as_ref()?
            .text(a.min(b), a.max(b));
        (!text.is_empty()).then_some(text)
    }

    /// 返回预览中选区覆盖的 Markdown 原文；没有选中、文档无源码（docx/EPUB/阅读标签）或解析
    /// 尚未匹配当前文档时返回 `None`。
    pub(crate) fn markdown_selected_source(&self) -> Option<String> {
        let (a, b) = self.preview.markdown.selection?;
        let (from, to) = (a.min(b), a.max(b));
        if from == to {
            return None;
        }
        let doc = self.editor.active()?;
        if doc.unsupported.is_some()
            || doc.reading.is_some()
            || self.preview.markdown.lines.is_some()
            || self.preview.markdown.doc != Some(doc.id)
            || self.preview.markdown.checked != Some(doc.revision)
        {
            return None;
        }
        let layout = self.preview.markdown.layout.as_ref()?;
        let parsed = self.preview.markdown.parsed.as_ref()?;
        if layout.blocks.len() != parsed.blocks.len() || parsed.blocks.is_empty() {
            return None;
        }
        let first = layout
            .starts
            .partition_point(|&s| s <= from)
            .saturating_sub(1)
            .min(parsed.blocks.len() - 1);
        let last = layout
            .starts
            .partition_point(|&s| s < to)
            .saturating_sub(1)
            .min(parsed.blocks.len() - 1);
        let byte_start = parsed.ranges[first].start;
        let byte_end = parsed.ranges[last].end;
        let rope = doc.text().rope()?;
        if byte_start >= byte_end {
            return None;
        }
        let source = rope.get_byte_slice(byte_start..byte_end)?.to_string();
        let trimmed = source.trim_end_matches(['\r', '\n']);
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    /// 选中预览中的文字（⌘A）：选区完全位于同一个代码块内且尚未全选该代码块时，先全选该代码块；
    /// 再次按 ⌘A 或在代码块外时，全选整篇预览文档。
    pub(crate) fn markdown_select_all(&mut self) {
        let Some(layout) = &self.preview.markdown.layout else {
            self.preview.markdown.selection = Some((0, 0));
            self.request_redraw();
            return;
        };
        let next = self
            .preview
            .markdown
            .selection
            .and_then(|(a, b)| {
                let (from, to) = (a.min(b), a.max(b));
                let range = layout.code_range(from, to)?;
                ((from, to) != range).then_some(range)
            })
            .unwrap_or((0, layout.chars()));
        self.preview.markdown.selection = Some(next);
        self.request_redraw();
    }

    /// 返回查找用的预览文字（见 [`MarkdownPreview::find_doc`]），尚未装入时立即装入。
    ///
    /// 尚未排版时返回 `None`。
    pub(crate) fn markdown_find_doc(&mut self) -> Option<&winc_editor::Document> {
        if self.preview.markdown.find_doc.is_none() {
            let text = crate::app::preview::markdown::laid::full_text(self)?;
            let md = &mut self.preview.markdown;
            md.find_serial += 1;
            // 与实际文档、差异所用的标识互不重叠。
            let id = DocumentId(u64::MAX - 1 - md.find_serial);
            md.find_doc = Some(winc_editor::Document::from_text(id, &text));
        }
        self.preview.markdown.find_doc.as_ref()
    }

    /// 选中预览中第 `from` 到 `to` 个字符（查找跳转到的匹配）并滚动使其可见：已在屏幕内时
    /// 不滚动，否则滚动到距顶部三分之一屏处。
    pub(crate) fn select_in_markdown(&mut self, from: usize, to: usize) {
        self.preview.markdown.selection = Some((from, to));
        if let Some(y) = crate::app::preview::markdown::laid::offset_top(self, from) {
            let md = &mut self.preview.markdown;
            let scroll = md.scroll();
            if y < scroll || y + 40.0 > scroll + md.area.h {
                let y = y - md.area.h / 3.0;
                self.glide_pane_to(ScrollTarget::Markdown, y);
            }
        }
        self.request_redraw();
    }
}
