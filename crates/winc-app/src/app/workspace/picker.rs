//! 快速打开面板（`⌘P`）：面板的开关、查询、选择，以及最近打开的文件。
//!
//! 输入框内容以 `>` 开头时进入命令面板（见 `palette.rs`），以 `@` 开头时列出当前文件的符号。
//! 文件名后面可以写位置（`main.rs:42:7`、`main.rs#L10-L20` 等，见 [`goto`]），打开后选中该处；
//! 只写 `:位置` 时在当前文件中跳转，输入时预览目标行。

use winc_editor::goto::{self, TargetPos};

use super::*;
use crate::winc::WindowKey;
use winc_layout::PickerParts;

pub use winc_layout::{PICKER_PAD, PICKER_ROW, PLACES_FOOTER};
/// 文件图标左边缘到卡片左边缘的距离（逻辑像素）。
///
/// 输入框行的放大镜与结果行的文件图标在竖直方向上对齐。
pub const PICKER_ICON_X: f32 = 14.0;
/// 文字左边缘到卡片左边缘的距离（逻辑像素）。
///
/// 输入框中输入的文字与结果行的名字在竖直方向上对齐。
pub const PICKER_TEXT_X: f32 = 40.0;

/// 结果列表最多同时显示的行数（行）；结果更多时滚动。
pub const PICKER_MAX_ROWS: usize = 10;
/// 位置浮窗的宽度（逻辑像素）：放得下文件名、行号和一行代码；窄窗口下随编辑区收窄。
const PLACES_WIDTH: f32 = 720.0;
/// 位置浮窗与名字所在行之间的间距（逻辑像素）。
const PLACES_GAP: f32 = 4.0;

/// 位置浮窗关闭时的状态，淡出动画据此绘制（此时面板状态已清空）。
pub struct PlacesGhost {
    /// 列出的位置。
    pub places: editor::definition::Places,
    /// 筛选后留下的条目序号。
    pub hits: Vec<usize>,
    /// 选中项在 `hits` 中的序号。
    pub selected: usize,
    /// 列表的滚动量（逻辑像素）。
    pub scroll: f32,
    /// 筛选文字。
    pub filter: String,
    /// 浮窗的位置。
    pub rect: Rect,
    /// 淡出的动画时钟。
    pub clock: Clock,
}

/// 面板高度的过渡：结果数量变化时，卡片的下边沿从原高度滑向新高度。
///
/// 时长为 [`PICKER_ANIMATION`]，缓动为 [`Clock`] 的三次缓出。
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct PickerMotion {
    /// 起始高度（逻辑像素）。
    pub(in crate::app) from: f32,
    /// 目标高度（逻辑像素）。
    pub(in crate::app) to: f32,
    /// 过渡的时钟。
    pub(in crate::app) clock: Clock,
}

impl PickerMotion {
    /// 返回此刻卡片的高度（逻辑像素）。
    pub(in crate::app) fn height(&self) -> f32 {
        self.clock.between(self.from, self.to)
    }

    /// 创建从此刻的高度滑向 `to` 的过渡。
    ///
    /// 上一段过渡 `motion` 尚未结束时，从该过渡当前的高度继续，不跳回起点；没有过渡时从
    /// 上一次的高度 `last` 开始。
    pub(in crate::app) fn toward(
        motion: Option<PickerMotion>,
        last: f32,
        to: f32,
        clock: Clock,
    ) -> PickerMotion {
        PickerMotion {
            from: motion.map_or(last, |m| m.height()),
            to,
            clock,
        }
    }
}

/// 输入框中的文字 `query` 写的是存在的文件时返回其路径：绝对路径，或以 `~` 开头的路径。
pub(crate) fn typed_path(query: &str, home: Option<&Path>) -> Option<PathBuf> {
    let query = query.trim();
    let path = match query.strip_prefix('~') {
        Some(rest) => home?.join(rest.trim_start_matches(['/', '\\'])),
        None => PathBuf::from(query),
    };
    (path.is_absolute() && winc_backend::fs::is_file(&path)).then_some(path)
}

/// 远端项目打开时，把快速打开中输入的 POSIX 绝对路径按当前远端主机解析为虚拟路径。
///
/// 不访问网络（界面线程禁止阻塞）；文件是否存在交由打开流程异步确认。不是绝对路径、以 `/` 结尾
/// 或解析为根目录时返回 `None`。
fn remote_typed_path(root: &Path, query: &str) -> Option<PathBuf> {
    let query = query.trim();
    if !query.starts_with('/') || query.ends_with('/') {
        return None;
    }
    let resolved = winc_backend::resolve(root, query)?;
    winc_backend::locate(&resolved)
        .is_some_and(|loc| !loc.name().is_empty())
        .then_some(resolved)
}

/// 用户的主目录；相应的环境变量未设置时为 `None`。
pub(crate) fn home_dir() -> Option<PathBuf> {
    let name = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(name).map(PathBuf::from)
}

impl App {
    /// 返回文件列表第 `i` 行（`Picker::hits` 中的下标）路径里命中查询的字符下标，绘制时标出
    /// 这些字符；末尾的位置不参与匹配。
    pub(crate) fn picker_matched(&self, i: usize) -> Vec<usize> {
        let picker = &self.overlays.picker;
        (picker.hits.get(i)).map_or_else(Vec::new, |&index| {
            picker.index.matched(&picker.query, index)
        })
    }

    /// 返回用来匹配文件的查询：去掉粘贴的路径开头的工作区目录和 `./`，使绝对路径、相对路径都能
    /// 匹配文件表。
    fn file_query(&self, query: &str) -> String {
        let query = query.trim();
        let root = self.editor.root();
        let relative = root.and_then(|root| match winc_backend::is_remote(root) {
            true if query.starts_with('/') => {
                let resolved = winc_backend::resolve(root, query)?;
                winc_backend::relative_lossy(&resolved, root)
            }
            true => None,
            false => Path::new(query)
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(str::to_owned),
        });
        let query = relative.as_deref().unwrap_or(query);
        let dotted = (query.strip_prefix("./")).or_else(|| query.strip_prefix(".\\"));
        dotted.unwrap_or(query).to_owned()
    }

