//! 文件的打开与保存、标签的切换与多选，以及无法打开的文件在编辑区给出的操作。
//!
//! 系统文件面板由 [`Pick`] 描述用途，[`App::pick`] 弹出，选择结果经事件循环回到
//! [`App::on_picked`]。保存有界面线程与后台两条路径，后台保存见 `background_save.rs`。

use std::time::{Duration, Instant};

use winc_config::AutoSave;
use winc_i18n::t;

use super::*;
use crate::app::lsp::LspSource;
use crate::system;

mod pick;
mod reveal;
mod save;
pub use pick::{Pick, PickField};

/// 「停止输入后」自动保存时，最后一次修改之后等待的时间。
const AUTO_SAVE_DELAY: Duration = Duration::from_secs(1);

/// 自动保存的时机（见 [`App::auto_save_tick`]）。
#[derive(Debug, Default)]
pub(crate) struct AutoSaveWatch {
    /// 上次检查时的焦点。
    focus: Option<Focus>,
    /// 等待保存的文档（标识和版本号）；`due` 为 `None` 时仅保留已分配的容量供下次复用。
    pending: Vec<(DocumentId, u64)>,
    /// `pending` 到期保存的时刻；未排定时为 `None`。
    due: Option<Instant>,
    /// 上次尝试保存时的文档和版本号。
    tried: Vec<(DocumentId, u64)>,
    /// 调用 [`App::auto_save`] 时复用的文档标识缓冲。
    ids: Vec<DocumentId>,
}

/// 无法打开的文件在编辑区中给出的操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaceholderAction {
    /// 以文本方式打开二进制文件，只读。
    OpenAsText,
    /// 按十六进制查看文件的字节。
    ShowHex,
    /// 读取失败时重试。
    Retry,
    /// 用系统默认应用打开。
    OpenWithDefaultApp,
    /// 在系统文件管理器中显示。
    Reveal,
    /// SVG 预览无法绘制时切回源代码。
    ShowSource,
    /// 阅读标签的内容未能取回时，在浏览器中查看。
    OpenInBrowser,
}

/// 一个标签在标签栏上的位置，绘制时记录，点击时使用。
#[derive(Debug, Clone, Copy)]
pub struct TabHit {
    /// 标签在 `documents` 中的下标。
    pub index: usize,
    /// 标签的矩形（窗口坐标，逻辑像素）。
    pub tab: Rect,
    /// 关闭按钮的矩形（窗口坐标，逻辑像素）。
    pub close: Rect,
    /// 标签上的名称是否被截短；没有对应文件的标签据此决定是否显示提示。
    pub elided: bool,
}

/// 标签栏的滚动位置，以及绘制时记录的几何信息，供点击和滚轮使用。
#[derive(Debug, Default)]
pub struct TabBar {
    /// 当前窗格的预览标签，见 [`App::preview_index`]。
    pub(in crate::app) preview: Option<DocumentId>,
    /// 标签的可见范围；放不下全部标签时，右侧为新建按钮和「⌄」留出位置。
    pub view: Rect,
    /// 新建按钮的矩形。
    pub new_tab: Rect,
    /// 放不下全部标签时最右端的「⌄」按钮，点击后列出全部标签；放得下时为 `None`。
    pub list: Option<Rect>,
    /// 全部标签排开的总宽度（逻辑像素）。
    pub content: f32,
    /// 每个标签的宽度（逻辑像素），顺序与标签一致。
    pub widths: Vec<f32>,
    /// 用鼠标关闭标签时锁定的宽度：关掉的标签的下标和宽度。
    ///
    /// 标签宽度贴合文件名，关掉一个以后右边的标签移过来，它的关闭按钮一般不在鼠标下面。锁定期间
    /// 移到该下标上的标签暂用被关闭标签的宽度，关闭按钮正好在鼠标下面，可以继续关闭；
    /// 鼠标离开顶栏后解除。
    pub width_lock: Option<(usize, f32)>,
    /// 横向滚动位置（逻辑像素）。
    pub scroll: f32,
    /// 上次滚入可见范围的标签，以及当时标签栏可见部分的宽度（逻辑像素）。
    ///
    /// 当前标签或可见宽度变化时才自动滚动，避免打断手动滚动；刚打开的标签展开完成后才记入。
    pub revealed: Option<(DocumentId, f32)>,
    /// 按住的标签的拖动状态。
    pub drag: Option<TabDrag>,
    /// 拖到文件树上的未命名文档此刻松开时另存进的目录（见 `App::tab_save_dir_at`）。
    pub save_into: Option<std::path::PathBuf>,
    /// 正在滑动的标签。
    pub slides: Vec<TabSlide>,
    /// 正在标签栏中内联重命名的文件标签（文档编号，输入框）。
    pub rename: Option<(DocumentId, crate::field::TextField)>,
    /// 内联重命名输入框上一帧的绘制矩形，供鼠标命中测试使用。
    pub rename_rect: Option<Rect>,
    /// 按在当前激活文件标签上等待松开时触发重命名的文档编号（发生拖动时清除）。
    pub rename_pending: Option<DocumentId>,
    /// 刚关掉、正在原地淡出的标签（右边的标签同时滑过来补上它的位置）。
    pub closing: Vec<TabGhost>,
    /// 上一帧有哪些标签（`None`：还没画过）：多出来的一个是刚打开的，从零宽过渡到原宽并淡入。
    pub known: Option<Vec<DocumentId>>,
    /// 刚打开、正在展开的标签。
    pub opening: Vec<(DocumentId, crate::app::animation::Clock)>,
    /// `⌘` 单击、`⇧` 单击选中的各个标签。
    ///
    /// 当前标签在其中、且不止一个时才算多选（见
    /// `App::tab_selection`）：通过其他方式切换到别的标签后不再计入。
    pub marked: Vec<DocumentId>,
    /// 按 `⇧` 扩展选区时的起点。
    pub anchor: Option<DocumentId>,
}

/// 刚关闭的一个标签：内容在原位淡出，之后宽度收起，右侧的标签滑入（`App::animate_tab_close`）。
#[derive(Debug, Clone)]
pub struct TabGhost {
    /// 原来的左边在全部标签里的横坐标（从第一个标签的左边起算，逻辑像素）。
    pub left: f32,
    /// 原来的宽度。
    pub width: f32,
    /// 标签上的名字。
    pub name: String,
    /// 画图标用的文件名。
    pub icon: String,
    /// 是日志标签（画 Git 的图标）。
    pub log: bool,
    /// 是终端标签（画终端图标）。
    pub terminal: bool,
    /// 是运行工具窗口页签（画运行图标）。
    pub run_pane: bool,
    /// 关掉时是当前标签（凸起的底色跟着淡出）。
    pub active: bool,
    /// 内容淡出的时钟。
    pub fade: crate::app::animation::Clock,
    /// 宽度收起的时钟，在 `fade` 结束时开始。
    pub clock: crate::app::animation::Clock,
}

