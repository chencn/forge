//! `image`、`svg` 和 `animation` 节点的读取：图片的来源、显示尺寸、点击区域和动画的帧。

use std::sync::Arc;

use winc_config::Json;

use super::{MAX_TOOLTIP, flag, valid_id};
use crate::app::plugins::code::base64;
use crate::app::plugins::code::messages::{MAX_TEXT, plain};
use crate::app::plugins::pages::{
    Anim, Blob, DEFAULT_FRAME_MS, Hotspot, MAX_FRAMES, MAX_HOTSPOTS, MAX_IMAGE, MAX_SVG,
    MIN_FRAME_MS, Media, MediaSource, NodeKind, Repeat,
};

/// 图片键最多的字符数。
pub(in crate::app::plugins::code) const MAX_KEY: usize = 128;
/// 动画帧标签最多保留的字符数。
pub(in crate::app::plugins::code) const MAX_LABEL: usize = 200;
/// 动画每帧停留时间的上限（毫秒）。
pub(in crate::app::plugins::code) const MAX_FRAME_MS: f64 = u32::MAX as f64;
/// 点击区域坐标的绝对值上限（逻辑像素）。
pub(in crate::app::plugins::code) const MAX_COORD: f64 = 100_000.0;

/// 读取 `image` 节点：`key` 指向事先送来的图片，或用 `mime` 和 `data` 自带图片。
pub(super) fn image(item: &Json) -> Option<NodeKind> {
    media(item, false).map(NodeKind::Media)
}

/// 读取 `svg` 节点：`source` 是 SVG 文本，也可以像 `image` 那样用 `key`。
pub(super) fn svg(item: &Json) -> Option<NodeKind> {
    media(item, true).map(NodeKind::Media)
}

/// 读取容器的 `backdrop`：只接受 `svg` 节点，规则和上限与页面中的 `svg` 节点相同。
///
/// 背景图不接受点击，点击区域一律丢弃。
pub(super) fn backdrop(item: &Json) -> Option<Media> {
    if item.get("type")?.as_str()? != "svg" {
        return None;
    }
    media(item, true).map(|media| Media {
        hotspots: Arc::default(),
        ..media
    })
}

/// 图片键是否有效：非空，不超过 [`MAX_KEY`] 个字符，不含控制字符。
pub(in crate::app::plugins) fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.chars().nth(MAX_KEY).is_none() && !key.chars().any(char::is_control)
}

/// 只接受页面支持的图片类型。
pub(in crate::app::plugins) fn image_mime(mime: &str) -> Option<&'static str> {
    [
        "image/png",
        "image/jpeg",
        "image/gif",
        "image/webp",
        "image/svg+xml",
    ]
    .into_iter()
    .find(|&name| name == mime)
}

/// 解码标准 base64，拒绝空图片和超过字节上限的图片。
pub(in crate::app::plugins) fn decode(data: &str, mime: &'static str) -> Option<Blob> {
    let limit = if mime == "image/svg+xml" {
        MAX_SVG
    } else {
        MAX_IMAGE
    };
    if data.len() / 4 * 3 > limit + 3 {
        return None;
    }
    let bytes = base64::decode(data)?;
    (bytes.len() <= limit && !bytes.is_empty()).then(|| Blob::new(bytes, mime))
}

/// 读取 `item` 描述的图片，`svg_type` 为真时 `source` 是 SVG 文本。没有可用的来源时为 `None`。
fn media(item: &Json, svg_type: bool) -> Option<Media> {
    let source = if let Some(key) = item.get("key") {
        let key = key.as_str().filter(|key| valid_key(key))?;
        MediaSource::Key(Arc::from(key), svg_type)
    } else if svg_type {
        let text = item
            .get("source")?
            .as_str()
            .filter(|text| !text.is_empty() && text.len() <= MAX_SVG)?;
        MediaSource::Blob(Blob::new(text.as_bytes().to_vec(), "image/svg+xml"))
    } else {
        let mime = image_mime(item.get("mime")?.as_str()?)?;
        MediaSource::Blob(decode(item.get("data")?.as_str()?, mime)?)
    };
    let alt = (item.get("alt").and_then(Json::as_str))
        .map_or_else(String::new, |alt| plain(alt, MAX_TEXT, false));
    Some(Media {
        source,
        width: size(item, "width"),
        height: size(item, "height"),
        alt,
        hotspots: hotspots(item).into(),
    })
}

