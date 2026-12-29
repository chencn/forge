//! 处理从系统文件管理器等来源，以及从另一个窗口的文件树拖入窗口的文件和目录。
//!
//! 拖动经过窗口时标出落点：文件树上复制进落点所在的目录，终端上输入转义后的路径，其他位置打开。
//! 另一个窗口的文件树拖来的项只放进文件树或终端，规则同窗口内拖动（见 `tree_drag.rs`）。
//!
//! 系统只在拖入窗口、拖出窗口和松手时各通知一次（`HoveredFile`、`HoveredFileCancelled`、
//! `DroppedFile`），拖动移动过程中既没有通知也没有鼠标移动事件。经过窗口期间按 [`POLL`] 的间隔
//! 查询鼠标位置，落点随之更新。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::*;

/// 拖动文件经过窗口时查询鼠标位置的间隔。
///
/// 取 16 667 µs，即 60 Hz 的一帧；系统在拖动期间不发送鼠标移动事件，落点更新频率不能低于帧率。
const POLL: Duration = Duration::from_micros(16_667);

/// 拖入窗口的文件或目录此刻松手时的落点。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropZone {
    /// 文件树中的目录：文件复制进去。
    Tree(PathBuf),
    /// 终端：将转义后的路径输入到指定序号的终端栏。
    Terminal(usize),
    /// 插件页面上接收文件的输入框或容器：文件交给页面所属的插件。
    Page(winc_editor::DocumentId, std::sync::Arc<str>),
    /// 其他位置：文件在编辑区打开，目录切换为工作区。落在编辑区里时记着落点所在的窗格，
    /// 以及贴近的那条边（文件在那一侧拆出的新窗格里打开）。
    Open(Option<PaneDrop>),
}

/// 拖进来的文件落在编辑区的哪个窗格、贴近它的哪条边（拆分的方向，新窗格是否在前）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneDrop {
    /// 落点所在的窗格。
    pub pane: winc_editor::panes::PaneId,
    /// 贴近的边；在窗格中部或标签栏那一行时为 `None`。
    pub edge: Option<(winc_editor::panes::Axis, bool)>,
}

impl App {
    /// 返回在 (`x`, `y`) 处松手时拖入的文件或目录的落点。
    ///
    /// 文件树显示搜索面板或侧栏收起时，落在侧栏位置上也算打开。
    /// 落在编辑区中的终端上时与其他标签相同，打开文件或拆分窗格。
    pub(in crate::app) fn drop_zone(&self, x: f32, y: f32) -> DropZone {
        if let Some((doc, id)) = self.page_drop_at(x, y) {
            return DropZone::Page(doc, id);
        }
        if self.terminal_dock_at(x, y).is_some()
            && let Some(group) = self.terminal_drop_group(x, y)
        {
            return DropZone::Terminal(group);
        }
        let on_tree =
            self.panels.sidebar.view == SidebarView::Files && self.layout.sidebar.right() > 0.0;
        match on_tree.then(|| self.tree_dir_at(x, y)).flatten() {
            Some(dir) => DropZone::Tree(dir),
            None => DropZone::Open((self.pane_drop_at((x, y))).map(|(pane, edge)| PaneDrop {
                pane: pane.id,
                edge,
            })),
        }
    }

    /// 拖动中的落点（见 [`DropZone`]），绘制时据此铺底色；没有拖动时为 `None`。
    pub(crate) fn file_hover(&self) -> Option<&DropZone> {
        self.panels.file_hover.as_ref()
    }

    /// 文件或目录拖入了窗口（`HoveredFile`；同时拖动多项时每项触发一次）：开始跟踪落点。
    pub(in crate::app) fn hover_file(&mut self) {
        self.panes.dropped_into = None;
        // 从 Winc 拖出的文件不放回 Winc 的窗口，不标出落点。
        #[cfg(target_os = "macos")]
        if crate::macos::dragging_out() {
            return;
        }
        self.update_file_hover();
    }

