//! 在文件树中拖动文件或目录，移入其他目录（按着 `⌥` 松开时复制，不同主机之间总是复制）；拖到
//! 另一个窗口上时由该窗口标出落点并放下；拖出到其他位置时交给系统的拖放，放进其他程序时复制。
//!
//! 从系统文件管理器等来源、从另一个窗口拖入窗口的文件和目录见 `file_drop.rs`。

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use winc_editor::{EntryKind, Workspace};
use winc_i18n::t;

use super::*;
use crate::winc::{Request, WindowKey};

/// 判定为拖动的鼠标移动距离（逻辑像素）：按下后移动不足此距离时，松开按单击处理。
const DRAG_THRESHOLD: f32 = 4.0;

/// 拖动时停在收起的目录上多久之后自动展开该目录。
///
/// 取 600 ms：足以与路过区分，又不会让用户等待；展开后可以继续把项目放入其中的
/// 子目录。
const EXPAND_DELAY: Duration = Duration::from_millis(600);

/// 触发自动滚动的区域高度（逻辑像素）：鼠标距文件树上下边缘不足此距离时开始滚动。
///
/// 取一行的高度 [`TREE_ROW`]。
const EDGE: f32 = TREE_ROW;
/// 鼠标贴着文件树上下边缘时每帧的滚动量（逻辑像素，取自调参）。
///
/// 滚动量随鼠标向 [`EDGE`] 区域内侧移动而线性减小，到区域内侧边界时为 0。
const EDGE_SPEED: f32 = 12.0;

/// 文件树中被按住的项。
pub struct TreeDrag {
    /// 被按住的项的路径。
    pub from: PathBuf,
    /// 被按住的项是文件还是目录。
    pub kind: EntryKind,
    /// 被按住的项的显示名。
    pub name: String,
    /// 拖动时一起移动的各项：按在多选的一行上时是选中的各项（去掉上级目录也选中了的），
    /// 否则只有 `from`。
    pub paths: Vec<PathBuf>,
    /// 按下点的窗口坐标（逻辑像素）。
    origin: (f32, f32),
    /// 是否已形成拖动：鼠标移动超过 `DRAG_THRESHOLD` 之后才是拖动，之前松开按单击处理。
    pub active: bool,
    /// 按在固定于顶部的目录上时，该目录的层级（从 0 起）。
    pub(in crate::app) sticky: Option<usize>,
    /// 按下的是双击：松开时在普通标签中打开文件。
    pub(in crate::app) keep: bool,
    /// 此刻松开会放入的目录。
    ///
    /// 放置没有效果时为 `None`：目标在某个被拖项自身或其子目录内、被拖项都已在目标目录中，
    /// 或鼠标在文件树之外。
    pub target: Option<PathBuf>,
    /// 正在重排的附加顶层目录在 `Workspace::extra_folders` 中的下标；普通文件/目录拖动时为 `None`。
    pub folder_reorder: Option<usize>,
    /// 顶层目录重排时的落点：`(extra 插入下标, 文件树插入横线的行槽位)`；无变化或在树外时为 `None`。
    pub folder_insert: Option<(usize, usize)>,
    /// 鼠标停留的收起目录，以及开始停留的时刻。
    resting: Option<(PathBuf, Instant)>,
    /// 光标此刻所在的另一个窗口：由该窗口标出落点，松开时放进该窗口；不在其他窗口上时为 `None`。
    pub(in crate::app) over: Option<WindowKey>,
}

