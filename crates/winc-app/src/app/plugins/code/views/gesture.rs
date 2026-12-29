//! 一次拖动只使用按下时的页码和坐标变换。

use super::*;
use annotations::{Caption, Operation};
use objects::Point;
use winit::keyboard::{Key, NamedKey};

pub(super) struct DragInk {
    pub index: usize,
    pub mark: Arc<Mark>,
    pub delta: Point,
    pub moving: bool,
    pub erase: bool,
    resize: Option<Point>,
    origin: Point,
    page: geometry::Page,
    area: Rect,
    scale: f64,
    pressure: bool,
}
impl DragInk {
    fn sample(&mut self, (x, y): (f32, f32), pressure: Option<f64>, last: bool) {
        let (x, y) = (
            (f64::from(x - self.area.x) / self.scale).clamp(0., self.page.width),
            (f64::from(y - self.area.y) / self.scale).clamp(0., self.page.height),
        );
        let (a, b) = self.origin;
        if let Some((a, b)) = self.resize {
            if (x - a).abs() * self.scale >= 6. && (y - b).abs() * self.scale >= 6. {
                Arc::make_mut(&mut self.mark).rect =
                    [a.min(x), b.min(y), (x - a).abs(), (y - b).abs()];
            }
            return;
        }
        if self.moving || self.erase {
            let (min_x, max_x, min_y, max_y) = if self.mark.samples.is_empty() {
                let [u, v, w, h] = self.mark.rect;
                (u, u + w, v, v + h)
            } else {
                self.mark.samples.iter().fold(
                    (
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                    ),
                    |(ax, bx, ay, by), &(sx, sy, _)| {
                        (ax.min(sx), bx.max(sx), ay.min(sy), by.max(sy))
                    },
                )
            };
            let mut dx = (x - a).clamp(-min_x, (self.page.width - max_x).max(0.));
            let mut dy = (y - b).clamp(-min_y, (self.page.height - max_y).max(0.));
            if min_x + dx < 0. {
                dx = dx.next_up();
            }
            if max_x + dx > self.page.width {
                dx = dx.next_down();
            }
            if min_y + dy < 0. {
                dy = dy.next_up();
            }
            if max_y + dy > self.page.height {
                dy = dy.next_down();
            }
            self.delta = (dx, dy);
            return;
        }
        let m = Arc::make_mut(&mut self.mark);
        if m.stroke() {
            let p = pressure.filter(|_| self.pressure);
            if let Some(&(u, v, _)) = m.samples.last() {
                let d = (x - u).hypot(y - v) * self.scale;
                if d == 0. || !last && d < 0.65 {
                    return;
                }
            }
            if m.samples.len() == 4096 {
                let mut i = 0;
                m.samples.retain(|_| {
                    i += 1;
                    i % 2 == 1 || i == 4096
                });
            }
            m.add((x, y, p));
        } else if m.line() {
            m.samples.clear();
            m.add((a, b, None));
            m.add((x, y, None));
        } else {
            m.rect = [x.min(a), y.min(b), (x - a).abs(), (y - b).abs()];
            if m.kind == "text" && (x - a).hypot(y - b) * self.scale < 4. {
                let w = (m.weight * 15.).min(self.page.width);
                let h = (m.weight * 5.).min(self.page.height);
                m.rect = [
                    a.min(self.page.width - w),
                    b.min(self.page.height - h),
                    w,
                    h,
                ];
            }
        }
    }
}

