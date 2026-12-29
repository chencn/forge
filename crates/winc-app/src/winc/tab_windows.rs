//! 标签页在编辑器窗口之间的转移。

use super::*;
use winc_editor::{DocumentId, display_name, display_path};

/// 待移动文档的标识、开始解析时的路径和解析后的真实路径。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovingTab {
    pub(crate) id: DocumentId,
    pub(crate) path: Option<PathBuf>,
    pub(crate) real: Option<PathBuf>,
}

impl Winc {
    pub(super) fn move_to_new_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        from: WindowKey,
        documents: Handoff,
    ) {
        // 不能新建窗口时将文档放回来源窗口；新建后立即接管移入的文档，不触发启动视图。
        self.open_handoff_window(event_loop, Some(from), documents);
    }

    pub(super) fn copy_to_new_window(&mut self, event_loop: &ActiveEventLoop, documents: Handoff) {
        self.open_handoff_window(event_loop, None, documents);
    }

    fn open_handoff_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        fallback: Option<WindowKey>,
        documents: Handoff,
    ) {
        let key = self
            .new_window_for_content(event_loop, None, None, true)
            .or(fallback);
        if let Some(app) = key.and_then(|key| self.by_key(key)) {
            app.adopt_documents(documents.take());
        }
    }

    /// 按窗口顺序列出目标，重名时附上路径或窗口编号。
    pub(crate) fn pick_tab_window(&mut self, from: WindowKey, ids: Vec<DocumentId>) {
        let windows: Vec<_> = self
            .windows
            .iter()
            .filter(|s| s.key != from && s.app.accepts_moved_tabs())
            .map(|s| {
                let editor = &s.app.editor;
                let (name, path) = if let Some(root) = editor.root() {
                    (display_name(root), Some(root))
                } else if let Some(doc) = editor.active() {
                    (doc.name(), doc.path.as_deref())
                } else {
                    (winc_i18n::t!("workspace-sidebar-no-folder").into(), None)
                };
                (s.key, name, path)
            })
            .collect();
        if windows.is_empty() {
            return;
        }
        let rows = windows
            .iter()
            .map(|&(key, ref name, path)| {
                let same = |(k, n, _): &(WindowKey, _, _)| *k != key && n == name;
                let label = if !windows.iter().any(same) {
                    name.to_string()
                } else if let Some(path) = path
                    && !windows.iter().any(|row| same(row) && row.2 == Some(path))
                {
                    format!("{name} ({})", display_path(path, None))
                } else {
                    format!("{name} #{}", key.0)
                };
                (key, label)
            })
            .collect();
        if let Some(source) = self.by_key(from) {
            source.pick_tab_window(ids, rows);
        }
    }

    /// 同时取得两个仍打开且未处于关闭/弹窗流程中的窗口后才从来源窗口取出文档。
    pub(crate) fn move_tabs(&mut self, from: WindowKey, to: WindowKey, tabs: Vec<MovingTab>) {
        let a = self.windows.iter().position(|s| {
            s.key == from
                && !s.app.is_settings_window()
                && !s.app.window.hidden
                && !s.app.closing_pending()
        });
        let b = self
            .windows
            .iter()
            .position(|s| s.key == to && s.app.accepts_moved_tabs());
        let (Some(a), Some(b)) = (a, b) else {
            return;
        };
        let Ok([source, target]) = self.windows.get_disjoint_mut([a, b]) else {
            return;
        };
        let documents = source.app.take_tabs_for(to, &target.app.editor, tabs);
        if !documents.is_empty() {
            target.app.adopt_documents(documents);
            target.app.raise();
            self.activate(to);
        }
    }
}
