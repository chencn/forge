//! 窗口布局：分配各面板、编辑区和预览区域，定位工具按钮。

use winc_config::plugin::ButtonLocation;

use super::*;
use crate::app::bar_buttons::PLACED;

/// 分栏时每一边的最小宽度或高度（逻辑像素，取自调参）。
const SPLIT_MIN: f32 = 240.0;

impl App {
    /// 重新计算各区域的矩形。
    ///
    /// 窗口尺寸、面板宽度、标签或预览状态变化后调用；面板跟着焦点关闭也在这一步完成。
    pub(crate) fn relayout(&mut self) {
        if self.snippet.is_some() {
            self.sync_snippet();
        }
        self.sync_editor_terminal_focus();
        self.track_recent_tabs();
        self.note_terminal_tab_position();
        self.sync_project_offer();
        // 面板打开以后换了标签（⌘W、切换标签、后退前进、新建文件）：面板里的符号、书签、用法
        // 都属于原来的文档，回车会在新标签里跳到错误的位置，所以关掉。`close_picker` 会再次
        // 调用本函数，那时面板已经关了。
        if self.overlays.picker.open
            && self.overlays.picker.tab_windows.is_none()
            && self.editor.active().map(|d| d.id) != self.overlays.picker.doc
        {
            self.close_picker();
            return;
        }
        // 浮层和焦点不分家：快捷键、点击把焦点挪到了其他位置（⌘F、⇧⌘F、⌃G、⌃Tab、点编辑区……）
        // 时面板、输入条跟着关掉。否则 Esc 和回车都到不了面板，面板会一直留在屏幕上。
        if self.overlays.picker.open && self.focus != Focus::Picker {
            self.close_picker();
            return;
        }
        // 插件和 Git 的对话框关闭后焦点回到查找对话框，其间查找对话框不关闭。
        if self.search_dialog.open
            && !matches!(
                self.focus,
                Focus::SearchDialog
                    | Focus::SearchMask
                    | Focus::SearchExclude
                    | Focus::PluginInput
                    | Focus::Dialog
            )
        {
            self.close_search_dialog();
        }
        if self.bars.goto_input.is_some() && self.focus != Focus::Prompt {
            self.bars.goto_input = None;
            // 焦点移到了别处（例如点了编辑区）：停在预览的位置，不再滚回去。
            self.end_goto_preview(true);
        }
        self.drop_moved_chord();
        // 切换到不能替换的标签时收起替换。
        if self.bars.find.replace_open && !self.can_replace() {
            self.bars.find.replace_open = false;
            if self.focus == Focus::Replace {
                self.set_focus(Focus::Search);
            }
        }
        let Some(renderer) = &self.frame.renderer else {
            return;
        };
        let (w, h) = renderer.logical_size();
        let scale = renderer.scale();

        // 隐藏状态栏时留下和窗口其他三边一样的边距，卡片不贴着窗口底边。
        // Vim 模式的命令行占状态栏所在的一行：状态栏隐藏时临时显示。
        let status_height = if self.status_bar_shown() || self.vim_prompt_open() {
            STATUS_HEIGHT
        } else {
            ISLAND_MARGIN
        };
        let rows = match self.bars.find.open && self.editor.active.is_some() {
            true => self.bars.find.row_heights(),
            false => (0.0, 0.0),
        };
        let (panel, shown) = (self.panels.sidebar.width, self.sidebar_shown());
        self.layout = Layout::compute(
            w,
            h,
            panel,
            shown,
            rows,
            self.gutter_width(),
            status_height,
            (self.left_end(), self.sidebar_view_count()),
        );
        // 缩略图的行高取整到物理像素，行与行之间不出现半个像素的接缝；至少两个物理像素，微缩
        // 字形才有笔画可见。
        self.layout.minimap_row_height = (MINIMAP_ROW * scale).floor().max(2.0) / scale;

        self.place_git_and_plugin_panels();
        self.place_maven();
        self.place_terminal();
        self.place_docked_outline();
        self.place_window_controls();
        self.place_panes();
        // 编辑区宽度已定：合并提交的审阅按它决定显示三栏还是两栏差异，之后的排布按结果进行。
        self.fit_merge_review();
        // 查找条放在差异标题栏下面，「未提交的更改」（含换进某一段期间）放在工具栏和段头下面，
        // 不遮住按钮。拆分时窗格会重新放置查找条，因此在窗格之后下移。
        let doc = self.editor.active().map(|d| d.id);
        let top = if self.combined_tab().is_some_and(|t| Some(t.doc) == doc) {
            Some(crate::app::diff::DIFF_HEADER + crate::app::git::combined::SECTION_ROW)
        } else {
            let diff = self.editor.active().and_then(|d| d.diff.as_deref());
            diff.map(crate::app::diff::diff_top)
        };
        if let Some(top) = top.filter(|_| self.layout.search.h > 0.0) {
            self.layout.search.y += top;
        }
        self.sync_plugin_selection();
        self.sync_plugin_buttons();
        // 快速打开面板至少显示一行，最多显示 `PICKER_MAX_ROWS` 行，且不能延伸到状态栏。
        if self.overlays.picker.open {
            let bar = self.layout.plugin_toolbar;
            let chrome_end = TOP_BAR_END + crate::theme::TOOLBAR_H;
            let top = if bar.y == chrome_end {
                bar.bottom()
            } else {
                chrome_end
            };
            let room = (h - status_height - top - BAR_HEIGHT - 2.0 * PICKER_PAD - 16.0).max(0.0);
            let most = ((room / PICKER_ROW).floor() as usize).clamp(1, PICKER_MAX_ROWS);
            let message = usize::from(self.remote_picker_message().is_some());
            let rows = self.overlays.picker.hits.len() + message;
            self.layout.place_picker(rows.clamp(1, most), top);
        }
        self.place_editor_parts();
        if let Some(y) = self.document_search_top() {
            self.layout.search.y = y;
        }
        // 依附于触发位置的浮层在终端、窗格都排好以后再放。
        self.place_places();
        self.place_git_picker();
        self.animate_picker((w, h));
        if let Some(bottom) = self.overlays.picker.places_bottom {
            self.layout.picker.y = bottom - self.layout.picker.h;
        }

        self.place_open_editors();
        self.place_sections();
        self.place_outline();
        self.place_tree_filter();
        // 搜索和插件页面有自己的内容，不能命中工作区文件树原来的区域。
        if matches!(
            self.panels.sidebar.view,
            SidebarView::Search | SidebarView::Plugin(_)
        ) {
            let tree = self.layout.tree;
            self.layout.tree = Rect::new(tree.x, tree.y, 0.0, 0.0);
        }
        self.sync_wrap();
        self.sync_terminal();
        // 新建、重开的终端标签此时才有名字。
        self.sync_terminal_editor_titles();
        self.prepare_combined();
        // 插件按钮已按当前标签排好，插件设置页「按钮与命令」一组随之更新。
        self.refresh_plugin_shown();
    }

