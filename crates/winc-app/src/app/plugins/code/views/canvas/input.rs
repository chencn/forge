//! 画布的指针、滚轮、捏合和按键输入，按发生的顺序排队等待下一次请求。

use super::*;
use crate::app::plugins::code::editor_keys::{key_name, modifier_names};
use std::collections::VecDeque;
use winit::event::MouseButton;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// 等待发送的输入数上限。
pub(super) const EVENTS: usize = 256;
/// 画布接收的鼠标按键，序号对应按住状态中的二进制位。
const BUTTONS: [(MouseButton, &str); 3] = [
    (MouseButton::Left, "left"),
    (MouseButton::Middle, "middle"),
    (MouseButton::Right, "right"),
];

/// 一次输入的内容，按键以 [`BUTTONS`] 中的序号表示。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Event {
    Down(usize, u8),
    Move,
    Up(usize),
    Wheel(f32, f32),
    Pinch(f64),
    Key(String),
    Cancel,
}

impl Event {
    /// 将同类的连续移动、滚轮或捏合事件合并到自身（位移相加、缩放相乘并钳制防溢出）。
    fn merge(&mut self, other: &Self) -> bool {
        match (self, other) {
            (Self::Move, Self::Move) => true,
            (Self::Wheel(x, y), Self::Wheel(dx, dy)) => {
                *x += *dx;
                *y += *dy;
                true
            }
            (Self::Pinch(factor), Self::Pinch(by)) => {
                *factor = (*factor * *by).clamp(1e-4, 1e4);
                true
            }
            _ => false,
        }
    }
}

struct Entry {
    event: Event,
    at: (f32, f32),
    held: u8,
    modifiers: ModifiersState,
}

impl Entry {
    fn json(&self) -> Json {
        let round = |v: f32| Json::Number((f64::from(v) * 100.).round() / 100.);
        let button = |i: usize| ("button", string(BUTTONS[i].1));
        let (name, mut fields) = match &self.event {
            Event::Down(i, clicks) => (
                "down",
                vec![button(*i), ("clicks", number(u64::from(*clicks)))],
            ),
            Event::Move => ("move", vec![]),
            Event::Up(i) => ("up", vec![button(*i)]),
            Event::Wheel(dx, dy) => ("wheel", vec![("dx", round(*dx)), ("dy", round(*dy))]),
            Event::Pinch(factor) => ("pinch", vec![("factor", Json::Number(*factor))]),
            Event::Key(key) => ("key", vec![("key", string(key))]),
            Event::Cancel => ("cancel", vec![]),
        };
        fields.push(("type", string(name)));
        if self.event != Event::Cancel {
            fields.push(("modifiers", modifier_names(self.modifiers)));
        }
        if !matches!(self.event, Event::Cancel | Event::Key(_)) {
            fields.extend([("x", round(self.at.0)), ("y", round(self.at.1))]);
        }
        if matches!(self.event, Event::Down(..) | Event::Move | Event::Up(_)) {
            let held = (BUTTONS.iter().enumerate())
                .filter(|(i, _)| self.held & 1 << i != 0)
                .map(|(_, (_, name))| string(name));
            fields.push(("buttons", Json::Array(held.collect())));
        }
        Json::object(fields)
    }
}

/// 等待发送的输入和尚未得到应答的输入。
#[derive(Default)]
pub(super) struct Queue {
    waiting: VecDeque<Entry>,
    sent: Vec<Entry>,
    held: u8,
}

impl Queue {
    pub(super) fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// 取出等待的输入放入请求。
    pub(super) fn send(&mut self) -> Json {
        self.sent = self.waiting.drain(..).collect();
        Json::Array(self.sent.iter().map(Entry::json).collect())
    }

    pub(super) fn delivered(&mut self) {
        self.sent.clear();
    }

    /// 插件没有处理上一次请求时，把其中的输入放回队列前端，同时合并边界连续事件并守住 [`EVENTS`] 上限。
    pub(super) fn restore(&mut self) {
        for entry in self.sent.drain(..).rev() {
            if let Some(first) = self.waiting.front_mut()
                && (first.held, first.modifiers) == (entry.held, entry.modifiers)
                && first.event.merge(&entry.event)
            {
                continue;
            }
            if self.waiting.len() >= EVENTS && !matches!(entry.event, Event::Up(_) | Event::Cancel)
            {
                continue;
            }
            self.waiting.push_front(entry);
        }
    }

    /// 合并连续的同类输入，队列已满时只接受松开和中断。
    fn push(&mut self, event: Event, at: (f32, f32), modifiers: ModifiersState) -> bool {
        if let Some(last) = self.waiting.back_mut()
            && (last.held, last.modifiers) == (self.held, modifiers)
            && last.event.merge(&event)
        {
            last.at = at;
            return true;
        }
        if self.waiting.len() >= EVENTS && !matches!(event, Event::Up(_) | Event::Cancel) {
            return false;
        }
        self.waiting.push_back(Entry {
            event,
            at,
            held: self.held,
            modifiers,
        });
        true
    }

