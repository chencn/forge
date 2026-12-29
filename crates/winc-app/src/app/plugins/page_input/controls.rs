//! 控件的鼠标操作、键盘操作和本标签中的取值。

use super::super::pages::controls::{HIGH, Scale, SelectKind, Widget};
use super::*;
use crate::app::input::context_menu::{MenuButton, MenuTarget, menu_above, menu_below};
use winc_config::Json;

fn position(scale: Scale, vertical: bool, track: Rect, (x, y): (f32, f32)) -> f64 {
    let fraction = if vertical {
        (track.bottom() - y) / track.h.max(1.0)
    } else {
        (x - track.x) / track.w.max(1.0)
    };
    let fraction = f64::from(fraction.clamp(0.0, 1.0));
    scale.min.get() + (scale.max.get() - scale.min.get()) * fraction
}

impl App {
    fn change_control(
        &mut self,
        doc: DocumentId,
        id: &str,
        widget: Widget,
        property: &'static str,
        value: Json,
    ) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let Some(page) = plugins.pages.get_mut(doc) else {
            return;
        };
        if property == "playing" && value == Json::Bool(true) && plugins.timers.full() {
            self.notify(NoticeKind::Error, t!("plugin-page-players-full"));
            return;
        }
        let id = Arc::<str>::from(id);
        let persistent = page.editing.control(&id, Some(&widget));
        if persistent {
            page.local_revision += 1;
        }
        page.controls.patches.insert(id.clone(), widget);
        let plugin = (!page.detached()).then(|| page.plugin.clone());
        if property == "playing" {
            plugins.timers.sync_play(page);
        }
        plugins.pages.queue_change(doc, id, property, value);
        if persistent {
            self.page_modified(doc);
        }
        if let Some(plugin) = plugin {
            self.code_interacted(&plugin);
        }
        self.request_redraw();
    }

    /// 菜单打开期间若选项变化或控件消失，原序号不再有效。
    pub(in crate::app) fn choose_page_option(
        &mut self,
        doc: DocumentId,
        id: &str,
        options: &[String],
        index: usize,
    ) {
        if !self.page_visible(doc) {
            return;
        }
        let Some(page) = self.plugin_page(doc) else {
            return;
        };
        if let Some(Widget::Select {
            kind: SelectKind::Dropdown | SelectKind::Menu,
            options: current,
            ..
        }) = page.widget(id)
            && options == &**current
            && index < options.len()
            && page.action_of(id) == Some(PageAction::Control)
        {
            self.page_interaction(Some(doc));
            self.choose_option(doc, id, index as u16);
        }
    }

    /// 页面 `doc` 中标识为 `id` 的下拉菜单是否正打开着选项菜单。
    pub(crate) fn page_menu_open(&self, doc: DocumentId, id: &str) -> bool {
        self.overlays.menu_button == Some(MenuButton::PageSelect)
            && self.overlays.context_menu.as_ref().is_some_and(|menu| {
                matches!(&menu.target, MenuTarget::PageSelect(d, i, ..) if *d == doc && i == id)
            })
    }

    fn choose_option(&mut self, doc: DocumentId, id: &str, at: u16) {
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        let Some(mut widget) = page.widget(id).cloned() else {
            return;
        };
        let Widget::Select {
            kind,
            selected,
            options,
            ..
        } = &mut widget
        else {
            return;
        };
        if usize::from(at) >= options.len() {
            return;
        }
        let number = |at: u16| Json::Number(f64::from(at));
        let value = if *kind == SelectKind::Multi {
            page.controls.cursors.insert(Arc::from(id), at);
            match selected.binary_search(&at) {
                Ok(i) => {
                    selected.remove(i);
                }
                Err(i) => selected.insert(i, at),
            }
            Json::Array(selected.iter().copied().map(number).collect())
        } else if *kind == SelectKind::Menu {
            number(at)
        } else {
            if selected.first() == Some(&at) {
                return;
            }
            *selected = vec![at];
            number(at)
        };
        self.change_control(doc, id, widget, "value", value);
    }

    pub(super) fn click_control(&mut self, doc: DocumentId, id: &str, hit: HitKind, rect: Rect) {
        let mouse = self.pointer.mouse;
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        let Some(mut widget) = page.widget(id).cloned() else {
            return;
        };
        page.focus = Some(id.to_owned());
        let (property, value) = match (&mut widget, hit) {
            (Widget::Check { value, .. }, HitKind::Toggle) => {
                *value = !*value;
                ("value", Json::Bool(*value))
            }
            (Widget::Play { playing, .. }, HitKind::Play) => {
                *playing = !*playing;
                ("playing", Json::Bool(*playing))
            }
            (
                Widget::Play {
                    repeat,
                    show_repeat: true,
                    ..
                },
                HitKind::Repeat,
            ) => {
                *repeat = !*repeat;
                ("repeat", Json::Bool(*repeat))
            }
            (
                Widget::Select {
                    kind: kind @ (SelectKind::Dropdown | SelectKind::Menu),
                    options,
                    groups,
                    selected,
                    up,
                    ..
                },
                HitKind::Dropdown,
            ) => {
                if *up {
                    self.overlays.menu_above = Some(menu_above(rect));
                }
                let picked = (*kind == SelectKind::Dropdown)
                    .then(|| selected.first().copied())
                    .flatten();
                let target = MenuTarget::PageSelect(
                    doc,
                    id.to_owned(),
                    options.clone(),
                    groups.clone(),
                    picked,
                );
                return self.open_button_menu(MenuButton::PageSelect, target, menu_below(rect));
            }
            (Widget::Select { .. }, HitKind::Option(at, _)) => {
                return self.choose_option(doc, id, at);
            }
            (
                Widget::Slider {
                    scale,
                    value,
                    vertical,
                    ..
                },
                HitKind::Slider(track),
            ) => {
                let n = position(*scale, *vertical, track, mouse);
                let high = value.hi.is_some_and(|hi| {
                    if hi == value.lo {
                        n >= hi.get()
                    } else {
                        (hi.get() - n).abs() < (value.lo.get() - n).abs()
                    }
                });
                if high {
                    page.focus = Some(format!("{id}{HIGH}"));
                }
                page.controls.drag = Some(Arc::from(id));
                self.pointer.drag = Drag::PageSlider {
                    doc,
                    rect: track,
                    high,
                };
                return self.drag_page_slider(doc, track, high, false);
            }
            _ => return,
        };
        self.change_control(doc, id, widget, property, value);
    }

    /// 只移动按下时选定的滑钮。松开时即使刻度没有变化也发送最终值。
    pub(in crate::app) fn drag_page_slider(
        &mut self,
        doc: DocumentId,
        rect: Rect,
        high: bool,
        release: bool,
    ) {
        let mouse = self.pointer.mouse;
        let Some(page) = self.plugin_page_mut(doc) else {
            return;
        };
        let Some(id) = page.controls.drag.clone() else {
            return;
        };
        if release {
            page.controls.drag = None;
        }
        let Some(mut widget) = page.widget(&id).cloned() else {
            return;
        };
        let Widget::Slider {
            scale,
            value,
            vertical,
            ..
        } = &mut widget
        else {
            return;
        };
        let old = *value;
        value.move_to(*scale, high, position(*scale, *vertical, rect, mouse));
        if !release && *value == old && page.controls.patches.contains_key(&id) {
            return;
        }
        let json = value.json();
        self.change_control(doc, &id, widget, "value", json);
    }

    pub(super) fn control_key(&mut self, doc: DocumentId, key: &Key, space: bool) -> bool {
        let Some(page) = self.plugin_page(doc) else {
            return false;
        };
        let Some(focus) = page.focus.as_deref() else {
            return false;
        };
        let id = focus.strip_suffix(HIGH).unwrap_or(focus);
        if page.action_of(focus) != Some(PageAction::Control) {
            return false;
        }
        let high = id != focus;
        let Some(mut widget) = page.widget(id).cloned() else {
            return false;
        };
        let id = id.to_owned();
        let activate = space || *key == Key::Named(NamedKey::Enter);
        match &mut widget {
            Widget::Slider { scale, value, .. } => {
                let old = if high {
                    value.hi.unwrap_or(value.lo)
                } else {
                    value.lo
                }
                .get();
                let step = scale.step.get();
                let n = match key {
                    Key::Named(NamedKey::ArrowLeft) => old - step,
                    Key::Named(NamedKey::ArrowRight) => old + step,
                    _ => return false,
                };
                let before = *value;
                value.move_to(*scale, high, n);
                if before != *value {
                    let json = value.json();
                    self.change_control(doc, &id, widget, "value", json);
                }
            }
            Widget::Check { .. } if activate => {
                self.click_control(doc, &id, HitKind::Toggle, Rect::default())
            }
            Widget::Play { .. } if space => {
                self.click_control(doc, &id, HitKind::Play, Rect::default())
            }
            Widget::Select {
                kind: SelectKind::Dropdown | SelectKind::Menu,
                ..
            } if activate => {
                if let Some((rect, _)) = self.hits.plugin_page.iter().find(|(_, hit)| {
                    hit.doc == doc && *hit.id == id && hit.kind == HitKind::Dropdown
                }) {
                    self.click_control(doc, &id, HitKind::Dropdown, *rect);
                }
            }
            Widget::Select {
                kind,
                options,
                selected,
                ..
            } => {
                let multi = *kind == SelectKind::Multi;
                let current = if multi {
                    page.option_cursor(&id)
                } else {
                    selected.first().copied()
                };
                if multi && space {
                    self.choose_option(doc, &id, current.unwrap_or(0));
                    return true;
                }
                let back = match key {
                    Key::Named(NamedKey::ArrowLeft) if *kind == SelectKind::Buttons => true,
                    Key::Named(NamedKey::ArrowRight) if *kind == SelectKind::Buttons => false,
                    Key::Named(NamedKey::ArrowUp) => true,
                    Key::Named(NamedKey::ArrowDown) => false,
                    _ => return false,
                };
                let last = (options.len() - 1) as u16;
                let next = match current {
                    None if back => last,
                    None => 0,
                    Some(at) if back => at.saturating_sub(1),
                    Some(at) => (at + 1).min(last),
                };
                if multi {
                    if let Some(page) = self.plugin_page_mut(doc) {
                        page.controls.cursors.insert(Arc::from(id.as_str()), next);
                    }
                    self.request_redraw();
                } else {
                    self.choose_option(doc, &id, next);
                }
                self.reveal_page_focus(doc, &id);
            }
            _ => return false,
        }
        true
    }
}