    /// 命令「打开 WSL 目录」：只有一个发行版时直接打开目录选择框，有多个时在面板中列出供选择。
    pub(in crate::app) fn open_wsl_folder(&mut self) {
        match crate::system::wsl_distributions() {
            [] => {}
            [only] => self.pick(Pick::WslFolder(only.clone())),
            _ => self.open_name_list(|picker| picker.wsl_distros = true),
        }
    }

    /// 列出可接收标签的窗口，保留执行命令时选中的文档。
    pub(crate) fn pick_tab_window(&mut self, ids: Vec<DocumentId>, rows: Vec<(WindowKey, String)>) {
        self.open_name_list(|picker| picker.tab_windows = Some(TabWindows { ids, rows }));
    }

    fn open_name_list(&mut self, init: impl FnOnce(&mut Picker)) {
        if self.overlays.picker.open {
            self.close_picker();
        }
        self.finish_name_input();
        let picker = &mut self.overlays.picker;
        init(picker);
        picker.open = true;
        picker.doc = self.editor.active().map(|d| d.id);
        picker.input.set_text("");
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 没有查询时按原顺序列出名称，有查询时按匹配度排列。
    fn filter_names<'a>(query: &str, names: impl Iterator<Item = &'a String>) -> Vec<usize> {
        use crate::app::input::palette::{needle, rate};
        let needle = needle(query);
        if needle.is_empty() {
            (0..names.count()).collect()
        } else {
            let mut ranked: Vec<(u32, usize)> = (names.enumerate())
                .filter_map(|(i, name)| Some((rate(&needle, name)?, i)))
                .collect();
            ranked.sort_unstable();
            ranked.into_iter().map(|(_, i)| i).collect()
        }
    }

    /// 第 `row` 行（`Picker::hits` 中的下标）的发行版名称中命中查询的字符下标，绘制时标出。
    pub(crate) fn wsl_matched(&self, row: usize) -> Vec<usize> {
        use crate::app::input::palette::{matched, needle};
        let needle = needle(self.overlays.picker.input.text());
        (self.overlays.picker.hits.get(row))
            .and_then(|&i| crate::system::wsl_distributions().get(i))
            .map_or_else(Vec::new, |name| matched(&needle, name))
    }

    /// 打开选中的 WSL 发行版的目录选择框。
    fn wsl_picker_accept(&mut self) {
        let hit = self.overlays.picker.hits.get(self.overlays.picker.selected);
        let Some(distro) = hit
            .and_then(|&i| crate::system::wsl_distributions().get(i))
            .cloned()
        else {
            return;
        };
        self.close_picker();
        self.pick(Pick::WslFolder(distro));
    }

    /// 打开列出文件的面板，见 [`Self::open_file_picker`]。
    ///
    /// 文件表由 `picker_refresh` 在需要时建立；通常已在打开目录时由 `index_folder` 预先建好。
    pub(in crate::app) fn open_picker(&mut self) {
        self.open_file_picker(false);
    }

