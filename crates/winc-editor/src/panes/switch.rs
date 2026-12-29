//! 拆分、切换和合并窗格：标签换成另一个窗格的，各文档换上它在那个窗格里的视图状态。

use super::*;
use crate::{Document, DocumentId, Editor};

impl Editor {
    /// 前台窗格的标签，按标签栏中的顺序。
    pub fn tabs(&self) -> &[Document] {
        &self.documents[..self.panes.shown]
    }

    /// 前台窗格的标签个数。
    pub fn tab_count(&self) -> usize {
        self.panes.shown
    }

    /// 记住当前标签从本窗格的哪个标签打开，供关闭时返回。
    pub fn set_tab_opener(&mut self, source: DocumentId) {
        if let Some(tab) = self.active().map(|d| d.id)
            && tab != source
            && self.tabs().iter().any(|d| d.id == source)
        {
            self.panes.openers.insert((self.panes.focused, tab), source);
        }
    }

    /// 返回窗格 `pane` 的标签（文档编号，按标签栏中的顺序）和当前标签。
    pub fn pane_tabs(&self, pane: PaneId) -> (Vec<DocumentId>, Option<DocumentId>) {
        if pane == self.panes.focused {
            let tabs = self.tabs().iter().map(|d| d.id).collect();
            return (tabs, self.active().map(|d| d.id));
        }
        self.panes
            .other(pane)
            .map_or((Vec::new(), None), |p| (p.tabs.clone(), p.active))
    }

    /// 把前台窗格按 `axis` 拆开，新窗格在后（右边或下边），打开当前标签，光标和滚动位置相同，
    /// 并成为前台。没有当前标签时不拆，返回 `None`。
    pub fn split(&mut self, axis: Axis) -> Option<PaneId> {
        let doc = self.active()?.id;
        self.split_with(axis, false, doc, self.panes.focused)
    }

    /// 把前台窗格按 `axis` 拆开，新窗格在后（`before` 为真时在前），只打开文档 `doc`，光标和
    /// 滚动位置取它在窗格 `from` 里的，并成为前台。`doc` 不存在时不拆，返回 `None`。
    pub fn split_with(
        &mut self,
        axis: Axis,
        before: bool,
        doc: DocumentId,
        from: PaneId,
    ) -> Option<PaneId> {
        let index = self.index_of(doc)?;
        let new = self.panes.allocate();
        let focused = self.panes.focused;
        self.panes.tree.split(focused, axis, new, before);
        self.documents[index].copy_view(from, new);
        self.panes.others.push(PaneTabs {
            id: new,
            tabs: vec![doc],
            active: Some(doc),
        });
        self.focus_pane(new);
        Some(new)
    }

    /// 把前台窗格换成 `pane`；`pane` 已在前台或不存在时返回 `false`。
    pub fn focus_pane(&mut self, pane: PaneId) -> bool {
        let Some(at) = self.panes.others.iter().position(|p| p.id == pane) else {
            return false;
        };
        let old = self.panes.focused;
        let leaving = PaneTabs {
            id: old,
            tabs: self.tabs().iter().map(|d| d.id).collect(),
            active: self.active().map(|d| d.id),
        };
        let entering = std::mem::replace(&mut self.panes.others[at], leaving);
        self.enter(entering);
        true
    }

    /// 让窗格 `entering` 到前台：它的标签排到 `documents` 的最前面，换上它的视图状态。
    fn enter(&mut self, entering: PaneTabs) {
        let mut shown = 0;
        for id in &entering.tabs {
            let at = self.plugin_document_index(*id).or_else(|| {
                self.documents[shown..]
                    .iter()
                    .position(|d| d.id == *id)
                    .map(|offset| shown + offset)
            });
            if let Some(at) = at.filter(|&at| at >= shown) {
                if at != shown {
                    self.documents.swap(shown, at);
                    self.plugin_swapped(shown, at);
                }
                shown += 1;
            }
        }
        self.panes.shown = shown;
        self.panes.focused = entering.id;
        // 只有也开在别的窗格里的文档需要换视图状态。
        for doc in &mut self.documents[..self.panes.shown] {
            doc.show_in(entering.id, None);
        }
        let active = entering.active.and_then(|id| self.index_of(id));
        self.active = active
            .filter(|&at| at < self.panes.shown)
            .or((self.panes.shown > 0).then_some(0));
    }