/// 读取 `item` 的显示边长 `key`（逻辑像素），取整并保留原始比例，不是有限数时为 `None`。
fn size(item: &Json, key: &str) -> Option<u32> {
    let n = item.get(key)?.as_number().filter(|n| n.is_finite())?;
    Some(n.round().max(1.0) as u32)
}

/// 读取 `item` 的点击区域，没有提示也没有标识的区域和格式不对的区域被略去。
fn hotspots(item: &Json) -> Vec<Hotspot> {
    let Some(list) = item.get("hotspots").and_then(Json::as_array) else {
        return Vec::new();
    };
    let coord = |spot: &Json, key: &str| {
        let n = spot.get(key)?.as_number().filter(|n| n.is_finite())?;
        Some(n.round().clamp(-MAX_COORD, MAX_COORD) as i32)
    };
    let mut kept = Vec::new();
    for spot in list.iter().take(MAX_HOTSPOTS) {
        let (Some(x), Some(y), Some(w), Some(h)) = (
            coord(spot, "x"),
            coord(spot, "y"),
            coord(spot, "w"),
            coord(spot, "h"),
        ) else {
            continue;
        };
        let tip = (spot.get("tooltip").and_then(Json::as_str))
            .map(|tip| plain(tip, MAX_TOOLTIP, true))
            .filter(|tip| !tip.trim().is_empty())
            .map(Arc::<str>::from);
        let id = (spot.get("id").and_then(Json::as_str))
            .filter(|id| valid_id(id))
            .map(Arc::<str>::from);
        if w <= 0 || h <= 0 || (tip.is_none() && id.is_none()) {
            continue;
        }
        kept.push(Hotspot {
            x,
            y,
            w,
            h,
            tip,
            id,
        });
    }
    kept
}

/// 读取 `animation` 节点：`frames` 中的每一帧是 `image` 或 `svg` 节点，任何一帧无效则整个
/// 节点无效。
pub(super) fn animation(item: &Json) -> Option<NodeKind> {
    let list = item.get("frames")?.as_array()?;
    if list.is_empty() || list.len() > MAX_FRAMES {
        return None;
    }
    let frames = (list.iter())
        .map(|frame| match frame.get("type")?.as_str()? {
            "image" => media(frame, false),
            "svg" => media(frame, true),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let repeat = match item.get("loop").and_then(Json::as_str) {
        None | Some("loop") => Repeat::Loop,
        Some("once") => Repeat::Once,
        Some("reflect") => Repeat::Reflect,
        Some(_) => return None,
    };
    let labels = (item.get("labels").and_then(Json::as_array))
        .map(|labels| {
            (labels.iter().take(frames.len()))
                .map(|label| {
                    label
                        .as_str()
                        .map_or_else(String::new, |text| plain(text, MAX_LABEL, false))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let label_chars = labels.iter().map(|s| s.chars().count()).sum();
    let labels = (0..frames.len())
        .map(|i| {
            labels.get(i).filter(|s| !s.is_empty()).map_or_else(
                || Arc::from(format!("{} / {}", i + 1, frames.len())),
                |label| Arc::from(label.as_str()),
            )
        })
        .collect();
    Some(NodeKind::Anim(Anim {
        durations: durations(item.get("durations"), frames.len()).into(),
        frames: frames.into(),
        labels,
        label_chars,
        repeat,
        autoplay: flag(item, "autoplay"),
        width: size(item, "width"),
        height: size(item, "height"),
    }))
}

/// 读取 `value` 中各帧停留的毫秒数：一个数字或数字列表，不足 [`MIN_FRAME_MS`] 的按它算，
/// 不是数字的项按 [`DEFAULT_FRAME_MS`] 算。没有给出时每帧 [`DEFAULT_FRAME_MS`]。
fn durations(value: Option<&Json>, frames: usize) -> Vec<u32> {
    let one = |n: &Json| {
        let ms = n.as_number().filter(|n| n.is_finite());
        ms.map_or(DEFAULT_FRAME_MS, |ms| {
            ms.round().clamp(f64::from(MIN_FRAME_MS), MAX_FRAME_MS) as u32
        })
    };
    let list: Vec<u32> = match value {
        Some(Json::Array(items)) => items.iter().take(frames).map(one).collect(),
        Some(number) => vec![one(number)],
        None => Vec::new(),
    };
    match list.is_empty() {
        true => vec![DEFAULT_FRAME_MS],
        false => list,
    }
}