    /// 另一个窗口的文件树中拖动的 `paths` 经过本窗口（`copy` 为是否按着 `⌥`）：按光标此刻的
    /// 位置标出落点。
    pub(crate) fn drag_over(&mut self, paths: &[PathBuf], copy: bool) {
        match &mut self.panels.dragged_in {
            Some((dragged, held)) if dragged.as_slice() == paths => *held = copy,
            dragged => *dragged = Some((paths.to_vec(), copy)),
        }
        self.update_file_hover();
    }

    /// 另一个窗口的文件树中拖动的项离开了本窗口，或拖动已取消：不再标出落点。
    pub(crate) fn drag_left(&mut self) {
        self.panels.dragged_in = None;
        self.end_file_hover();
    }

    /// 在本窗口上松开了另一个窗口的文件树中拖动的 `paths`（`copy` 为是否按着 `⌥`）。
    ///
    /// 落在文件树中的目录上时按 [`App::drop_entries`] 移动或复制进去，落在终端上时插入各项的
    /// 路径，落在其他位置或放下没有效果时不处理。
    pub(crate) fn drop_dragged_in(&mut self, paths: Vec<PathBuf>, copy: bool) {
        self.panels.dragged_in = None;
        self.end_file_hover();
        let (x, y) = self.drop_point();
        match self.dragged_in_zone(&paths, copy, x, y) {
            Some(DropZone::Tree(dir)) => self.drop_entries(paths, dir, copy),
            Some(DropZone::Page(doc, id)) => self.send_page_drop(doc, &id, paths),
            Some(DropZone::Terminal(group)) => {
                // 光标的移动事件都发给了发起拖动的窗口，本窗口记着的位置是旧的。
                self.pointer.mouse = (x, y);
                self.drop_paths_on_terminal(group, x, y, &paths);
            }
            Some(DropZone::Open(_)) | None => {}
        }
        self.request_redraw();
    }

    /// 返回另一个窗口的文件树中拖动的 `paths` 在 (`x`, `y`) 处松开时的落点：可以放进的目录
    /// （见 `tree_drag::drop_dir`）或终端；其他位置、放下没有效果时返回 `None`。
    fn dragged_in_zone(&self, paths: &[PathBuf], copy: bool, x: f32, y: f32) -> Option<DropZone> {
        match self.drop_zone(x, y) {
            DropZone::Tree(dir) => super::tree_drag::drop_dir(paths, dir, copy).map(DropZone::Tree),
            zone @ (DropZone::Terminal(_) | DropZone::Page(..)) => Some(zone),
            DropZone::Open(_) => None,
        }
    }

    /// 拖出了窗口或松了手：不再标出落点。
    pub(in crate::app) fn end_file_hover(&mut self) {
        if self.panels.file_hover.take().is_some() {
            self.request_redraw();
        }
    }

    /// 拖动文件经过窗口时，按 [`POLL`] 的间隔查询鼠标位置并更新落点，返回下一次查询的时刻；
    /// 没有拖动时返回 `None`。
    pub(in crate::app) fn file_hover_tick(&mut self, now: Instant) -> Option<Instant> {
        self.panels.file_hover.as_ref()?;
        self.update_file_hover();
        Some(now + POLL)
    }

    /// 按鼠标当前位置重新计算落点，落点变化时才请求重绘。
    fn update_file_hover(&mut self) {
        let (x, y) = self.drop_point();
        let zone = match &self.panels.dragged_in {
            Some((paths, copy)) => self.dragged_in_zone(paths, *copy, x, y),
            None => Some(self.drop_zone(x, y)),
        };
        if zone != self.panels.file_hover {
            self.panels.file_hover = zone;
            self.request_redraw();
        }
    }

