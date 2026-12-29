//! 页面选区只记录节点和两端的字节位置。代码输入框沿用自身的选区。

use super::*;
use crate::app::plugins::pages::{NodeKind, PageNode, TextTarget};
use std::ops::Range;
use unicode_segmentation::GraphemeCursor;
use winc_core::movement;

/// 单个标签内的文本选区。拖动路径只用于定位，不作为复制依据。
#[derive(Debug, Clone)]
pub(crate) struct PageSelection {
    /// 按下时所在的节点。
    pub target: Arc<TextTarget>,
    anchor: usize,
    head: usize,
    route: Vec<usize>,
}

impl PageSelection {
    /// 按原文顺序排列的字节范围。
    pub(crate) fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    fn copy(&self, node: &PageNode) -> Option<String> {
        let range = self.range();
        let source = node.selectable()?;
        let text = source.get(range.clone())?;
        if text.is_empty() {
            return None;
        }
        let controls = match &node.kind {
            NodeKind::Rich(rich) => &rich.controls,
            NodeKind::Typeset(t) => &t.controls,
            _ => return Some(text.to_owned()),
        };
        if controls.is_empty() {
            return Some(text.to_owned());
        }
        let mut out = String::with_capacity(text.len());
        let mut start = range.start;
        let first = controls.partition_point(|&(i, _)| (i as usize) < start);
        for &(at, c) in &controls[first..] {
            let at = at as usize;
            if at >= range.end {
                break;
            }
            if at >= start {
                out.push_str(source.get(start..at)?);
                start = at + 1;
            }
            out.push(c);
        }
        out.push_str(source.get(start..range.end)?);
        Some(out)
    }
}

/// 文字段的样式边界可能落在字素内部。
fn snap(text: &str, byte: usize, forward: bool) -> usize {
    let mut at = byte.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let mut cursor = GraphemeCursor::new(at, text.len(), true);
    if cursor.is_boundary(text, 0) == Ok(true) {
        return at;
    }
    if forward {
        cursor
            .next_boundary(text, 0)
            .ok()
            .flatten()
            .unwrap_or(text.len())
    } else {
        cursor.prev_boundary(text, 0).ok().flatten().unwrap_or(0)
    }
}

fn unit(text: &str, at: usize, count: u8) -> Range<usize> {
    let at = snap(text, at, false);
    if count == 1 {
        return at..at;
    }
    let start = text[..at].rfind('\n').map_or(0, |n| n + 1);
    let end = text[at..].find('\n').map_or(text.len(), |n| at + n);
    if count == 3 {
        return start..(end + 1).min(text.len());
    }
    let line = ropey::Rope::from_str(&text[start..end]);
    let pos = movement::snap_to_grapheme(&line, line.byte_to_char(at - start));
    let (a, b) = movement::word_at(&line, pos);
    snap(text, start + line.char_to_byte(a), false)..snap(text, start + line.char_to_byte(b), true)
}

impl App {
    fn hit_page_text(
        &mut self,
        doc: DocumentId,
        mouse: (f32, f32),
        route: Option<&mut Vec<usize>>,
        strict: bool,
    ) -> Option<crate::plugin_page::PagePoint> {
        let area = self.page_area(doc);
        let (revision, view, ..) = self.page_hit_stamp(doc);
        let (pane, background) = self.page_layout_target(doc);
        let page = self.plugins.as_ref()?.pages.get(doc)?;
        self.preview
            .pages
            .text_layout(doc, pane, background, revision, view)?
            .text_at(page, &self.frame.fonts, area, mouse, route, strict)
    }

    /// 悬停沿用已绘制窗格的排版和各层滚动偏移。
    pub(in crate::app) fn page_text_hovered(&mut self) -> bool {
        if let Some(link) = self.document_hover() {
            return !link;
        }
        let (x, y) = self.pointer.mouse;
        let Some(doc) = self.page_at(x, y).or_else(|| self.docked_page_at(x, y)) else {
            return false;
        };
        self.hit_page_text(doc, (x, y), None, true)
            .is_some_and(|hit| hit.text.is_some())
    }

