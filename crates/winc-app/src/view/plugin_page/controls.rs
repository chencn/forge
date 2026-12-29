//! 插件页面中的控件、选项和滑钮，命中范围裁剪到页面。

use super::*;
use crate::app::plugins::pages::controls::{Caption, HIGH, Scale, SelectKind, Thumbs, Widget};
use crate::app::plugins::pages::text_mark;
use crate::icons::Direction;
use crate::plugin_page::{COMPACT_CHEVRON, COMPACT_GAP, COMPACT_ICON, COMPACT_PAD};
use crate::view::controls::{popup_text, segment_track};
use crate::view::dialog::focus_outline;

pub(super) fn label(
    app: &App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    caption: &Caption,
    width: f32,
    rect: Rect,
) -> Rect {
    if width > 0.0 {
        let text = clipped(
            &mut paint.labels,
            frame,
            &caption.label,
            app.fonts.ui,
            (width - 8.0).max(0.0),
        );
        let row = Rect::new(rect.x, rect.y, width, rect.h.min(BUTTON_H));
        let color = if caption.disabled {
            app.palette.text_dim
        } else {
            app.palette.text
        };
        ui_text(
            frame,
            app,
            rect.x,
            row,
            text,
            color,
            row.intersect(paint.area),
        );
    }
    Rect::new(rect.x + width, rect.y, (rect.w - width).max(1.0), rect.h)
}

pub(super) fn dim(frame: &mut Frame<'_>, paint: &RowPaint, rect: Rect, disabled: bool) {
    if disabled {
        frame.rect_clipped(rect, 0.0, paint.base.alpha(0.5), paint.area);
    }
}

pub(super) fn hit(
    app: &mut App,
    paint: &RowPaint,
    caption: &Caption,
    id: &Arc<str>,
    rect: Rect,
    kind: HitKind,
    tip: Option<&Arc<str>>,
) -> bool {
    let hovered =
        !caption.disabled && app.pointer.hover == Hover::PluginPage(app.hits.plugin_page.len());
    let hit = PageHit {
        stamp: paint.stamp,
        doc: paint.doc,
        id: id.clone(),
        kind: if caption.disabled {
            HitKind::Inert
        } else {
            kind
        },
        url: None,
        tip: caption.tip.clone().or_else(|| tip.cloned()),
    };
    app.hits.plugin_page.push((rect.intersect(paint.area), hit));
    hovered
}

pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    row: &RowKind,
    rect: Rect,
) {
    let RowKind::Control {
        caption,
        id,
        label: left,
        widget,
        columns,
    } = row
    else {
        return;
    };
    let rect = label(app, frame, paint, caption, *left, rect);
    let clip = rect.intersect(paint.area);
    let p = app.palette.clone();
    let focused = paint.focused(id);
    let high = paint.ring_key().and_then(|s| s.strip_suffix(HIGH)) == Some(id);
    let widget = paint.controls.patches.get(id).unwrap_or(widget);
    let mut ring = rect;
    let mut focus = focused;
    match *widget {
        Widget::Check { value, toggle } => {
            let hovered = hit(app, paint, caption, id, rect, HitKind::Toggle, None);
            if toggle {
                frame.rect_clipped(rect, RADIUS_ROW, p.hover, clip);
                draw_toggle(frame, &p, rect, clip, hovered, value);
                icons::check(
                    frame,
                    center(rect),
                    13.0,
                    if value { p.accent } else { p.text_dim },
                    clip,
                );
            } else {
                draw_button(frame, &p, rect, clip, hovered, false);
                icons::checkbox(
                    frame,
                    center(rect),
                    value.then_some(true),
                    p.accent,
                    p.text_dim,
                    p.text_on_accent,
                    clip,
                );
            }
        }
        Widget::Select {
            kind: SelectKind::Menu,
            compact: true,
            icon: Some(ref icon),
            ..
        } => {
            let hover = hit(app, paint, caption, id, rect, HitKind::Dropdown, None);
            let open = app.page_menu_open(paint.doc, id);
            draw_button(frame, &p, rect, clip, hover, open);
            let ink = if caption.disabled {
                p.text_dim
            } else if hover || open {
                p.text
            } else {
                p.text_muted
            };
            super::draw_coloured_icon(app, frame, icon, ink, clip, |_| center(rect));
        }
        Widget::Select {
            kind: SelectKind::Dropdown | SelectKind::Menu,
            compact: true,
            ref selected,
            ref options,
            ref icon,
            up,
            ..
        } => {
            let hover = hit(app, paint, caption, id, rect, HitKind::Dropdown, None);
            let open = app.page_menu_open(paint.doc, id);
            draw_button(frame, &p, rect, clip, hover, open);
            let ink = if caption.disabled {
                p.text_dim
            } else if hover || open {
                p.text
            } else {
                p.text_muted
            };
            let mut x = rect.x + COMPACT_PAD;
            if let Some(icon) = icon {
                super::draw_coloured_icon(app, frame, icon, ink, clip, |_| {
                    (x + 8.0, rect.y + rect.h / 2.0)
                });
                x += COMPACT_ICON;
            }
            let room = (rect.right() - COMPACT_PAD - COMPACT_CHEVRON - COMPACT_GAP - x).max(0.0);
            let text = selected
                .first()
                .map_or("", |&i| options[usize::from(i)].as_str());
            let text = clipped(&mut paint.labels, frame, text, app.fonts.ui, room);
            ui_text(frame, app, x, rect, text, ink, clip);
            let arrow = (
                rect.right() - COMPACT_PAD - COMPACT_CHEVRON / 2.0,
                rect.y + rect.h / 2.0,
            );
            let direction = if up { Direction::Up } else { Direction::Down };
            icons::chevron(frame, arrow, COMPACT_CHEVRON, direction, ink, clip);
        }
        Widget::Select {
            kind: SelectKind::Dropdown | SelectKind::Menu,
            ref selected,
            ref options,
            up,
            ..
        } => {
            let hover = hit(app, paint, caption, id, rect, HitKind::Dropdown, None);
            let text = selected
                .first()
                .map_or("", |&i| options[usize::from(i)].as_str());
            let width = crate::view::controls::popup_text_width(rect.w);
            let text = clipped(&mut paint.labels, frame, text, app.fonts.ui, width);
            let arrows = popup_text(app, frame, rect, text, selected.is_empty(), hover, clip);
            if up {
                icons::chevron(frame, arrows, 6.0, Direction::Up, p.text_dim, clip);
            } else {
                icons::up_down(frame, arrows, p.text_dim, clip);
            }
        }
        Widget::Select {
            kind,
            ref selected,
            ref options,
            ..
        } => {
            let current = paint
                .controls
                .cursors
                .get(id)
                .or_else(|| selected.first())
                .copied()
                .unwrap_or(0);
            let buttons = kind == SelectKind::Buttons;
            let col = rect.w / *columns as f32;
            focus = false;
            let first = ((clip.y - rect.y) / BUTTON_H).floor().max(0.0) as usize * columns;
            for (i, option) in options.iter().enumerate().skip(first) {
                let x = rect.x + (i % columns) as f32 * col;
                let y = rect.y + (i / columns) as f32 * BUTTON_H;
                let slot = Rect::new(x, y, col, BUTTON_H);
                if y >= clip.bottom() {
                    break;
                }
                if slot.bottom() <= clip.y {
                    continue;
                }
                let on = selected.binary_search(&(i as u16)).is_ok();
                let hovered = hit(
                    app,
                    paint,
                    caption,
                    id,
                    slot,
                    HitKind::Option(i as u16, text_mark(option)),
                    None,
                );
                let inner = slot.intersect(clip);
                if focused && current == i as u16 {
                    ring = slot.inset(1.0, 1.0);
                    focus = true;
                }
                if buttons {
                    if i % columns == 0 {
                        let count = (*columns).min(options.len() - i);
                        let track = Rect::new(x, y, col * count as f32, BUTTON_H);
                        let chosen = selected
                            .first()
                            .map(|&at| usize::from(at))
                            .filter(|at| (i..i + count).contains(at))
                            .map(|at| {
                                Rect::new(x + (at - i) as f32 * col, y, col, BUTTON_H)
                                    .inset(2.0, 2.0)
                            });
                        segment_track(frame, &p, track, paint.base, chosen, clip);
                    }
                    draw_button(frame, &p, slot.inset(2.0, 2.0), clip, hovered, false);
                    let text = clipped(
                        &mut paint.labels,
                        frame,
                        option,
                        app.fonts.ui,
                        (col - 12.0).max(0.0),
                    );
                    let width = frame.measure(Font::ui(app.fonts.ui), text);
                    ui_text(
                        frame,
                        app,
                        x + (col - width) * 0.5,
                        slot,
                        text,
                        if on { p.text } else { p.text_muted },
                        inner,
                    );
                    continue;
                }
                draw_button(
                    frame,
                    &p,
                    slot,
                    clip,
                    hovered,
                    kind == SelectKind::List && on,
                );
                let pad = if kind == SelectKind::List { 8.0 } else { 26.0 };
                let text = clipped(
                    &mut paint.labels,
                    frame,
                    option,
                    app.fonts.ui,
                    (col - pad - 6.0).max(0.0),
                );
                if kind == SelectKind::Multi {
                    frame.within(inner, |frame| {
                        draw_check_option(app, frame, slot.inset(6.0, 0.0), text, on);
                    });
                } else {
                    if kind == SelectKind::Radio {
                        let dot = Rect::new(x + 6.0, y + BUTTON_H * 0.5 - 6.0, 12.0, 12.0);
                        frame.rect_clipped(dot, 6.0, if on { p.accent } else { p.text_dim }, inner);
                        frame.rect_clipped(dot.inset(1.0, 1.0), 5.0, paint.base, inner);
                        if on {
                            frame.rect_clipped(dot.inset(3.0, 3.0), 3.0, p.accent, inner);
                        }
                    }
                    ui_text(frame, app, x + pad, slot, text, p.text, inner);
                }
            }
        }
        Widget::Slider {
            scale,
            value,
            vertical,
            readout,
        } => {
            let mut bar = rect;
            if readout {
                let area = if vertical {
                    bar.h -= BUTTON_H;
                    Rect::new(rect.x, bar.bottom(), rect.w, BUTTON_H)
                } else {
                    let w = (if value.hi.is_some() {
                        104.0f32
                    } else {
                        64.0f32
                    })
                    .min(rect.w * 0.45);
                    bar.w -= w;
                    Rect::new(bar.right(), rect.y, w, BUTTON_H)
                };
                let text =
                    formatted_value(paint, id, value, Some(scale), frame, app.fonts.ui, area.w);
                let w = frame.measure(Font::ui(app.fonts.ui), text);
                ui_text(
                    frame,
                    app,
                    area.x + (area.w - w) * 0.5,
                    area,
                    text,
                    p.text_muted,
                    clip,
                );
            }
            let track = slider(
                frame,
                &p,
                bar,
                clip,
                (scale, value),
                vertical,
                (focused, high),
            );
            hit(app, paint, caption, id, bar, HitKind::Slider(track), None);
            focus = false;
        }
        Widget::Play {
            value,
            playing,
            repeat,
            show_repeat,
            ..
        } => {
            let width = BUTTON_H.min(rect.w / 3.0);
            let mut x = rect.x;
            for kind in [HitKind::Play, HitKind::Repeat] {
                let looping = kind == HitKind::Repeat;
                if looping && !show_repeat {
                    break;
                }
                use std::sync::OnceLock;
                use winc_i18n::Locale;
                static TIPS: [OnceLock<[Arc<str>; 3]>; Locale::COUNT] =
                    [const { OnceLock::new() }; Locale::COUNT];
                let tips = TIPS[winc_i18n::locale().index()].get_or_init(|| {
                    [
                        Arc::from(t!("editor-page-control-play")),
                        Arc::from(t!("editor-page-control-pause")),
                        Arc::from(t!("editor-page-control-repeat")),
                    ]
                });
                let tip = &tips[if looping { 2 } else { usize::from(playing) }];
                let slot = Rect::new(x, rect.y, width, BUTTON_H);
                let hovered = hit(app, paint, caption, id, slot, kind, Some(tip));
                draw_toggle(frame, &p, slot, clip, hovered, looping && repeat);
                let (cx, cy) = center(slot);
                if looping {
                    icons::refresh(
                        frame,
                        (cx, cy),
                        if repeat { p.accent } else { p.text_muted },
                        clip,
                    );
                } else if playing {
                    for dx in [-4.0, 2.0] {
                        frame.rect_clipped(
                            Rect::new(cx + dx, cy - 5.0, 2.0, 10.0),
                            0.0,
                            p.text,
                            clip,
                        );
                    }
                } else {
                    icons::play(frame, (cx, cy), p.text, clip);
                }
                x += width;
            }
            let text = formatted_value(
                paint,
                id,
                Thumbs {
                    lo: value,
                    hi: None,
                },
                None,
                frame,
                app.fonts.ui,
                (rect.right() - x - 6.0).max(0.0),
            );
            ui_text(frame, app, x + 6.0, rect, text, p.text_muted, clip);
        }
    }
    if focus {
        focus_outline(
            frame,
            ring.inset(-2.0, -2.0),
            RADIUS_ROW,
            p.accent,
            paint.ring,
        );
    }
    dim(frame, paint, rect, caption.disabled);
}