    /// 返回快速打开预填的查询：焦点在编辑区且有选区时取选区的文字，Markdown 预览和差异视图中的
    /// 选区也算，长度与单行的限制同 [`App::search_seed`]。只有光标时不取光标所在的词：面板仍然
    /// 列出最近打开的文件。
    fn picker_seed(&self) -> Option<String> {
        if self.focus != Focus::Editor {
            return None;
        }
        // Markdown 预览只取选区，没有选区时 `search_seed` 返回 `None`。
        let selected = if self.markdown_focused() {
            true
        } else if let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) {
            match self.diff_editing_doc(view) {
                Some(source) => !source.selection.is_empty(),
                None => (view.read_selection).is_some_and(|read| read.range.0 != read.range.1),
            }
        } else {
            !self.editor.active()?.selection.is_empty()
        };
        selected.then(|| self.search_seed()).flatten()
    }

    /// 打开列出文件的面板：`recent` 为真时只列出本窗口最近打开的文件（「打开最近的文件」），
    /// 否则列出整个目录的文件。后者在编辑区有选区时用选区文字预填查询（见 [`Self::picker_seed`]）。
    /// 没有打开目录时也可以打开，输入文件的完整路径打开工作区以外的文件。
    pub(in crate::app) fn open_file_picker(&mut self, recent: bool) {
        self.finish_name_input();
        self.overlays.picker.places = None;
        self.overlays.picker.log_choices = None;
        self.overlays.picker.branch_rows = None;
        self.overlays.picker.location_rows = None;
        self.overlays.picker.folders = false;
        self.overlays.picker.recent_files = recent;
        self.overlays.picker.languages = false;
        self.overlays.picker.wsl_distros = false;
        self.overlays.picker.tab_windows = None;
        self.overlays.picker.snippets = false;
        self.overlays.picker.python = None;
        self.overlays.picker.notices = false;
        self.overlays.picker.vim_list = None;
        self.overlays.picker.remote = None;
        self.overlays.picker.compare_file = None;
        self.overlays.picker.open = true;
        // 上一次没能列出远端的文件：打开面板时重试。
        let index = &mut self.overlays.picker.index;
        if index.failed() && index.is_ready() {
            index.refresh();
        }
        self.overlays.picker.doc = self.editor.active().map(|d| d.id);
        let seed = if recent { None } else { self.picker_seed() };
        self.overlays
            .picker
            .input
            .set_text(seed.as_deref().unwrap_or_default());
        self.overlays.picker.selected = 0;
        self.overlays.picker.scroll = 0.0;
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 关闭面板：释放查询结果，清除输入法组字，并将焦点交还表单或编辑区。
    ///
    /// 位置浮窗关闭后淡出：按关闭时的状态再绘制 100 ms（见 [`PlacesGhost`]）。
    pub(in crate::app) fn close_picker(&mut self) {
        let form = self.picker_chooses_form_base();
        self.drop_symbols();
        self.drop_workspace_symbols();
        self.end_goto_preview(false);
        self.overlays.picker.goto = None;
        self.overlays.picker.index.forget_query();
        self.overlays.picker.open = false;
        self.overlays.picker.log_choices = None;
        self.overlays.picker.branch_rows = None;
        self.overlays.picker.location_rows = None;
        self.overlays.picker.folders = false;
        self.overlays.picker.recent_files = false;
        self.overlays.picker.languages = false;
        self.overlays.picker.wsl_distros = false;
        self.overlays.picker.tab_windows = None;
        self.overlays.picker.snippets = false;
        self.overlays.picker.python = None;
        self.overlays.picker.notices = false;
        self.overlays.picker.vim_list = None;
        self.overlays.picker.remote = None;
        self.overlays.picker.compare_file = None;
        self.hits.picker_parts.clear();
        self.overlays.picker.fold = None;
        self.overlays.picker.places_in = None;
        if let Some(places) = self.overlays.picker.places.take()
            && let Some(clock) = self.clock(POPUP_OUT)
        {
            self.overlays.picker.places_out = Some(PlacesGhost {
                places,
                hits: self.overlays.picker.hits.clone(),
                selected: self.overlays.picker.selected,
                scroll: self.overlays.picker.scroll,
                filter: self.overlays.picker.input.text().to_owned(),
                rect: self.layout.picker,
                clock,
            });
        }
        self.ime.field_preedit.clear();
        // 选目录期间收起的对话框放回；其间又打开了别的对话框时不再放回。
        if let Some(dialog) = self.overlays.parked_dialog.take()
            && self.overlays.form_dialog.is_none()
        {
            self.overlays.form_dialog = Some(dialog);
        }
        let restored_plugin_input = if let Some(dialog) = self.overlays.parked_plugin_input.take()
            && self.overlays.plugin_input.is_none()
        {
            self.overlays.plugin_input = Some(dialog);
            true
        } else {
            false
        };

        if self.focus == Focus::Picker {
            self.set_focus(if restored_plugin_input {
                Focus::PluginInput
            } else if form {
                Focus::Dialog
            } else {
                Focus::Editor
            });
        }
        if form {
            self.pointer.drag = crate::app::Drag::None;
            self.set_hover(crate::app::Hover::None);
            self.update_cursor_icon();
        }

        self.relayout();
        self.request_redraw();
    }

    /// 布局完成后调用：面板的目标高度变化时，从当前高度滑向新高度；动画期间用此刻的高度
    /// 替换布局中的面板高度。
    ///
    /// `size` 为窗口尺寸。
    ///
    /// 刚打开面板、窗口大小变化时直接到位：拖动窗口时每帧尺寸都在变，动画无法跟随。
    pub(in crate::app) fn animate_picker(&mut self, size: (f32, f32)) {
        if !self.overlays.picker.open || self.layout.picker.h <= 0.0 {
            self.overlays.picker.height = None;
            self.overlays.picker.motion = None;
            return;
        }

        let target = self.layout.picker.h;
        // 位置浮窗和分支、位置选择器都依附于触发位置，筛选时高度直接到位：卡片边沿的滑动会使
        // 列表看起来在滚动。
        if self.overlays.picker.places.is_some()
            || self.picker_lists_branches()
            || self.picker_lists_locations()
        {
            self.overlays.picker.motion = None;
            self.overlays.picker.height = Some((target, size));
            return;
        }
        match self.overlays.picker.height {
            Some((last, at)) if at == size && last != target => {
                let motion = self.overlays.picker.motion;
                self.overlays.picker.motion = self
                    .clock(PICKER_ANIMATION)
                    .map(|clock| PickerMotion::toward(motion, last, target, clock));
            }
            Some((_, at)) if at != size => self.overlays.picker.motion = None,
            _ => {}
        }
        self.overlays.picker.height = Some((target, size));

        if let Some(motion) = self.overlays.picker.motion {
            self.layout.picker.h = motion.height();
        }
    }

    /// 列出位置（定义、用法、书签）时，将面板改为位于名字旁边的浮窗：在名字所在行的下方，
    /// 左边缘比名字所在的列靠左 12 逻辑像素，使文件图标落在名字下方附近；下方放不下全部行、
    /// 上方空间更多时放在上方。
    ///
    /// 左右不超出编辑区，名字不在屏幕上时贴着编辑区顶部居中。
    pub(in crate::app) fn place_places(&mut self) {
        self.overlays.picker.places_bottom = None;
        let Some(places) = self
            .overlays
            .picker
            .places
            .as_ref()
            .filter(|_| self.overlays.picker.open)
        else {
            return;
        };
        let editor = self.layout.editor;
        let w = PLACES_WIDTH.min(editor.w - 24.0).max(0.0);
        let chrome = BAR_HEIGHT + 2.0 * PICKER_PAD + PLACES_FOOTER;
        let fit = |space: f32| ((space - chrome) / PICKER_ROW).floor().max(0.0) as usize;
        let wanted = self.overlays.picker.hits.len().clamp(1, PICKER_MAX_ROWS);
        let line_h = self.fonts.line_height;

        let (x, top) = self
            .anchor_point(places.anchor)
            .filter(|&(_, y)| y >= editor.y && y + line_h <= editor.bottom())
            .unwrap_or((
                editor.x + (editor.w - w) / 2.0 + 12.0,
                editor.y + 8.0 - line_h,
            ));
        let below = editor.bottom() - 8.0 - (top + line_h + PLACES_GAP);
        let above = top - PLACES_GAP - (editor.y + 8.0);
        let up = fit(below) < wanted && above > below;
        let rows = wanted.min(fit(if up { above } else { below })).max(1);
        let h = chrome + rows as f32 * PICKER_ROW;
        let right = editor.right() - SCROLLBAR_HIT - 8.0;
        let x = (x - 12.0).min(right - w).max(editor.x + 8.0).round();
        let y = if up {
            self.overlays.picker.places_bottom = Some(top - PLACES_GAP);
            top - PLACES_GAP - h
        } else {
            top + line_h + PLACES_GAP
        };
        self.layout.picker = Rect::new(x, y.round(), w, h);
    }

    /// 面板是否为分支选择器或位置选择器。
    pub(crate) fn picker_is_git(&self) -> bool {
        self.picker_lists_branches()
            || self.picker_lists_locations()
            || self.overlays.picker.log_choices.is_some()
    }

    /// 位置浮窗是否在名字上方。
    pub(crate) fn places_above(&self) -> bool {
        self.overlays.picker.places_bottom.is_some()
    }

    /// 返回当前文档中位置 `pos` 在窗口中的横坐标，以及它所在显示行的顶边纵坐标（逻辑像素）。
    pub(crate) fn anchor_point(&self, pos: usize) -> Option<(f32, f32)> {
        // 差异的文字在两侧，不在标签的文档中：挂在差异的光标处。
        if self.editor.active().is_some_and(|d| d.diff.is_some()) {
            return self.diff_caret_point();
        }
        let doc = self.editor.active().filter(|_| !self.combined_active())?;
        let text = self.layout.text;
        let row = doc.row_at(pos) as f64;
        let y = text.y + (row - doc.scroll_line) as f32 * self.fonts.line_height;
        let (line, col) = doc.text().pos_to_line_col(pos);
        let units = doc.x_in_row_units(line, col, self.editor.active_tab_width());
        let x = self
            .metrics
            .text_x(text.x + self.text_pad() - doc.scroll_x)
            .x(units);
        Some((x, y))
    }

    /// 返回结果列表的区域、绘制用的滚动量和全部行的高度，供滚动条使用；面板关着时返回 `None`。
    pub(crate) fn picker_list_extent(&self) -> Option<(Rect, f32, f32)> {
        // 日志候选展开时底栏仍在移动，等它到位后再显示和命中滚动条。
        let picker = &self.overlays.picker;
        if !picker.open || (picker.log_choices.is_some() && picker.motion.is_some()) {
            return None;
        }
        let list = picker_parts(self, self.picker_rect()).list;
        let content = self.overlays.picker.hits.len() as f32 * PICKER_ROW;
        Some((list, self.picker_drawn_scroll(), content))
    }

    /// 返回面板布局完成后的位置；动画期间高度取动画终点的高度。
    ///
    /// 滚动范围按该位置计算，不随动画逐帧变化。
    pub(crate) fn picker_rect(&self) -> Rect {
        let mut rect = self.layout.picker;
        if let Some((height, _)) = self.overlays.picker.height {
            rect.h = height;
        }
        rect
    }

    /// 面板是否按输入框的前缀切换内容（文件、`>` 命令、`@` 符号、`#` 工作区符号、`:` 位置）：
    /// 位置浮窗和分支、位置、目录、语言、提示、Vim、远端等列表不按前缀切换。
    pub(crate) fn picker_in_text_mode(&self) -> bool {
        let picker = &self.overlays.picker;
        picker.places.is_none()
            && !self.picker_is_git()
            && !picker.folders
            && !picker.recent_files
            && !picker.languages
            && !picker.wsl_distros
            && picker.tab_windows.is_none()
            && !picker.snippets
            && picker.python.is_none()
            && !picker.notices
            && picker.vim_list.is_none()
            && picker.remote.is_none()
    }

    /// 按输入框中的文字重新生成结果列表，每次键入都调用。
    pub(in crate::app) fn picker_refresh(&mut self) {
        if !self.picker_lists_workspace_symbols() {
            self.drop_workspace_symbols();
        }
        self.overlays.picker.selected = 0;
        self.overlays.picker.scroll = 0.0;
        self.overlays.picker.recent = 0;
        self.overlays.picker.goto = None;
        if self.overlays.picker.places.is_some() {
            self.places_refresh();
            return;
        }
        self.overlays.picker.fold = None;
        if self.overlays.picker.log_choices.is_some() {
            // 仅在读取提示换成完整列表时过渡高度，打开和键入筛选时直接到位。
            self.overlays.picker.height = None;
            self.overlays.picker.motion = None;
            self.refresh_log_choices();
            return;
        }
        if self.picker_lists_branches() {
            self.drop_symbols();
            self.branch_picker_refresh();
            return;
        }
        if self.picker_lists_locations() {
            self.drop_symbols();
            self.location_picker_refresh();
            return;
        }
        if self.overlays.picker.folders {
            self.drop_symbols();
            self.folder_picker_refresh();
            return;
        }
        if self.overlays.picker.snippets {
            self.drop_symbols();
            self.snippet_picker_refresh();
            return;
        }
        if self.overlays.picker.languages {
            self.drop_symbols();
            self.language_picker_refresh();
            return;
        }
        if self.overlays.picker.wsl_distros || self.overlays.picker.tab_windows.is_some() {
            self.drop_symbols();
            let picker = &mut self.overlays.picker;
            let query = picker.input.text();
            picker.hits = match &picker.tab_windows {
                Some(list) => Self::filter_names(query, list.rows.iter().map(|(_, name)| name)),
                None => Self::filter_names(query, crate::system::wsl_distributions().iter()),
            };
            return;
        }
        if self.overlays.picker.python.is_some() {
            self.drop_symbols();
            self.python_picker_refresh();
            return;
        }
        if self.overlays.picker.notices {
            self.drop_symbols();
            self.notice_history_refresh();
            return;
        }
        if self.overlays.picker.remote.is_some() {
            self.drop_symbols();
            self.remote_picker_refresh();
            return;
        }
        if self.overlays.picker.vim_list.is_some() {
            self.drop_symbols();
            self.vim_list_refresh();
            return;
        }
        if self.picker_lists_workspace_symbols() {
            self.drop_symbols();
            self.workspace_symbols_refresh();
            return;
        }
        if self.picker_lists_symbols() {
            self.symbols_refresh();
            return;
        }
        self.drop_symbols();
        if self.picker_lists_commands() {
            self.palette_refresh();
            return;
        }

        // 只写 `:位置` 时在当前文件内跳转，不列出文件；计数行不再显示上一次查询的命中数。
        let input = self.overlays.picker.input.text();
        if let Some(position) = input.trim_start().strip_prefix(':') {
            let target = goto::parse_position(position);
            self.overlays.picker.goto = target;
            self.overlays.picker.hits.clear();
            self.overlays.picker.index.forget_query();
            self.preview_goto(target);
            return;
        }
        self.end_goto_preview(false);

        // 写的是工作区以外的文件（本机绝对路径 / `~/`，或远端项目下的 POSIX 绝对路径）：只列出这一个文件。
        let (path, goto) = goto::split_typed(self.overlays.picker.input.text());
        let path = path.to_owned();
        self.overlays.picker.goto = goto;
        let typed = match self.editor.root() {
            Some(root) if winc_backend::is_remote(root) => remote_typed_path(root, &path),
            _ => typed_path(&path, home_dir().as_deref()),
        };
        if let Some(file) = typed.filter(|file| self.overlays.picker.index.indexed(file).is_none())
        {
            let index = self.overlays.picker.index.outside(file);
            self.overlays.picker.hits = vec![index];
            self.overlays.picker.query.clear();
            return;
        }
        // 没有打开目录（已关闭）时，文件表仍属于旧目录，不能列出。
        if self.editor.root().is_none() {
            self.overlays.picker.hits.clear();
            return;
        }
        self.prepare_index();
        let query = self.file_query(&path);

        // 最近打开过、文件表中没有的文件（被忽略或已删除）要看磁盘上是否还在，只看这几个；打开的
        // 标签仍然列出。远端的路径按 `may_be_file` 的规则，不阻塞界面。
        let index = &self.overlays.picker.index;
        let visited: Vec<&Path> = (self.history.files.iter())
            .map(PathBuf::as_path)
            .filter(|path| match index.indexed(path) {
                Some(true) => true,
                Some(false) => self.may_be_file(path),
                None => false,
            })
            .collect();

        // 「打开最近的文件」只在这些文件中查找。当前文件不列出：第一条是上一个文件，回车即可切回。
        let recent_only = self.overlays.picker.recent_files;
        let active = self.editor.active().and_then(|d| d.path.as_deref());
        let tabs = (self.editor.documents.iter()).filter_map(|doc| doc.path.as_deref());
        let candidates: Vec<&Path> = match recent_only {
            true => visited
                .into_iter()
                .filter(|path| Some(*path) != active)
                .collect(),
            false => visited.into_iter().chain(tabs).collect(),
        };
        let index = &mut self.overlays.picker.index;
        let mut search = |query: &str| match recent_only {
            true => index.search_among(query, candidates.iter().copied()),
            false => index.search_with_opened(query, candidates.iter().copied()),
        };
        let mut query = query;
        let mut hits = search(&query);
        // 从 `git diff` 的输出中复制的路径带 `a/`、`b/`：原样找不到时去掉再找。
        if hits.is_empty()
            && let Some(stripped) = goto::strip_diff_prefix(&query)
        {
            let stripped = stripped.to_owned();
            hits = search(&stripped);
            query = stripped;
        }
        self.overlays.picker.hits = hits;
        self.overlays.picker.query = query;
        if recent_only {
            // 每一行都是最近打开的，不另标出。
            self.overlays.picker.recent = 0;
            return;
        }

        // 没有输入时，最近打开的文件排在最前面；第一条是上一个文件，因此 `⌘P` 加回车即可切回。
        if self.overlays.picker.query.trim().is_empty() {
            let active = self.editor.active().and_then(|d| d.path.as_deref());
            let recent: Vec<usize> = self
                .history
                .files
                .iter()
                .filter(|p| Some(p.as_path()) != active)
                .filter_map(|p| self.overlays.picker.index.position_of(p))
                .collect();

            self.overlays.picker.hits.retain(|i| !recent.contains(i));
            self.overlays.picker.recent = recent.len();
            self.overlays.picker.hits.splice(0..0, recent);
            self.overlays
                .picker
                .hits
                .truncate(winc_editor::PICKER_MAX_RESULTS);
        }
    }

    /// 是否应显示「正在索引文件…」：首次建立文件表且还没有可列出的文件时为 `true`。
    ///
    /// 重新遍历目录时旧表仍然存在，继续列出旧表中的结果（面板高度也按这些结果计算），
    /// 避免只显示一行文字而下方留出大片空白。
    pub(crate) fn picker_indexing(&self) -> bool {
        !self.overlays.picker.index.is_ready() && self.overlays.picker.index.quick_open_len() == 0
    }

    /// 打开目录之后，在后台建立 `⌘P` 面板的文件表，使第一次按 `⌘P` 时即可列出文件。
    ///
    /// 目录处于监视状态时，文件表建好后随变化增量更新，不需要重新遍历。建表耗时：大目录约
    /// 1 至 2 秒，整个主目录约 3 秒以上。基准测试模式和没有事件循环时不建立，
    /// 避免干扰启动耗时和内存的测量。
    pub(super) fn index_folder(&mut self) {
        if !self.frame.bench.silent() && self.link.proxy.is_some() {
            self.prepare_index();
        }
    }

    /// 在列出文件之前确保文件表可用。
    ///
    /// 打开的目录还没有文件表，或窗口失去过焦点（文件可能被增删，`Picker::stale`）时，
    /// 在后台建立新表。
    pub(in crate::app) fn prepare_index(&mut self) {
        let Some(root) = self.editor.root().map(Path::to_path_buf) else {
            return;
        };

        if self.overlays.picker.stale && self.overlays.picker.index.root() == Some(root.as_path()) {
            self.picker_invalidate();
        }

        if !self
            .overlays
            .picker
            .index
            .covers(&root, &self.extra_folders())
        {
            self.overlays.picker.index.cancel();
            self.build_index(&root);
        }
    }

    /// 后台的文件表建好后调用：换用新表。
    ///
    /// 面板打开时按新表重新列出结果，并保持原来选中的文件（用户可能已用 `↓` 选好，正要按 `↩`）；
    /// 新表中没有该文件时才回到第一条。
    pub(in crate::app) fn picker_indexed(&mut self) {
        // 结果下标只对旧表有效，换表之前先按旧表取出选中项的路径。
        let selected = self
            .overlays
            .picker
            .hits
            .get(self.overlays.picker.selected)
            .and_then(|&i| self.overlays.picker.index.absolute(i));

        let changed = self.overlays.picker.index.poll();
        let missing = self.overlays.picker.index.take_missing();
        self.forget_recent(&missing);
        if !changed {
            return;
        }
        self.reveal_filtered();

        let files = !self.picker_lists_commands()
            && !self.picker_lists_symbols()
            && !self.picker_lists_workspace_symbols()
            && !self.picker_is_git()
            && !self.overlays.picker.folders
            && !self.overlays.picker.languages
            && !self.overlays.picker.wsl_distros
            && self.overlays.picker.tab_windows.is_none()
            && !self.overlays.picker.snippets
            && self.overlays.picker.python.is_none()
            && !self.overlays.picker.notices
            && self.overlays.picker.remote.is_none()
            && self.overlays.picker.vim_list.is_none();
        if self.overlays.picker.open && files && self.overlays.picker.places.is_none() {
            let scroll = self.overlays.picker.scroll;
            self.picker_refresh();

            let at = selected
                .and_then(|path| self.overlays.picker.index.position_of(&path))
                .and_then(|position| {
                    self.overlays
                        .picker
                        .hits
                        .iter()
                        .position(|&i| i == position)
                });
            if let Some(at) = at {
                self.overlays.picker.selected = at;
                self.overlays.picker.scroll = scroll;
                self.picker_reveal();
            }
        }
        self.request_redraw();
    }

    /// 把当前文件记入最近打开列表，供 `⌘P` 面板的「最近打开」使用。
    pub(super) fn note_recent_file(&mut self) {
        // 最多记录的文件数（个）：取一屏行数 `PICKER_MAX_ROWS` 的 3 倍。
        const MAX_RECENT_FILES: usize = 30;

        let Some(path) = self.editor.active().and_then(|d| d.path.clone()) else {
            return;
        };
        self.history.files.retain(|p| *p != path);
        self.history.files.insert(0, path);
        self.history.files.truncate(MAX_RECENT_FILES);
    }

    /// 上下移动选中项，`down` 为 `true` 时向下；到达两端后停止，不绕回。
    pub(in crate::app) fn picker_move(&mut self, down: bool) {
        if self.overlays.picker.hits.is_empty() {
            return;
        }

        let last = self.overlays.picker.hits.len() - 1;
        self.overlays.picker.default = None;
        self.overlays.picker.selected = if self.picker_lists_branches() {
            self.branch_picker_step(down)
        } else if down {
            (self.overlays.picker.selected + 1).min(last)
        } else {
            self.overlays.picker.selected.saturating_sub(1)
        };

        self.picker_reveal();
        if self.picker_lists_symbols() {
            self.symbols_preview();
        }
        // 浏览远端目录时提前读取选中的子目录。
        self.prefetch_remote_listing();
        self.request_redraw();
    }

    /// 滚动结果列表，使选中项进入可见范围。
    pub(in crate::app) fn picker_reveal(&mut self) {
        let height = crate::app::workspace::picker::picker_span(self);
        if height <= 0.0 {
            return;
        }

        let top = self.overlays.picker.selected as f32 * PICKER_ROW;
        self.overlays.picker.scroll =
            scroll_to_show(self.overlays.picker.scroll, top, top + PICKER_ROW, height);
    }

    /// 确认选中项。
    ///
    /// 文件列表中打开选中的文件（已有标签则切换过去，否则新开一个）；命令面板中执行选中的命令；
    /// 符号列表和位置列表中跳转到选中的位置；最近目录列表中打开选中的目录。
    pub(in crate::app) fn picker_accept(&mut self) {
        if self.overlays.picker.places.is_some() {
            self.places_accept();
            return;
        }
        if self.overlays.picker.log_choices.is_some() {
            self.toggle_log_choice();
            return;
        }
        if self.picker_lists_branches() {
            self.branch_picker_accept();
            return;
        }
        if self.picker_lists_locations() {
            self.location_picker_accept();
            return;
        }
        if self.overlays.picker.folders {
            self.folder_picker_accept();
            return;
        }
        if self.overlays.picker.snippets {
            self.snippet_picker_accept();
            return;
        }
        if self.overlays.picker.languages {
            self.language_picker_accept();
            return;
        }
        if self.overlays.picker.wsl_distros {
            self.wsl_picker_accept();
            return;
        }
        let picker = &mut self.overlays.picker;
        if let Some(list) = &mut picker.tab_windows {
            if let Some(&(to, _)) = picker
                .hits
                .get(picker.selected)
                .and_then(|&i| list.rows.get(i))
            {
                let ids = std::mem::take(&mut list.ids);
                self.close_picker();
                self.move_tabs_into(to, ids);
            }
            return;
        }
        if self.overlays.picker.python.is_some() {
            self.python_picker_accept();
            return;
        }
        if self.overlays.picker.notices {
            self.notice_history_accept();
            return;
        }
        if self.overlays.picker.remote.is_some() {
            self.remote_picker_accept();
            return;
        }
        if self.overlays.picker.vim_list.is_some() {
            self.vim_list_accept();
            return;
        }
        if self.picker_lists_commands() {
            self.palette_accept();
            return;
        }
        if self.picker_lists_workspace_symbols() {
            self.workspace_symbols_accept();
            return;
        }
        if self.picker_lists_symbols() {
            self.symbols_accept();
            return;
        }
        let goto = self.overlays.picker.goto.take();
        let path = self
            .overlays
            .picker
            .hits
            .get(self.overlays.picker.selected)
            .and_then(|&index| self.overlays.picker.index.absolute(index));

        match (path, goto) {
            (Some(path), goto) => {
                self.close_picker();
                self.editor.choose_spelling(&path);
                self.open_path_then(&path, move |app| {
                    if let Some(goto) = goto {
                        app.go_to_target(goto);
                    }
                });
            }
            // 只写了 `:位置` 时，在当前文件内跳转。
            (None, Some(goto)) if self.editor.active.is_some() => {
                self.end_goto_preview(true);
                self.close_picker();
                self.set_focus(Focus::Editor);
                self.go_to_target(goto);
            }
            (None, _) => return,
        }

        self.request_redraw();
    }

    /// 从最近打开的文件中去掉已不存在的 `gone`（文件，或目录连同其下的文件）：快速打开不再
    /// 列出它们。远端的文件在界面线程上查不到是否还在，由文件表的更新确认。
    pub(in crate::app) fn forget_recent(&mut self, gone: &[PathBuf]) {
        if !gone.is_empty() {
            (self.history.files).retain(|path| !gone.iter().any(|gone| path.starts_with(gone)));
            self.history
                .pending_recent
                .retain(|(path, _)| !gone.iter().any(|gone| path.starts_with(gone)));
        }
    }

    /// 通知文件表：`paths` 中的路径在本程序内被新建、删除、改名或另存为。
    ///
    /// 文件表在后台只更新这几项，不等待目录监视的通知，也不重新遍历整个目录。
    pub(in crate::app) fn picker_touched(&mut self, paths: Vec<PathBuf>) {
        self.overlays.picker.index.apply(winc_editor::Changes {
            paths,
            ..Default::default()
        });
    }

    /// 让文件表失效并重新遍历整个目录。
    ///
    /// 用户点击刷新目录，或没有监视目录时需要使用 `⌘P`，都会调用。
    pub(super) fn picker_invalidate(&mut self) {
        self.overlays.picker.stale = false;
        let Some(root) = self.overlays.picker.index.root().map(Path::to_path_buf) else {
            return;
        };

        self.build_index(&root);

        if self.overlays.picker.open {
            self.picker_refresh();
        }
    }

    /// 在后台为 `root` 建立文件表，建好后发送 [`UserEvent::Indexed`]。
    ///
    /// 已有旧表时保留旧表，新表建好之前面板仍可使用，不会变空。测试中没有事件循环，同步建立。
    fn build_index(&mut self, root: &Path) {
        let extra = self.extra_folders();
        let Some(proxy) = self.link.proxy.clone() else {
            self.overlays.picker.index = FileIndex::collect_now_with(root, &extra);
            return;
        };
        if self.overlays.picker.index.covers(root, &extra) {
            self.overlays.picker.index.refresh();
        } else {
            self.overlays.picker.index = FileIndex::spawn_with(root, &extra, move || {
                let _ = proxy.send_event(UserEvent::Indexed);
            });
        }
    }
}