impl TreeDrag {
    /// 创建对 `ws` 第 `index` 行的按住状态，`origin` 为按下点的窗口坐标（逻辑像素）。
    pub(in crate::app) fn new(ws: &Workspace, index: usize, origin: (f32, f32)) -> Self {
        let entry = &ws.rows()[index];
        let from = entry.path.clone();
        // 拖动合并显示的一行时，移动的是选中的那一级目录。
        let segment = ws.segment().filter(|_| ws.selected == Some(index));
        let dragged = segment.unwrap_or(&from);
        let name = winc_editor::segment_name(dragged).into_owned();
        let paths = if ws.multi_selected() && ws.is_selected(index) {
            ws.selection_roots()
        } else {
            vec![dragged.to_path_buf()]
        };
        let folder_reorder =
            (paths.len() == 1 && entry.depth == 0 && ws.extra_folders().len() >= 2)
                .then(|| ws.extra_folders().iter().position(|f| f == dragged))
                .flatten();
        TreeDrag {
            from,
            kind: entry.kind,
            name,
            paths,
            origin,
            active: false,
            sticky: None,
            keep: false,
            target: None,
            folder_reorder,
            folder_insert: None,
            resting: None,
            over: None,
        }
    }
}

impl App {
    /// 返回正在拖动的文件树项；没有按住，或尚未形成拖动时返回 `None`。
    pub(crate) fn tree_dragging(&self) -> Option<&TreeDrag> {
        self.panels.tree.drag.as_ref().filter(|d| d.active)
    }

    /// 是否按住了文件树中的一个文件、尚未形成拖动：此时松开就会打开该文件。
    pub(crate) fn tree_open_pending(&self) -> bool {
        self.panels
            .tree
            .drag
            .as_ref()
            .is_some_and(|d| !d.active && d.kind == EntryKind::File)
    }

    /// 处理按住文件树项时的鼠标移动，(`x`, `y`) 为鼠标的窗口坐标（逻辑像素）。
    ///
    /// 移动距离超过 [`DRAG_THRESHOLD`] 后形成拖动，之后随鼠标位置重新计算放置目标。光标下最上层
    /// 是另一个窗口时请该窗口标出落点（[`Request::DragOver`]）；在窗口外的其他位置时交给系统的
    /// 拖放（见 [`Self::drag_out`]）。按住鼠标期间移动事件都发给本窗口，光标离开窗口后仍会调用。
    pub(in crate::app) fn drag_tree_item(&mut self, x: f32, y: f32) {
        let Some(drag) = &mut self.panels.tree.drag else {
            return;
        };
        if !drag.active {
            let (ox, oy) = drag.origin;
            if (x - ox).hypot(y - oy) < DRAG_THRESHOLD {
                return;
            }
            drag.active = true;
        }

        if let Some(from) = drag.folder_reorder {
            let insert = self.folder_reorder_target(from, x, y);
            if let Some(drag) = &mut self.panels.tree.drag {
                drag.target = None;
                drag.resting = None;
                drag.folder_insert = insert;
            }
            self.request_redraw();
            return;
        }

        let paths = drag.paths.clone();
        // 另一个窗口可能叠在本窗口之前：光标在本窗口的范围内时也要查询。
        let over = self.link.shared.window_at_cursor(self.link.key);
        self.drag_over_window(over, &paths);
        if over.is_some() {
            if let Some(drag) = &mut self.panels.tree.drag {
                drag.target = None;
                drag.resting = None;
            }
            self.request_redraw();
            return;
        }
        if !self.layout.window.contains(x, y) && self.drag_out(&paths) {
            return;
        }
        let target = self.drop_target(&paths, x, y, self.pointer.modifiers.alt_key());
        // 只有鼠标所在行是收起的目录、且该目录正是当前放置目标时才计时；停留的目录改变时重新计时。
        let collapsed = self
            .tree_row_at(y)
            .and_then(|i| self.editor.workspace.as_ref()?.rows().get(i))
            .filter(|e| e.kind == EntryKind::Dir && !e.expanded)
            .map(|e| e.path.clone())
            .filter(|path| target.as_ref() == Some(path));

        let Some(drag) = &mut self.panels.tree.drag else {
            return;
        };
        drag.target = target;
        if collapsed.as_ref() != drag.resting.as_ref().map(|(path, _)| path) {
            drag.resting = collapsed.map(|path| (path, Instant::now()));
        }
        self.request_redraw();
    }

