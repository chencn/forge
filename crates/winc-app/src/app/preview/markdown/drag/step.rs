//! 块把手菜单的上移 / 下移操作，以及拖动放置边界的判定与换算。

use winc_preview::markdown::Markdown;

use super::{Boundary, Element, ItemShape, drag_ready, drop, element_movable, rewrite};
use crate::app::App;
use crate::app::preview::markdown::laid::Laid;

/// 块上移或下移的方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MoveDir {
    /// 上移一格。
    Up,
    /// 下移一格。
    Down,
}

/// 计算 `element` 沿 `dir` 方向移动一格的目标边界，不可移动时返回 `None`。
fn move_target(app: &App, element: Element, dir: MoveDir) -> Option<Boundary> {
    if !drag_ready(app) || !element_movable(app, element) {
        return None;
    }
    let md = &app.preview.markdown;
    let (laid, parsed) = (md.layout.as_ref()?, md.parsed.as_ref()?);
    if laid.source != md.parse_serial {
        return None;
    }
    let target = match element {
        Element::Item { block, item } => {
            let list = md.drag.list_items(app, block)?;
            let count = list.ranges.len();
            let slot = match dir {
                MoveDir::Up => item.checked_sub(1)?,
                MoveDir::Down if item + 1 < count => item + 2,
                MoveDir::Down => return None,
            };
            Boundary::Item(slot)
        }
        Element::Block(block) => {
            let (count, len) = (laid.blocks.len(), parsed.len);
            match dir {
                MoveDir::Up => {
                    let prev = (0..block)
                        .rev()
                        .find(|&i| drop::visible_block(laid, parsed, len, i))?;
                    Boundary::Block(prev)
                }
                MoveDir::Down => {
                    let next =
                        (block + 1..count).find(|&i| drop::visible_block(laid, parsed, len, i))?;
                    let after_next = (next + 1..count)
                        .find(|&i| drop::visible_block(laid, parsed, len, i))
                        .unwrap_or(count);
                    Boundary::Block(after_next)
                }
            }
        }
    };
    boundary_effective(app, parsed, element, target).then_some(target)
}

/// `element` 是否可以沿 `dir` 方向移动一格。
pub(crate) fn can_move_markdown_block(app: &App, element: Element, dir: MoveDir) -> bool {
    move_target(app, element, dir).is_some()
}

impl App {
    /// 将 `element` 沿 `dir` 方向移动一格，返回是否改动了文档。
    pub(in crate::app) fn move_markdown_block(&mut self, element: Element, dir: MoveDir) -> bool {
        if !self.check_markdown_editable() {
            return false;
        }
        let Some(target) = move_target(self, element, dir) else {
            return false;
        };
        let moved = {
            let md = &self.preview.markdown;
            let Some(doc) = self.editor.active() else {
                return false;
            };
            let (Some(laid), Some(rope)) = (md.layout.as_ref(), doc.text().rope()) else {
                return false;
            };
            match (element, target) {
                (Element::Block(block), Boundary::Block(slot)) => {
                    let eol = doc.line_ending.as_str();
                    rewrite::moved_block(rope, &laid.ranges, block, slot, eol)
                }
                (Element::Item { block, item }, Boundary::Item(slot)) => {
                    let Some(range) = laid.ranges.get(block) else {
                        return false;
                    };
                    let len = rope.len_bytes();
                    let start = range.start.min(len);
                    let text = rope
                        .byte_slice(start..range.end.min(len).max(start))
                        .to_string();
                    let Some(list) = md.drag.list_items(self, block) else {
                        return false;
                    };
                    rewrite::moved_list_text(&text, start, &list, item, slot)
                }
                _ => None,
            }
        };
        let Some(moved) = moved else {
            return false;
        };
        if !self.commit_text_move(&moved) {
            return false;
        }
        self.preview.markdown.slide = true;
        self.preview.markdown.goal = None;
        self.preview.markdown.line_end = None;
        self.preview.markdown.selection = None;
        self.preview.markdown.editing = None;
        self.preview.markdown.followed = self
            .live_caret_source()
            .zip(self.editor.active())
            .map(|(source, doc)| (doc.id, source, doc.revision));
        true
    }
}

/// 返回列表项边界：距离内容坐标 `y` 最近的项起点，或列表末尾。
pub(super) fn item_target(app: &App, block: usize, y: f32, up: bool) -> Option<(usize, f32)> {
    let layout = app.preview.markdown.layout.as_ref()?;
    let items = app.preview.markdown.drag.list_items(app, block)?;
    let shapes = app
        .preview
        .markdown
        .drag
        .item_shapes(layout, block, &items)?;
    // 向上拖时指针进入某一项的下边缘即插到该项之前，向下拖时进入上边缘即插到该项之后：
    // 指针进入相邻项时该项立即让位，不必越过该项的中线。
    let edge = |shape: &ItemShape| if up { shape.bottom } else { shape.top };
    let slot = (shapes.iter())
        .position(|shape| y < edge(shape))
        .unwrap_or(shapes.len());
    let end = layout.tops[block] + layout.blocks[block].block.height;
    let boundary = shapes.get(slot).map_or(end, |shape| shape.top);
    Some((slot, boundary))
}

/// 目标边界是否可以放置并会改变顺序。
///
/// 原位和紧邻原位不改变顺序；文首 front matter 之前、收起的一节之中（含该节与下一个标题之间）
/// 不可放置。
pub(super) fn boundary_effective(
    app: &App,
    parsed: &Markdown,
    element: Element,
    target: Boundary,
) -> bool {
    let Some(laid) = app.preview.markdown.layout.as_ref() else {
        return false;
    };
    match (element, target) {
        (Element::Block(block), Boundary::Block(target)) => {
            let (count, len) = (laid.blocks.len(), parsed.len);
            let placeable = target == count || drop::visible_block(laid, parsed, len, target);
            let next = (block + 1..count)
                .find(|&i| drop::visible_block(laid, parsed, len, i))
                .unwrap_or(count);
            placeable
                && target != block
                && target != next
                && !drop::inside_fold(laid, parsed, len, target)
                && !(target == 0 && drop::front_matter(app))
        }
        (Element::Item { item, .. }, Boundary::Item(slot)) => slot != item && slot != item + 1,
        _ => false,
    }
}

/// 返回距离内容坐标 `y` 最近的块边界序号：插到第几块之前，等于块数时表示插到最后。
///
/// 看不见的块和脚注不算边界（见 [`drop::visible_block`]）：放在这些块之前的位置会被误认为
/// 移到了别处。收起的标题之前可以放置；front matter 之前、收起的一节之中的边界仍会返回，由
/// [`boundary_effective`] 判为不可放置，不显示插入框。
pub(super) fn boundary_near(laid: &Laid, parsed: &Markdown, y: f32, up: bool) -> usize {
    // 向上拖时，指针进入某块的下边界即插到该块之前；向下拖时进入上边界即插到该块之后。
    for i in 0..laid.blocks.len() {
        if !drop::visible_block(laid, parsed, parsed.len, i) {
            continue;
        }
        let edge = if up {
            laid.tops[i] + laid.blocks[i].block.height
        } else {
            laid.tops[i]
        };
        if y < edge {
            return i;
        }
    }
    laid.blocks.len()
}

/// 返回第 `target` 个边界在内容中的纵坐标（逻辑像素）。
pub(super) fn boundary_y(laid: &Laid, target: usize) -> f32 {
    laid.tops.get(target).copied().unwrap_or(laid.height)
}
