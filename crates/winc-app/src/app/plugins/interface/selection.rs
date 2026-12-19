//! 在后台准备留在磁盘上的文档选区。

use winc_core::Selection;
use winc_editor::{Content, Document};

use super::*;

const SELECTION_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SelectionKey {
    doc: DocumentId,
    revision: u64,
    range: Selection,
}

impl SelectionKey {
    fn for_doc(doc: &Document) -> Option<Self> {
        let range = doc.selection;
        (doc.text().is_large() && !range.is_empty() && range.range().len() <= SELECTION_LIMIT)
            .then_some(Self {
                doc: doc.id,
                revision: doc.revision,
                range,
            })
    }
}

/// 在后台读出的主选区及其对应的文档版本。
#[derive(Debug)]
pub struct LargeSelection {
    key: SelectionKey,
    text: Option<String>,
}

impl App {
    pub(in crate::app) fn large_plugin_selection(&self) -> Option<&str> {
        let selection = self.plugins.as_ref()?.interface.large_selection.as_ref()?;
        (SelectionKey::for_doc(self.editor.active()?) == Some(selection.key))
            .then_some(selection.text.as_deref())
            .flatten()
    }

    pub(in crate::app) fn sync_plugin_selection(&mut self) {
        if self.showing_background_pane() {
            return;
        }
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let doc = self
            .editor
            .active()
            .filter(|_| plugins.active.reads_selection);
        let key = doc.and_then(SelectionKey::for_doc);
        let ui = &mut plugins.interface;
        if ui.selection_requested == key {
            return;
        }
        ui.selection_requested = key;
        ui.large_selection = None;
        let (Some(key), Some(Content::Large(content))) = (key, doc.map(Document::text)) else {
            return;
        };
        let Ok(content) = content.try_clone() else {
            return;
        };
        let read = move || {
            let content = Content::Large(Box::new(content));
            let text = content.text_range(key.range.from(), key.range.to(), SELECTION_LIMIT as u64);
            LargeSelection { key, text }
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginLargeSelection(read()));
            });
        } else {
            self.receive_large_plugin_selection(read());
        }
    }

    pub(in crate::app) fn receive_large_plugin_selection(&mut self, selection: LargeSelection) {
        let Some(plugins) = &mut self.plugins else {
            return;
        };
        let ui = &mut plugins.interface;
        if ui.selection_requested == Some(selection.key) {
            ui.large_selection = Some(selection);
            ui.invalidate_buttons();
            self.request_redraw();
        }
    }
}
