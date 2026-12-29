//! 指针只在本机命中文字与链接，按下和松开命中同一链接才允许导航。

use super::*;
use text::{Link, Selection};
use winit::keyboard::{Key, NamedKey};

pub(super) struct Gesture {
    pub(super) view: u64,
    snapshot: u64,
    start: (f32, f32),
    extending: bool,
    link: Option<(usize, usize, Link)>,
    pub(super) moved: bool,
    pub(super) count: u8,
}

impl Mount {
    /// 将指针位置换算为页号和页内坐标。
    pub(super) fn point(&self, (x, y): (f32, f32)) -> Option<(usize, f32, f32)> {
        let book = self.book.as_ref()?;
        let i = self.port.first(book, y);
        let rect = self.port.rect(book, i);
        let s = self.port.scale as f32;
        Some((i, (x - rect.x) / s, (y - rect.y) / s))
    }

    fn link(&self, layers: &text::Layers, pos: (f32, f32)) -> Option<(usize, usize, Link)> {
        if !self.book.as_ref()?.links {
            return None;
        }
        let (i, x, y) = self.point(pos)?;
        let (at, (_, link)) = layers
            .get(self, i)?
            .links
            .iter()
            .enumerate()
            .find(|(_, (r, _))| r.contains(x, y))?;
        Some((i, at, link.clone()))
    }

    pub(super) fn select(
        &mut self,
        layers: &text::Layers,
        pos: (f32, f32),
        count: u8,
        extend: bool,
    ) {
        if !self.book.as_ref().is_some_and(|b| b.text) {
            return;
        }
        let Some((i, x, y)) = self.point(pos) else {
            return;
        };
        let Some(l) = layers.get(self, i) else {
            self.text.urgent = Some(i);
            return;
        };
        let Some(g) = l.nearest(x, y) else { return };
        let r = g.bounds;
        let after = if g.vertical {
            y > r.y + r.h / 2.
        } else {
            x > r.x + r.w / 2.
        };
        let caret = if after != g.reverse { g.end } else { g.start };
        let (a, b) = if count == 2 {
            let line = ropey::Rope::from_str(&l.raw);
            let (a, b) = winc_core::movement::word_at(&line, g.start);
            let mut a = a.min(g.start);
            let mut b = b.max(g.end);
            if let Some(first) = l.glyphs.get(l.glyphs.partition_point(|c| c.end <= a)) {
                a = a.min(first.start);
            }
            if let Some(last) = l.glyphs.get(l.glyphs.partition_point(|c| c.end < b))
                && last.start < b
            {
                b = b.max(last.end)
            }
            (a, b)
        } else if count >= 3 {
            let at = l.glyphs.partition_point(|c| c.start < g.start);
            let a = l.glyphs[..at]
                .iter()
                .rev()
                .take_while(|c| c.line == g.line)
                .last()
                .unwrap_or(g);
            let b = l.glyphs[at..]
                .iter()
                .take_while(|c| c.line == g.line)
                .last()
                .unwrap_or(g);
            (a.start, b.end)
        } else {
            (caret, caret)
        };
        let anchor = self
            .text
            .selection
            .filter(|_| extend)
            .map_or((i, a), |s| s.0);
        self.text.selection = Some((anchor, (i, b)));
        self.text.urgent = None;
        self.text.epoch = serial();
    }