    /// 处理鼠标松开。
    ///
    /// 未形成拖动时按单击处理：只选中这一行，文件打开，目录展开或收起。已形成拖动时把被拖的
    /// 各项放入目标目录。
    pub(in crate::app) fn release_tree_item(&mut self) {
        let Some(drag) = self.panels.tree.drag.take() else {
            return;
        };

        if let Some(to) = drag.over {
            let copy = self.pointer.modifiers.alt_key();
            self.link
                .shared
                .request(Request::DropOn(to, drag.paths, copy));
            self.refresh_pointer_hover();
            self.request_redraw();
            return;
        }
        if !drag.active {
            if let Some(ws) = &mut self.editor.workspace
                && ws.multi_selected()
            {
                let index = ws.rows().iter().position(|e| e.path == drag.from);
                ws.select(index);
            }
            if let Some(level) = drag.sticky
                && let Some(ws) = &self.editor.workspace
                && let Some(index) = ws.rows().iter().position(|e| e.path == drag.from)
            {
                self.settle_sticky(index, level);
            }
            self.open_tree_entry(&drag.from, drag.keep);
            return;
        }

        if let Some(from) = drag.folder_reorder {
            if let Some((to, _)) = drag.folder_insert {
                self.reorder_extra_folder(from, to);
            }
            self.refresh_pointer_hover();
            self.request_redraw();
            return;
        }

        let (x, y) = self.pointer.mouse;
        if let Some((doc, id)) = self.page_drop_at(x, y) {
            // 拖到插件页面的输入框或容器上：把文件交给插件，不移动文件。
            self.send_page_drop(doc, &id, drag.paths);
        } else if let Some(group) = self.terminal_drop_group(x, y) {
            // 拖进终端：插入路径，不移动文件。
            self.drop_paths_on_terminal(group, x, y, &drag.paths);
        } else if self.terminal_dock_at(x, y).is_some() {
            // 终端面板中没有终端的位置：不处理。
        } else if self.drop_paths_on_markdown(&drag.paths, x, y) {
            // 拖进 Markdown 编辑区：已在落点处插入相对路径引用，不移动文件。
        } else if self.pointer.modifiers.alt_key() {
            // 按着 `⌥` 松开：复制。松开前才按下 `⌥` 时放置目标没有按复制计算过，这里重新计算。
            if let Some(dir) = self.drop_target(&drag.paths, x, y, true) {
                self.copy_entries_into(drag.paths, dir);
            }
        } else if let Some(dir) = drag.target {
            self.drop_entries(drag.paths, dir, false);
        }
        self.refresh_pointer_hover();
        self.request_redraw();
    }

    /// 把拖出窗口的 `paths` 交给系统的拖放，交出后结束窗口内的拖动；返回是否已交出。
    ///
    /// 只交出本机的文件，远程的项留在窗口内。系统只提供复制，拖回 Winc 的窗口时不放下。
    /// Linux 上不交出。
    fn drag_out(&mut self, paths: &[PathBuf]) -> bool {
        if paths.iter().any(|path| winc_backend::is_remote(path)) || !self.start_drag_out(paths) {
            return false;
        }
        self.cancel_tree_drag();
        true
    }

    /// 窗口失去焦点时调用：正拖着文件树里的项切到其他程序（`Alt+Tab`、`⌘Tab`）时交给系统的
    /// 拖放（见 [`Self::drag_out`]），在那个程序里仍能放下。交不出时（远程的项，或系统不在按着
    /// 鼠标的时刻开始拖放）留给 `App::drop_drags` 取消。
    pub(in crate::app) fn hand_tree_drag_out(&mut self) {
        let Some(drag) = self.panels.tree.drag.as_ref().filter(|drag| drag.active) else {
            return;
        };
        let paths = drag.paths.clone();
        self.drag_out(&paths);
    }

