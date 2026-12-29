//! 窗口内的颜色、行标记和标注共用字节限额，优先回收最早更新的不可见文档。

use super::*;

pub(super) const LIMIT: usize = 64 << 20;

#[derive(Default, Debug)]
pub(super) struct Budget {
    used: usize,
    serial: u64,
    charges: HashMap<DocumentId, (u64, usize)>,
    order: BTreeMap<u64, DocumentId>,
    pub(super) visible: Vec<DocumentId>,
}

#[derive(Default, PartialEq, Eq)]
pub(super) enum Refresh {
    #[default]
    Current,
    Evicted,
    Queued,
}

impl Budget {
    fn release(&mut self, id: DocumentId) {
        if let Some((at, bytes)) = self.charges.remove(&id) {
            self.order.remove(&at);
            self.used -= bytes;
        }
    }
}

impl CodeProcesses {
    /// 只重新计量有变动的文档。
    pub(super) fn charge(&mut self, id: DocumentId) {
        let b = &mut self.decorations;
        b.release(id);
        let bytes = self.colors.get(&id).map_or(0, |list| {
            list.capacity() * size_of::<colors::Colors>()
                + list.iter().map(colors::Colors::bytes).sum::<usize>()
        }) + self.line_marks.get(&id).map_or(0, marks::LineMarks::bytes)
            + self.notes.get(&id).map_or(0, annotations::Notes::bytes);
        if bytes != 0 {
            b.serial += 1;
            b.charges.insert(id, (b.serial, bytes + 512));
            b.order.insert(b.serial, id);
            b.used += bytes + 512;
        }
    }

    /// 每轮回收的文档数有上限，无法容纳时放弃本次写入的文档缓存。
    pub(super) fn trim(&mut self, id: DocumentId, editor: &Editor) {
        self.charge(id);
        let b = &mut self.decorations;
        let visible = |doc: DocumentId| {
            editor.active().is_some_and(|d| d.id == doc)
                || editor
                    .panes
                    .others
                    .iter()
                    .any(|pane| pane.active == Some(doc))
        };
        for step in 0..=documents::CHECKS {
            if b.used <= LIMIT {
                break;
            }
            let victim = if step == documents::CHECKS || !visible(id) {
                id
            } else {
                b.order
                    .values()
                    .take(documents::CHECKS)
                    .copied()
                    .find(|&d| !visible(d))
                    .unwrap_or(id)
            };
            b.release(victim);
            let colors = self.colors.remove(&victim);
            let marks = self.line_marks.remove(&victim);
            let notes = self.notes.remove(&victim);
            for (name, process) in &mut self.running {
                if (colors
                    .as_ref()
                    .is_some_and(|list| list.iter().any(|c| c.belongs(name)))
                    || marks.as_ref().is_some_and(|m| m.contains(name))
                    || notes.as_ref().is_some_and(|n| n.contains(name)))
                    && let Some(followed) = process.followed.get_mut(&victim)
                {
                    followed.refresh = Refresh::Evicted;
                }
            }
        }
    }
}