/// 返回位置浮窗标题行 `bar` 右端「在底部显示」按钮的位置。
pub(crate) fn places_dock_button(bar: Rect) -> Rect {
    let side = winc_theme::BUTTON_SMALL;
    Rect::new(
        bar.right() - PLACES_BUTTON_INSET - side,
        bar.y + (bar.h - side) / 2.0,
        side,
        side,
    )
}

/// 位置浮窗标题行中按钮离卡片右边的距离（逻辑像素）：等于按钮在标题行中上下的留白，按钮离
/// 右边与离上下边一样远。
const PLACES_BUTTON_INSET: f32 = (winc_theme::BAR_HEIGHT - winc_theme::BUTTON_SMALL) / 2.0;

/// 返回快速打开卡片（或位置浮窗）中结果列表可显示区域的高度（逻辑像素）。
///
/// 界面还没有排版（没有窗口）时为 0。
pub(crate) fn picker_span(app: &App) -> f32 {
    picker_parts(app, app.picker_rect()).list.h
}

/// 返回卡片 `card` 的各部件：列出位置（定义、用法、书签）时是带底栏的位置浮窗，否则是快速
/// 打开面板。
///
/// 绘制、点击和滚动都用这里的几何。
pub(crate) fn picker_parts(app: &App, card: Rect) -> PickerParts {
    if app.overlays.picker.places.is_some() {
        PickerParts::places(card)
    } else if app.picker_is_git() {
        use crate::app::git::branch::picker::GIT_PICKER_ACTIONS;
        let actions = if app.picker_has_actions() {
            GIT_PICKER_ACTIONS
        } else {
            0.0
        };
        PickerParts::menu(card, actions, app.git_picker_footer())
    } else {
        PickerParts::new(card)
    }
}