    fn extend_selection(&mut self, layers: &text::Layers, forward: bool) {
        let Some(book) = &self.book else { return };
        let home = self.port.first(book, self.port.clip.y);
        let (anchor, (mut i, mut n)) = self.text.selection.unwrap_or(((home, 0), (home, 0)));
        let Some(l) = layers.get(self, i) else {
            self.text.urgent = Some(i);
            return;
        };
        n = n.min(l.count());
        let line = ropey::Rope::from_str(&l.raw);
        if forward && n < l.count() {
            n = winc_core::movement::next_grapheme(&line, n);
        } else if !forward && n > 0 {
            n = winc_core::movement::prev_grapheme(&line, n);
        } else if forward && i + 1 < book.pages.len() {
            i += 1;
            n = 0;
        } else if !forward && i > 0 {
            i -= 1;
            n = usize::MAX;
        } else {
            return;
        }
        self.text.selection = Some((anchor, (i, n)));
        self.text.epoch = serial();
        if let Some(l) = layers.get(self, i) {
            let at = l.glyphs.partition_point(|g| g.end <= n);
            if let Some(g) = l.glyphs.get(at).or_else(|| l.glyphs.last()) {
                let r = self.port.rect(book, i);
                let (x, y) = (g.bounds.x, g.bounds.y);
                let s = self.port.scale as f32;
                if !self.port.clip.contains(r.x + x * s, r.y + y * s) {
                    self.port.jump = Some((i, x, y))
                }
            }
        } else {
            self.text.urgent = Some(i);
            self.port.jump = Some((i, 0., 0.));
        }
    }

    fn focus_link(&mut self, layers: &text::Layers, back: bool) -> bool {
        let Some(book) = &self.book else { return false };
        let current = self.port.link.as_ref().map(|(i, n, _)| (*i, *n));
        let mut next = None;
        let mut first = None;
        for &i in &self.port.visible {
            let Some(l) = layers.get(self, i) else {
                continue;
            };
            let page = self.port.rect(book, i);
            let s = self.port.scale as f32;
            for (n, (r, link)) in l.links.iter().enumerate() {
                let hit = Rect::new(page.x + r.x * s, page.y + r.y * s, r.w * s, r.h * s)
                    .intersect(self.port.clip);
                if hit.w <= 0. || hit.h <= 0. {
                    continue;
                }
                if back || first.is_none() {
                    first = Some((i, n, link.clone()))
                }
                if current.is_none_or(|p| if back { (i, n) < p } else { (i, n) > p })
                    && (back || next.is_none())
                {
                    next = Some((i, n, link.clone()));
                }
            }
        }
        self.port.link = next.or(first);
        self.port.link.is_some()
    }

    fn copy_cached(&self, layers: &text::Layers, (a, b): Selection) -> Option<String> {
        if b.0 - a.0 >= 32 {
            return None;
        }
        let mut result = String::new();
        for i in a.0..=b.0 {
            let part = layers.get(self, i)?.slice(i, (a, b))?;
            if i != a.0 {
                result.push('\n')
            }
            if result.len() + part.len() > 64 << 10 {
                return None;
            }
            result.push_str(part);
        }
        Some(result)
    }
}

impl App {
    pub(super) fn active_view(&self, doc: DocumentId) -> Option<u64> {
        let views = self.views()?;
        let page = self.plugin_page(doc)?;
        views
            .mounts
            .iter()
            .find(|m| {
                m.doc == doc
                    && m.port.shown
                    && m.matches(page)
                    && (m.spec.height.is_none()
                        || views.focus == Some(m.view)
                            && page.focus.is_none()
                            && page.view.selection.is_none())
            })
            .map(|m| m.view)
    }

    pub(super) fn under(&self, doc: DocumentId, point: (f32, f32)) -> Option<u64> {
        let page = self.plugin_page(doc)?;
        let PageState::Ready(tree) = &page.state else {
            return None;
        };
        self.views()?
            .mounts
            .iter()
            .find(|m| {
                m.doc == doc
                    && m.port.shown
                    && m.port.clip.contains(point.0, point.1)
                    && m.port.fallback.is_none()
                    && m.matches(page)
                    && tree.visible(&m.id, &page.view).is_some()
            })
            .map(|m| m.view)
    }

    /// 指针所指的位置是链接或正文。
    pub(in crate::app) fn document_hover(&self) -> Option<bool> {
        let v = self.views()?;
        let pos = self.pointer.mouse;
        let doc = self
            .page_at(pos.0, pos.1)
            .or_else(|| self.docked_page_at(pos.0, pos.1))?;
        let view = self.under(doc, pos)?;
        let m = v.mounts.iter().find(|m| m.view == view)?;
        if m.link(&v.layers, pos).is_some() {
            return Some(true);
        }
        let (i, x, y) = m.point(pos)?;
        if self.jump_modifier() && m.live.is_some() && m.book.as_ref().is_some_and(|b| b.mapped) {
            return Some(true);
        }
        v.layers
            .get(m, i)?
            .nearest(x, y)?
            .bounds
            .contains(x, y)
            .then_some(false)
    }