    /// 结束进行中的拖动，不再等待松开。
    pub(super) fn interrupt(&mut self) {
        if std::mem::take(&mut self.held) != 0 {
            self.push(Event::Cancel, (0., 0.), ModifiersState::empty());
        }
    }
}

impl Canvas {
    /// 指针相对画布左上角的位置，不在前台窗格中时换算到前台窗格的尺寸。
    fn local(&self, (x, y): (f32, f32), dragging: bool) -> Option<(f32, f32)> {
        let front = self.places.first()?.0;
        let area = (self.places.iter())
            .find(|(_, clip, _)| !dragging && clip.contains(x, y))
            .map_or(front, |place| place.0);
        Some((
            (x - area.x) * front.w / area.w,
            (y - area.y) * front.h / area.h,
        ))
    }
}

impl App {
    /// 窗口中是否有画布。
    pub(in crate::app) fn has_canvases(&self) -> bool {
        self.views().is_some_and(|v| !v.canvases.is_empty())
    }

    /// 画布 `view` 是否仍存活且当前可见。
    pub(in crate::app) fn canvas_alive(&self, view: u64) -> bool {
        self.canvas(view).is_some_and(|c| c.shown && !c.retired)
    }

    fn canvas(&self, view: u64) -> Option<&Canvas> {
        self.views()?.canvases.iter().find(|c| c.view == view)
    }

    /// 页面 `doc` 中位于 `(x, y)` 的画布。
    pub(in crate::app) fn canvas_at(&self, doc: DocumentId, (x, y): (f32, f32)) -> Option<u64> {
        (self.views()?.canvases.iter())
            .find(|c| {
                c.doc == doc
                    && c.shown
                    && !c.retired
                    && c.places.iter().any(|(_, clip, _)| clip.contains(x, y))
            })
            .map(|c| c.view)
    }

    /// 画布 `view` 是否接收没有按键时的指针移动。
    pub(in crate::app) fn canvas_hovers(&self, view: u64) -> bool {
        self.canvas(view).is_some_and(|c| c.spec.hover)
    }

    /// 画布 `view` 是否独占滚动：铺满页面的画布始终如此，其余画布仅在有焦点时如此。
    pub(in crate::app) fn canvas_scrolls(&self, view: u64) -> bool {
        self.canvas(view).is_some_and(|c| {
            c.spec.height.is_none()
                || self.keyboard_page() == Some(c.doc)
                    && (self.plugin_page(c.doc))
                        .is_some_and(|page| page.focus.as_deref() == Some(&*c.id))
        })
    }

    /// 把发生在指针处的输入 `event` 交给画布 `view`。
    fn canvas_event(&mut self, view: u64, event: Event) -> bool {
        let (pos, modifiers) = (self.pointer.mouse, self.pointer.modifiers);
        let Some(v) = self.views_mut() else {
            return false;
        };
        let dragging = v.pressed == Some(view);
        let Some(c) = v.canvases.iter_mut().find(|c| c.view == view) else {
            return false;
        };
        let Some(at) = c.local(pos, dragging) else {
            return false;
        };
        c.input.push(event, at, modifiers)
    }

    /// 记录当前手势所属的页面和画布，以及手势是否用于缩放。
    pub(in crate::app) fn set_canvas_gesture(&mut self, to: Option<(DocumentId, u64, bool)>) {
        if let Some(v) = self.views_mut() {
            v.wheel = to;
        }
    }

    pub(in crate::app) fn canvas_gesture(&self) -> Option<(DocumentId, u64, bool)> {
        self.views()?.wheel
    }

    /// 没有按下按键时指针移动到画布 `view` 上的另一处。
    pub(in crate::app) fn canvas_hover(&mut self, view: u64) {
        self.canvas_event(view, Event::Move);
    }

    /// 按像素滚动画布 `view`，向右和向下为正。
    pub(in crate::app) fn canvas_scroll(&mut self, view: u64, (dx, dy): (f32, f32)) {
        if (dx, dy) != (0., 0.) {
            self.canvas_event(view, Event::Wheel(dx, dy));
        }
    }

    /// 按比例缩放画布 `view`，放大时 `factor` 大于一。
    pub(in crate::app) fn canvas_zoom(&mut self, view: u64, factor: f32) {
        if factor.is_finite() && factor != 1. {
            self.canvas_event(view, Event::Pinch(f64::from(factor.clamp(0.1, 10.))));
        }
    }