impl TabBar {
    /// 返回最大横向滚动位置（逻辑像素）：全部标签的总宽度超出可见范围的部分。
    pub fn max_scroll(&self) -> f32 {
        (self.content - self.view.w).max(0.0)
    }
}

/// 新建标签的特殊打开来源：用于区分外部导航与调试器跳转打开的文件。
pub(in crate::app) enum OpenOrigin {
    /// 由语言服务器导航跳转到项目外打开。
    Lsp(LspSource),
    /// 由调试器停在调用栈帧时打开。
    Debug,
}

impl App {
    /// 返回坐标 (`x`, `y`) 处的标签下标，以及该点是否在该标签的关闭按钮上。
    ///
    /// 不在任何标签上时返回 `None`。关闭按钮的判定范围向四周各扩大 2 逻辑像素。
    pub(in crate::app) fn tab_at(&self, x: f32, y: f32) -> Option<(usize, bool)> {
        if !self.tabs.view.contains(x, y) {
            return None;
        }

        // 被拖动的标签最后绘制、压在其他标签之上，因此从后向前查找，先判断被拖动的标签。
        let hit = self.hits.tabs.iter().rev().find(|h| h.tab.contains(x, y))?;
        Some((hit.index, hit.close.inset(-2.0, -2.0).contains(x, y)))
    }

    pub(in crate::app) fn open_preloaded_path(&mut self, path: &Path, opened: winc_editor::Opened) {
        self.open_file(path, false, false, Some(opened), None);
    }

    /// 打开文件或目录 `path`（拖入窗口的，或在「打开」面板中选择的）。
    ///
    /// 文件总会打开一个标签，无法打开的在编辑区中说明原因；只打开该文件，还没有打开目录时
    /// 不把它所在的目录当作项目打开（那可能是「下载」或主目录）。目录见 [`Self::open_folder`]。
    /// 文件在预览标签中时，该标签成为普通标签。
    pub(crate) fn open_path(&mut self, path: &Path) {
        self.open_file(path, false, false, None, None);
    }

    /// 打开命令行给出的文件或目录 `path`，同 [`Self::open_path`]；文件不存在时打开对应该路径的
    /// 新文件，保存时才写入磁盘（见 [`winc_editor::Editor::open_tab_or_new`]）。
    pub(in crate::app) fn open_path_or_new(&mut self, path: &Path) {
        self.open_file(path, false, true, None, None);
    }

    /// 从窗口外（命令行、文件管理器、程序坞、拖入、「打开」面板）或最近列表打开了文件
    /// `path`：立即记入最近打开的文件。目录不记，设置中停用了记录最近打开的文件时也不记。
    pub(crate) fn note_opened_file(&mut self, path: &Path) {
        if !self.records_recent_files() {
            return;
        }
        let path = self.editor.document_path(path);
        if self.is_folder(&path) || !self.may_be_file(&path) {
            return;
        }
        (self.history.pending_recent).retain(|(file, _)| *file != path);
        let time = super::recent::recent_time();
        self.update_state(move |state| state.remember_file(&path, time));
    }

    /// 在预览标签中打开文件 `path`。
    ///
    /// 文件已打开时切换到其标签；否则替换现有的预览标签，没有预览标签时新建一个。
    pub(in crate::app) fn preview_path(&mut self, path: &Path) {
        self.open_file(path, true, false, None, None);
    }

    /// 设置中是否启用了预览标签（`tree.previewOnClick`）。
    pub(in crate::app) fn preview_on_click(&self) -> bool {
        self.config.preview_on_click == Some(true)
    }

    /// 设置中是否启用了双击关闭标签（`editor.closeTabOnDoubleClick`）。
    pub(in crate::app) fn close_tab_on_double_click(&self) -> bool {
        self.config.close_tab_on_double_click == Some(true)
    }

    /// 返回前台窗格中预览标签的序号；未启用预览标签、预览标签不在前台窗格、已固定、已关闭或已修改时
    /// 为 `None`。
    ///
    /// 修改过（有可撤销或重做的修改）的预览标签成为普通标签，撤销修改后仍是普通标签。
    pub(crate) fn preview_index(&self) -> Option<usize> {
        let id = self.tabs.preview.filter(|_| self.preview_on_click())?;
        let index = self.tab_index(id)?;
        let doc = &self.editor.documents[index];
        (!doc.is_pinned() && !doc.history.has_changes()).then_some(index)
    }

    /// 第 `index` 个标签是预览标签时，使其成为普通标签。
    pub(in crate::app) fn keep_tab(&mut self, index: usize) {
        if let Some(tab) = self.editor.tabs().get(index)
            && self.forget_preview_tab(tab.id)
        {
            self.queue_recent_file(index);
            self.request_redraw();
        }
    }

    /// 返回 `path` 作为操作目标时的目录：目录取它自己，文件取所在的目录。
    pub(in crate::app) fn folder_of(&self, path: &Path) -> PathBuf {
        if self.is_folder(path) {
            path.to_path_buf()
        } else {
            path.parent().unwrap_or(path).to_path_buf()
        }
    }

    /// `path` 是否目录。
    ///
    /// 本机的路径以磁盘为准。远端的路径不能在界面线程上查询，查询的结果一律是「不是目录」：类别
    /// 取自文件树和已打开的文档（[`Self::known_folder`]），其中没有的才查询磁盘。
    pub(in crate::app) fn is_folder(&self, path: &Path) -> bool {
        let known = winc_backend::is_remote(path)
            .then(|| self.known_folder(path))
            .flatten();
        known.unwrap_or_else(|| winc_backend::fs::is_dir(path))
    }

    /// 不查询磁盘能确定时返回 `path` 是否目录：打开的目录、文件树上可见的行（合并显示的各级
    /// 目录也算）和已打开的文档。
    pub(in crate::app) fn known_folder(&self, path: &Path) -> Option<bool> {
        if let Some(workspace) = &self.editor.workspace {
            if path == workspace.root.as_path() {
                return Some(true);
            }
            if let Some(row) = workspace.row_of(path) {
                return Some(workspace.rows()[row].kind == winc_editor::EntryKind::Dir);
            }
        }
        // 打开的文档都是文件。
        let documents = &self.editor.documents;
        let open = documents
            .iter()
            .any(|doc| doc.path.as_deref() == Some(path));
        open.then_some(false)
    }

    /// `path` 是否可以当作文件打开。
    ///
    /// 本机的路径以磁盘为准。远端的路径在界面线程上查不到：文件树和已打开的文档知道的照实
    /// 回答，其余按可以打开处理，文件不存在时由随后的读取在标签中报告，而不是把存在的文件当作
    /// 不存在。
    pub(in crate::app) fn may_be_file(&self, path: &Path) -> bool {
        if !winc_backend::is_remote(path) {
            return winc_backend::fs::is_file(path);
        }
        self.known_folder(path).is_none_or(|folder| !folder)
    }