    fn jump_modifier(&self) -> bool {
        if cfg!(target_os = "macos") {
            self.pointer.modifiers.super_key()
        } else {
            self.pointer.modifiers.control_key()
        }
    }

    /// 在普通页面文字之前定位视口内的文字。
    pub(in crate::app) fn press_document(&mut self, doc: DocumentId) -> bool {
        let pos = self.pointer.mouse;
        let Some(view) = self.under(doc, pos) else {
            if let Some(v) = self.views_mut() {
                v.focus = None;
                v.drag = None
            }
            return false;
        };
        if self.ink_typing(doc) {
            if self
                .ink_input(doc)
                .is_some_and(|i| i.field.view.area.contains(pos.0, pos.1))
            {
                self.click_field(pos.0, pos.1);
                return true;
            }
            if !self.finish_caption(doc, false) {
                return true;
            }
        }
        let shift = self.pointer.modifiers.shift_key();
        let count = if shift {
            1
        } else {
            self.click_count(pos.0, pos.1)
        };
        if self.focus == Focus::PageField
            && let Some(old) = self.keyboard_page()
        {
            self.leave_page_field(old)
        }
        self.set_focus(self.page_home_focus(doc));
        if let Some(page) = self.plugin_page_mut(doc) {
            page.focus = None;
            page.view.selection = None
        }
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == view) else {
            return false;
        };
        if m.edit.is_some() && self.press_ink(view, doc, count) {
            return true;
        }
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == view) else {
            return false;
        };
        v.focus = Some(view);
        v.drag = Some(Gesture {
            view,
            snapshot: m.snapshot,
            start: pos,
            extending: shift,
            link: if count == 1 && !shift {
                m.link(&v.layers, pos)
            } else {
                None
            },
            moved: false,
            count,
        });
        m.port.link = None;
        if !shift {
            m.text.selection = None
        }
        m.select(&v.layers, pos, count, shift);
        self.pointer.drag = Drag::PageText { doc, code: None };
        self.request_redraw();
        true
    }

    /// 拖选时在视口边缘连续滚动。
    pub(in crate::app) fn drag_document(&mut self, doc: DocumentId) -> bool {
        if self.ink_move(doc, false) {
            return true;
        }
        let pos = self.pointer.mouse;
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some(d) = &mut v.drag else { return false };
        let Some(m) = v
            .mounts
            .iter_mut()
            .find(|m| m.view == d.view && m.doc == doc && m.shown)
        else {
            return false;
        };
        d.moved |= (d.start.0 - pos.0).hypot(d.start.1 - pos.1) > 3.;
        if !d.moved {
            return true;
        }
        let clip = m.port.clip;
        let y = pos.1.clamp(clip.y, clip.bottom());
        let delta = (pos.1 - y).clamp(-32., 32.);
        let next = (m.port.y as f32 + delta).clamp(0., m.port.max);
        let scroll = next != m.port.y as f32;
        m.port.y = f64::from(next);
        m.select(&v.layers, (pos.0, y), 1, true);
        let (id, max) = (m.id.clone(), m.port.max);
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.set_offset(&id, next, max, false)
        }
        self.pointer.drag_scrolled_at = scroll.then(Instant::now);
        self.request_redraw();
        true
    }

    /// 内部位置直接滚动，外部地址须从提示条确认。
    pub(in crate::app) fn release_document(&mut self, doc: DocumentId) {
        if self.ink_move(doc, true) {
            return;
        }
        let pos = self.pointer.mouse;
        let Some(d) = self.views_mut().and_then(|v| v.drag.take()) else {
            return;
        };
        if d.moved
            || (d.start.0 - pos.0).hypot(d.start.1 - pos.1) > 3.
            || d.count != 1
            || self.under(doc, pos) != Some(d.view)
            || !self.page_visible(doc)
        {
            return;
        }
        let shift = self.pointer.modifiers.shift_key();
        let primary = self.jump_modifier();
        let Some(v) = self.views_mut() else { return };
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == d.view) else {
            return;
        };
        if m.snapshot != d.snapshot {
            return;
        }
        if d.link.is_none() && !d.extending && !shift {
            if primary && m.jump_at(pos) {
                let plugin = m.plugin.clone();
                self.code_interacted(&plugin);
            }
            return;
        }
        let Some((_, _, link)) = d
            .link
            .filter(|l| m.link(&v.layers, pos).as_ref() == Some(l))
        else {
            return;
        };
        if let Some(point) = m.point(pos) {
            self.follow_document_link(d.view, link, point);
        }
    }

    fn follow_document_link(&mut self, view: u64, link: Link, (index, x, y): (usize, f32, f32)) {
        match link {
            Link::Id(id) => {
                let Some(m) = self
                    .views()
                    .and_then(|v| v.mounts.iter().find(|m| m.view == view))
                else {
                    return;
                };
                let position = Json::object([
                    ("view", number(view)),
                    ("snapshot", number(m.snapshot)),
                    (
                        "position",
                        Json::object([
                            ("index", number(index as u64)),
                            ("x", Json::Number(x.into())),
                            ("y", Json::Number(y.into())),
                        ]),
                    ),
                ]);
                self.send_page_event(m.doc, PageEvent::ViewClick(id.to_string(), position));
            }
            Link::Page(i, x, y) => {
                if let Some(m) = self
                    .views_mut()
                    .and_then(|v| v.mounts.iter_mut().find(|m| m.view == view))
                {
                    m.port.jump = Some((i, x, y));
                }
            }
            Link::Url(url) => self.notify_with(
                NoticeKind::Info,
                t!("plugin-view-url", url = &*url),
                NoticeAction::OpenUrl(url.to_string()),
            ),
        }
        self.request_redraw();
    }

    /// 当前选区的标识只在内容或逻辑端点变化时更新。
    pub(in crate::app) fn document_selection(&self, doc: DocumentId) -> Option<u64> {
        let view = self.active_view(doc)?;
        let m = self.views()?.mounts.iter().find(|m| m.view == view)?;
        m.range().map(|_| m.text.epoch)
    }

    /// 对辅助功能只公开已完整缓存的文字。
    pub(in crate::app) fn document_selected(&self, doc: DocumentId) -> Option<String> {
        let view = self.active_view(doc)?;
        let v = self.views()?;
        let m = v.mounts.iter().find(|m| m.view == view)?;
        m.copy_cached(&v.layers, m.range()?)
    }

    /// 全选覆盖逻辑文档，未缓存的复制操作持有本次剪贴板凭据。
    pub(in crate::app) fn document_text_action(&mut self, doc: DocumentId, all: bool) -> bool {
        let Some(view) = self.active_view(doc) else {
            return false;
        };
        if !all && let Some(text) = self.document_selected(doc) {
            self.set_clipboard(text, false);
            return true;
        }
        let ticket = if !all && self.document_selection(doc).is_some() {
            self.clipboard.image_ticket().at()
        } else {
            0
        };
        let Some(m) = self
            .views_mut()
            .and_then(|v| v.mounts.iter_mut().find(|m| m.view == view))
        else {
            return false;
        };
        if let Some(book) = m.book.as_ref().filter(|b| b.text) {
            if all {
                m.text.selection = Some(((0, 0), (book.pages.len() - 1, usize::MAX)));
                m.text.epoch = serial();
            } else if let Some(range) = m.range() {
                m.text.copy = Some(text::CopyJob {
                    ticket,
                    range,
                    index: range.0.0,
                    result: String::new(),
                });
            }
            self.request_redraw();
        }
        true
    }

    /// 按宽度适配为基准，以指针或视口中心为缩放锚点。
    pub(in crate::app) fn document_zoom(&mut self, up: Option<bool>, pinch: Option<f32>) -> bool {
        if !matches!(
            self.focus,
            Focus::Editor
                | Focus::SidebarPage
                | Focus::PanelPage
                | Focus::DockPage
                | Focus::SectionPage(_)
                | Focus::Search
        ) && pinch.is_none()
        {
            return false;
        }
        let pos = self.pointer.mouse;
        let Some(doc) = pinch
            .and_then(|_| self.page_at(pos.0, pos.1))
            .or_else(|| self.keyboard_page())
        else {
            return false;
        };
        let view = if pinch.is_some() {
            self.under(doc, pos)
        } else {
            self.active_view(doc)
        };
        view.is_some_and(|view| self.zoom_view(view, up, pinch))
    }

    /// 缩放视图 `view` 并显示缩放比例：`pinch` 按比例连续缩放，`up` 切换一档，两者都没有时还原。
    pub(super) fn zoom_view(&mut self, view: u64, up: Option<bool>, pinch: Option<f32>) -> bool {
        let pos = self.pointer.mouse;
        let Some(m) = self
            .views_mut()
            .and_then(|v| v.mounts.iter_mut().find(|m| m.view == view))
        else {
            return false;
        };
        let Some(book) = &m.book else { return true };
        let p = &mut m.port;
        let mut steps = book.zooms().iter().map(|&z| f64::from(z));
        let (min, max) = book.zoom_range();
        p.zoom = match (pinch, up) {
            (Some(delta), _) if delta.is_finite() => {
                (p.zoom * (1. + f64::from(delta))).clamp(min, max)
            }
            (Some(_), _) => return true,
            (_, Some(true)) => steps.find(|&z| z > p.zoom).unwrap_or(max),
            (_, Some(false)) => steps.rev().find(|&z| z < p.zoom).unwrap_or(min),
            _ => 1.,
        };
        let point = Some(if pinch.is_some() {
            (pos.0 - p.area.x, pos.1 - p.area.y)
        } else {
            (p.area.w / 2., p.area.h / 2.)
        });
        p.resize(book, p.area, point);
        p.settle = Some(Instant::now() + Duration::from_millis(80));
        let percent = annotations::percent(p.zoom);
        let (doc, id, y, max) = (m.doc, m.id.clone(), p.y as f32, p.max);
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.set_offset(&id, y, max, false)
        }
        self.flash(t!("plugin-view-zoom", zoom = percent));
        self.request_redraw();
        true
    }

    /// 只平移指针下的视口。
    pub(in crate::app) fn pan_document(&mut self, doc: DocumentId, pos: (f32, f32), dx: f32) {
        if dx == 0. {
            return;
        }
        if let Some(view) = self.under(doc, pos)
            && let Some(m) = self
                .views_mut()
                .and_then(|v| v.mounts.iter_mut().find(|m| m.view == view))
            && let Some(book) = &m.book
        {
            m.port.pan(book, -dx);
        }
    }

    /// 文档获得焦点时优先处理导航键。
    pub(in crate::app) fn document_key(&mut self, doc: DocumentId, key: &Key) -> bool {
        if matches!(key, Key::Named(NamedKey::Tab))
            && self.active_view(doc).is_none()
            && self.plugin_page(doc).is_some_and(|p| p.focus.is_none())
            && let Some(v) = self.views_mut()
            && let Some(m) = v
                .mounts
                .iter()
                .find(|m| m.doc == doc && m.port.shown && m.edit.is_some() && !m.failed)
        {
            v.focus = Some(m.view)
        }
        let Some(view) = self.active_view(doc) else {
            return false;
        };
        if matches!(key, Key::Named(NamedKey::Escape)) && self.bars.find.open {
            self.close_search();
            return true;
        }
        let back = self.pointer.modifiers.shift_key();
        if self.ink_key(doc, view, key, back) {
            return true;
        }
        let Some(v) = self.views_mut() else {
            return false;
        };
        let Some(m) = v.mounts.iter_mut().find(|m| m.view == view) else {
            return false;
        };
        if matches!(key, Key::Named(NamedKey::Tab)) && m.spec.height.is_none() {
            if !m.focus_link(&v.layers, back) {
                return false;
            }
            self.request_redraw();
            return true;
        }
        if matches!(key, Key::Named(NamedKey::Enter))
            && let Some((i, n, link)) = &m.port.link
            && m.port.visible.contains(i)
            && let Some((rect, target)) = v.layers.get(m, *i).and_then(|l| l.links.get(*n))
            && target == link
        {
            let point = (*i, rect.x + rect.w / 2., rect.y + rect.h / 2.);
            let link = link.clone();
            self.follow_document_link(view, link, point);
            return true;
        }
        m.port.link = None;
        if back
            && matches!(key, Key::Named(NamedKey::ArrowLeft | NamedKey::ArrowRight))
            && m.book.as_ref().is_some_and(|b| b.text)
        {
            m.extend_selection(&v.layers, matches!(key, Key::Named(NamedKey::ArrowRight)));
            self.request_redraw();
            return true;
        }
        let Some(book) = &m.book else { return false };
        let p = &mut m.port;
        let page = (p.area.h - 96.).max(48.);
        let dy = match key {
            Key::Named(NamedKey::ArrowUp) => -48.,
            Key::Named(NamedKey::ArrowDown) => 48.,
            Key::Named(NamedKey::ArrowLeft) => {
                p.pan(book, -48.);
                0.
            }
            Key::Named(NamedKey::ArrowRight) => {
                p.pan(book, 48.);
                0.
            }
            Key::Named(NamedKey::PageUp) => -page,
            Key::Named(NamedKey::PageDown) => page,
            Key::Named(NamedKey::Home) => -p.max,
            Key::Named(NamedKey::End) => p.max,
            Key::Named(NamedKey::Escape) => {
                m.text.selection = None;
                0.
            }
            k if matches!(k, Key::Named(NamedKey::Space)) || *k == Key::Character(" ".into()) => {
                if back {
                    -page
                } else {
                    page
                }
            }
            _ => return false,
        };
        let (id, y, max) = (m.id.clone(), (p.y as f32 + dy).clamp(0., p.max), p.max);
        if let Some(page) = self.plugin_page_mut(doc) {
            page.view.set_offset(&id, y, max, false)
        }
        self.request_redraw();
        true
    }

    /// 编辑区右上角的查找条让开文档视图工具栏时的上沿。查找条未打开或其下没有铺满页面的文档视图
    /// 时返回 `None`。
    pub(in crate::app) fn document_search_top(&self) -> Option<f32> {
        const GAP: f32 = 8.;
        let (bar, editor) = (self.layout.search, self.layout.editor);
        if bar.h <= 0. {
            return None;
        }
        let (doc, area) = match self.preview_page() {
            Some(doc) => (doc, self.preview_page_area()),
            None => (
                self.editor.active().filter(|d| page_input::is_page(d))?.id,
                editor,
            ),
        };
        let m = self
            .views()?
            .mounts
            .iter()
            .find(|m| m.doc == doc && !m.retired && m.spec.height.is_none())?;
        let below = area.y == editor.y && area.right() > bar.x && area.x < bar.right();
        let toolbar = m.edit.as_ref().filter(|_| below);
        Some(editor.y + toolbar.map_or(0., |e| e.bar.height(area)) + GAP)
    }

    /// 查找的是插件页面或其中的文档视图：没有可替换的文字，也没有可筛选的行。
    pub(crate) fn searches_page(&self) -> bool {
        self.document_findable() || self.editor.active().is_some_and(page_input::is_page)
    }

    /// 当前标签中的文档是否接受查找操作。
    pub(in crate::app) fn document_findable(&self) -> bool {
        self.keyboard_page()
            .and_then(|doc| self.active_view(doc))
            .and_then(|id| self.views()?.mounts.iter().find(|m| m.view == id))
            .is_some_and(|m| m.book.as_ref().is_some_and(|book| book.text))
    }
}