impl EditorState {
    fn caption(&mut self, index: usize, mark: Mark) {
        let input = pages::PageField::new(
            "",
            &Arc::new(mark.text.to_string()),
            mark.text.chars().count(),
            (true, 4),
            pages::controls::InputKind::Text,
            false,
            None,
        );
        self.caption = Some(Box::new(Caption {
            index,
            mark,
            input,
            layout: Default::default(),
        }));
    }
    fn finish(&mut self, mut d: DragInk) -> bool {
        let kind = if d.erase {
            "remove"
        } else if d.resize.is_some() {
            if self
                .selected
                .as_ref()
                .is_some_and(|(_, old)| old.rect == d.mark.rect)
            {
                return true;
            }
            "replace"
        } else if d.moving {
            if d.delta.0.hypot(d.delta.1) * d.scale < 2. {
                return true;
            }
            "move"
        } else {
            let [_, _, w, h] = d.mark.rect;
            if d.mark.line() && w + h == 0. || d.mark.samples.is_empty() && w.min(h) < 0.001 {
                return true;
            }
            if d.mark.kind == "text" {
                self.caption(d.index, Arc::unwrap_or_clone(d.mark));
                return true;
            }
            if let Some(mark) = Arc::get_mut(&mut d.mark) {
                mark.samples.shrink_to_fit()
            }
            "add"
        };
        self.push(Operation {
            kind,
            index: d.index,
            mark: Some(d.mark),
            delta: d.delta,
        })
    }
    fn finish_text(&mut self, cancel: bool) -> bool {
        let Some(mut c) = self.caption.take() else {
            return true;
        };
        if cancel || c.input.field.text().trim().is_empty() {
            return true;
        }
        c.mark.text = c.input.field.text().into();
        let kind = if c.mark.id.is_empty() {
            "add"
        } else {
            "replace"
        };
        if !self.push(Operation {
            kind,
            index: c.index,
            mark: Some(Arc::new(c.mark.clone())),
            delta: (0., 0.),
        }) {
            self.caption = Some(c);
            return false;
        }
        self.submitted = Some((self.seq + self.queue.len() as u64, c));
        true
    }
}

impl App {
    pub(in crate::app::plugins::code) fn finish_ink_inputs(
        &mut self,
        affects: impl Fn(DocumentId) -> bool,
    ) -> bool {
        let ids: Vec<DocumentId> = self
            .views()
            .map(|v| {
                v.mounts
                    .iter()
                    .filter(|m| {
                        m.edit
                            .as_ref()
                            .is_some_and(|e| e.drag.is_some() || e.caption.is_some())
                            && affects(m.doc)
                    })
                    .map(|m| m.doc)
                    .collect()
            })
            .unwrap_or_default();
        for id in ids {
            self.ink_move(id, true);
            if !self.finish_caption(id, false) {
                return false;
            }
        }
        true
    }
    fn ink_mut(&mut self, view: u64) -> Option<&mut EditorState> {
        self.views_mut()?
            .mounts
            .iter_mut()
            .find(|m| m.view == view)?
            .edit
            .as_deref_mut()
    }
    fn caption_mount(&self, doc: DocumentId) -> Option<u64> {
        self.views()?
            .mounts
            .iter()
            .find(|m| m.doc == doc && m.edit.as_ref().is_some_and(|e| e.caption.is_some()))
            .map(|m| m.view)
    }
    pub(in crate::app::plugins) fn ink_typing(&self, doc: DocumentId) -> bool {
        self.caption_mount(doc).is_some()
            && self.plugin_page(doc).is_some_and(|p| p.focus.is_none())
    }
    pub(in crate::app::plugins) fn ink_input_ref(
        &self,
        doc: DocumentId,
    ) -> Option<&pages::PageField> {
        let view = self.caption_mount(doc)?;
        Some(
            &self
                .views()?
                .mounts
                .iter()
                .find(|m| m.view == view)?
                .edit
                .as_ref()?
                .caption
                .as_ref()?
                .input,
        )
    }
    pub(in crate::app::plugins) fn ink_input_identity(&self, doc: DocumentId) -> Option<u64> {
        self.ink_input_ref(doc).map(|input| input.instance)
    }
    pub(in crate::app::plugins) fn ink_input(
        &mut self,
        doc: DocumentId,
    ) -> Option<&mut pages::PageField> {
        let view = self.caption_mount(doc)?;
        Some(&mut self.ink_mut(view)?.caption.as_mut()?.input)
    }
    pub(super) fn focus_caption(&mut self, doc: DocumentId) {
        if let Some(p) = self.plugins.as_mut() {
            if let Some(page) = p.pages.get_mut(doc) {
                page.focus = None;
            }
            p.pages.typing = Some(doc)
        }
        self.set_focus(Focus::PageField);
        self.reset_blink();
    }
    /// 只有批注和持久化控件均已确认时，文件页面才恢复为未修改状态。
    pub(super) fn sync_ink(&mut self, doc: DocumentId, version: u64, dirty: bool) {
        let Some(page) = self
            .plugin_page_mut(doc)
            .filter(|p| !p.detached() && p.file.is_some())
        else {
            return;
        };
        if matches!(page.editing, pages::Editing::Inactive) {
            page.editing = pages::Editing::Active(None);
        }
        let fields_dirty = page.fields_dirty;
        let pending = self.page_request_pending(doc);
        let Some(d) = self.editor.document_mut(doc) else {
            return;
        };
        d.revision = d.revision.max(version);
        if dirty {
            self.mark_page_unsaved(doc);
        } else if !fields_dirty && !pending && version == d.revision {
            d.history.mark_saved();
        }
    }
    fn changed_ink(&mut self, view: u64, ok: bool) {
        if let Some(v) = self.views_mut() {
            v.ink.invalidate(view)
        }
        let Some(m) = self
            .views()
            .and_then(|v| v.mounts.iter().find(|m| m.view == view))
        else {
            return;
        };
        let Some(e) = m.edit.as_ref() else { return };
        let doc = m.doc;
        let dirty = e.pending() || e.history.dirty;
        self.sync_ink(doc, e.history.version, dirty);
        if dirty && let Some(page) = self.plugin_page_mut(doc) {
            page.local_revision += 1;
        }
        if !ok {
            self.notify(NoticeKind::Error, t!("plugin-ink-full"))
        }
        self.request_redraw()
    }
    pub(in crate::app::plugins) fn finish_caption(
        &mut self,
        doc: DocumentId,
        cancel: bool,
    ) -> bool {
        let Some(view) = self.caption_mount(doc) else {
            return true;
        };
        if !cancel && !self.ime.field_preedit.is_empty() && self.composing_page() == Some(doc) {
            return false;
        }
        let ok = self.ink_mut(view).is_some_and(|e| e.finish_text(cancel));
        if ok
            && self.focus == Focus::PageField
            && self.keyboard_page() == Some(doc)
            && self.plugin_page(doc).is_some_and(|p| p.focus.is_none())
        {
            self.leave_page_field(doc)
        }
        self.changed_ink(view, ok);
        ok
    }