    /// `path` 是否存在；远端的路径查不到时按存在处理，规则同 [`Self::may_be_file`]。
    pub(in crate::app) fn may_exist(&self, path: &Path) -> bool {
        winc_backend::is_remote(path) || winc_backend::fs::exists(path)
    }

    /// 打开文件或目录 `path`；`preview` 为真时在预览标签中打开文件（见 [`Self::preview_path`]），
    /// `new` 为真时文件不存在则打开新文件（见 [`Self::open_path_or_new`]）。
    pub(super) fn open_file(
        &mut self,
        path: &Path,
        preview: bool,
        new: bool,
        opened: Option<winc_editor::Opened>,
        origin: Option<OpenOrigin>,
    ) {
        if self.is_folder(path) {
            self.open_folder(path);
            return;
        }

        self.open_file_tab(path, preview, new, opened, origin);
    }

    /// 打开已知是文件的路径，无须再查询它是否为目录。
    pub(in crate::app) fn open_file_tab(
        &mut self,
        path: &Path,
        preview: bool,
        new: bool,
        opened: Option<winc_editor::Opened>,
        origin: Option<OpenOrigin>,
    ) {
        let replace = self.preview_index().map(|at| self.editor.documents[at].id);
        if replace.is_none()
            && let Some(id) = self.tabs.preview.take()
            && let Some(index) = self.tab_index(id)
            && self.editor.documents[index].history.has_changes()
        {
            self.queue_recent_file(index);
        }
        let startup = self.startup_file_index().and(self.startup_file);
        self.auto_save_active();
        let count = self.editor.tab_count();
        let index = match new {
            true => self.editor.open_tab_or_new(path),
            false => self.editor.open_tab(path),
        };
        let id = self.editor.documents[index].id;
        let pinned = self.editor.documents[index].is_pinned();
        let added = self.editor.tab_count() > count;
        if added && let Some(origin) = origin {
            match origin {
                OpenOrigin::Lsp(source) => self.record_lsp_origin(id, source),
                OpenOrigin::Debug => self.debug.record_opened(id),
            }
        }
        // 从别的窗格带入固定标签时，原标签的下标可能已经改变。
        if added {
            let old = startup.or(replace.filter(|_| preview && !pinned));
            if let Some(old) = old.and_then(|old| self.tab_index(old)) {
                self.replace_preview_tab(old, index);
            }
        }
        if !preview || pinned {
            // 以其他方式打开预览标签中的文件时，该标签成为普通标签。
            self.forget_preview_tab(id);
        } else if added {
            self.tabs.preview = Some(id);
        }
        if let Some(opened) = opened
            && let Some(job) = self.editor.active.and_then(|at| self.editor.begin_load(at))
        {
            self.accept_loaded_file(id, job.with_opened(opened));
        } else {
            self.load_active_in_background();
        }

        self.make_room_for_editor();
        self.set_focus(Focus::Editor);
        self.note_recent_file();
        if let Some(active) = self.editor.active {
            self.queue_recent_file(active);
        }
        self.relayout();
        self.auto_reveal_active();
        self.announce_readonly();
        // 打开文件保留原视口；指定位置的跳转在读取后单独执行。
        self.clamp_scroll();
        self.reset_blink();
        self.request_redraw();
    }

    /// 用新打开的第 `new` 个标签替换预览标签或启动时新建的文件（第 `old` 个）：新标签移到
    /// 原位置，原标签关闭，不播放动画，不记入最近关闭的标签。
    fn replace_preview_tab(&mut self, old: usize, new: usize) {
        let id = self.editor.documents[new].id;
        let replaced = self.editor.documents[old].id;
        self.editor.move_document(new, old);
        // 标签栏将新标签视为原标签，不播放打开动画。
        if let Some(known) = &mut self.tabs.known
            && let Some(slot) = known.iter_mut().find(|k| **k == replaced)
        {
            *slot = id;
        }
        self.discard_tab(replaced);
    }

    /// 在 `from`（文件或目录）移到 `to` 之后，同步更新各处的记录。
    ///
    /// 已打开的文档、`⌘P` 面板的最近文件、已关闭标签（`⇧⌘T`）的记录和后退前进历史都换成新路径；
    /// `⌘P` 的文件表只更新 `from` 和 `to` 这两项；全局搜索结果重新搜索。
    pub(in crate::app) fn paths_moved(&mut self, from: &Path, to: &Path) {
        self.editor.moved(from, to);
        self.debug_paths_moved(from, to);
        self.lsp_documents_changed();
        let relocate = |path: &mut PathBuf| {
            if let Ok(rest) = path.strip_prefix(from) {
                *path = if rest.as_os_str().is_empty() {
                    to.to_path_buf()
                } else {
                    to.join(rest)
                };
            }
        };
        self.history.files.iter_mut().for_each(relocate);
        self.history
            .pending_recent
            .iter_mut()
            .for_each(|(path, _)| relocate(path));
        self.history
            .closed
            .iter_mut()
            .for_each(|(path, _)| relocate(path));
        self.jumps.navigation.relocate(from, to);
        let known = |(path, _): &(PathBuf, _)| path.starts_with(from);
        if self.state.places.iter().any(known) {
            let (old, new) = (from.to_path_buf(), to.to_path_buf());
            self.update_state(move |state| state.move_places(&old, &new));
        }
        self.picker_touched(vec![from.to_path_buf(), to.to_path_buf()]);
        self.files_changed_under_results();
    }

    /// 别的窗口把 `from` 移到了 `to`（在那里粘贴了本窗口中剪切的文件）：更新打开的文件、
    /// 最近的文件和文件树。
    pub(crate) fn moved_elsewhere(&mut self, from: &Path, to: &Path) {
        self.paths_moved(from, to);
        if let Some(ws) = self.editor.workspace.as_mut()
            && ws.refresh_paths(&[from.to_path_buf(), to.to_path_buf()])
        {
            self.relayout();
        }
        self.request_redraw();
    }

    /// 把当前标签设为只读或恢复为可以编辑；因自身的状态而只读的标签给出原因。
    pub(in crate::app) fn toggle_read_only(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        if doc.preview_lockable() {
            let (id, lock) = (doc.id, !doc.is_preview_locked());
            if let Some(doc) = self.editor.document_mut(id) {
                doc.set_preview_locked(lock);
            }
            self.request_redraw();
            return;
        }
        match doc.unwritable_reason() {
            Some(reason) => self.flash(reason),
            None => self.set_read_only(doc.id, !doc.is_locked()),
        }
    }