    /// 返回拖入中的文件此刻的位置（逻辑像素）。
    ///
    /// 系统在拖动期间不发送鼠标移动事件，需要向系统查询；查不到时（测试中没有窗口）使用最后一次
    /// 鼠标移动的位置。Wayland 上 winit 不传递拖入的文件，不会走到这里。
    fn drop_point(&self) -> (f32, f32) {
        #[cfg(target_os = "macos")]
        let query = crate::macos::mouse_location;
        #[cfg(windows)]
        let query = crate::windows::mouse_location;
        #[cfg(all(unix, not(target_os = "macos")))]
        let query = crate::x11::mouse_location;
        #[cfg(any(unix, windows))]
        if let Some((x, y)) = self.window.handle.as_ref().and_then(|w| query(w)) {
            return (x / self.zoom(), y / self.zoom());
        }
        self.pointer.mouse
    }

    /// 处理拖进窗口松手的文件或目录 `path`，规则见 [`Self::drop_file_at`]。
    pub(in crate::app) fn drop_file(&mut self, path: &Path) {
        self.end_file_hover();
        let (x, y) = self.drop_point();
        self.drop_file_at(path, x, y);
    }

    /// 处理在窗口客户区 `at` 处（系统逻辑像素）松手的各个文件或目录，规则见
    /// [`Self::drop_file_at`]。
    #[cfg(windows)]
    pub(in crate::app) fn drop_files(&mut self, paths: &[PathBuf], at: (f32, f32)) {
        self.end_file_hover();
        let (x, y) = (at.0 / self.zoom(), at.1 / self.zoom());
        for path in paths {
            self.drop_file_at(path, x, y);
        }
    }

    /// 处理在 (`x`, `y`) 处放下的外部文件或目录 `path`，按 [`Self::drop_zone`] 的结果选择处理方式。
    ///
    /// 可以加为附加目录的目录先按设置询问或添加（见 [`App::drop_folder`]）。
    pub(in crate::app) fn drop_file_at(&mut self, path: &Path, x: f32, y: f32) {
        let into = match self.drop_zone(x, y) {
            DropZone::Tree(dir) => Some(dir),
            DropZone::Page(doc, id) => {
                self.queue_page_drop(doc, id, path);
                return;
            }
            DropZone::Terminal(group) => {
                self.drop_paths_on_terminal(group, x, y, &[path.to_path_buf()]);
                return;
            }
            DropZone::Open(Some(PaneDrop {
                pane,
                edge: Some(edge),
            })) if winc_backend::fs::is_file(path) => {
                let mapped = (self.link.shared).wsl_project_file(path, self.link.key);
                let path = mapped.as_deref().unwrap_or(path);
                self.open_dropped_in_split(path, pane, edge);
                self.note_opened_file(path);
                return;
            }
            DropZone::Open(drop) => {
                if let Some(drop) = drop {
                    self.focus_pane(drop.pane);
                }
                None
            }
        };
        self.drop_folder(path, into);
    }

    /// 按落点处理放下的 `path`：`into` 是文件树上的目标目录，为 `None` 时落在编辑区。
    ///
    /// 落在编辑区时打开它。落在文件树上时复制进目标目录；已在目标目录中时不复制，只在树中
    /// 选中它。
    pub(in crate::app) fn drop_plain(&mut self, path: &Path, into: Option<PathBuf>) {
        let Some(dir) = into else {
            self.open_from_outside(path);
            return;
        };
        // 文件树里的路径是打开时的写法，比较之前换成同一写法（见 `Editor::document_path`）。
        let path = &self.editor.document_path(path);

        let Some(ws) = self.editor.workspace.as_mut() else {
            return;
        };
        if path.parent() != Some(dir.as_path()) {
            self.queue_dropped_copy(path.to_path_buf(), dir);
            return;
        }
        ws.reveal(path);
        let selected = ws.selected;
        self.panels.tree.motion = None;
        self.set_focus(Focus::Tree);
        if let Some(index) = selected {
            self.scroll_tree_to(index, false);
        }
        self.relayout();
        self.request_redraw();
    }
}
