//! Markdown 中的图片：`winc-image:键` 指向插件事先送来的图片，`data:` 地址在读取时解码，
//! 其余地址不加载，显示替代文字。

use std::collections::HashSet;
use winc_preview::markdown::{Block, Inline};

use super::each_inline;
use crate::app::plugins::code::nodes::{decode, image_mime, valid_key};
use crate::app::plugins::pages::{Blob, MediaSource};
use crate::app::preview::markdown::percent_decode;
use std::sync::Arc;

/// 指向插件事先送来的图片的地址前缀。
const KEY_SCHEME: &str = "winc-image:";

/// Markdown 中一个会加载的图片地址。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ImageRef {
    /// Markdown 中写的地址。
    pub url: String,
    /// 已解码的字节或指向进程图片库的名称。
    pub source: MediaSource,
}

/// 把 `blocks` 中会加载的图片地址按出现的先后返回，重复的地址只登记一次。
/// 解不出图片的 `data:` 地址不登记。
pub(super) fn collect(blocks: &[Block]) -> Vec<ImageRef> {
    let mut refs = Vec::new();
    let mut seen = HashSet::new();
    each_inline(blocks, &mut |inline: &Inline| {
        for image in &inline.images {
            for url in std::iter::once(&image.url).chain(&image.dark) {
                if !seen.insert(url.clone()) {
                    continue;
                }
                if let Some(key) = url.strip_prefix(KEY_SCHEME).filter(|key| valid_key(key)) {
                    refs.push(ImageRef {
                        url: url.clone(),
                        source: MediaSource::Key(Arc::from(key), false),
                    });
                } else if let Some(blob) = data_uri(url) {
                    refs.push(ImageRef {
                        url: url.clone(),
                        source: MediaSource::Blob(blob),
                    });
                }
            }
        }
    });
    refs
}

/// 读取标准 base64 图片或经过网址转义的 SVG 文本。
fn data_uri(url: &str) -> Option<Blob> {
    let rest = url.strip_prefix("data:")?;
    let (meta, payload) = rest.split_once(',')?;
    let mut parts = meta.split(';');
    let mime = image_mime(parts.next()?)?;
    let payload = percent_decode(payload);
    if parts.any(|part| part == "base64") {
        return decode(&payload, mime);
    }
    (mime == "image/svg+xml" && !payload.is_empty() && payload.len() <= super::super::MAX_SVG)
        .then(|| Blob::new(payload.into_bytes(), mime))
}