    /// 让只在其他窗格里打开的第 `index` 个文档也成为前台窗格的标签（排在同组末尾），返回它的标签
    /// 序号；已是前台窗格的标签时直接返回 `index`。
    pub fn bring(&mut self, index: usize) -> usize {
        let from = (self.documents.get(index)).and_then(|doc| {
            (self.panes.others.iter())
                .find(|p| p.tabs.contains(&doc.id))
                .map(|p| p.id)
        });
        self.bring_from(index, from)
    }

    /// 让文档 `doc` 成为前台窗格的标签，光标和滚动位置取它在窗格 `from` 里的；返回它的标签
    /// 序号，`doc` 不存在时返回 `None`。
    pub fn adopt_tab(&mut self, doc: DocumentId, from: PaneId) -> Option<usize> {
        let index = self.index_of(doc)?;
        Some(self.bring_from(index, Some(from)))
    }

    fn bring_from(&mut self, index: usize, from: Option<PaneId>) -> usize {
        let shown = self.panes.shown;
        if index < shown {
            return index;
        }
        let mut doc = self.documents.remove(index);
        doc.show_in(self.panes.focused, from);
        self.insert_visible_tab(doc, Some(index))
    }

    /// 前台窗格没有标签、又不是唯一的窗格时去掉它，前台换成它后面的窗格（没有时换成前面的）；
    /// 返回是否去掉了。
    pub fn drop_empty_pane(&mut self) -> bool {
        if self.panes.shown != 0 || !self.panes.is_split() {
            return false;
        }
        let gone = self.panes.focused;
        let order = self.panes.tree.panes();
        let at = order.iter().position(|p| *p == gone).unwrap_or(0);
        let next = order.get(at + 1).or(order.get(at.wrapping_sub(1))).copied();
        let Some(next) = next.and_then(|n| self.panes.others.iter().position(|p| p.id == n)) else {
            return false;
        };
        self.panes.tree.remove(gone);
        let entering = self.panes.others.remove(next);
        self.panes.clear_expanded_if_single();
        for doc in &mut self.documents {
            doc.forget_view(gone);
        }
        self.enter(entering);
        true
    }

    /// 把前台以外的窗格 `pane` 中的文档 `doc` 去掉；窗格因此没有标签时连窗格一起去掉。
    ///
    /// 只调整窗格，不关闭文档：调用方确认文档仍是某个窗格的标签。
    pub fn remove_from_pane(&mut self, pane: PaneId, doc: DocumentId) {
        let Some(at) = self.panes.others.iter().position(|p| p.id == pane) else {
            return;
        };
        let Some(slot) = self.panes.others[at].tabs.iter().position(|id| *id == doc) else {
            return;
        };
        let opener = self.panes.take_opener(pane, doc);
        let other = &mut self.panes.others[at];
        other.tabs.remove(slot);
        if other.active == Some(doc) {
            other.active = opener.or_else(|| other.tabs.get(slot).or(other.tabs.last()).copied());
        }
        if other.tabs.is_empty() {
            self.panes.others.remove(at);
            self.panes.tree.remove(pane);
            self.panes.clear_expanded_if_single();
        }
        if let Some(document) = self.documents.iter_mut().find(|d| d.id == doc) {
            document.forget_view(pane);
        }
    }

    /// 合并全部窗格：其他窗格的标签依次加到前台窗格的同组末尾（已有的不重复）。
    pub fn unsplit(&mut self) {
        let others = std::mem::take(&mut self.panes.others);
        for pane in &others {
            for id in &pane.tabs {
                if let Some(index) = self.index_of(*id).filter(|&i| i >= self.panes.shown) {
                    self.bring_from(index, Some(pane.id));
                }
            }
        }
        for doc in &mut self.documents {
            for pane in &others {
                doc.forget_view(pane.id);
            }
        }
        self.panes
            .openers
            .retain(|&(pane, _), _| pane == self.panes.focused);
        self.panes.tree = Node::Pane(self.panes.focused);
        self.panes.clear_expanded_if_single();
    }

    /// 前台窗格里固定的标签数；它们排在最左边。
    pub(crate) fn pinned_tabs(&self) -> usize {
        self.tabs().iter().filter(|doc| doc.is_pinned()).count()
    }

    /// 固定或取消固定前台窗格的第 `index` 个标签：固定的移到固定标签的末尾，取消固定的移到
    /// 固定标签之后。
    pub fn pin_tab(&mut self, index: usize, pinned: bool) {
        self.pin_tabs(&[index], pinned);
    }