/// 待移动的文档与可接收它们的窗口。
pub(crate) struct TabWindows {
    ids: Vec<DocumentId>,
    /// 窗口标识和列表中显示的名称。
    pub(crate) rows: Vec<(WindowKey, String)>,
}

/// 快速打开面板与位置浮窗的状态：文件索引、查询、结果列表，以及符号、位置、分支等列表模式。
pub struct Picker {
    /// 工作区中各文件的路径与匹配用的索引。
    pub(crate) index: FileIndex,
    /// 快速打开面板是否打开。
    pub(crate) open: bool,
    /// 面板打开时的当前文档；当前文档变化后关闭面板（见 `relayout`）。
    pub(crate) doc: Option<DocumentId>,
    /// 快速打开面板中的查询输入。
    pub(crate) input: TextField,
    /// 当前查询命中的文件索引下标。
    pub(crate) hits: Vec<usize>,
    /// 当前选中的结果在 `Picker::hits` 中的序号（从 0 起）。
    pub(crate) selected: usize,
    /// 分支选择器打开时自动选中的行（`Picker::selected` 的值）；移动选中项或输入查询后为 `None`。
    ///
    /// 自动选中的行不一定是当前分支：只列出最近使用的分支时，默认选中上一个用过的分支，
    /// 回车即切回。该行因此以浅色底显示，避免强调色底被误认为当前分支；当前分支由行首的对勾标出。
    pub(crate) default: Option<usize>,
    /// 结果开头属于「最近打开」的条数（未输入查询时列在最前面）。
    pub(crate) recent: usize,
    /// 查询末尾的位置，打开文件后选中该处；只写 `:位置` 时是当前文件中的位置。
    pub(crate) goto: Option<TargetPos>,
    /// 文件列表实际匹配的查询：去掉了位置、粘贴的工作区目录和 `git diff` 的路径前缀。
    pub(crate) query: String,
    /// 是否需要在下次打开 ⌘P 时于后台重新扫描文件表。
    ///
    /// 目录监视不可用时，窗口重新获得焦点后目录内容可能已有增删。
    pub(crate) stale: bool,
    /// 结果列表的滚动位置（像素）。
    pub(crate) scroll: f32,
    /// 在快速打开中输入 `@` 时列出的当前文件的符号。
    pub(crate) symbols: Option<crate::app::editor::symbols::SymbolList>,
    /// 转到定义找到多个位置时，卡片中列出的位置。
    pub(crate) places: Option<crate::app::editor::definition::Places>,
    /// 日志多选筛选器中尚未应用的候选项与选择。
    pub(crate) log_choices: Option<crate::app::git::log::LogChoices>,
    /// 面板列出分支（分支选择器）时的各行。
    pub(crate) branch_rows: Option<Vec<crate::app::git::branch::picker::BranchRow>>,
    /// 表单选择器中改变过的目录展开状态，与其他分支选择器各自保存。
    pub(in crate::app) form_branch_folders: std::collections::HashSet<(bool, String)>,
    /// 面板列出位置（位置选择器）时的各行。
    pub(crate) location_rows: Option<Vec<crate::app::git::location_picker::Place>>,
    /// 面板是否列出最近打开的目录（`⌃R`）；为真时 `Picker::hits` 是最近列表中的下标。
    pub(crate) folders: bool,
    /// 面板是否只列出本窗口最近打开的文件（「打开最近的文件」）；为真时 `Picker::hits` 仍是
    /// 文件表中的下标，都来自 [`History::files`](crate::app::workspace::History::files)。
    pub(crate) recent_files: bool,
    /// 面板是否列出语言（更改文件的语言）；为真时 `Picker::hits` 的含义见
    /// `status::language_picker::LanguageRow::of`。
    pub(crate) languages: bool,
    /// 面板是否列出 WSL 发行版（「打开 WSL 目录」）；为真时 `Picker::hits` 是
    /// [`crate::system::wsl_distributions`] 中的下标。
    pub(crate) wsl_distros: bool,
    /// 移动标签时列出的窗口。
    pub(crate) tab_windows: Option<TabWindows>,
    /// 面板是否列出当前文档可用的代码片段。
    pub(crate) snippets: bool,
    /// 列出 Python 解释器（「选择 Python 解释器」）；为 `None` 时不是这一列表。
    pub(crate) python: Option<crate::app::terminal::python::picker::PythonList>,
    /// 面板是否列出最近的提示；为真时 `Picker::hits` 是 `Notices::history` 中的下标。
    pub(crate) notices: bool,
    /// 面板用于连接远端主机（选主机、浏览目录）时的内容；`Picker::hits` 是其各行的下标。
    pub(crate) remote: Option<crate::app::remote::picker::RemoteList>,
    /// 面板列出 Vim 模式的寄存器、标记或文档时的各行；`Picker::hits` 是其中的下标。
    pub(crate) vim_list: Option<crate::app::vim::VimList>,
    /// 分支选择器、位置选择器的展开位置。
    pub(crate) anchor: GitAnchor,
    /// 「与分支比较…」选中的仓库根目录与文件路径，选择分支后用于打开差异；两者相同时比较整个
    /// 分支。
    pub(crate) compare_file: Option<(PathBuf, PathBuf)>,
    /// ⌘P 面板上次排版时的高度，以及当时的窗口大小。
    pub(crate) height: Option<(f32, (f32, f32))>,
    pub(in crate::app) motion: Option<PickerMotion>,
    /// 分支、位置选择器中目录或分组展开、收起的动画。
    pub(crate) fold: Option<crate::app::git::branch::picker::PickerFold>,
    /// `⌘P` 面板出现、消失的动画。
    pub(crate) card: crate::app::animation::CardFx,
    /// 位置浮窗（定义、用法、书签）位于名字上方时浮窗底边的纵坐标。
    ///
    /// 高度变化时底边保持不动、顶边移动；浮窗位于下方或未打开时为 `None`。
    pub(in crate::app) places_bottom: Option<f32>,
    /// 位置浮窗中尚未累计满一行的滚轮滚动量（逻辑像素）；浮窗按整行滚动。
    pub(in crate::app) places_wheel: f32,
    /// 位置浮窗出现的动画（滑出并淡入）；动画结束后为 `None`。
    pub(crate) places_in: Option<crate::app::animation::Clock>,
    /// 位置浮窗关闭后的淡出状态；不在淡出时为 `None`。
    pub(crate) places_out: Option<PlacesGhost>,
}

