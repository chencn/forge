//! Markdown、公式和表格节点的排版：各块交给排版引擎排好，每块占页面中的一行，块之间的间距
//! 取相邻两块外边距的较大值。

use std::hash::Hash;
use std::sync::Arc;

use winc_typeset::{LaidBlock, margins, memo_key};

use super::flow::Flow;
use super::{PageRow, RowKind, TypesetJob};
use crate::app::plugins::pages::{MAX_SPAN_LINKS, Typeset, link_key};
use winc_typeset::{DETAILS, Item};

/// 页面中的一行排版引擎排好的内容。
#[derive(Clone)]
pub(crate) struct TypesetRow {
    /// 排好的块，位置相对行的左上角。
    pub laid: Arc<LaidBlock>,
    /// 这一行的标识：所在节点的散列和块的序号，横向滚动的位置按它记录。
    pub key: u64,
    /// 所属节点的开合与链接范围。
    pub scope: u64,
    /// 块在节点原文中的起始字节。
    pub base: usize,
    /// 块在同一节点中的序号。
    pub(super) index: usize,
    /// 当前已排好的同一节点块数。
    pub(super) count: usize,
    /// 可聚焦链接的首个绘制项和焦点键。
    pub links: Arc<[(usize, Arc<str>)]>,
}

impl std::fmt::Debug for TypesetRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypesetRow")
            .field("height", &self.laid.height)
            .field("key", &self.key)
            .finish()
    }
}

/// 排版块按节点独立保存，每次重排只保留当前布局使用的部分。
#[derive(Debug, Default)]
pub(super) struct Section {
    rows: Vec<TypesetRow>,
}

impl Flow<'_> {
    /// 排出散列为 `hash` 的节点中的 `typeset`，左边为 `x`、宽 `width`，从 `y` 起，返回高度。
    pub(super) fn typeset(
        &mut self,
        hash: u64,
        typeset: &Typeset,
        (x, y, width): (f32, f32, f32),
        rows: &mut Vec<PageRow>,
    ) -> f32 {
        if typeset.blocks.is_empty() {
            return 0.0;
        }
        let empty = Default::default();
        let toggled = self.view.toggled.get(&hash).unwrap_or(&empty);
        let section = memo_key(|hasher| {
            (
                hash,
                width.to_bits(),
                toggled.iter().fold(0u64, |a, b| a ^ b),
            )
                .hash(hasher);
            for image in typeset.images.iter() {
                let (size, failed) = self.m.image(&image.source);
                failed.hash(hasher);
                size.map(|(w, h)| (w.to_bits(), h.to_bits())).hash(hasher);
                if let super::MediaSource::Key(name, _) = &image.source {
                    self.m.asset(name).hash(hasher);
                }
            }
        });
        self.used.push(section);
        let cache = &mut self.sections.entry(section).or_default().rows;
        let start = cache.len();
        let mut end = start;
        for &cost in &typeset.costs[start..] {
            if cost > self.remaining {
                break;
            }
            self.remaining -= cost;
            end += 1;
        }
        self.pending = end < typeset.blocks.len();
        let job = TypesetJob {
            blocks: &typeset.blocks[start..end],
            repeats: typeset.repeats.get(start..end).unwrap_or_default(),
            images: &typeset.images,
            width,
            size: self.size,
            toggled,
        };
        if start < end {
            let mut urls = std::collections::HashSet::<Arc<str>>::new();
            for (i, mut laid) in (start..end).zip(self.m.typeset(&job, self.memo)) {
                let key = memo_key(|hasher| (hash, i).hash(hasher));
                let mut links = Vec::new();
                let mut previous = None;
                for (at, item) in laid.items.iter_mut().enumerate() {
                    let Item::Link {
                        url, occurrence, ..
                    } = item
                    else {
                        continue;
                    };
                    if url.starts_with(DETAILS) || previous == Some(*occurrence) {
                        continue;
                    }
                    previous = Some(*occurrence);
                    if let Some(shared) = urls.get(url.as_ref()) {
                        *url = shared.clone();
                    } else {
                        urls.insert(url.clone());
                    }
                    links.push((at, Arc::from(link_key(key, at))));
                    if links.len() == MAX_SPAN_LINKS {
                        break;
                    }
                }
                cache.push(TypesetRow {
                    laid: Arc::new(laid),
                    key,
                    scope: hash,
                    base: typeset.starts.get(i).copied().unwrap_or_default(),
                    index: i,
                    count: 0,
                    links: links.into(),
                });
            }
        }
        let mut top = y;
        let mut below: Option<f32> = None;
        for (block, row) in typeset.blocks.iter().zip(cache.iter()) {
            let (before, after) = margins(block, self.size, false);
            if let Some(below) = below {
                top += below.max(before);
            }
            let h = row.laid.height;
            rows.push(PageRow {
                anchor: self.anchor,
                target: None,
                x,
                y: top,
                h,
                w: width,
                kind: RowKind::Typeset(TypesetRow {
                    count: cache.len(),
                    ..row.clone()
                }),
            });
            top += h;
            below = Some(after);
        }
        top - y
    }
}