    /// 测试中代替系统的拖放，记录拖出的各项。
    #[cfg(test)]
    fn start_drag_out(&mut self, paths: &[PathBuf]) -> bool {
        self.panels.tree.dragged_out = paths.to_vec();
        true
    }

    /// 把 `paths` 交给系统的拖放，返回系统是否开始拖放。
    #[cfg(not(test))]
    fn start_drag_out(&mut self, paths: &[PathBuf]) -> bool {
        #[cfg(target_os = "macos")]
        let start = crate::macos::drag_files;
        #[cfg(windows)]
        let start = crate::windows::drag_files;
        #[cfg(not(any(target_os = "macos", windows)))]
        let start = |_: &winit::window::Window, _: &[PathBuf]| false;
        self.window.handle.as_ref().is_some_and(|w| start(w, paths))
    }

    /// 取消拖动（按下 Esc，或窗口失去焦点而没能交给系统的拖放），不移动任何文件。
    pub(in crate::app) fn cancel_tree_drag(&mut self) {
        let Some(drag) = self.panels.tree.drag.take() else {
            return;
        };
        if drag.over.is_some() {
            self.link
                .shared
                .request(Request::DragOver(None, Vec::new(), false));
        }
        if drag.active {
            self.refresh_pointer_hover();
            self.request_redraw();
        }
    }

    /// 拖动经过的其他窗口变为 `over`（不在其他窗口上时为 `None`）：请应用层让该窗口按光标位置
    /// 标出 `paths` 的落点，之前经过的窗口不再标出；一直不在其他窗口上时不发出请求。
    fn drag_over_window(&mut self, over: Option<WindowKey>, paths: &[PathBuf]) {
        let copy = self.pointer.modifiers.alt_key();
        let Some(drag) = &mut self.panels.tree.drag else {
            return;
        };
        if over.is_none() && drag.over.is_none() {
            return;
        }
        drag.over = over;
        let request = Request::DragOver(over, paths.to_vec(), copy);
        self.link.shared.request(request);
    }

    /// 处理对 `path` 的单击：文件在编辑区打开，焦点保留在文件树，便于用方向键继续浏览；
    /// 目录展开或收起。
    ///
    /// 启用预览标签时文件在预览标签中打开（见 [`App::preview_path`]），`keep`（双击）时在普通
    /// 标签中打开。
    fn open_tree_entry(&mut self, path: &Path, keep: bool) {
        let Some(ws) = &self.editor.workspace else {
            return;
        };
        let Some(index) = ws.rows().iter().position(|e| e.path == path) else {
            return;
        };

        if ws.rows()[index].kind == EntryKind::Dir {
            // 按着 `⌥` 单击：递归展开或收起。
            if self.pointer.modifiers.alt_key() {
                self.toggle_dir_recursively(index);
            } else {
                self.set_dir_expanded(index, None);
            }
        } else {
            self.editor.choose_spelling(path);
            if keep || !self.preview_on_click() {
                self.open_path(path);
            } else {
                self.preview_path(path);
            }
            self.set_focus(Focus::Tree);
        }
    }