    /// 把文档 `id` 设为只读（`on`）或恢复为可以编辑，并记入会话。
    pub(in crate::app) fn set_read_only(&mut self, id: DocumentId, on: bool) {
        let Some(doc) = self.editor.document_mut(id) else {
            return;
        };
        // 只看 Markdown 预览时锁的是预览里的编辑，换到源代码自动解除。
        if doc.preview_lockable() {
            doc.set_preview_locked(on);
        } else {
            doc.set_locked(on);
        }
        self.remember_session();
        self.request_redraw();
    }

    /// 把窗口里的全部标签设为只读（`on`）或恢复，并记入会话。
    pub(in crate::app) fn set_read_only_all(&mut self, on: bool) {
        self.editor.set_all_locked(on);
        self.remember_session();
        self.request_redraw();
    }

    /// 当前文档只读时，在状态栏说明原因；无法打开的文件已在编辑区说明，不重复提示。
    pub(in crate::app) fn announce_readonly(&mut self) {
        if let Some(reason) = self
            .editor
            .active()
            // 尚未读取完成的文档不提示：读取完成后再判断（`loading.rs`）。
            .filter(|d| d.shows_text() && !d.is_pending())
            .and_then(|d| d.unwritable_reason())
        {
            self.flash(reason);
        }
    }

    /// 当前文档是命令行打开的新文件（[`winc_editor::Document::is_new_file`]）时，在状态栏说明
    /// 保存后才写入磁盘：路径写错时可以及时发现。
    pub(crate) fn announce_new_file(&mut self) {
        if self
            .editor
            .active()
            .is_some_and(winc_editor::Document::is_new_file)
        {
            self.flash(t!("editor-new-file"));
        }
    }

    /// 当前标签的编辑区是否显示文本（不是图片、无法打开的文件或 SVG、Markdown 的预览）。
    pub(in crate::app) fn active_shows_text(&self) -> bool {
        // 「未提交的更改」下面是一个空文档，显示的是各段的差异，不是它的文字。
        self.editor.active().is_some_and(|d| d.shows_text()) && !self.combined_active()
    }

    /// 执行无法打开的文件在编辑区中的按钮操作 `action`。
    pub(in crate::app) fn run_placeholder_action(&mut self, action: PlaceholderAction) {
        let Some(index) = self.editor.active else {
            return;
        };
        // 「更新日志」标签没有对应的文件：重新取回或在浏览器中查看。
        if self.is_release_notes_tab(index) {
            match action {
                PlaceholderAction::Retry => self.reload_release_notes(),
                PlaceholderAction::OpenInBrowser => self.open_release_notes_page(),
                _ => {}
            }
            return;
        }
        if self.run_doc_tab_action(index, action) {
            return;
        }
        let Some(path) = self.editor.documents[index].path.clone() else {
            return;
        };

        match action {
            PlaceholderAction::ShowSource => self.toggle_preview(),
            PlaceholderAction::ShowHex => self.show_hex(),
            PlaceholderAction::OpenAsText | PlaceholderAction::Retry => {
                let as_text = action == PlaceholderAction::OpenAsText;
                // 读好后由 `poll_loads` 换入标签并提示只读的原因。
                if self.editor.reopen(index, as_text) {
                    self.load_active_in_background();
                }
            }
            PlaceholderAction::OpenWithDefaultApp => self.open_with_default_app(&path),
            PlaceholderAction::Reveal => self.reveal_in_file_manager(&path),
            PlaceholderAction::OpenInBrowser => {}
        }

        self.relayout();
        self.request_redraw();
    }

    /// 用本机的默认应用打开 `path`；失败时提示原因。
    ///
    /// 远端的文件在挂载到本机的目录之内时（配置项 `remote.localFolders`）打开本机上的那一份；
    /// 没有挂载时说明无法打开。
    pub(in crate::app) fn open_with_default_app(&mut self, path: &Path) {
        let Some(path) = self.local_copy(path, t!("workspace-remote-local-only")) else {
            return;
        };
        if let Err(e) = system::open_with_default_app(&path) {
            self.notify(
                NoticeKind::Error,
                t!("workspace-open-default-app-failed", error = e.to_string()),
            );
        }
    }

