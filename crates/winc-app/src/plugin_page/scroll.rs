//! 显式定位从内向外滚动。内容变化时只记录可见行，在新布局中按标识查找坐标。

use super::*;

fn expose(scroll: f32, top: f32, h: f32, room: f32) -> f32 {
    scroll.max(top + h - room).min(top)
}

impl PageRow {
    fn expose(&self, view: &mut PageView, (top, h): (f32, f32)) -> Option<(f32, f32)> {
        let RowKind::Container {
            key,
            content,
            pad,
            end,
            ..
        } = &self.kind
        else {
            return None;
        };
        let room = self.h - 2.0 * pad;
        let max = (content.h - room).max(0.0);
        let mut offset = 0.0;
        if let Some(id) = key {
            let old = view.offset(id, max, *end);
            offset = expose(old, top, h, room).clamp(0.0, max);
            view.set_offset(id, offset, max, *end);
        }
        Some((self.y + pad + (top - offset).max(0.0), h.min(room)))
    }
}

impl Laid {
    /// 链接和匿名标签使用内部焦点标识，不在节点索引中。
    fn local_focus(&self, key: &str, view: &mut PageView) -> Option<(f32, f32)> {
        for row in &self.rows {
            if let RowKind::Container { content, .. } = &row.kind {
                if let Some(span) = content.local_focus(key, view) {
                    return row.expose(view, span);
                }
            } else if let Some(span) = row.focus_box(key, None) {
                return Some(span);
            }
        }
        None
    }
}

impl PageLayout {
    /// 顶层按钮可合并成块，块内的顺序与节点路径的字典序相同。
    fn position(&self, tree: &PageTree, id: &str) -> Option<(&TopBlock, &Position)> {
        let path = tree.path(id)?;
        let first = usize::from(*path.first()?);
        let at = self.blocks.partition_point(|block| block.first <= first);
        let block = self.blocks.get(at.checked_sub(1)?)?;
        let nodes = &block.laid.anchors;
        let index = nodes
            .binary_search_by(|node| tree.path(&node.id).cmp(&Some(path)))
            .ok()?;
        Some((block, &nodes[index]))
    }

    /// 未排到的节点可能已经登记位置，此时高度仍为零。
    pub(crate) fn placed(&self, tree: &PageTree, id: &str) -> bool {
        self.position(tree, id).is_some_and(|(_, pos)| pos.h > 0.0)
    }

    /// 只沿目标的容器路径滚动，逐层传递可见的光标行或控件范围。
    pub(crate) fn reveal(
        &self,
        page: &mut PluginPage,
        key: &str,
        caret: Option<(f32, f32)>,
        (height, pad_top, pad_bottom): (f32, f32, f32),
    ) {
        let PageState::Ready(tree) = &page.state else {
            return;
        };
        let target = if let Some((block, pos)) = self.position(tree, key) {
            let mut laid = &*block.laid;
            let mut parents = [None; MAX_DEPTH];
            for (slot, &index) in parents.iter_mut().zip(&pos.route) {
                if index == 0 {
                    break;
                }
                let row = &laid.rows[usize::from(index - 1)];
                let RowKind::Container { content, .. } = &row.kind else {
                    return;
                };
                *slot = Some(row);
                laid = content;
            }
            let mut span = caret
                .map(|(y, h)| (pos.y + y, h))
                .or_else(|| {
                    let row = laid.rows.get(usize::from(pos.row))?;
                    if matches!(row.kind, RowKind::AccordionHead { .. }) {
                        return laid.rows[usize::from(pos.row)..]
                            .iter()
                            .find_map(|row| row.focus_box(key, None));
                    }
                    if let RowKind::Tree(id, rows) = &row.kind {
                        let (y, h) = rows.cursor_box(page.view.trees.get(id))?;
                        return Some((row.y + y, h));
                    }
                    row.focus_box(key, page.option_cursor(key))
                })
                .unwrap_or((pos.y, pos.h));
            for row in parents.into_iter().rev().flatten() {
                let Some(next) = row.expose(&mut page.view, span) else {
                    return;
                };
                span = next;
            }
            Some((block.y + span.0, span.1))
        } else if key.starts_with(crate::app::plugins::pages::URL_KEY) || key.ends_with(HIGH) {
            self.blocks.iter().find_map(|block| {
                let (y, h) = block.laid.local_focus(key, &mut page.view)?;
                Some((block.y + y, h))
            })
        } else {
            None
        };
        if let Some((top, h)) = target {
            let cap = ((height - h) * 0.5).max(0.0);
            let top_margin = caret.map_or(pad_top, |(_, line)| line).min(cap);
            let bottom_margin = caret.map_or(pad_bottom, |(_, line)| line).min(cap);
            page.scroll = expose(
                page.scroll,
                top + pad_top - top_margin,
                h,
                height - top_margin - bottom_margin,
            )
            .clamp(0.0, self.max_scroll);
        }
    }