    /// 按下画布 `view`：画布获得键盘焦点并开始拖动。
    pub(in crate::app) fn canvas_down(&mut self, view: u64, button: MouseButton, clicks: u8) {
        let Some(c) = self.canvas(view) else {
            return;
        };
        let (doc, id, plugin) = (c.doc, c.id.to_string(), c.plugin.clone());
        self.code_interacted(&plugin);
        if self.focus == Focus::PageField
            && let Some(old) = self.keyboard_page()
        {
            self.leave_page_field(old);
        }
        self.set_focus(self.page_home_focus(doc));
        if let Some(page) = self.plugin_page_mut(doc) {
            page.focus = Some(id);
            page.view.selection = None;
        }
        self.report_page_focus();
        let pos = self.pointer.mouse;
        if let Some(v) = self.views_mut() {
            v.focus = None;
            v.pressed = Some(view);
            if let Some(c) = v.canvases.iter_mut().find(|c| c.view == view)
                && let Some(at) =
                    (c.places.iter()).position(|(_, clip, _)| clip.contains(pos.0, pos.1))
            {
                c.input.interrupt();
                c.places.swap(0, at);
                let (area, _, dpr) = c.places[0];
                c.wanted = fit(area, dpr, c.spec.file);
            }
        }
        self.pointer.drag = Drag::PageCanvas;
        self.canvas_press(button, clicks);
        self.request_redraw();
    }

    /// 拖动期间又按下一个按键。已经按住的按键重复按下时返回 `false`，此时前一次拖动已中断。
    pub(in crate::app) fn canvas_press(&mut self, button: MouseButton, clicks: u8) -> bool {
        let Some(v) = self.views_mut() else {
            return false;
        };
        let pressed = v.pressed;
        let Some(c) = v.canvases.iter_mut().find(|c| Some(c.view) == pressed) else {
            return false;
        };
        let Some(i) = BUTTONS.iter().position(|(b, _)| *b == button) else {
            return true;
        };
        let (view, old) = (c.view, c.input.held);
        if old & 1 << i != 0 {
            c.input.interrupt();
            v.pressed = None;
            return false;
        }
        c.input.held |= 1 << i;
        if !self.canvas_event(view, Event::Down(i, clicks))
            && let Some(c) =
                (self.views_mut()).and_then(|v| v.canvases.iter_mut().find(|c| c.view == view))
        {
            c.input.held = old;
        }
        true
    }

    /// 拖动中的指针移动，可以在画布之外。
    pub(in crate::app) fn canvas_drag(&mut self) {
        if let Some(v) = self.views()
            && let Some(view) = v.pressed
            && self.canvas(view).is_some_and(|c| c.input.held != 0)
        {
            self.canvas_event(view, Event::Move);
        }
    }

    /// 松开按键，返回拖动是否已结束。
    pub(in crate::app) fn canvas_up(&mut self, button: MouseButton) -> bool {
        let Some(v) = self.views_mut() else {
            return true;
        };
        let pressed = v.pressed;
        let Some(c) = v.canvases.iter_mut().find(|c| Some(c.view) == pressed) else {
            return true;
        };
        let view = c.view;
        let bit = BUTTONS.iter().position(|(b, _)| *b == button);
        if let Some(i) = bit.filter(|i| c.input.held & 1 << i != 0) {
            c.input.held &= !(1 << i);
            self.canvas_event(view, Event::Up(i));
        }
        let done = self.canvas(view).is_none_or(|c| c.input.held == 0);
        if done && let Some(v) = self.views_mut() {
            v.pressed = None;
        }
        done
    }

    /// 键盘焦点是否在画布上。
    pub(in crate::app) fn canvas_focused(&self) -> bool {
        self.has_canvases()
            && (self.keyboard_page()).is_some_and(|doc| self.focused_canvas(doc).is_some())
    }

    fn focused_canvas(&self, doc: DocumentId) -> Option<u64> {
        let focus = self.plugin_page(doc)?.focus.as_deref()?;
        (self.views()?.canvases.iter())
            .find(|c| c.doc == doc && c.shown && !c.retired && *c.id == *focus)
            .map(|c| c.view)
    }

    /// 把导航键、空格、回车和单个字符交给页面 `doc` 中有焦点的画布，返回是否已处理。
    pub(in crate::app) fn canvas_key(&mut self, doc: DocumentId, key: &Key) -> bool {
        let Some(view) = self.focused_canvas(doc) else {
            return false;
        };
        let name = match key {
            Key::Character(text) if text == " " => "Space".to_owned(),
            Key::Character(text) if text.chars().count() == 1 => key_name(key),
            Key::Named(
                NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::Home
                | NamedKey::End
                | NamedKey::PageUp
                | NamedKey::PageDown
                | NamedKey::Space
                | NamedKey::Enter,
            ) => key_name(key),
            _ => return false,
        };
        if let Some(plugin) = self.canvas(view).map(|c| c.plugin.clone()) {
            self.code_interacted(&plugin);
        }
        self.canvas_event(view, Event::Key(name));
        true
    }
}
