//! 按文档合并打开、替换、编辑、语言变化与关闭事件。仅在有文档订阅时启用。

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError, Weak};

use crate::{Document, DocumentId, Editor};

/// 值为真表示文档仍然打开。
type Changes = Mutex<BTreeMap<u64, bool>>;

/// 按下标分批登记文档，按标识合并后续事件。
#[derive(Default)]
pub(crate) struct Events {
    changes: Arc<Changes>,
    positions: BTreeMap<u64, usize>,
    /// 扫描期间换到已扫描区间的文档，按标识补查一次。
    crossed: BTreeSet<u64>,
    /// 分批登记已有文档。标签调序使旧下标失效时重新登记。
    scan: usize,
}

/// 文档在当前窗口中的位置及共享事件队列。
pub(crate) struct Watch {
    changes: Weak<Changes>,
}

impl Document {
    /// 通知订阅方核对当前文档。
    pub(crate) fn plugin_changed(&self) {
        if let Some(changes) = self.plugin_watch.as_ref().and_then(|w| w.changes.upgrade()) {
            changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(self.id.0, true);
        }
    }

    /// 关闭事件取代该文档尚未处理的改动。
    pub(crate) fn plugin_closed(&mut self) {
        if let Some(changes) = self.plugin_watch.take().and_then(|w| w.changes.upgrade()) {
            changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(self.id.0, false);
        }
    }
}

impl Editor {
    /// 返回插件页面的文档下标，不依赖文本订阅的扫描进度。
    pub fn page_index(&self, id: DocumentId) -> Option<usize> {
        let index = *self.page_slots.get(&id)?;
        self.documents
            .get(index)
            .filter(|doc| doc.id == id)
            .map(|_| index)
    }

    /// 标签移动时只更新受影响的页面。
    pub(crate) fn page_moved(&mut self, from: usize, to: usize) {
        if self.page_slots.is_empty() {
            return;
        }
        for slot in self.page_slots.values_mut() {
            if *slot == from {
                *slot = to;
            } else if (from..=to).contains(slot) {
                *slot -= 1;
            } else if (to..=from).contains(slot) {
                *slot += 1;
            }
        }
    }

    /// 有文档订阅时分批核对全部文档，取消订阅时使所有登记失效。
    pub fn watch_plugin_documents(&mut self, enabled: bool) {
        if enabled {
            self.plugin_events.get_or_insert_with(Default::default).scan = 0;
        } else if let Some(events) = self.plugin_events.take() {
            self.retiring_plugins = Some(0);
            crate::background::spawn(move || drop(events));
        }
    }

    /// 分批清除已失效的插件订阅及待发文字，返回是否需要继续清理。
    pub fn retire_plugin_links(&mut self) -> bool {
        let Some(start) = self.retiring_plugins else {
            return false;
        };
        let end = (start + 64).min(self.documents.len());
        for doc in &mut self.documents[start.min(end)..end] {
            doc.retire_plugins();
        }
        self.retiring_plugins = (end < self.documents.len()).then_some(end);
        self.retiring_plugins.is_some()
    }

    /// 标签顺序改变时，从最早受影响的位置继续登记。
    pub(crate) fn plugin_indices_changed(&mut self, start: usize) {
        if let Some(next) = &mut self.retiring_plugins {
            *next = (*next).min(start);
        }
        if let Some(events) = &mut self.plugin_events {
            events.scan = events.scan.min(start);
        }
    }

    /// 窗格交换只更新位置。扫描尚未完成时单独记录跨过扫描位置的文档。
    pub(crate) fn plugin_swapped(&mut self, a: usize, b: usize) {
        if let Some(next) = self.retiring_plugins
            && a.min(b) < next
            && a.max(b) >= next
        {
            self.documents[a.min(b)].retire_plugins();
        }
        if !self.page_slots.is_empty() {
            for index in [a, b] {
                if let Some(slot) = self.page_slots.get_mut(&self.documents[index].id) {
                    *slot = index;
                }
            }
        }
        let Some(events) = &mut self.plugin_events else {
            return;
        };
        for index in [a, b] {
            let doc = &mut self.documents[index];
            if index < events.scan && a.max(b) >= events.scan {
                events.register(doc, index);
                events.crossed.insert(doc.id.0);
            } else if let Some(slot) = events.positions.get_mut(&doc.id.0) {
                *slot = index;
            }
        }
    }

    /// 待投递事件对应的当前文档下标。
    pub fn plugin_document_index(&self, id: DocumentId) -> Option<usize> {
        let index = *self.plugin_events.as_ref()?.positions.get(&id.0)?;
        self.documents
            .get(index)
            .filter(|doc| doc.id == id)
            .map(|_| index)
    }

    /// 在待投递的标识区间内按顺序取出一个登记位置。
    pub fn plugin_document_in(
        &self,
        range: std::ops::RangeInclusive<u64>,
    ) -> Option<(DocumentId, usize)> {
        let (&id, &at) = self.plugin_events.as_ref()?.positions.range(range).next()?;
        Some((DocumentId(id), at))
    }

    /// 当前已有文档中尚未登记的起始下标。
    pub fn plugin_scan_position(&self) -> Option<usize> {
        let scan = self.plugin_events.as_ref()?.scan;
        (scan < self.documents.len()).then_some(scan)
    }

    /// 取出一个需要核对的文档及其当前下标。文档已经关闭时下标为空。
    pub fn next_plugin_document(&mut self) -> Option<(DocumentId, Option<usize>)> {
        let events = self.plugin_events.as_mut()?;
        if let Some(doc) = self.documents.get_mut(events.scan) {
            let index = events.scan;
            events.scan += 1;
            events.register(doc, index);
            events.crossed.remove(&doc.id.0);
            events
                .changes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&doc.id.0);
            return Some((doc.id, Some(index)));
        }
        if let Some(id) = events.crossed.pop_first() {
            let index = events
                .positions
                .get(&id)
                .copied()
                .filter(|&at| self.documents.get(at).is_some_and(|doc| doc.id.0 == id));
            return Some((DocumentId(id), index));
        }
        let (id, open) = events
            .changes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop_first()?;
        let id = DocumentId(id);
        if !open {
            events.positions.remove(&id.0);
        }
        Some((id, events.positions.get(&id.0).copied()))
    }
}

impl Events {
    fn register(&mut self, doc: &mut Document, index: usize) {
        self.positions.insert(doc.id.0, index);
        if doc
            .plugin_watch
            .as_ref()
            .is_none_or(|w| !w.changes.ptr_eq(&Arc::downgrade(&self.changes)))
        {
            doc.plugin_watch = Some(Box::new(Watch {
                changes: Arc::downgrade(&self.changes),
            }));
        }
    }
}