    /// 处理拖动中与时间相关的操作，返回下一次需要唤醒的时刻。
    ///
    /// - 鼠标在收起的目录上停留满 [`EXPAND_DELAY`] 后，展开该目录。
    /// - 鼠标靠近文件树上下边缘时，自动滚动文件树。
    ///
    /// 没有形成拖动，或无需再次唤醒时返回 `None`。
    pub(in crate::app) fn tree_drag_tick(&mut self, now: Instant) -> Option<Instant> {
        let resting = self.tree_dragging()?.resting.clone();
        let mut wake = None;

        if let Some((dir, since)) = resting {
            let due = since + EXPAND_DELAY;
            if now < due {
                wake = Some(due);
            } else {
                let index = self
                    .editor
                    .workspace
                    .as_ref()
                    .and_then(|ws| ws.rows().iter().position(|e| e.path == dir));
                if let Some(index) = index {
                    self.set_dir_expanded(index, Some(true));
                }
                if let Some(drag) = &mut self.panels.tree.drag {
                    drag.resting = None;
                }
            }
        }

        let (x, y) = self.pointer.mouse;
        let tree = self.layout.tree;
        let push = if !tree.contains(x, y) {
            0.0
        } else if y < tree.y + EDGE {
            y - (tree.y + EDGE)
        } else if y > tree.bottom() - EDGE {
            y - (tree.bottom() - EDGE)
        } else {
            0.0
        };
        let rows = self.editor.workspace.as_ref().map_or(0, |w| w.rows().len());
        let scroll = (self.panels.tree.scroll + push / EDGE * EDGE_SPEED)
            .clamp(0.0, self.tree_max_scroll(rows));
        if scroll != self.panels.tree.scroll {
            self.panels.tree.scroll = scroll;
            // 文件树滚动后，鼠标下方的行改变，需要重新计算放置目标。
            self.drag_tree_item(x, y);
            let next = now + self.frame.frame_interval;
            wake = Some(wake.map_or(next, |w: Instant| w.min(next)));
        }

        wake
    }

    /// 计算拖动第 `from` 个附加顶层目录到 (`x`, `y`) 时的重排插入位置：
    /// 返回 `(extra 插入下标, 文件树插入横线的行槽位)`；鼠标在树外或位置未变化时返回 `None`。
    fn folder_reorder_target(&self, from: usize, x: f32, y: f32) -> Option<(usize, usize)> {
        let ws = self.editor.workspace.as_ref()?;
        let extra = ws.extra_folders();
        if extra.len() < 2 || (!self.layout.tree.contains(x, y) && !self.in_tree_overflow(x, y)) {
            return None;
        }
        let rows = ws.rows();
        let cursor_y = y - self.layout.tree.y + self.panels.tree.scroll;
        let mut target = None;
        let mut last_end = rows.len();
        for (i, folder) in extra.iter().enumerate() {
            let start = ws.row_of(folder)?;
            let end = rows.get(start)?.end;
            last_end = end;
            if target.is_none() && cursor_y < (start + end) as f32 * 0.5 * TREE_ROW {
                target = Some((i, start));
            }
        }
        let (to, slot) = target.unwrap_or((extra.len(), last_end));
        (to != from && to != from + 1).then_some((to, slot))
    }

    /// 返回在 (`x`, `y`) 处放下时的目标目录；鼠标在文件树之外时返回 `None`。
    ///
    /// - 鼠标在目录行上：该目录。
    /// - 鼠标在文件行上：该文件所在的目录。
    /// - 鼠标在文件树的空白处：根目录。
    pub(super) fn tree_dir_at(&self, x: f32, y: f32) -> Option<PathBuf> {
        let ws = self.editor.workspace.as_ref()?;
        if !self.layout.tree.contains(x, y) && !self.in_tree_overflow(x, y) {
            return None;
        }

        let Some(index) = self.tree_row_at(y) else {
            return Some(ws.root.clone());
        };
        let entry = &ws.rows()[index];
        Some(match entry.kind {
            // 合并显示的一行放进鼠标所在的那一级目录，其余位置放进这一行本身。
            EntryKind::Dir => self
                .tree_segment_at(index, x)
                .unwrap_or_else(|| entry.path.clone()),
            EntryKind::File => entry.path.parent()?.to_path_buf(),
        })
    }

    /// 返回在 (`x`, `y`) 处松开时 `paths` 的目标目录（见 [`Self::tree_dir_at`]）；鼠标在文件树
    /// 之外、放置没有效果（见 [`drop_dir`]）时返回 `None`。
    fn drop_target(&self, paths: &[PathBuf], x: f32, y: f32, copy: bool) -> Option<PathBuf> {
        drop_dir(paths, self.tree_dir_at(x, y)?, copy)
    }