    /// 在页面正文中放置选区，容器留白不属于文字。
    pub(in crate::app) fn press_page_text(&mut self, doc: DocumentId) -> bool {
        if self.preview_error_input(doc, self.pointer.mouse, None) || self.press_document(doc) {
            return true;
        }
        let mouse = self.pointer.mouse;
        let mut route = Vec::new();
        let Some(hit) =
            self.hit_page_text(doc, mouse, Some(&mut route), self.focus == Focus::PageField)
        else {
            return false;
        };
        let shift = self.pointer.modifiers.shift_key();
        let count = self.click_count(mouse.0, mouse.1);
        if count == 2
            && let Some(id) = hit.activate
        {
            self.send_page_event(doc, PageEvent::Activate(id.to_string()));
            return true;
        }
        let Some((target, at, ..)) = hit.text else {
            return false;
        };
        let Some(page) = self.plugin_page(doc) else {
            return false;
        };
        let PageState::Ready(tree) = &page.state else {
            return false;
        };
        let Some(text) = target.node(tree).and_then(PageNode::selectable) else {
            return false;
        };
        let range = unit(text, at, if shift { 1 } else { count });
        let anchor = page
            .view
            .selection
            .as_ref()
            .filter(|old| shift && old.target == target)
            .map_or(range.start, |old| old.anchor);
        if self.focus == Focus::PageField
            && let Some(old) = self.keyboard_page()
        {
            self.leave_page_field(old);
        }
        self.set_focus(self.page_home_focus(doc));
        if let Some(page) = self.plugin_page_mut(doc) {
            page.focus = None;
            page.view.selection = Some(Box::new(PageSelection {
                target,
                anchor,
                head: range.end,
                route,
            }));
        }
        self.pointer.drag = Drag::PageText { doc, code: None };
        self.request_redraw();
        true
    }

    /// 可编辑代码按行选取，所有修改仍由输入框处理。
    pub(super) fn press_page_code(&mut self, doc: DocumentId) -> bool {
        if !self
            .focused_page_field()
            .is_some_and(|f| f.language.is_some())
        {
            return false;
        }
        let (x, y) = self.pointer.mouse;
        let count = self.click_count(x, y);
        let shift = self.pointer.modifiers.shift_key();
        let Some(input) = self.focused_page_field() else {
            return false;
        };
        let field = &mut input.field;
        let at = field.view.position_at_point(x, y);
        let range = unit(field.text(), at, if shift { 1 } else { count });
        field.set_caret(range.start, shift);
        field.set_caret(range.end, true);
        self.pointer.drag = Drag::PageText {
            doc,
            code: Some(input.revision),
        };
        self.reset_blink();
        true
    }

    /// 拖选期间只使用按下时的节点。文本或焦点已变时停止扩展。
    pub(in crate::app) fn drag_page_text(&mut self, doc: DocumentId, code: Option<u64>) {
        let focus = if code.is_some() {
            Focus::PageField
        } else {
            self.page_home_focus(doc)
        };
        if self.focus != focus || self.keyboard_page() != Some(doc) || !self.page_visible(doc) {
            self.pointer.drag = Drag::None;
            return;
        }
        if code.is_none() && self.drag_document(doc) {
            return;
        }
        let last = self.pointer.drag_scrolled_at.take();
        let (x, y) = self.pointer.mouse;
        let (bounds, clip) = if let Some(rev) = code {
            let Some(page) = self.plugin_page(doc) else {
                return;
            };
            let Some(input) = page
                .inputs
                .iter()
                .find(|i| i.revision == rev && page.focus.as_ref() == Some(&i.id))
            else {
                return;
            };
            let bounds = input.field.view.area;
            let Some(clip) = self.hits.plugin_page.iter().find_map(|(rect, hit)| {
                (hit.doc == doc
                    && matches!(hit.kind, HitKind::Field(_))
                    && *hit.id == input.id
                    && hit.stamp == self.page_hit_stamp(doc))
                .then_some(*rect)
            }) else {
                return;
            };
            let clip = clip.intersect(bounds);
            if clip.h <= 0.0 {
                return;
            }
            let Some(input) = self.focused_page_field() else {
                return;
            };
            let field = &mut input.field;
            let height = (field.view.last_row() + 1) as f32 * field.view.line_height;
            let content = Rect::new(bounds.x, field.view.top, bounds.w, height);
            let pos = field
                .view
                .position_at_point(x, y.clamp(clip.y, (clip.bottom() - 0.01).max(clip.y)));
            field.set_caret(snap(field.text(), pos, pos > field.caret()), true);
            (content, clip)
        } else {
            let Some(mut selection) = self
                .plugin_page_mut(doc)
                .and_then(|page| page.view.selection.take())
            else {
                return;
            };
            let hit = self.hit_page_text(doc, (x, y), Some(&mut selection.route), false);
            let Some(page) = self.plugin_page_mut(doc) else {
                return;
            };
            page.view.selection = Some(selection);
            let Some((target, at, bounds, clip)) = hit.and_then(|hit| hit.text) else {
                return;
            };
            let Some(selection) = page.view.selection.as_mut().filter(|s| s.target == target)
            else {
                return;
            };
            let PageState::Ready(tree) = &page.state else {
                return;
            };
            let Some(text) = target.node(tree).and_then(PageNode::selectable) else {
                return;
            };
            selection.head = snap(text, at, at > selection.anchor);
            (bounds, clip)
        };
        let margin = self.fonts.line_height.min(clip.h / 3.0);
        let depth = if y < clip.y + margin && bounds.y < clip.y {
            clip.y + margin - y
        } else if y > clip.bottom() - margin && bounds.bottom() > clip.bottom() {
            clip.bottom() - margin - y
        } else {
            0.0
        };
        if depth != 0.0 {
            self.pointer.drag_scrolled_at = last;
            let line = self.fonts.line_height;
            let dy = depth.signum() * self.drag_scroll_lines(depth.abs() / line) * line;
            let inside = (bounds.x + bounds.w * 0.5, clip.y + clip.h * 0.5);
            let before = self.page_hit_stamp(doc);
            if code.is_none() || !self.scroll_code_cell(doc, inside, dy) {
                self.scroll_page_boxes(doc, inside, dy);
                if self.page_hit_stamp(doc) == before {
                    self.pointer.drag_scrolled_at = None;
                }
            }
        }
        self.request_redraw();
    }