    /// 在编辑区里放置随当前标签变化的部分：标签栏右端的按钮、分栏预览、合并的两侧、缩略图。
    pub(in crate::app) fn place_editor_parts(&mut self) {
        self.select_document_pane();
        self.prepare_preview();
        self.place_terminal_return();
        self.place_toolbar_capsule();
        self.place_plugin_buttons();
        self.place_preview_button();
        self.place_bar_buttons();
        self.place_split();
        self.place_preview_page();
        self.place_merge_panes();
        self.place_minimap();
    }

    /// 当前标签是终端、运行或日志时，编辑区里它自己的工具窗口标题栏已经有「移至面板」
    /// 与收起按钮，标签栏右端不再重复放一个「移至面板」按钮。
    fn place_terminal_return(&mut self) {
        self.layout.terminal_return = Rect::default();
    }

    /// 当前文件能预览（SVG）时，在标签栏右端留出「源代码 / 分栏 / 预览」三个按钮，标签栏
    /// 让出这一块。
    ///
    /// 在可预览与不可预览的文件之间切换时，按钮组按比例从右侧展开或收起，标签栏随之让出或
    /// 收回空间。
    fn place_preview_button(&mut self) {
        let present = self.can_show_preview();
        let extra = self.provider_width();
        let share = self.motion.module_fx.preview.share(present);
        let l = &mut self.layout;
        l.preview = Rect::default();
        let full = winc_layout::PREVIEW_GROUP_W + extra;
        if share <= 0.0 || l.tabs.w < full * 2.0 {
            return;
        }
        let (tabs, w) = (l.tabs, full * share);
        l.preview = Rect::new(
            tabs.right() - w,
            tabs.y + (tabs.h - BUTTON) / 2.0,
            w,
            BUTTON,
        );
        l.tabs.w -= (full + TAB_GAP) * share;
    }