    /// 把拖动的 `paths` 放进目录 `dir`：按着 `⌥`（`copy`）或与 `dir` 不在同一台主机上时复制
    /// （不同主机之间只能复制），否则移动，按设置先确认。
    pub(in crate::app) fn drop_entries(&mut self, paths: Vec<PathBuf>, dir: PathBuf, copy: bool) {
        if copy || !same_host(&paths, &dir) {
            self.copy_entries_into(paths, dir);
        } else {
            self.ask_move(paths, dir);
        }
    }

    /// 在后台把 `paths` 中的各项复制进目录 `dir`，完成后选中各个副本（[`App::copied_into_tree`]）。
    ///
    /// 同名时副本改名（见 [`winc_editor::copy_entry`]）。目录可能很大，复制时间与内容大小成正比，
    /// 因此不在界面线程上执行（[`App::spawn_copy`]）。某一项复制失败时提示原因，其余各项仍然复制。
    pub(in crate::app) fn copy_entries_into(&mut self, paths: Vec<PathBuf>, dir: PathBuf) {
        let Some(root) = self.folder_root(&dir) else {
            return;
        };
        let remote =
            winc_backend::is_remote(&dir) || paths.iter().any(|path| winc_backend::is_remote(path));
        let copy = move |copying: &winc_editor::Copying| {
            let (mut copies, mut failures) = (Vec::new(), Vec::new());
            for from in &paths {
                match winc_editor::copy_entry(&root, from, &dir, copying) {
                    Ok(copy) => copies.push(copy),
                    // 取消之后其余各项不再复制，也不算失败。
                    Err(_) if copying.is_cancelled() => break,
                    Err(e) => failures.push(t!(
                        "workspace-tree-copy-failed",
                        name = winc_editor::display_name(from),
                        error = e.to_string()
                    )),
                }
            }
            (copies, failures)
        };
        let done = |(copies, failures), copying| UserEvent::Copied(copies, failures, copying);
        if let Some((copies, failures)) = self.spawn_copy(remote, false, copy, done) {
            self.copied_into_tree(copies, failures);
        }
    }

    /// 拖进文件树的各项复制完成：刷新文件树并选中各个副本 `copies`，提示复制失败的各项。
    pub(in crate::app) fn copied_into_tree(&mut self, copies: Vec<PathBuf>, failures: Vec<String>) {
        for failure in failures {
            self.notify(NoticeKind::Error, failure);
        }
        if !copies.is_empty() {
            let copies = copies.clone();
            self.set_focus(Focus::Tree);
            self.rescan_tree(move |app| {
                let Some(ws) = &mut app.editor.workspace else {
                    return;
                };
                // 展开到各个副本所在的位置，再一起选中（只能选中显示出来的行）。
                for copy in &copies {
                    ws.reveal(copy);
                }
                ws.select_paths(&copies);
                app.panels.tree.motion = None;
                if let Some(index) = ws.selected {
                    app.scroll_tree_to(index, false);
                }
                app.relayout();
                app.request_redraw();
            });
        }
        self.picker_touched(copies);
        self.relayout();
        self.request_redraw();
    }

    /// 确认后把 `paths` 里的各项移入 `dir`。
    ///
    /// 先弹出提示框，用户确认后才移动。移动没有撤销，确认可以避免误拖。
    /// 配置项 `tree.confirmDragAndDrop` 为 `false`（提示框上勾选过「不再询问」）时不询问，
    /// 直接移动。
    fn ask_move(&mut self, paths: Vec<PathBuf>, dir: PathBuf) {
        if self.config.confirm_drag_and_drop != Some(false) && self.window.handle.is_some() {
            use crate::app::AlertButton;

            let to = winc_editor::display_name(&dir);
            let message = match paths.as_slice() {
                [from] => t!(
                    "workspace-tree-move-confirm-one",
                    name = winc_editor::display_name(from),
                    folder = to
                ),
                many => t!(
                    "workspace-tree-move-confirm-many",
                    count = many.len(),
                    folder = to
                ),
            };
            let buttons = vec![
                AlertButton::new(t!("workspace-tree-move")),
                AlertButton::cancel(t!("common-cancel")),
            ];
            let asked = Some((t!("workspace-tree-dont-ask"), false));
            self.show_alert(&message, "", buttons, asked, move |index, never| {
                (index == 0).then(|| UserEvent::Move(paths.clone(), dir.clone(), never))
            });
            return;
        }

        // 不需要询问、没有窗口（测试中）时直接移动。
        self.move_entries(&paths, &dir);
    }

