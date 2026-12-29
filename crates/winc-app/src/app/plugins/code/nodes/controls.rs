//! 在读取线程中校验控件的参数和初值。

use super::*;
use crate::app::plugins::pages::controls::{
    Caption, InputKeys, InputKind, Number, Scale, SelectKind, Thumbs, Widget,
};

/// 非下拉选择控件的选项数上限。
pub(in crate::app::plugins::code) const MAX_OPTIONS: usize = 100;
/// 下拉菜单的选项数上限。
pub(in crate::app::plugins::code) const MAX_DROPDOWN: usize = 1000;

/// 自动播放的最短间隔，单位为毫秒。
pub(in crate::app::plugins::code) const MIN_PLAY_MS: u32 = 30;

pub(super) fn caption(item: &Json) -> Caption {
    Caption {
        label: item
            .get("label")
            .and_then(Json::as_str)
            .map_or_else(String::new, |s| plain(s, MAX_TEXT, false)),
        tip: item
            .get("tooltip")
            .and_then(Json::as_str)
            .map(|s| plain(s, MAX_TOOLTIP, true))
            .filter(|s| !s.trim().is_empty())
            .map(Arc::from),
        disabled: flag(item, "disabled"),
    }
}

pub(super) fn input_kind(item: &Json) -> Option<InputKind> {
    Some(match item.get("kind").and_then(Json::as_str) {
        None | Some("text") => InputKind::Text,
        Some("password") => InputKind::Password,
        Some("int") => InputKind::Int,
        Some("float") => InputKind::Float,
        _ => return None,
    })
}

/// 输入框声明的按键数量上限。
pub(in crate::app::plugins::code) const MAX_KEYS: usize = 16;

/// 读取输入框的 `keys`：没有或为 `null` 时为空，否则须是不超过 [`MAX_KEYS`] 项、都在
/// [`InputKeys::NAMES`] 之中的字符串列表。
pub(super) fn input_keys(item: &Json) -> Option<InputKeys> {
    let names = match item.get("keys") {
        None | Some(Json::Null) => return Some(InputKeys::default()),
        Some(names) => names.as_array().filter(|names| names.len() <= MAX_KEYS)?,
    };
    InputKeys::from_names(names.iter().map(Json::as_str).collect::<Option<Vec<_>>>()?)
}

fn number(value: &Json) -> Option<f64> {
    value.as_number().filter(|n| n.is_finite())
}

fn scale(item: &Json, integer: bool) -> Option<Scale> {
    let read = |name, default| item.get(name).map_or(Some(default), number);
    let (min, max, step) = (read("min", 0.0)?, read("max", 100.0)?, read("step", 1.0)?);
    if max <= min
        || step <= 0.0
        || !((max - min) / step).is_finite()
        || (integer && [min, max, step].iter().any(|n| n.fract() != 0.0))
    {
        return None;
    }
    Some(Scale {
        min: Number::new(min),
        max: Number::new(max),
        step: Number::new(step),
    })
}

fn select(item: &Json, icons: &PageIcons) -> Option<Widget> {
    let kind = match item.get("kind").and_then(Json::as_str) {
        None | Some("dropdown") => SelectKind::Dropdown,
        Some("menu") => SelectKind::Menu,
        Some("radio") => SelectKind::Radio,
        Some("list") => SelectKind::List,
        Some("multi") => SelectKind::Multi,
        Some("buttons") => SelectKind::Buttons,
        _ => return None,
    };
    let limit = if matches!(kind, SelectKind::Dropdown | SelectKind::Menu) {
        MAX_DROPDOWN
    } else {
        MAX_OPTIONS
    };
    let mut options = Vec::new();
    let mut groups = Vec::new();
    let mut has_group = false;
    for entry in item.get("options")?.as_array()?.iter().take(limit) {
        if let Some(s) = entry.as_str() {
            options.push(plain(s, MAX_TEXT, false));
            groups.push(None);
        } else {
            let label = entry.get("label").and_then(Json::as_str)?;
            options.push(plain(label, MAX_TEXT, false));
            let group = entry
                .get("group")
                .and_then(Json::as_str)
                .map(|g| plain(g, MAX_TEXT, false))
                .filter(|g| !g.trim().is_empty());
            if group.is_some() {
                has_group = true;
            }
            groups.push(group);
        }
    }
    if options.is_empty() {
        return None;
    }
    let index = |value: &Json| {
        let n = number(value)?;
        (n.fract() == 0.0 && n >= 0.0 && n < options.len() as f64).then_some(n as u16)
    };
    let selected = match (kind, item.get("value")) {
        (SelectKind::Menu, _) | (_, None) => Vec::new(),
        (SelectKind::Multi, Some(Json::Array(items))) => {
            let mut values = items
                .iter()
                .take(limit)
                .filter_map(index)
                .collect::<Vec<_>>();
            values.sort_unstable();
            values.dedup();
            values
        }
        (SelectKind::Multi, _) => return None,
        (_, Some(Json::Null)) => Vec::new(),
        (_, Some(n)) => index(n).into_iter().collect(),
    };
    let up = match item.get("opens").and_then(Json::as_str) {
        None | Some("down") => false,
        Some("up") => true,
        _ => return None,
    };
    let popup = matches!(kind, SelectKind::Dropdown | SelectKind::Menu);
    let up = up && popup;
    let compact = popup && flag(item, "compact");
    let icon = item
        .get("icon")
        .filter(|_| compact)
        .and_then(|value| icons.get(value));
    Some(Widget::Select {
        kind,
        options: options.into(),
        groups: (popup && has_group).then(|| groups.into()),
        selected,
        compact,
        icon,
        up,
    })
}

pub(super) fn read(item: &Json, name: &str, icons: &PageIcons) -> Option<NodeKind> {
    let widget = match name {
        "checkbox" => Widget::Check {
            value: flag(item, "value"),
            toggle: flag(item, "toggle"),
        },
        "select" => select(item, icons)?,
        "slider" => {
            let scale = scale(item, flag(item, "integer"))?;
            let snap = |n| number(n).map(|n| scale.snap(n));
            let value = match item.get("value") {
                Some(Json::Array(values)) => {
                    let [lo, hi] = values.as_slice() else {
                        return None;
                    };
                    let (lo, hi) = (snap(lo)?, snap(hi)?);
                    if lo.get() > hi.get() {
                        Thumbs {
                            lo: hi,
                            hi: Some(lo),
                        }
                    } else {
                        Thumbs { lo, hi: Some(hi) }
                    }
                }
                n => Thumbs {
                    lo: n.map_or(Some(scale.min), snap)?,
                    hi: None,
                },
            };
            Widget::Slider {
                scale,
                value,
                vertical: flag(item, "vertical"),
                readout: item.get("readout").and_then(Json::as_bool).unwrap_or(true),
            }
        }
        "play" => {
            let scale = scale(item, false)?;
            let interval = item.get("interval").map_or(Some(100.0), number)?;
            let n = item.get("value").map_or(Some(scale.min.get()), number)?;
            Widget::Play {
                scale,
                value: Number::new(n.clamp(scale.min.get(), scale.max.get())),
                interval: (interval as u32).max(MIN_PLAY_MS),
                playing: flag(item, "playing"),
                repeat: flag(item, "repeat"),
                show_repeat: item
                    .get("showRepeat")
                    .and_then(Json::as_bool)
                    .unwrap_or(true),
            }
        }
        _ => return None,
    };
    Some(NodeKind::Control(caption(item), widget))
}