    /// 在标签栏右端放置标签栏内置按钮（[`PLACED`]），标签栏让出按钮所占的宽度；工具栏内置按钮
    /// 已在 `place_toolbar_capsule` 中排入最右端胶囊，这里保持不变。
    fn place_bar_buttons(&mut self) {
        for (i, button) in PLACED.iter().enumerate() {
            if button.bar == ButtonLocation::Toolbar {
                continue;
            }
            let (share, _) = button.reveal(self);
            self.layout.bar_buttons[i] = self.take_tab_button(share);
        }
        // 旧的单独几何与内置按钮保持一致，供仍读取它们的代码使用。
        self.layout.browser = self.layout.bar_buttons[1];
        self.layout.run_file = self.layout.bar_buttons[2];
    }

    /// 在标签栏右端按出现的比例 `share`（0 到 1）留出一个按钮，标签栏让出该处，返回按钮的位置；
    /// 按钮不显示或标签栏过窄时返回空矩形。
    fn take_tab_button(&mut self, share: f32) -> Rect {
        let l = &mut self.layout;
        if share <= 0.0 || l.tabs.w < BUTTON * 4.0 {
            return Rect::default();
        }
        let (tabs, w) = (l.tabs, BUTTON * share);
        l.tabs.w -= (BUTTON + TAB_GAP) * share;
        Rect::new(
            tabs.right() - w,
            tabs.y + (tabs.h - BUTTON) / 2.0,
            w,
            BUTTON,
        )
    }

    /// 分栏预览中间的分隔线是否正被悬停或拖动。
    pub(crate) fn split_divider_active(&self) -> bool {
        self.pointer.hover == Hover::SplitDivider
            || matches!(self.pointer.drag, Drag::SplitDivider { .. })
    }

    fn place_minimap(&mut self) {
        // 编辑区窄于该宽度时不显示（逻辑像素）：优先留给代码。
        const MINIMAP_MIN: f32 = 480.0;
        // 缩略图占的宽度（逻辑像素，取自调参），右边一段让给滚动条。
        const MINIMAP_W: f32 = 84.0;
        self.layout.minimap = Rect::default();
        let shows_code = self.editor.active().is_some_and(|doc| {
            doc.shows_text()
                && doc.diff.is_none()
                && doc.log.is_none()
                && self.display_mode() != Some(winc_editor::PreviewMode::Preview)
        }) && !self.combined_active();
        let l = &mut self.layout;
        if self.config.minimap != Some(true) || !shows_code || l.editor.w < MINIMAP_MIN {
            return;
        }
        l.text.w = (l.text.w - MINIMAP_W).max(0.0);
        l.minimap = Rect::new(
            l.text.right(),
            l.editor.y,
            MINIMAP_W - SCROLLBAR_HIT,
            l.editor.h,
        );
    }

    /// 分栏时两侧都须容纳最小宽度或高度。
    pub(in crate::app) fn preview_fits(&self, area: Rect) -> bool {
        let span = if self.split_position().vertical() {
            area.h
        } else {
            area.w
        };
        span >= SPLIT_MIN * 2.0
    }

    /// 分栏预览：编辑区按 [`App::split_position`] 左右或上下分开，一边是行号栏和文字，另一边
    /// 画预览，中间一道分隔线。
    ///
    /// 在前的一边（左边或上边）占的比例按 `split_share`（默认各占一半），两边都至少留
    /// `SPLIT_MIN`。编辑区太窄（上下分栏时太矮）、两边都放不下 `SPLIT_MIN` 时不分，只显示源代码。
    fn place_split(&mut self) {
        // 分隔线两侧各放宽的可拖动范围（逻辑像素，取自调参）。
        const GRIP: f32 = 4.0;
        let share = self.preview.split_share.unwrap_or(0.5);
        let position = self.split_position();
        let split = self.display_mode();
        let fits = self.preview_fits(self.layout.editor);
        let l = &mut self.layout;
        l.split = Rect::default();
        l.split_divider = Rect::default();
        let total = if position.vertical() {
            l.editor.h
        } else {
            l.editor.w
        };
        if split != Some(winc_editor::PreviewMode::Split) || !fits {
            return;
        }
        let first = (total * share).round().clamp(SPLIT_MIN, total - SPLIT_MIN);
        let e = l.editor;
        if position.vertical() {
            l.split_divider = Rect::new(e.x, e.y + first - GRIP, e.w, 2.0 * GRIP + 1.0);
            place_split_rows(l, position.preview_first(), first);
        } else {
            l.split_divider = Rect::new(e.x + first - GRIP, e.y, 2.0 * GRIP + 1.0, e.h);
            place_split_columns(l, position.preview_first(), first);
        }
    }