    /// 处理提示框上的「移动」按钮。
    ///
    /// `never_ask` 为 `true`（勾选了「不再询问」）时写入配置，之后拖动不再询问。
    pub(in crate::app) fn confirm_move(&mut self, paths: &[PathBuf], dir: &Path, never_ask: bool) {
        if never_ask {
            self.config.confirm_drag_and_drop = Some(false);
            self.save_config();
        }
        self.move_entries(paths, dir);
    }

    /// 把 `paths` 里的各项移入目录 `dir`，并同步更新文件树和已打开文档的路径；移动后选中移过去
    /// 的各项。
    ///
    /// 文档的内容和修改状态不变。某一项移动失败时提示原因，其余各项仍然移动。
    pub(in crate::app) fn move_entries(&mut self, paths: &[PathBuf], dir: &Path) {
        // 先等待后台保存完成，否则保存会在原位置重新写出文件。远端的保存与移动按顺序执行。
        if !winc_backend::is_remote(dir) {
            self.wait_for_saves();
        }
        let Some(root) = self.folder_root(dir) else {
            return;
        };
        // 打开的目录和附加的目录本身不移动。
        let folders: Vec<PathBuf> = (self.editor.workspace.iter())
            .flat_map(|ws| ws.folders().map(Path::to_path_buf))
            .collect();
        let paths: Vec<PathBuf> = (paths.iter().filter(|p| !folders.contains(p)))
            .cloned()
            .collect();
        let into = dir.to_path_buf();
        let relocate = move || {
            let results = (paths.iter())
                .map(|from| winc_editor::move_at(&root, from, &into))
                .collect();
            (paths, results)
        };
        self.file_work(dir, relocate, |app, (paths, results)| {
            app.entries_moved(&paths, results);
        });
    }