    pub(super) fn press_ink(&mut self, view: u64, doc: DocumentId, count: u8) -> bool {
        let pos = self.pointer.mouse;
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == view) else {
            return false;
        };
        let Some(book) = m.book.as_ref() else {
            return false;
        };
        let Some(e) = m.edit.as_mut() else {
            return false;
        };
        v.focus = Some(view);
        v.drag = None;
        e.bar.focus = None;
        e.bar.confirm = None;
        if e.caption.is_some() {
            self.focus_caption(doc);
            return true;
        }
        if e.revert.is_some() || e.uncertain || e.bar.locked || e.submitted.is_some() {
            return true;
        }
        let i = m.port.first(book, pos.1);
        let area = m.port.rect(book, i);
        let page = book.pages[i];
        let s = m.port.scale;
        let point = (f64::from(pos.0 - area.x) / s, f64::from(pos.1 - area.y) / s);
        if !area.contains(pos.0, pos.1) {
            return true;
        }
        let tool = &e.bar.tools[e.bar.active];
        let moving = tool.kind == "select";
        let erase = tool.kind == "eraser";
        let resize = e.selected.take().and_then(|(index, mark)| {
            if !moving || index != i || !matches!(mark.kind, "rectangle" | "ellipse" | "text") {
                return None;
            }
            let [x, y, w, h] = mark.rect;
            for dx in [0., w] {
                for dy in [0., h] {
                    if (point.0 - x - dx).abs().max((point.1 - y - dy).abs()) * s <= 7. {
                        return Some((mark, (x + w - dx, y + h - dy)));
                    }
                }
            }
            None
        });
        let anchor = resize.as_ref().map(|(_, a)| *a);
        let mark = if let Some((mark, _)) = resize {
            e.selected = Some((i, mark.clone()));
            mark
        } else if moving || erase {
            let Some(mark) = e
                .layers
                .get(&i)
                .and_then(|l| l.hit(page.height, point, 4. / s))
            else {
                return erase;
            };
            if e.queue
                .iter()
                .any(|op| op.mark.as_ref().is_some_and(|m| m.id == mark.id))
            {
                return true;
            }
            if moving
                && count == 2
                && mark.kind == "text"
                && e.bar.tools.iter().any(|t| t.kind == "text")
            {
                e.caption(i, (*mark).clone());
                self.focus_caption(doc);
                self.changed_ink(view, true);
                return true;
            }
            e.selected = Some((i, mark.clone()));
            mark
        } else {
            let mut mark = tool.mark();
            if mark.stroke() {
                mark.samples.reserve_exact(4096)
            }
            Arc::new(mark)
        };
        let mut drag = DragInk {
            resize: anchor,
            index: i,
            mark,
            delta: (0., 0.),
            moving,
            erase,
            origin: point,
            page,
            area,
            scale: s,
            pressure: tool.pressure,
        };
        if anchor.is_none() {
            drag.sample(pos, v.pressure, false)
        }
        e.drag = Some(drag);
        m.text.selection = None;
        m.port.link = None;
        self.pointer.drag = Drag::PageText { doc, code: None };
        self.changed_ink(view, true);
        true
    }
    pub(super) fn ink_move(&mut self, doc: DocumentId, release: bool) -> bool {
        let pos = self.pointer.mouse;
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some(m) = v
            .mounts
            .iter_mut()
            .find(|m| m.doc == doc && m.edit.as_ref().is_some_and(|e| e.drag.is_some()))
        else {
            return false;
        };
        let Some(e) = m.edit.as_mut() else {
            return false;
        };
        let Some(mut d) = e.drag.take() else {
            return false;
        };
        d.sample(pos, v.pressure, release);
        if !release {
            e.drag = Some(d);
            self.request_redraw();
            return true;
        }
        let ok = e.finish(d);
        if !ok {
            e.rejected += 1
        }
        let typing = e.caption.is_some();
        let view = m.view;
        if typing {
            self.focus_caption(doc)
        }
        self.changed_ink(view, ok);
        true
    }
    pub(in crate::app) fn touch_ink(&mut self, p: Option<f64>) -> bool {
        let pos = self.pointer.mouse;
        let doc = self
            .page_at(pos.0, pos.1)
            .or_else(|| self.docked_page_at(pos.0, pos.1));
        let view = doc.and_then(|doc| self.under(doc, pos));
        if self.canvas_takes_touch() {
            return true;
        }
        let Some(v) = self.views_mut() else {
            return false;
        };
        v.pressure = p.filter(|v| v.is_finite()).map(|v| v.clamp(0., 1.));
        v.mounts.iter().any(|m| {
            Some(m.view) == view
                && m.edit.as_ref().is_some_and(|e| {
                    e.bar.tools[e.bar.active].kind != "select" || e.selected.is_some()
                })
        })
    }
    pub(in crate::app) fn cancel_ink(&mut self) {
        let Some(m) = self.views_mut().and_then(|v| {
            v.mounts
                .iter_mut()
                .find(|m| m.edit.as_ref().is_some_and(|e| e.drag.is_some()))
        }) else {
            return;
        };
        let view = m.view;
        if let Some(e) = &mut m.edit {
            e.drag = None
        }
        self.changed_ink(view, true)
    }

    pub(in crate::app) fn ink_history(&mut self, redo: bool) -> bool {
        let Some(doc) = self.keyboard_page() else {
            return false;
        };
        let Some(view) = self.active_view(doc) else {
            return false;
        };
        self.ink_step(view, redo)
    }

    /// 撤销或重做视图 `view` 中的一步批注，视图没有批注会话时返回 `false`。
    fn ink_step(&mut self, view: u64, redo: bool) -> bool {
        let Some(e) = self.ink_mut(view) else {
            return false;
        };
        if e.drag.take().is_some() {
            self.changed_ink(view, true);
            return true;
        }
        e.bar.confirm = None;
        if !e.uncertain
            && e.revert.is_none()
            && (if redo {
                e.history.redo
            } else {
                e.history.undo || !e.queue.is_empty()
            })
        {
            let ok = e.push(Operation {
                kind: if redo { "redo" } else { "undo" },
                index: 0,
                mark: None,
                delta: (0., 0.),
            });
            self.changed_ink(view, ok)
        }
        true
    }

    pub(in crate::app) fn confirm_revert(&mut self, doc: DocumentId, view: u64, nonce: u64) {
        if self
            .ink_mut(view)
            .is_some_and(|e| e.bar.confirm == Some(nonce))
        {
            self.ink_button(doc, view, Button::Revert, None)
        }
    }

    pub(in crate::app) fn set_ink_colour(&mut self, view: u64, tool: usize, [r, g, b, a]: [u8; 4]) {
        let Some(e) = self.ink_mut(view) else { return };
        if let Some(t) = Arc::make_mut(&mut e.bar.tools).get_mut(tool) {
            t.rgb = u32::from_be_bytes([0, r, g, b]);
            t.opacity = (f64::from(a) / 255.).to_bits();
        }
    }

    pub(in crate::app) fn ink_button(
        &mut self,
        doc: DocumentId,
        view: u64,
        b: Button,
        anchor: Option<Rect>,
    ) {
        let zoom = match b {
            Button::ZoomOut => Some(Some(false)),
            Button::ZoomReset => Some(None),
            Button::ZoomIn => Some(Some(true)),
            _ => None,
        };
        if let Some(up) = zoom {
            self.zoom_view(view, up, None);
            return;
        }
        if self.page_request_pending(doc) && matches!(b, Button::Save | Button::Revert) {
            return;
        }
        if !self.finish_caption(doc, false) {
            return;
        }
        let Some(v) = self.views_mut() else { return };
        let Some(m) = v
            .mounts
            .iter_mut()
            .find(|m| m.doc == doc && m.view == view && m.shown && !m.failed)
        else {
            return;
        };
        let Some(e) = &mut m.edit else { return };
        if !e.bar.enabled(b) || e.revert.is_some() {
            return;
        }
        v.focus = Some(view);
        if b != Button::Revert {
            e.bar.confirm = None;
        }
        if b == Button::Colour
            && let Some(rect) = anchor
        {
            let index = e.bar.active;
            let tool = &e.bar.tools[index];
            let [_, r, g, b] = tool.rgb.to_be_bytes();
            let a = (f64::from_bits(tool.opacity) * 255.).round() as u8;
            self.open_ink_picker(doc, rect, (view, index), [r, g, b, a]);
            return;
        }
        match b {
            Button::Undo | Button::Redo => {
                self.ink_step(view, b == Button::Redo);
            }
            Button::Save => self.save_page(doc, None, None),
            Button::Revert if e.bar.confirm.is_some() => {
                e.bar.confirm = None;
                e.revert = Some(serial());
            }
            Button::Revert => {
                let nonce = serial();
                e.bar.confirm = Some(nonce);
                self.notify_optional(
                    NoticeKind::Warning,
                    t!("plugin-ink-confirm"),
                    None,
                    Some(NoticeAction::RevertAnnotations(doc, view, nonce)),
                );
            }
            _ => e.change(b),
        }
        self.request_redraw()
    }
    pub(super) fn ink_key(&mut self, doc: DocumentId, view: u64, key: &Key, back: bool) -> bool {
        let Some(e) = self.ink_mut(view) else {
            return false;
        };
        if matches!(
            key,
            Key::Named(NamedKey::Tab | NamedKey::ArrowLeft | NamedKey::ArrowRight)
        ) {
            let tab = matches!(key, Key::Named(NamedKey::Tab));
            if !tab && e.bar.focus.is_none() {
                return false;
            }
            let count = e.bar.buttons().count();
            let reverse = back || matches!(key, Key::Named(NamedKey::ArrowLeft));
            let start = e
                .bar
                .focus
                .unwrap_or(if reverse { count } else { count - 1 });
            let next = (1..=count)
                .map(|d| {
                    if reverse {
                        (start + count - d) % count
                    } else {
                        (start + d) % count
                    }
                })
                .find(|&i| e.bar.buttons().nth(i).is_some_and(|b| e.bar.enabled(b)));
            if tab
                && e.bar
                    .focus
                    .is_some_and(|i| next.is_some_and(|n| if reverse { n >= i } else { n <= i }))
            {
                e.bar.focus = None;
                return false;
            }
            e.bar.focus = next;
        } else if matches!(key, Key::Named(NamedKey::Enter | NamedKey::Space))
            || *key == Key::Character(" ".into())
        {
            let Some(b) = e.bar.focus.and_then(|at| e.bar.buttons().nth(at)) else {
                return false;
            };
            self.ink_button(doc, view, b, None);
        } else if matches!(key, Key::Named(NamedKey::Escape)) {
            e.bar.focus = None;
            e.bar.confirm = None;
            e.selected = None;
            if e.drag.take().is_none() {
                return false;
            }
            self.changed_ink(view, true);
        } else if matches!(key, Key::Named(NamedKey::Delete | NamedKey::Backspace))
            && !e.uncertain
            && e.revert.is_none()
        {
            e.bar.confirm = None;
            let Some((index, m)) = e.selected.take() else {
                return false;
            };
            let ok = e.push(Operation {
                kind: "remove",
                index,
                mark: Some(m),
                delta: (0., 0.),
            });
            self.changed_ink(view, ok);
        } else {
            return false;
        }
        self.request_redraw();
        true
    }
}