    /// 一起固定或取消固定前台窗格的标签，保留组内顺序和当前文档。
    pub fn pin_tabs(&mut self, indices: &[usize], pinned: bool) {
        let active = self.active().map(|doc| doc.id);
        let tabs = &mut self.documents[..self.panes.shown];
        let mut changed = false;
        for &index in indices {
            if let Some(doc) = tabs.get_mut(index)
                && doc.is_pinned() != pinned
            {
                doc.set_pinned(pinned);
                changed = true;
            }
        }
        if !changed {
            return;
        }
        tabs.sort_by_key(|doc| !doc.is_pinned());
        self.active = active.and_then(|id| tabs.iter().position(|doc| doc.id == id));
        if !self.page_slots.is_empty() {
            for (index, doc) in tabs.iter().enumerate() {
                if let Some(slot) = self.page_slots.get_mut(&doc.id) {
                    *slot = index;
                }
            }
        }
        self.plugin_indices_changed(0);
        // 固定状态属于文档，同一文档在其他窗格中的位置也要随之调整。
        self.order_pinned_tabs();
    }

    /// 把第 `from` 个标签移动到第 `to` 个的位置，活动标签仍然指向同一个文档。
    ///
    /// 固定的标签只能在固定的标签之间移动，其余的标签排在它们之后；`to` 越过界线时停在界线上。
    /// `from` 或 `to` 越界，或二者相等时不做任何改动。
    pub fn move_document(&mut self, from: usize, to: usize) {
        let shown = self.panes.shown;
        if from >= shown || to >= shown {
            return;
        }
        let pins = self.pinned_tabs();
        let to = if self.documents[from].is_pinned() {
            to.min(pins.saturating_sub(1))
        } else {
            to.max(pins)
        };
        if from == to {
            return;
        }

        let document = self.documents.remove(from);
        self.documents.insert(to, document);
        self.page_moved(from, to);
        self.plugin_indices_changed(from.min(to));

        self.active = self.active.map(|active| match active {
            a if a == from => to,
            a if from < a && a <= to => a - 1,
            a if to <= a && a < from => a + 1,
            a => a,
        });
    }

    /// 后台窗格各自保留组内顺序，活动标签按文档编号记录，不受重排影响。
    pub(crate) fn order_pinned_tabs(&mut self) {
        if self.panes.others.is_empty() {
            return;
        }
        let pinned: std::collections::HashSet<_> = self
            .documents
            .iter()
            .filter(|doc| doc.is_pinned())
            .map(|doc| doc.id)
            .collect();
        for pane in &mut self.panes.others {
            pane.tabs.sort_by_key(|id| !pinned.contains(id));
        }
    }

    /// 按窗格树和各窗格的标签恢复拆分：`panes` 中每一项是（窗格编号，标签，当前标签）。
    ///
    /// 第一个窗格成为前台；标签中已关闭的文档略去，没有任何标签的窗格不恢复。
    pub fn restore_panes(&mut self, tree: Node, panes: Vec<PaneTabs>) {
        let ids = tree.panes();
        let panes: Vec<PaneTabs> = (panes.into_iter())
            .filter(|p| ids.contains(&p.id))
            .map(|mut p| {
                p.tabs.retain(|id| self.index_of(*id).is_some());
                p
            })
            .filter(|p| !p.tabs.is_empty())
            .collect();
        let mut tree = tree;
        for id in &ids {
            if !panes.iter().any(|p| p.id == *id) {
                tree.remove(*id);
            }
        }
        let Some(first) = tree.panes().first().copied() else {
            return;
        };
        let Some(at) = panes.iter().position(|p| p.id == first) else {
            return;
        };
        self.panes.others = panes;
        self.order_pinned_tabs();
        let entering = self.panes.others.remove(at);
        self.panes.next = ids.iter().map(|p| p.0 + 1).max().unwrap_or(1);
        self.panes.tree = tree;
        self.panes.openers.clear();
        self.panes.clear_expanded_if_single();
        // 恢复时各窗格的视图状态都从开头开始。
        self.enter(entering);
        // 不属于任何窗格的文档（现场之外恢复的备份）放进前台窗格。
        let orphans: Vec<DocumentId> = (self.documents[self.panes.shown..].iter())
            .map(|d| d.id)
            .filter(|id| !self.panes.elsewhere(*id))
            .collect();
        for id in orphans {
            if let Some(index) = self.index_of(id) {
                self.bring(index);
            }
        }
    }
}