    /// 移动完成：更新文件树和已打开文档的路径，选中移过去的各项；`results` 是 `paths` 中各项
    /// 的结果。
    fn entries_moved(
        &mut self,
        paths: &[PathBuf],
        results: Vec<std::io::Result<winc_backend::fs::Destination>>,
    ) {
        let relocated: Vec<(PathBuf, PathBuf)> = (paths.iter().zip(&results))
            .filter_map(|(from, result)| Some((from, &result.as_ref().ok()?.path)))
            .filter(|(from, to)| from != to)
            .map(|(from, to)| (from.clone(), to.clone()))
            .collect();
        if let Some(ws) = &mut self.editor.workspace {
            ws.relocated_all(&relocated);
        }
        let mut moved = Vec::new();
        for (from, result) in paths.iter().zip(results) {
            match result {
                Ok(target) => {
                    self.paths_moved(from, &target);
                    // 从别的窗口剪切来的：原窗口打开的文件、文件树也要跟着改。
                    let elsewhere = self
                        .editor
                        .workspace
                        .as_ref()
                        .is_some_and(|ws| ws.folder_of(from).is_none());
                    if elsewhere {
                        let request = crate::winc::Request::Moved(from.clone(), target.clone());
                        self.link.shared.request(request);
                    }
                    moved.push(target.path);
                }
                Err(e) => {
                    let name = winc_editor::display_name(from);
                    self.notify(
                        NoticeKind::Error,
                        t!(
                            "workspace-tree-move-failed",
                            name = name,
                            error = e.to_string()
                        ),
                    );
                }
            }
        }

        if !moved.is_empty()
            && let Some(ws) = &mut self.editor.workspace
        {
            ws.select_paths(&moved);
            let selected = ws.selected;
            self.panels.tree.motion = None;
            self.set_focus(Focus::Tree);
            if let Some(index) = selected {
                self.scroll_tree_to(index, false);
            }
        }

        self.relayout();
        self.request_redraw();
    }
    /// 将从文件树拖到 Markdown 编辑区（源码或可编辑预览）的文件在落点处插入相对路径引用：
    /// 图片生成 `![name](rel/path)`，其他文件生成 `[filename](rel/path)`，忽略目录。
    fn drop_paths_on_markdown(&mut self, paths: &[PathBuf], x: f32, y: f32) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        if doc.preview_kind() != Some(winc_editor::PreviewKind::Markdown)
            || doc.is_locked()
            || doc.diff.is_some()
            || doc.terminal
            || doc.hex.is_some()
        {
            return false;
        }
        let live = self.markdown_live();
        let drop_pos = if live {
            if !self.preview.markdown.area.contains(x, y) {
                return false;
            }
            let byte = crate::app::preview::markdown::laid::source_at(self, x, y);
            let fallback = doc.selection.head;
            byte.and_then(|b| {
                doc.text()
                    .rope()
                    .map(|rope| rope.byte_to_char(b.min(rope.len_bytes())))
            })
            .unwrap_or(fallback)
        } else if self.layout.editor.contains(x, y) {
            self.pos_at(x, y).unwrap_or(doc.selection.head)
        } else {
            return false;
        };
        let doc_path = doc.path.clone();
        let root = doc_path
            .as_deref()
            .and_then(|p| self.editor.folder_of(p))
            .or_else(|| self.editor.root())
            .map(Path::to_path_buf);
        let ws = self.editor.workspace.as_ref();
        let files: Vec<PathBuf> = paths
            .iter()
            .filter(|path| {
                let is_dir = ws
                    .and_then(|ws| ws.row_of(path).map(|i| ws.rows()[i].kind == EntryKind::Dir))
                    .unwrap_or_else(|| winc_backend::fs::is_dir(path));
                !is_dir
            })
            .cloned()
            .collect();
        if files.is_empty() {
            return false;
        }
        let doc_dir = doc_path
            .as_deref()
            .and_then(Path::parent)
            .or(root.as_deref());
        let snippet = winc_editor::paste::markdown_links(doc_dir, root.as_deref(), &files);
        if let Some(doc) = self.editor.active_mut() {
            doc.collapse_selections();
            doc.selection = winc_core::Selection::point(drop_pos);
        }
        self.set_focus(Focus::Editor);
        self.insert_snippet(snippet);
        if live {
            self.start_live_editing();
        }
        true
    }
}

/// 返回把 `paths` 放进目录 `dir` 时的目标目录，即 `dir`；放置没有效果时返回 `None`：`dir` 是
/// 某一项自身或其子目录，以及移动（`copy` 为 `false` 且与各项在同一台主机上）时各项都已在 `dir`
/// 中（放下后位置不变；复制时在原处复制出副本）。
pub(super) fn drop_dir(paths: &[PathBuf], dir: PathBuf, copy: bool) -> Option<PathBuf> {
    let inside = paths.iter().any(|from| dir.starts_with(from));
    let moves = !copy && same_host(paths, &dir);
    let stays = paths
        .iter()
        .all(|from| from.parent() == Some(dir.as_path()));
    (!inside && !(moves && stays)).then_some(dir)
}

/// 是否 `paths` 中各项都与 `dir` 在同一台主机上。
fn same_host(paths: &[PathBuf], dir: &Path) -> bool {
    let host = |path: &Path| winc_backend::locate(path).map(|at| at.target);
    paths.iter().all(|path| host(path) == host(dir))
}

#[cfg(test)]
mod tests;