    /// 记录已排好的可见范围，分帧排版时保留上一次完整布局的坐标。
    pub(crate) fn remember(&self, view: &mut PageView, scroll: f32, focus: Option<&str>) {
        if self.pending || !view.anchors.is_empty() || (scroll == 0.0 && view.offsets.is_empty()) {
            return;
        }
        let (height, pad) = self.viewport;
        let first = self
            .blocks
            .partition_point(|b| b.y + b.laid.h <= scroll - pad);
        let mut best = None;
        for block in &self.blocks[first..] {
            let origin = block.y - scroll;
            if origin >= height - pad {
                break;
            }
            let mut scan = Visible {
                view,
                focus,
                nodes: &block.laid.anchors,
            };
            scan.rows(&block.laid, origin, -pad, height - pad, &mut best);
        }
        if scroll > 0.0
            && let Some(node) = best
        {
            view.anchors.push((None, node.id, node.item, node.y));
        }
    }

    /// 先恢复内层偏移，再用校正后的子节点位置恢复外层，避免同一位移重复计算。
    pub(crate) fn restore(&self, page: &mut PluginPage) {
        let PageState::Ready(tree) = &page.state else {
            return;
        };
        let mut anchors = std::mem::take(&mut page.view.anchors);
        for (owner, id, item, old) in anchors.drain(..) {
            let Some((block, pos)) = self.position(tree, &id) else {
                continue;
            };
            let mut laid = &*block.laid;
            let mut y = block.y + pos.y;
            let mut limit = None;
            for &at in pos.route.iter().take_while(|&&at| at != 0) {
                let row = &laid.rows[usize::from(at - 1)];
                let RowKind::Container {
                    key,
                    content,
                    pad,
                    end,
                    ..
                } = &row.kind
                else {
                    break;
                };
                y += row.y + pad;
                if let Some(key) = key {
                    let max = (content.h - (row.h - 2.0 * pad)).max(0.0);
                    if owner.as_ref() == Some(key) && !end {
                        limit = Some(max);
                        y = pos.y;
                    } else {
                        y -= page.view.offset(key, max, *end);
                    }
                }
                laid = content;
            }
            if let Some(item) = item {
                let row = laid.rows.get(usize::from(pos.row));
                let Some(RowKind::Tree(_, rows)) = row.map(|row| &row.kind) else {
                    continue;
                };
                // 这一项已不再显示时保持原来的滚动量。
                let Some(top) = rows.top_of(&item) else {
                    continue;
                };
                y += top;
            }
            if let Some(key) = owner {
                if let Some(max) = limit
                    && page.view.offset(&key, max, false) > 0.0
                {
                    page.view
                        .set_offset(&key, (y - old).clamp(0.0, max), max, false);
                }
            } else if page.scroll > 0.0 {
                page.scroll = (y - old).clamp(0.0, self.max_scroll);
            }
        }
        page.view.anchors = anchors;
    }
}

struct Candidate {
    id: Arc<str>,
    /// 节点为树形列表时，最上面完整可见的一行所示的项。
    item: Option<Arc<str>>,
    y: f32,
    focused: bool,
}

struct Visible<'a> {
    view: &'a mut PageView,
    focus: Option<&'a str>,
    nodes: &'a [Position],
}

impl Visible<'_> {
    fn rows(
        &mut self,
        laid: &Laid,
        origin: f32,
        top: f32,
        bottom: f32,
        best: &mut Option<Candidate>,
    ) {
        laid.visible(top - origin, bottom - origin, |row| {
            let mut candidate = row
                .anchor
                .and_then(|at| self.nodes.get(usize::from(at)))
                .map(|pos| Candidate {
                    id: pos.id.clone(),
                    item: None,
                    y: origin + pos.y,
                    focused: self.focus.is_some_and(|key| row.holds(key)),
                });
            if let RowKind::Tree(_, rows) = &row.kind
                && let Some(node) = &mut candidate
                && let Some((item, y)) = rows.first_below(top - origin - row.y)
            {
                node.item = Some(item);
                node.y = origin + row.y + y;
            }
            if let RowKind::Container {
                key,
                content,
                pad,
                end,
                ..
            } = &row.kind
            {
                let start = origin + row.y + pad;
                let room = row.h - 2.0 * pad;
                let max = (content.h - room).max(0.0);
                let offset = key
                    .as_ref()
                    .map_or(0.0, |id| self.view.offset(id, max, *end));
                let mut child = None;
                let lo = top.max(start);
                let hi = bottom.min(start + room);
                if lo < hi {
                    self.rows(content, start - offset, lo, hi, &mut child);
                }
                if let Some(inner) = child {
                    if let Some(key) = key
                        && !end
                        && offset > 0.0
                    {
                        self.view.anchors.push((
                            Some(key.clone()),
                            inner.id.clone(),
                            inner.item.clone(),
                            inner.y - start,
                        ));
                    }
                    if inner.focused || candidate.is_none() || key.is_none() && start < top {
                        candidate = Some(inner);
                    }
                }
            }
            if let Some(node) = candidate
                && best.as_ref().is_none_or(|old| {
                    node.focused && !old.focused || node.focused == old.focused && node.y < old.y
                })
            {
                *best = Some(node);
            }
        });
    }
}