    /// 菜单只为当前标签内的有效选区提供复制。
    pub(in crate::app) fn page_copy_target(&self, doc: DocumentId) -> Option<MenuTarget> {
        let page = self.plugin_page(doc)?;
        if self.focus == Focus::PageField && self.keyboard_page() == Some(doc) {
            if self.ink_typing(doc) {
                let input = self.ink_input_ref(doc)?;
                return (!input.field.is_masked() && !input.field.selected_text().is_empty())
                    .then_some(MenuTarget::PageCopy(doc, Some(input.instance)));
            }
            let input = page
                .inputs
                .iter()
                .find(|i| page.focus.as_ref() == Some(&i.id))?;
            return (!input.field.is_masked() && !input.field.selected_text().is_empty())
                .then_some(MenuTarget::PageCopy(doc, Some(input.instance)));
        }
        if self.document_selection(doc).is_some() {
            return Some(MenuTarget::PageCopy(doc, None));
        }
        let selection = page.view.selection.as_ref()?;
        (page.focus.is_none() && !selection.range().is_empty())
            .then_some(MenuTarget::PageCopy(doc, None))
    }

    /// 全选与复制只作用于焦点所在的页面节点。
    pub(in crate::app) fn page_text_action(&mut self, doc: DocumentId, all: bool) {
        if self.document_text_action(doc, all) {
            return;
        }
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        if page.focus.is_some() {
            return;
        }
        let PageState::Ready(tree) = &page.state else {
            return;
        };
        let Some(s) = page.view.selection.as_mut() else {
            return;
        };
        let Some(node) = s.target.node(tree) else {
            return;
        };
        if all {
            s.anchor = 0;
            s.head = node.selectable().map_or(0, str::len);
            self.request_redraw();
        } else if let Some(text) = s.copy(node) {
            self.set_clipboard(text, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::plugins::code::messages;
    use crate::app::plugins::pages::{Cell, RichText, Span, SpanStyle, TableSpec, Typeset};

    #[test]
    fn stripped_bidi_controls_do_not_corrupt_copy_or_leak_from_tables() {
        for (raw, multiline, shown_expected, copied_expected) in [
            ("\u{202E}hello", false, "hello", "hello"),
            ("\u{200E}中文\t测试", false, "中文 测试", "中文\t测试"),
            ("a\r\u{200E}\nb\t", true, "a\n\nb ", "a\r\nb\t"),
            ("a\r\nb\t", false, "a  b ", "a\r\nb\t"),
        ] {
            let shown = messages::plain(raw, 64, multiline);
            assert_eq!(shown, shown_expected);
            let mut controls = Vec::new();
            super::super::pages::record_controls(&mut controls, 0, raw, &shown);
            let node = PageNode::new(
                None,
                NodeKind::Rich(RichText {
                    text: shown.clone(),
                    controls,
                    spans: vec![Span {
                        end: shown.len(),
                        style: SpanStyle::default(),
                    }],
                    mono: false,
                    muted: false,
                    tone: None,
                }),
            );
            let sel = PageSelection {
                target: TextTarget::new(&node, &[0]).unwrap(),
                anchor: 0,
                head: shown.len(),
                route: Vec::new(),
            };
            assert_eq!(sel.copy(&node).as_deref(), Some(copied_expected));
        }

        let spec = TableSpec {
            caption: "\u{202E}Title".into(),
            head: vec![],
            body: vec![vec![Cell {
                text: "\u{200E}中文\u{2067}!".into(),
                colspan: 1,
                rowspan: 1,
                align: winc_preview::markdown::Align::None,
                header: false,
            }]],
        };
        let table = Typeset::table(&spec, true, messages::plain).unwrap();
        let source = table.source.as_deref().unwrap();
        assert!(!source.contains('\u{202E}'));
        assert!(!source.contains('\u{200E}'));
        assert!(!source.contains('\u{2067}'));
    }
}