    /// 终端面板开着时从编辑区划出空间：先从右边切出整个一栏，再从剩下的编辑区卡片下面切出
    /// 一张卡片。两张卡片之间留间距，右侧间距可左右拖动改宽度，下方间距可上下拖动改高度。
    ///
    /// 窗口放不下最小尺寸时，面板不显示。动画里面板只露出一部分，这时间距不能拖。最大化时两种
    /// 位置相同：面板铺满编辑区一栏（连同顶栏那一行），编辑区和另一侧面板不占地方，见
    /// [`Self::place_full_terminal`]。
    fn place_terminal(&mut self) {
        use terminal::Dock;
        let l = &self.layout;
        let column = Rect::new(
            l.top_bar.x,
            l.top_bar.y,
            l.top_bar.w,
            l.editor.bottom() - l.top_bar.y,
        );
        self.layout.column = Rect::default();
        let right = if self.terminal_right() {
            Dock::Primary
        } else {
            Dock::Other
        };
        for dock in [right, right.opposite()] {
            let (shown, on_right) = self.dock_shown(dock);
            let full = self.terminal.fullscreen_dock();
            let (card, divider) = if shown > 0.0 && full.is_none_or(|full| full == dock) {
                self.layout.column = column;
                self.place_terminal_dock(column, shown, on_right, self.terminal.dock(dock).fill())
            } else {
                (Rect::default(), Rect::default())
            };
            match dock {
                Dock::Primary => {
                    self.layout.terminal = card;
                    self.layout.terminal_divider = divider;
                }
                Dock::Other => {
                    self.layout.other_terminal = card;
                    self.layout.other_terminal_divider = divider;
                }
            }
        }
    }

    /// 按露出比例和最大化进度划出面板的卡片与可拖动的间距。
    fn place_terminal_dock(
        &mut self,
        column: Rect,
        shown: f32,
        right: bool,
        full: f32,
    ) -> (Rect, Rect) {
        if full >= 1.0 {
            return (
                self.place_full_terminal(column, shown, right),
                Rect::default(),
            );
        }
        let l = &mut self.layout;
        let gap = if shown < 1.0 { 0.0 } else { ISLAND_GAP };
        let (card, divider) = if right {
            let room = l.editor.w - terminal::EDITOR_MIN_WIDTH - ISLAND_GAP;
            if room < terminal::MIN_WIDTH {
                return (Rect::default(), Rect::default());
            }
            let w = match self.terminal.width {
                w if w > 0.0 => w,
                _ => terminal::DEFAULT_WIDTH,
            };
            let w = w.clamp(terminal::MIN_WIDTH, room);
            let shrink = ((w + ISLAND_GAP) * shown).round();
            for rect in [&mut l.top_bar, &mut l.tabs, &mut l.editor, &mut l.text] {
                rect.w = (rect.w - shrink).max(0.0);
            }
            // 查找条贴着编辑区右边。
            l.search.x -= shrink;
            let top = l.top_bar.y;
            let h = l.editor.bottom() - top;
            (
                Rect::new(l.editor.right() + ISLAND_GAP, top, w, h),
                Rect::new(l.editor.right(), top, gap, h),
            )
        } else {
            let room = l.editor.h - terminal::EDITOR_MIN - ISLAND_GAP;
            if room < terminal::MIN_HEIGHT {
                return (Rect::default(), Rect::default());
            }
            let h = match self.terminal.height {
                h if h > 0.0 => h,
                _ => terminal::DEFAULT_HEIGHT,
            };
            let h = h.clamp(terminal::MIN_HEIGHT, room);
            let shrink = ((h + ISLAND_GAP) * shown).round();
            for rect in [&mut l.editor, &mut l.gutter, &mut l.text] {
                rect.h = (rect.h - shrink).max(0.0);
            }
            // 底部面板在活动栏右侧整行铺开，横跨侧栏和编辑区：
            // 侧栏/文件树、右侧 Maven 面板也随之上移，和编辑区底边一起在终端上方收口。
            // Maven 已在终端之前放置（见 `relayout`），这里按露出的高度收缩一次即可。
            for rect in [&mut l.sidebar, &mut l.tree, &mut l.splitter, &mut l.maven] {
                rect.h = (rect.h - shrink).max(0.0);
            }
            let left = RAIL_W + ISLAND_MARGIN;
            let right = l.window.right() - ISLAND_MARGIN;
            let w = (right - left).max(0.0);
            (
                Rect::new(left, l.editor.bottom() + ISLAND_GAP, w, h),
                Rect::new(left, l.editor.bottom(), w, gap),
            )
        };
        // 最大化、还原途中：编辑区按平常的大小排好不动，面板在平常的位置和整栏之间伸缩，
        // 盖在编辑区上面；途中分隔条不能拖。
        if full > 0.0 {
            let mix = |a: f32, b: f32| (a + (b - a) * full).round();
            let card = Rect::new(
                mix(card.x, column.x),
                mix(card.y, column.y),
                mix(card.w, column.w),
                mix(card.h, column.h),
            );
            (card, Rect::default())
        } else {
            (card, divider)
        }
    }