impl Default for Picker {
    fn default() -> Self {
        Picker {
            index: FileIndex::default(),
            open: false,
            doc: None,
            input: TextField::default(),
            hits: Vec::new(),
            selected: 0,
            default: None,
            recent: 0,
            goto: None,
            query: String::new(),
            stale: false,
            scroll: 0.0,
            symbols: None,
            places: None,
            log_choices: None,
            branch_rows: None,
            form_branch_folders: Default::default(),
            location_rows: None,
            folders: false,
            recent_files: false,
            languages: false,
            wsl_distros: false,
            tab_windows: None,
            snippets: false,
            python: None,
            notices: false,
            remote: None,
            vim_list: None,
            anchor: GitAnchor::Branch,
            compare_file: None,
            height: None,
            motion: None,
            fold: None,
            card: Default::default(),
            places_bottom: None,
            places_wheel: 0.0,
            places_in: None,
            places_out: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_typed_path_resolves_against_connected_host_and_displays_cleanly() {
        let target = winc_backend::Target::new("router").unwrap();
        let root = winc_backend::virtual_path(&target, b"/etc/config");

        let resolved = remote_typed_path(&root, " /etc/dropbear/dropbear.conf ").unwrap();
        assert_eq!(
            resolved,
            winc_backend::virtual_path(&target, b"/etc/dropbear/dropbear.conf")
        );
        assert!(remote_typed_path(&root, "dropbear.conf").is_none());
        assert!(remote_typed_path(&root, "/etc/dropbear/").is_none());
        assert!(remote_typed_path(&root, "/").is_none());
        assert!(remote_typed_path(&root, "/etc/..").is_none());

        let mut index = FileIndex::default();
        let pos = index.outside(resolved.clone());
        assert_eq!(
            index.file(pos).map(|file| file.path),
            Some("router:/etc/dropbear/dropbear.conf")
        );
        assert_eq!(index.absolute(pos), Some(resolved));
    }
}