    /// 在外部终端中打开 `path`。
    ///
    /// 目录打开它自己，文件打开它所在的目录；`path` 为 `None`（没有选中项，也没有打开的文件）
    /// 时打开工作区的目录，没有工作区时打开环境变量 `HOME` 指定的主目录（未设置时为 `/`）。
    /// 终端程序由配置项 `terminal.external` 指定。基准测量和测试中不启动终端，只记录目录。
    pub(in crate::app) fn open_in_terminal(&mut self, path: Option<&Path>) {
        let dir = match path {
            Some(path) => self.folder_of(path),
            None => match self.editor.root() {
                Some(root) => root.to_path_buf(),
                None => std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from),
            },
        };
        if self.open_in_builtin_terminal(&dir) {
            return;
        }
        let remote = winc_backend::is_remote(&dir);
        if self.frame.bench.silent() || cfg!(test) {
            self.opened_terminal = Some(dir.clone());
            if !remote {
                return;
            }
        }
        // 远端主机上的目录只能在内置终端中打开：本机的终端程序进不去。
        if remote {
            self.notify(NoticeKind::Warning, t!("workspace-remote-terminal"));
            return;
        }
        if let Err(e) = system::open_terminal(&dir, self.config.external_terminal.as_deref()) {
            let app = self.config.external_terminal.as_deref();
            let app = app.unwrap_or(t!("workspace-terminal-app-fallback"));
            self.notify(
                NoticeKind::Error,
                t!(
                    "workspace-open-app-failed",
                    app = app,
                    error = e.to_string()
                ),
            );
        }
    }

    /// 文档 `doc` 是否支持在标签页中内联重命名（普通磁盘文件或未命名文本标签）。
    pub(crate) fn can_rename_tab(doc: &winc_editor::Document) -> bool {
        !doc.terminal
            && doc.diff.is_none()
            && doc.log.is_none()
            && doc.unwritable_reason().is_none()
    }

    /// 在标签栏对文档 `id` 进入内联重命名模式，默认选中不含扩展名的文件名主体。
    pub(crate) fn open_tab_rename(&mut self, id: DocumentId) {
        self.finish_tab_rename(true);
        let Some(doc) = self.editor.document(id) else {
            return;
        };
        if !Self::can_rename_tab(doc) {
            return;
        }
        let name = doc
            .path
            .as_deref()
            .map(|p| winc_editor::segment_name(p).into_owned())
            .or_else(|| doc.title.clone())
            .unwrap_or_else(|| doc.name().into_owned());
        let mut field = crate::field::TextField::default();
        field.set_text(&name);
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 => dot,
            _ => name.len(),
        };
        field.set_caret(0, false);
        field.set_caret(stem, true);
        self.tabs.rename = Some((id, field));
        self.tabs.rename_pending = None;
        self.tabs.drag = None;
        self.ime.field_preedit.clear();
        self.set_focus(Focus::TabRename);
        self.request_redraw();
    }

    /// 结束文件标签页内联重命名：`keep` 为真时确认改名（磁盘文件同步改名并保留未保存内容，
    /// 未命名标签更新建议标题），否则取消。
    pub(crate) fn finish_tab_rename(&mut self, keep: bool) {
        let Some((id, field)) = self.tabs.rename.take() else {
            return;
        };
        self.tabs.rename_rect = None;
        if self.focus == Focus::TabRename {
            self.set_focus(Focus::Editor);
        }
        self.ime.field_preedit.clear();
        if !keep {
            self.request_redraw();
            return;
        }
        let name = field.text().trim().to_owned();
        let Some(doc) = self.editor.document(id) else {
            self.request_redraw();
            return;
        };
        if name.is_empty() {
            self.request_redraw();
            return;
        }
        if let Some(path) = doc.path.clone() {
            let current = winc_editor::segment_name(&path);
            if name == current.as_ref() {
                self.request_redraw();
                return;
            }
            if !winc_backend::is_remote(&path) {
                self.wait_for_saves();
            }
            let Some(root) = self
                .folder_root(&path)
                .filter(|root| path.starts_with(root))
                .or_else(|| path.parent().map(Path::to_path_buf))
            else {
                self.request_redraw();
                return;
            };
            let from = path.clone();
            let rename = move || winc_editor::rename_at(&root, &from, &name);
            self.file_work(&path.clone(), rename, move |app, renamed| {
                match renamed {
                    Ok(target) => app.renamed_on_disk(&path, &target),
                    Err(e) => app.flash(e.to_string()),
                }
                app.relayout();
                app.request_redraw();
            });
        } else {
            if name == "." || name == ".." || name.contains(['/', '\\']) {
                self.flash(t!("workspace-tree-invalid-name"));
                self.request_redraw();
                return;
            }
            if let Some(doc) = self.editor.document_mut(id) {
                doc.title = Some(name);
            }
            self.update_window_title();
            self.relayout();
            self.request_redraw();
        }
    }

    /// 文件标签页内联重命名输入框中的按键处理。
    pub(in crate::app) fn on_key_tab_rename(
        &mut self,
        event: &winit::event::KeyEvent,
        base: &str,
        cmd: bool,
    ) {
        use winit::keyboard::{Key, NamedKey};
        match &event.logical_key {
            Key::Named(NamedKey::Escape) => self.finish_tab_rename(false),
            Key::Named(NamedKey::Enter) => self.finish_tab_rename(true),
            _ => self.on_key_field(event, base, cmd),
        }
    }

    /// 点击标签栏的「+」：编辑区有终端时在按钮下方弹出新建文件、新建终端的菜单，否则直接新建
    /// 文件。
    pub(in crate::app) fn press_new_tab(&mut self) {
        use crate::app::input::context_menu::{MenuButton, MenuTarget, menu_below};
        let terminals = self.editor.documents.iter().any(|doc| doc.terminal);
        if !(terminals && self.terminal_enabled()) {
            return self.new_file();
        }
        let button = self.tabs.new_tab;
        let (_, y) = menu_below(button);
        self.open_button_menu(MenuButton::NewTab, MenuTarget::NewTab, (button.x, y));
    }

    /// 在标签栏最右端的「⌄」下方弹出标签列表，菜单右端与按钮对齐；选择一项即切换到该标签。
    pub(in crate::app) fn open_tab_list_menu(&mut self) {
        use crate::app::input::context_menu::{MenuButton, MenuTarget, menu_below};
        let Some(list) = self.tabs.list else {
            return;
        };
        let (_, y) = menu_below(list);
        self.open_button_menu(MenuButton::TabList, MenuTarget::TabList, (list.right(), y));
    }

    /// 切换到第 `index` 个文档；它只在其他窗格里打开时先成为前台窗格的标签。下标超出范围时不
    /// 处理。
    pub(in crate::app) fn activate_tab(&mut self, index: usize) {
        if index >= self.editor.documents.len() {
            return;
        }
        self.finish_terminal_rename(true);
        self.finish_tab_rename(true);
        self.close_color_picker(false);
        self.leave_editor_terminal();
        let index = self.editor.bring(index);

        if self.editor.active != Some(index) {
            self.auto_save_active();
        }
        self.editor.active = Some(index);
        self.load_active_in_background();
        self.make_room_for_editor();
        self.set_focus(Focus::Editor);
        self.activate_editor_terminal();
        self.note_recent_file();
        self.relayout();
        self.auto_reveal_active();
        self.request_redraw();
    }

    /// 文档在前台窗格中的标签下标。
    pub(in crate::app) fn tab_index(&self, id: DocumentId) -> Option<usize> {
        self.editor.tabs().iter().position(|d| d.id == id)
    }

    /// 对前台标签 `index` 操作时，按显示顺序返回同选区的标签下标。选区外只操作自身。
    pub(in crate::app) fn tab_targets(&self, index: usize) -> impl Iterator<Item = usize> + '_ {
        let docs = self.editor.tabs();
        let marked = self.marked_tabs();
        let range = if marked.contains(&docs[index].id) {
            0..docs.len()
        } else {
            index..index + 1
        };
        range.filter(move |&i| i == index || marked.contains(&docs[i].id))
    }

    /// 当前选区的文档，按标签顺序排列；没有活动标签时为空。
    pub(in crate::app) fn tab_selection(&self) -> Vec<DocumentId> {
        self.editor
            .active
            .into_iter()
            .flat_map(|index| self.tab_targets(index))
            .map(|i| self.editor.documents[i].id)
            .collect()
    }

    /// 当前标签在多选中时返回原始标记。只用来匹配前台标签，已关闭或移出的标记不参与操作。
    pub(crate) fn marked_tabs(&self) -> &[DocumentId] {
        let marked = &self.tabs.marked;
        if marked.len() > 1 && self.editor.active().is_some_and(|d| marked.contains(&d.id)) {
            marked
        } else {
            &[]
        }
    }

    /// 把第 `index` 个标签加入或移出选区（`⌘` 单击）；加入时切到它，移出的是当前标签时切到选区里
    /// 剩下的最后一个。
    ///
    /// 只剩一个时不移出。
    pub(in crate::app) fn toggle_tab_selected(&mut self, index: usize) {
        let Some(id) = self.editor.tabs().get(index).map(|d| d.id) else {
            return;
        };
        let mut marked = self.tab_selection();
        self.tabs.anchor = Some(id);
        if let Some(at) = marked.iter().position(|m| *m == id) {
            if marked.len() == 1 {
                return;
            }
            marked.remove(at);
            let active = self.editor.active().map(|d| d.id);
            let next = marked.last().copied();
            self.tabs.marked = marked;
            if active == Some(id)
                && let Some(next) = next.and_then(|n| self.editor.index_of(n))
            {
                self.activate_tab(next);
            }
        } else {
            marked.push(id);
            self.tabs.marked = marked;
            self.activate_tab(index);
        }
        self.request_redraw();
    }

    /// 选中从扩展选区的起点（没有时是当前标签）到第 `index` 个之间的标签（`⇧` 单击），切到第
    /// `index` 个。
    pub(in crate::app) fn select_tab_range(&mut self, index: usize) {
        let docs = self.editor.tabs();
        if index >= docs.len() {
            return;
        }
        let from = self
            .tabs
            .anchor
            .and_then(|a| self.editor.index_of(a))
            .filter(|&i| i < docs.len())
            .or(self.editor.active)
            .unwrap_or(index);
        self.tabs.anchor = Some(docs[from].id);
        self.tabs.marked = docs[from.min(index)..=from.max(index)]
            .iter()
            .map(|d| d.id)
            .collect();
        self.activate_tab(index);
    }

    /// 返回另存文档 `id` 时默认的文件名：已有文件名的沿用；未命名的用 `untitled_name`（或
    /// `untitled`）加所用语言的扩展名（见 [`winc_syntax::Language::file_name`]），保存后仍是这种
    /// 语言，纯文本加 `.txt`。
    pub(in crate::app) fn save_name(&self, id: DocumentId) -> String {
        let Some(doc) = self.editor.document(id) else {
            return "untitled.txt".to_owned();
        };
        if doc.path.is_some() {
            return doc.name().into_owned();
        }
        let stem = doc.untitled_name.as_deref().unwrap_or("untitled");
        let language = doc.highlighter.language();
        (language.file_name(stem)).unwrap_or_else(|| format!("{stem}.txt"))
    }

    /// 新建未命名文档并切换到该文档。
    pub(in crate::app) fn new_file(&mut self) {
        self.editor.new_untitled();
        // 新建的未命名文件使用设置的默认语言（`editor.defaultLanguage`）。
        if let Some(language) = self.default_language() {
            self.editor.choose_active_language(language);
        }
        self.set_focus(Focus::Editor);
        self.relayout();
        self.request_redraw();
    }

    pub(in crate::app) fn new_file_with_text(
        &mut self,
        text: String,
        language: Option<&'static winc_syntax::Language>,
    ) {
        let id = self.editor.allocate_id();
        let mut doc = winc_editor::Document::empty(id);
        doc.replace_text_range(0..0, text, Selection::point(0));
        if let Some(rope) = doc.text().rope() {
            doc.line_ending = winc_core::text::LineEnding::detect(rope);
        }
        self.editor.insert_document(doc);
        if let Some(language) = language.or_else(|| self.default_language()) {
            self.editor.choose_active_language(language);
        }
        self.set_focus(Focus::Editor);
        self.relayout();
        self.request_redraw();
    }

    /// 返回设置的新建文件的默认语言；未设置或没有这种语言时为 `None`。
    pub(crate) fn default_language(&self) -> Option<&'static winc_syntax::Language> {
        let id = self.config.default_language.as_deref()?;
        (self.editor.languages().iter().copied()).find(|l| l.id == id)
    }

    /// 循环切换标签：`forward` 为 `true` 时切到下一个，否则切到上一个；到两端后绕回。
    pub(in crate::app) fn cycle_tab(&mut self, forward: bool) {
        let n = self.editor.tab_count();

        if n > 0 {
            let current = self.editor.active.unwrap_or(0);
            self.activate_tab(if forward {
                (current + 1) % n
            } else {
                (current + n - 1) % n
            });
        }
    }

    /// 切到当前窗格的第 `index` 个标签页（从 0 起）；没有这个标签页时不做处理。
    pub(in crate::app) fn focus_tab_number(&mut self, index: usize) {
        if index < self.editor.tab_count() {
            self.activate_tab(index);
        }
    }

    /// 设置什么时候自动保存。
    pub(in crate::app) fn set_auto_save(&mut self, choice: AutoSave) {
        self.config.auto_save = Some(choice);
        self.save_config();
        self.request_redraw();
    }

    /// 事件循环空闲时调用：焦点离开编辑区（例如切到终端）时保存当前文档；「停止输入后」时，有
    /// 修改的文档在最后一次修改 [`AUTO_SAVE_DELAY`] 之后保存。返回下一次需要调用的时刻。
    pub(in crate::app) fn auto_save_tick(&mut self, now: Instant) -> Option<Instant> {
        // 查找条和跳转条在编辑区之内，不算离开。
        let left = self.auto_save_watch.focus == Some(Focus::Editor)
            && !matches!(
                self.focus,
                Focus::Editor | Focus::Search | Focus::Replace | Focus::Prompt
            );
        self.auto_save_watch.focus = Some(self.focus);
        if left {
            self.auto_save_active();
        }

        let watch = &mut self.auto_save_watch;
        if self.config.auto_save != Some(AutoSave::AfterDelay) {
            watch.due = None;
            watch.pending.clear();
            return None;
        }
        let mut dirty = self
            .editor
            .documents
            .iter()
            .filter(|doc| doc.is_dirty() && !doc.in_conflict())
            .map(|doc| (doc.id, doc.revision))
            .peekable();
        if dirty.peek().is_none() {
            watch.due = None;
            watch.pending.clear();
            return None;
        }
        // 等待期间与上次检查比较；保存尝试后与已尝试的版本比较，未变化时无需重写列表。
        let previous = if watch.due.is_some() {
            &watch.pending
        } else {
            &watch.tried
        };
        if dirty.clone().eq(previous.iter().copied()) {
            let at = watch.due?;
            if now < at {
                return Some(at);
            }
            watch.due = None;
            std::mem::swap(&mut watch.tried, &mut watch.pending);
            watch.pending.clear();
            let mut ids = std::mem::take(&mut watch.ids);
            ids.clear();
            ids.extend(watch.tried.iter().map(|&(id, _)| id));
            self.auto_save(&ids);
            ids.clear();
            self.auto_save_watch.ids = ids;
            return None;
        }
        watch.pending.clear();
        watch.pending.extend(dirty);
        // 文档集合可能变回上次保存失败时的样子，不重复尝试。
        if watch.pending == watch.tried {
            watch.due = None;
            watch.pending.clear();
            return None;
        }
        let at = now + AUTO_SAVE_DELAY;
        watch.due = Some(at);
        Some(at)
    }

    /// 开启「自动保存」时，在窗口失去焦点后保存所有有修改的文档。
    pub(in crate::app) fn auto_save_all(&mut self) {
        if self.config.auto_save.unwrap_or_default() == AutoSave::Off {
            return;
        }
        let mut ids = std::mem::take(&mut self.auto_save_watch.ids);
        ids.clear();
        ids.extend(
            self.editor
                .documents
                .iter()
                .filter(|doc| doc.is_dirty())
                .map(|doc| doc.id),
        );
        if !ids.is_empty() {
            self.auto_save(&ids);
        }
        ids.clear();
        self.auto_save_watch.ids = ids;
    }

    /// 开启「自动保存」时，在切换离开之前保存当前文档。
    fn auto_save_active(&mut self) {
        if let Some(id) = self
            .diff_navigation_doc()
            .or_else(|| self.editor.active())
            .map(|d| d.id)
        {
            self.auto_save(&[id]);
        }
    }

    /// 开启「自动保存」时，保存 `ids` 中有修改的文档。
    ///
    /// 只保存有路径且可写的文档，跳过几种情况：不格式化，因为用户不在操作，不应产生额外改动；正在
    /// 格式化的文档，格式化结果返回时会修改内容；磁盘上已被其他程序修改的文档，避免未经提示覆盖。
    /// 窗口上有提示框或已同意退出时也不保存：提示框和退出都会使窗口失去焦点，用户选择「不保存」
    /// 的内容不能因此写入。保存成功时不提示，失败时仍然提示。
    pub(in crate::app) fn auto_save(&mut self, ids: &[DocumentId]) {
        if self.config.auto_save.unwrap_or_default() == AutoSave::Off {
            return;
        }
        #[cfg(target_os = "macos")]
        if self
            .window
            .handle
            .as_deref()
            .is_some_and(crate::macos::has_sheet)
        {
            return;
        }
        // 窗口内绘制的提示框，以及尚未答复的关闭询问，与系统的提示框同样处理。
        if self.overlays.alert.is_some() || self.closing_pending() || self.closing.quit_requested {
            return;
        }
        for &id in ids {
            let Some(doc) = self.editor.document(id) else {
                continue;
            };
            // 处于临时编辑中（就地重命名）的内容在结束时撤回，不写入文件。
            let candidate = doc.is_dirty()
                && doc.title.is_none()
                && doc.unwritable_reason().is_none()
                && !doc.in_provisional();
            // 文件已从磁盘上删除：不自动写回，改为提示一次重新创建的方法；文件恢复后被再次删除时
            // 重新提示。
            if candidate && doc.deleted_on_disk() {
                if self.deleted_told.insert(id) {
                    let name = doc.name().into_owned();
                    let message = match winc_keymap::shortcut(winc_keymap::Action::Save) {
                        Some(key) => t!("workspace-deleted-on-disk-key", name = name, key = key),
                        None => t!("workspace-deleted-on-disk", name = name),
                    };
                    self.notify(NoticeKind::Warning, message);
                }
                continue;
            }
            self.deleted_told.remove(&id);
            if candidate && doc.can_save_quietly() && !self.is_formatting(id) {
                self.write_document_with(id, None, true, true);
            }
        }
    }

    /// 返回是否保存成功：保存标签 `id`（给出 `to` 时另存为到该路径），并在状态栏提示结果。
    ///
    /// 另存为会产生新文件，文件树和 `⌘P` 的文件表随之更新。
    pub(in crate::app) fn save_document(&mut self, id: DocumentId, to: Option<PathBuf>) -> bool {
        self.write_document(id, to, false)
    }

    /// 返回是否保存成功；行为与 [`App::save_document`] 相同，但 `quiet` 为 `true` 时保存成功
    /// 不提示。
    pub(in crate::app) fn write_document(
        &mut self,
        id: DocumentId,
        to: Option<PathBuf>,
        quiet: bool,
    ) -> bool {
        self.write_document_with(id, to, quiet, false)
    }

    /// 返回是否保存成功；行为与 [`App::write_document`] 相同，但 `background` 为 `true` 时在后台
    /// 写出（见 `background_save.rs`），返回值表示是否已经开始写，保存结果在完成后再提示。
    ///
    /// 只有 `⌘S` 和自动保存使用后台写出：其他保存随后要关闭、提交，必须等写完。
    pub(in crate::app) fn write_document_with(
        &mut self,
        id: DocumentId,
        to: Option<PathBuf>,
        quiet: bool,
        background: bool,
    ) -> bool {
        self.write_document_as(id, to, quiet, background, false)
    }

    /// 同 [`Self::write_document_with`]；`as_is` 为真时不做保存前的整理（见
    /// `Document::tidy_for_save`），原样写出。
    fn write_document_as(
        &mut self,
        id: DocumentId,
        to: Option<PathBuf>,
        quiet: bool,
        background: bool,
        as_is: bool,
    ) -> bool {
        // 就地重命名尚未结束：文本中是临时修改，结束时撤回或由服务器的编辑替换。
        if self.editor.document(id).is_some_and(|d| d.in_provisional()) {
            if !quiet {
                self.flash(t!("lsp-renaming"));
            }
            return false;
        }
        // 后台还在存上一次：需要在后台再存的，等这次存完再存一次；需要马上存的，先等这次保存完成，
        // 两次写入不会先后颠倒。
        if self.saving(id) {
            // 排队再存的一次按普通保存整理：原样写出的不排队，等这次存完马上写。
            if background && to.is_none() && !as_is {
                self.disk.saves.again.insert(id, quiet);
                return true;
            }
            self.wait_for_save(id);
        }
        // 另存为到已在其他标签中打开的文件时，两个标签对应同一个文件，但内容各自独立，
        // 先保存哪一个都会覆盖另一个的内容。因此对方有未保存的修改时不保存；对方没有修改时
        // 关闭对方的标签，内容以本次保存的为准。
        let to = to.map(|path| self.editor.document_path(&path));
        let other = to.as_ref().and_then(|path| {
            self.editor
                .documents
                .iter()
                .find(|d| d.id != id && d.path.as_ref() == Some(path))
                .map(|d| (d.id, d.is_dirty()))
        });
        if let Some((_, true)) = other {
            let name = to
                .as_deref()
                .map(winc_editor::display_name)
                .unwrap_or_default();
            self.notify(
                NoticeKind::Error,
                t!("workspace-save-as-dirty-elsewhere", name = name),
            );
            return false;
        }

        let Some(doc) = self.editor.document(id) else {
            return false;
        };
        let target = to.as_deref().or(doc.path.as_deref());
        let user_config = target.is_some_and(|path| self.is_user_config(path));
        if user_config && !self.check_user_config_encoding(doc.encoding) {
            return false;
        }
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        let saved_as = to.is_some();
        // 所有保存都经过这里：磁盘上的文件已被其他程序修改、用户还没选择保留哪一边时不写，
        // 切到该标签，由冲突卡片决定。关闭时选「保存」、保存时格式化期间才发现冲突，都在这里拦下。
        if !saved_as && doc.check_overwrite() {
            let name = doc.name().into_owned();
            if let Some(index) = self.editor.index_of(id) {
                self.activate_tab(index);
            }
            self.notify(
                NoticeKind::Error,
                t!("workspace-save-conflict", name = name),
            );
            return false;
        }
        // 项目配置（`.winc/config.json`）写了的以它为准，其次是用户设置；原样写出时不整理。
        let defaults = (!as_is).then(|| {
            let project = self.project_format();
            let pick = |get: fn(&winc_config::Config) -> Option<bool>| {
                project.as_ref().and_then(get).or(get(&self.config)) == Some(true)
            };
            winc_editor::editorconfig::SaveDefaults {
                trim_trailing_whitespace: pick(|c| c.files_trim_trailing_whitespace),
                insert_final_newline: pick(|c| c.files_insert_final_newline),
            }
        });
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        if let Some(defaults) = defaults {
            doc.tidy_for_save(to.as_deref(), quiet, defaults);
        }
        // 远端主机上的文档总是由后台线程写出：界面线程不发出远端的请求。必须等写完的保存在此
        // 等待后台完成。
        let remote = doc.path.as_deref().is_some_and(winc_backend::is_remote);
        // 远端的改名、移动或删除尚未完成：文档的路径可能即将改变，后台保存推迟到它完成之后。
        if remote && background && to.is_none() && self.file_work_pending() {
            if !self
                .disk
                .file_work
                .deferred
                .iter()
                .any(|(known, _)| *known == id)
            {
                self.disk.file_work.deferred.push((id, quiet));
            }
            return true;
        }
        let Some(doc) = self.editor.document_mut(id) else {
            return false;
        };
        if (background || remote) && to.is_none() {
            match doc.begin_save() {
                Ok(Some(mut job)) => {
                    if user_config {
                        job.require_private_permissions();
                    }
                    self.save_in_background(id, job, quiet);
                    if background {
                        return true;
                    }
                    self.wait_for_save(id);
                    return (self.editor.document(id)).is_some_and(|doc| !doc.is_dirty());
                }
                Ok(None) => {}
                Err(e) => {
                    let name = doc.name().into_owned();
                    self.notify(
                        NoticeKind::Error,
                        t!("workspace-save-failed", name = name, error = e.to_string()),
                    );
                    return false;
                }
            }
        }
        let old_path = saved_as.then(|| doc.path.clone()).flatten();
        let result = if user_config {
            doc.save_private(to)
        } else {
            match to {
                Some(path) => doc.save_as(path),
                None => doc.save(),
            }
        };
        let name = doc.name().into_owned();

        match result {
            Ok(()) => {
                if !quiet {
                    self.flash(t!("workspace-saved", name = name));
                }
                self.blame_saved(id);
                self.git_document_saved(id);
                self.latex_saved(id);
                let lost_origin = saved_as && self.forget_saved_lsp_origin(id);
                self.lsp_saved(id);
                self.run_file_saved(id);
                if let Some(old) = old_path.as_deref()
                    && self.editor.document(id).and_then(|d| d.path.as_deref()) != Some(old)
                {
                    self.clear_session_breakpoints(old);
                }
                self.send_breakpoints(id);
                self.exclude_file_saved(id);
                if let Some(snapshot) = self.config_snapshot(id) {
                    self.config_checked(id, snapshot.check(), true)
                }
                self.snippet_file_saved(id);
                self.theme_file_saved(id);
                if saved_as {
                    if let Some((other, _)) = other {
                        self.close_documents(&[other]);
                    }
                    if lost_origin {
                        self.lsp_opened(id);
                    }
                    let path = self.editor.document(id).and_then(|d| d.path.clone());
                    if let (Some(ws), Some(path)) = (&mut self.editor.workspace, &path) {
                        ws.refresh_paths(std::slice::from_ref(path));
                    }
                    self.picker_touched(path.into_iter().collect());
                } else if let Some(path) = self.editor.document(id).and_then(|d| d.path.clone())
                    && self
                        .editor
                        .workspace
                        .as_ref()
                        .is_some_and(|ws| ws.listing().metadata())
                {
                    self.rescan_tree_paths(std::slice::from_ref(&path));
                }
                self.run_plugins_after_save(id);
                true
            }
            // 另存为的新位置不以管理员身份重试：那是用户刚选的地方，可以换一个。
            Err(e) if saved_as => {
                self.notify(
                    NoticeKind::Error,
                    t!("workspace-save-failed", name = name, error = e.to_string()),
                );
                false
            }
            Err(e) => {
                self.save_failed(id, &name, &e);
                false
            }
        }
    }

    /// 返回活动本地文件的父目录，作为选择目录面板的初始位置。
    pub(in crate::app) fn search_folder_start(&self) -> Option<&Path> {
        let path = self.editor.active()?.path.as_deref()?;
        if winc_backend::is_remote(path) {
            return None;
        }
        path.parent()
    }

    /// 弹出选择目录的面板，打开在文件中查找的范围；当前是本地文件时从其所在的目录开始。
    pub(in crate::app) fn pick_search_folder(&mut self) {
        let kind = self.search_folder_pick();
        self.pick(kind);
    }

    /// 选择搜索目录的面板种类。
    fn search_folder_pick(&self) -> Pick {
        self.search_folder_start()
            .map_or(Pick::OpenFolder, |dir| Pick::FolderOf(dir.to_path_buf()))
    }

    /// 窗口重新获得焦点时检查外部修改。
    ///
    /// 所有已打开的文档都与磁盘比对，因为不在已打开目录中的文件不受监视。目录处于监视状态时，
    /// 文件树和 `⌘P` 的文件表已经保持最新；没有监视（启动监视失败）时，重读文件树，并让
    /// `⌘P` 的文件表在下次使用时于后台重新遍历。
    pub(in crate::app) fn check_disk(&mut self) {
        self.check_remote();
        self.sync_documents(|_| true);
        self.git_rediscover();
        self.restart_exited_watcher();
        self.check_user_snippets();
        // `.git` 在监视范围内时分支、储藏的变化已由监视报告，只补查一次工作区状态；否则（打开的
        // 是仓库中的子目录、工作树或子模块，或没有监视）连同分支、储藏一起重读。
        if self.git_watched() {
            self.git.others_wanted = true;
            self.git_refresh_status();
        } else {
            self.git_refresh();
        }
        let live = self
            .disk
            .watcher
            .as_ref()
            .is_some_and(winc_editor::Watcher::reliable);
        if !live {
            // 发行版无法访问时目录都读不到，保留现有的文件树。
            if self.editor.root().is_none_or(winc_editor::wsl::reachable) {
                self.rescan_tree(|_| {});
            }
            self.overlays.picker.stale = true;
        }

        self.relayout();
        self.clamp_scroll();
        self.request_redraw();
    }
}