fn formatted_value<'a>(
    paint: &'a mut RowPaint,
    id: &Arc<str>,
    value: Thumbs,
    scale: Option<Scale>,
    frame: &mut Frame<'_>,
    size: f32,
    width: f32,
) -> &'a str {
    if paint.readouts.get(id).is_none_or(|(old, _)| *old != value) {
        let mut text = if let Some(scale) = scale {
            let digits = scale.decimals();
            let mut text = format!("{:.*}", digits, value.lo.get());
            if let Some(hi) = value.hi {
                use std::fmt::Write;
                let _ = write!(text, " … {:.*}", digits, hi.get());
            }
            text
        } else {
            value.lo.get().to_string()
        };
        if let std::borrow::Cow::Owned(short) = ellipsize(frame, &text, size, width) {
            text = short;
        }
        paint.readouts.insert(id.clone(), (value, text));
    }
    &paint.readouts[id].1
}

fn slider(
    frame: &mut Frame<'_>,
    p: &Palette,
    bar: Rect,
    clip: Rect,
    (scale, value): (Scale, Thumbs),
    vertical: bool,
    (focused, high): (bool, bool),
) -> Rect {
    let (cx, cy) = center(bar);
    let track = if vertical {
        Rect::new(cx - 2.0, bar.y + 8.0, 4.0, (bar.h - 16.0).max(1.0))
    } else {
        Rect::new(bar.x + 8.0, cy - 2.0, (bar.w - 16.0).max(1.0), 4.0)
    };
    let lo = scale.fraction(value.lo);
    let hi = value.hi.map(|n| scale.fraction(n));
    let (start, end) = hi.map_or((0.0, lo), |hi| (lo, hi));
    let fill = if vertical {
        Rect::new(
            track.x,
            track.bottom() - end * track.h,
            4.0,
            (end - start) * track.h,
        )
    } else {
        Rect::new(
            track.x + start * track.w,
            track.y,
            (end - start) * track.w,
            4.0,
        )
    };
    frame.rect_clipped(track, 2.0, p.switch_off, clip);
    frame.rect_clipped(fill, 2.0, p.accent, clip);
    for (fraction, active) in [(Some(lo), focused), (hi, high)] {
        let Some(t) = fraction else { continue };
        let (x, y) = if vertical {
            (cx, track.bottom() - t * track.h)
        } else {
            (track.x + t * track.w, cy)
        };
        let knob = Rect::new(x - 5.0, y - 5.0, 10.0, 10.0);
        frame.rect_clipped(knob, 5.0, p.accent, clip);
        if active {
            focus_outline(frame, knob.inset(-3.0, -3.0), 8.0, p.accent, clip);
        }
    }
    track
}