    /// 最大化的面板：铺满编辑区一栏 `column`，编辑区、标签栏都不占地方；⌘P 面板仍在这一栏
    /// 中间，浮在面板上。
    ///
    /// 打开、收起的动画里面板整个从窗口边上滑进滑出（下面的滑到状态栏后面，右边的滑出窗口），
    /// 这时编辑区仍然显示在它后面。
    fn place_full_terminal(&mut self, column: Rect, shown: f32, right: bool) -> Rect {
        let l = &mut self.layout;
        let slide = 1.0 - shown;
        let card = if right {
            let dx = ((column.w + ISLAND_GAP) * slide).round();
            Rect::new(column.x + dx, column.y, column.w, column.h)
        } else {
            let dy = ((column.h + ISLAND_GAP) * slide).round();
            Rect::new(column.x, column.y + dy, column.w, column.h)
        };
        if shown < 1.0 {
            return card;
        }
        for rect in [
            &mut l.top_bar,
            &mut l.tabs,
            &mut l.editor,
            &mut l.gutter,
            &mut l.text,
        ] {
            rect.w = 0.0;
        }
        l.search = Rect::default();
        card
    }
}

/// 左右分栏：左边宽 `first`，`preview_left` 为真时预览在左边。
fn place_split_columns(l: &mut Layout, preview_left: bool, first: f32) {
    let (editor_width, shrink) = if preview_left {
        l.split = Rect::new(l.editor.x, l.editor.y, first, l.editor.h);
        let shift = first + 1.0;
        let width = l.editor.w - shift;
        l.editor.x += shift;
        l.gutter.x += shift;
        l.text.x += shift;
        if l.search.h > 0.0 {
            // 编辑区右边缘不变，横向空间不足时收窄查找条。
            let search_width = l.search.w.min(width - SCROLLBAR_HIT - 16.0);
            l.search.x += l.search.w - search_width;
            l.search.w = search_width;
        }
        (width, shift)
    } else {
        let shrink = l.editor.w - first;
        l.split = Rect::new(
            l.editor.x + first + 1.0,
            l.editor.y,
            shrink - 1.0,
            l.editor.h,
        );
        l.search.x -= shrink;
        (first, shrink)
    };
    l.editor.w = editor_width;
    l.text.w = (l.text.w - shrink).max(0.0);
}

/// 上下分栏：上边高 `first`，`preview_top` 为真时预览在上边。查找条随源代码一边的上边缘。
fn place_split_rows(l: &mut Layout, preview_top: bool, first: f32) {
    let height = if preview_top {
        l.split = Rect::new(l.editor.x, l.editor.y, l.editor.w, first);
        let shift = first + 1.0;
        for rect in [&mut l.editor, &mut l.gutter, &mut l.text] {
            rect.y += shift;
        }
        if l.search.h > 0.0 {
            l.search.y += shift;
        }
        l.editor.h - shift
    } else {
        let rest = l.editor.h - first;
        l.split = Rect::new(l.editor.x, l.editor.y + first + 1.0, l.editor.w, rest - 1.0);
        first
    };
    for rect in [&mut l.editor, &mut l.gutter, &mut l.text] {
        rect.h = height;
    }
}
