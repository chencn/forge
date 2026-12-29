//! 执行编辑命令，处理剪贴板和光标定位，以及使光标保持在可见范围内的滚动。

use std::collections::HashMap;

use winc_core::transform::{JSON_MAX_DEPTH, JsonError, JsonLayout};
use winc_i18n::t;

use super::*;

use crate::app::scroll::editor::TopRow;

/// 调整窗口大小时仍逐帧重新自动换行的最大字符数，超过时宽度稳定后再换行。
///
/// 取 1 Mi：整篇断行约 4 ms，不影响逐帧绘制。
pub(in crate::app) const LIVE_WRAP_CHARS: usize = 1 << 20;

/// 括号配对缓存的键：文档、版本号和光标位置都不变时，配对结果不变。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BraceKey {
    /// 缓存对应的文档。
    pub doc: DocumentId,
    /// 缓存对应的文档版本号（`revision`）。
    pub revision: u64,
    /// 缓存对应的光标位置（字符偏移）。
    pub head: usize,
    /// 缓存对应的语言定义版本：注释和字符串的范围随它变化。
    pub syntax: u64,
}

/// 返回一行开头 [`MAX_LINE_CHARS`] 个字符的定点宽度。
///
/// 开头全是可打印 ASCII 字符时直接取字节数，无需逐字符测量；
/// 实测一屏数十条超长行逐字符测量约需 1.5 ms。
fn head_units(line: ropey::RopeSlice<'_>, rule: text::CellRule) -> usize {
    let Some(text) = line.as_str() else {
        return text::text_units(line.chars().take(MAX_LINE_CHARS), 0, rule);
    };
    let head = &text.as_bytes()[..text.len().min(MAX_LINE_CHARS)];
    if head.iter().all(|b| (b' '..=b'~').contains(b)) {
        return head.len() * text::SUB;
    }
    text::text_units(text.chars().take(MAX_LINE_CHARS), 0, rule)
}

impl App {
    /// 返回行号栏的宽度（逻辑像素）。显示行号时随行数的位数变化，至少按 2 位计算。
    ///
    /// 隐藏行号时只保留改动标记栏。开启逐行追溯时，两种布局都计入追溯栏的宽度。
    pub(in crate::app) fn gutter_width(&self) -> f32 {
        if !self.line_numbers_shown() {
            return GUTTER_MARK_STRIP + self.blame_width();
        }
        let digits = self.line_count().max(1).ilog10() as usize + 1;
        let numbers = digits.max(2) as f32 * self.metrics.cell;
        numbers + 2.0 * GUTTER_PADDING + self.blame_width()
    }

    /// 是否在编辑区左侧显示行号。隐藏时行号栏只保留改动标记栏，不画折叠箭头和书签。
    pub(crate) fn line_numbers_shown(&self) -> bool {
        self.config.line_numbers != Some(false)
    }

    /// 代码注释是否以斜体显示（`editor.italicComments`），默认为是。
    pub(crate) fn italic_comments(&self) -> bool {
        self.config.editor_italic_comments != Some(false)
    }

    /// 是否用标签显示不可见的控制字符（`editor.renderControlCharacters`），默认为是。
    pub(crate) fn render_control_characters(&self) -> bool {
        self.config.render_control_characters != Some(false)
    }

    /// 返回制表位宽度为 `tab_width`、按当前设置决定控制字符宽度的列宽规则。
    pub(crate) fn cell_rule(&self, tab_width: usize) -> text::CellRule {
        text::CellRule::new(tab_width, self.render_control_characters())
            .with_advance(self.metrics.advance)
    }

    /// 是否按嵌套层级为配对括号着色（彩虹括号）。
    pub(crate) fn bracket_pair_colorization(&self) -> bool {
        self.config.bracket_pair_colorization != Some(false)
    }

    /// 返回竖向括号对引导线的显示方式。
    /// 编辑区缩进参考线的显示方式（`editor.indentGuides`，默认显示全部）。
    pub(crate) fn indent_guides(&self) -> winc_config::BracketGuides {
        self.config
            .indent_guides
            .unwrap_or(winc_config::BracketGuides::All)
    }

    pub(crate) fn bracket_pair_guides(&self) -> winc_config::BracketGuides {
        self.config.bracket_pair_guides.unwrap_or_default()
    }

    /// 返回横向括号对引导线的显示方式。
    pub(crate) fn bracket_pair_guides_horizontal(&self) -> winc_config::BracketGuides {
        self.config
            .bracket_pair_guides_horizontal
            .unwrap_or(winc_config::BracketGuides::Active)
    }

    /// 是否用激活色高亮光标所在的括号对。
    pub(crate) fn highlight_active_bracket_pair(&self) -> bool {
        self.config.highlight_active_bracket_pair != Some(false)
    }

    /// 返回文本区左侧的留白（逻辑像素），随是否显示行号变化，绘制和坐标换算共用。
    pub(crate) fn text_pad(&self) -> f32 {
        if !self.line_numbers_shown() {
            NARROW_TEXT_PAD
        } else {
            TEXT_PAD
        }
    }

    /// 返回自动换行时一个显示行可容纳的单元格数，至少 10 格。
    ///
    /// 可用宽度为文本区宽度减去左侧留白和右侧滚动条宽度。
    /// 下限取自调参：窗口极窄时每个显示行仍能显示若干字符。
    fn wrap_cells(&self) -> usize {
        let room = self.layout.text.w - self.text_pad() - SCROLLBAR_HIT;
        ((room / self.metrics.cell).floor() as usize).max(10)
    }

    /// 编辑区是否被铺满的终端遮住（排版时宽度置零）。
    ///
    /// 这时按宽度排版的内容（自动换行、合并差异、三栏合并、PDF 页面）保持原状：按零宽重算只会
    /// 得到极窄的结果，露出时还要沿用它直到过渡结束。
    pub(in crate::app) fn editor_covered(&self) -> bool {
        self.layout.editor.w <= 0.0
    }

    /// 文本区宽度是否正在逐帧变化：侧栏或终端面板的动画进行中，或正在拖动两者的分隔条。
    pub(in crate::app) fn text_width_changing(&self) -> bool {
        self.panels.sidebar.motion.is_some()
            || self.plugin_panel_moving()
            || self.terminal.primary.motion.is_some()
            || self.terminal.primary.grow.is_some()
            || self.terminal.other.motion.is_some()
            || self.terminal.other.grow.is_some()
            || matches!(
                self.pointer.drag,
                Drag::Splitter { .. }
                    | Drag::MavenDivider { .. }
                    | Drag::TerminalDivider { .. }
                    | Drag::PluginPanelDivider { .. }
                    | Drag::SplitDivider { .. }
                    | Drag::PaneDivider { .. }
            )
    }

    /// 使当前文档按当前设置和宽度断行；仅在宽度、内容或开关变化时才重新计算。
    ///
    /// 重新断行后，屏幕最上方的文字行保持在原位，不随其上方各行段数的变化而移动。
    pub(in crate::app) fn sync_wrap(&mut self) {
        if self.editor_covered() || self.sync_diff_wrap() {
            return;
        }
        let width = self.word_wrap_on().then(|| self.wrap_cells());
        let tab_width = self.editor.active_tab_width();
        let resizing = self.text_width_changing();
        let visible = self.visible_lines();
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        if !doc.shows_text() {
            return;
        }
        let before = doc.wrap_width();
        // 整篇断行的耗时与行数成正比（20 万行约 115 ms），不能在宽度逐帧变化时每帧执行。此时沿用
        // 已有的断行宽度，动画结束或松开分隔条后按最终宽度重新断行一次。
        let width = match (width, before) {
            (Some(_), Some((cells, _))) if resizing => Some(cells),
            _ => width,
        };
        let place = TopRow::of(doc);
        // 设置「超长行完整显示」的变化在此生效：各行的宽度和段数随之变化。
        let whole = doc.show_whole_lines(self.config.whole_lines == Some(true));
        if whole {
            self.caches.line_widths.1.clear();
            self.caches.max_scroll_x = None;
        }
        doc.ensure_wrap(width, tab_width);
        let job = doc.take_wrap_job().map(|job| (doc.id, job));
        // 大文件在后台断行；完成前先断开屏幕附近两屏的显示行，使换行立即生效。
        if doc.wrap_pending() {
            let top = doc.line_of_row(doc.scroll_line.max(0.0) as usize);
            doc.preview_wrap(top, 2 * visible);
        }
        let wrapping = doc.is_wrapping();
        if doc.wrap_width() != before || whole {
            place.restore(doc, wrapping);
            self.caches.sticky_cache.clear();
            self.motion.fold_motion = None;
            self.clamp_scroll();
        }
        if let Some((id, job)) = job {
            self.spawn_wrap_job(id, job);
        }
    }

    /// 在后台线程启动大文件断行任务，完成后推入 `caches.wraps` 并唤醒界面。
    fn spawn_wrap_job(&mut self, id: DocumentId, job: winc_editor::WrapJob) {
        let wraps = self.caches.wraps.clone();
        self.spawn_blocking_then(UserEvent::Wrapped, move || {
            let result = job.run();
            wraps
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((id, result));
        });
    }

    /// 展开第 `line` 行，此后显示整行；屏幕顶部的文字位置保持不变。
    pub(in crate::app) fn show_whole_line(&mut self, line: usize) {
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let place = TopRow::of(doc);
        doc.show_whole_line(line);
        let wrapping = doc.is_wrapping();
        place.restore(doc, wrapping);
        self.caches.line_widths.1.remove(&line);
        self.caches.max_scroll_x = None;
        self.caches.sticky_cache.clear();
        self.motion.fold_motion = None;
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 采用后台完成的大文件断行结果，屏幕顶部的文字位置保持不变。
    pub(in crate::app) fn poll_wraps(&mut self) {
        let results = std::mem::take(
            &mut *self
                .caches
                .wraps
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        let active = self.editor.active().map(|d| d.id);
        let mut changed = false;
        let mut redraw = false;
        let mut next_jobs = Vec::new();
        for (id, result) in results {
            let Some(doc) = self.editor.documents.iter_mut().find(|d| d.id == id) else {
                continue;
            };
            let place = TopRow::of(doc);
            match doc.finish_wrap(result) {
                winc_editor::FinishWrap::Live => {
                    place.restore(doc, true);
                    changed |= Some(id) == active;
                    redraw = true;
                }
                winc_editor::FinishWrap::Parked => {
                    redraw = true;
                }
                winc_editor::FinishWrap::Ignored => {}
            }
            if let Some(job) = doc.take_wrap_job() {
                next_jobs.push((id, job));
            }
        }
        for (id, job) in next_jobs {
            self.spawn_wrap_job(id, job);
        }
        if changed {
            self.scroll.glide = None;
            self.caches.sticky_cache.clear();
            self.motion.fold_motion = None;
            self.clamp_scroll();
        }
        if redraw {
            self.request_redraw();
        }
    }

    /// 处理自动换行开关的变化：重新断行，视图顶部的文本行保持不动，并在状态栏提示结果。
    pub(in crate::app) fn word_wrap_changed(&mut self) {
        // 正在进行的平滑滚动按断行前的显示行计算，断行后已不再对应原先的内容。
        self.scroll.glide = None;
        self.relayout();
        let message = match (self.word_wrap_on(), self.editor.active()) {
            // 编辑区被遮住时尚未断行，无从得知结果。
            (true, _) if self.editor_covered() => t!("editor-word-wrap-on"),
            (true, _) if self.combined_active() && self.combined_wrap_refused() => {
                t!("editor-word-wrap-on-large")
            }
            (true, _) if self.combined_active() => t!("editor-word-wrap-on"),
            (true, Some(doc)) if doc.diff.as_deref().is_some_and(|v| !v.is_wrapping()) => {
                t!("editor-word-wrap-on-large")
            }
            (true, Some(doc)) if doc.diff.is_some() => t!("editor-word-wrap-on"),
            (true, Some(doc)) if doc.wrap_pending() => t!("editor-word-wrap-on-pending"),
            (true, Some(doc)) if !doc.is_wrapping() => t!("editor-word-wrap-on-table"),
            (true, _) => t!("editor-word-wrap-on"),
            (false, _) => t!("editor-word-wrap-off"),
        };
        self.flash(message);
    }

    /// 返回缩略图最上方显示的行和滑块的位置。
    fn minimap_place(&self) -> (usize, Rect) {
        let area = self.layout.minimap;
        let row_height = self.layout.minimap_row_height;
        let scroll = self.editor.active().map_or(0.0, |doc| doc.scroll_line);
        let shown = self.layout.minimap_visible_rows();
        let first = crate::layout::minimap_first_row(
            self.row_count(),
            shown,
            scroll,
            self.max_scroll_line(),
        );
        let slider = Rect::new(
            area.x,
            area.y + (scroll - first as f64) as f32 * row_height,
            area.w,
            self.visible_lines() as f32 * row_height,
        );
        (first, slider)
    }

    /// 返回绘制缩略图所需的状态：最上方显示的行、滑块的位置，以及滑块是否加深。
    pub(crate) fn minimap_view(&self) -> (usize, Rect, bool) {
        let active = self.pointer.hover == Hover::Minimap
            || matches!(self.pointer.drag, Drag::Minimap { .. });
        let (first, slider) = self.minimap_place();
        (first, slider, active)
    }

    /// 在缩略图上按下，开始拖动滑块。
    ///
    /// 点在滑块外时把缩略图上点到的显示行居中，再从新的滚动位置开始拖动；点在文档末尾之后的
    /// 空白处时不滚动，也不开始拖动。
    pub(in crate::app) fn press_minimap(&mut self, y: f32) {
        let (first, slider) = self.minimap_place();
        if y < slider.y || y >= slider.bottom() {
            let offset = ((y - self.layout.minimap.y) / self.layout.minimap_row_height) as usize;
            let row = first + offset;
            if row >= self.row_count() {
                return;
            }
            self.set_minimap_scroll(row as f64 + 0.5 - self.visible_lines() as f64 / 2.0);
        }
        self.scroll.glide = None;
        let scroll = self.editor.active().map_or(0.0, |doc| doc.scroll_line);
        self.pointer.drag = Drag::Minimap { from: y, scroll };
    }

    /// 处理缩略图滑块的拖动：滚动位置从按下时的 `scroll` 起，按指针相对按下点 `from` 的位移变化，
    /// 指针不动时滚动位置不变。
    ///
    /// 滑块的可移动距离等于滚动到底时滑块的位置，因此滑块与指针同步移动。
    pub(in crate::app) fn drag_minimap(&mut self, y: f32, from: f32, scroll: f64) {
        let total = self.row_count();
        let row_height = self.layout.minimap_row_height;
        let shown = self.layout.minimap_visible_rows();
        let max = self.max_scroll_line();
        let first = crate::layout::minimap_first_row(total, shown, max, max);
        let room = (max - first as f64) as f32 * row_height;
        if room > 0.0 {
            self.set_minimap_scroll(scroll + f64::from((y - from) / room) * max);
        }
    }

    /// 把当前文档滚动到第 `line` 行（可为小数），不播放平滑滚动。
    fn set_minimap_scroll(&mut self, line: f64) {
        let max = self.max_scroll_line();
        self.scroll.glide = None;
        self.set_active_scroll(line.clamp(0.0, max));
        self.clamp_scroll();
        self.request_redraw();
    }

    /// 返回当前文档的文件行数；没有打开文档时为 0。
    pub(super) fn line_count(&self) -> usize {
        self.editor.active().map_or(0, |d| d.text().line_count())
    }

    /// 返回当前文档的显示行数；已折叠的行不计入。
    pub(in crate::app) fn row_count(&self) -> usize {
        // 「未提交的更改」标签的内容不在文档里，按各段的总长算。
        if self.combined_active() {
            return self.combined_rows();
        }
        self.editor.active().map_or(0, |d| d.row_count())
    }

    /// 返回文本区可容纳的行数，至少为 1。
    pub(in crate::app) fn visible_lines(&self) -> usize {
        (self.layout.text.h / self.fonts.line_height)
            .floor()
            .max(1.0) as usize
    }

    /// 返回翻页时移动的行数：可见行数减 1，至少为 1。
    pub(in crate::app) fn page_lines(&self) -> usize {
        self.visible_lines().saturating_sub(1).max(1)
    }

    /// 返回编辑区内容的总高度（逻辑像素），供滚动条使用：可滚动的距离加一屏高度。
    pub(in crate::app) fn content_height(&self) -> f32 {
        editor_content_height(
            self.row_count(),
            self.scroll_track().h,
            self.fonts.line_height,
        )
    }

    /// 返回编辑区竖直滚动条的轨道，供绘制和点击共用。
    ///
    /// 差异标签让出顶部的标题栏，滑块、概览标尺和点击范围都不延伸到标题栏中的按钮旁边。
    pub(crate) fn scroll_track(&self) -> Rect {
        let editor = self.layout.editor;
        // 日志标签：滚动条位于左侧提交列表的右边缘，详情栏不使用该滚动条。面板中的日志有自己的
        // 滚动条（`Scrollbar::GitPanel`），不经过编辑区的滚动条。
        if !self.git.panel.docked && self.log_active() {
            return self.log_parts().list;
        }
        if self.combined_active() {
            return self.combined_parts().body;
        }
        if self.hex_active() {
            return self.hex_parts().body;
        }
        if let Some(view) = self.editor.active().and_then(|d| d.diff.as_deref()) {
            let header = crate::app::diff::diff_top(view);
            Rect::new(
                editor.x,
                editor.y + header,
                editor.w,
                (editor.h - header).max(0.0),
            )
        } else {
            editor
        }
    }

    /// 返回窗口坐标 (`x`, `y`)（逻辑像素）对应的文档位置（字符偏移）。
    ///
    /// 位置在最后一个显示行之下时返回文档末尾；没有打开文档时返回 `None`。
    pub(in crate::app) fn pos_at(&self, x: f32, y: f32) -> Option<usize> {
        self.text_hit(x, y, false)
    }

    /// 返回指针覆盖的字符位置，供悬停和文字拖动使用。
    pub(in crate::app) fn pos_under(&self, x: f32, y: f32) -> Option<usize> {
        self.text_hit(x, y, true)
    }

    fn text_hit(&self, x: f32, y: f32, under: bool) -> Option<usize> {
        let doc = self.editor.active()?;
        let t = self.layout.text;
        let row = (f64::from((y - t.y) / self.fonts.line_height) + doc.scroll_line)
            .floor()
            .max(0.0) as usize;

        if row >= doc.row_count() {
            return Some(doc.text().end_pos());
        }
        let units = self
            .metrics
            .text_x(t.x + self.text_pad() - doc.scroll_x)
            .units(x);
        let tab = self.editor.active_tab_width();
        if doc.is_wrapping() {
            return Some(if under {
                doc.pos_under_x(row, units, tab)
            } else {
                doc.pos_in_row_x(row, units, tab)
            });
        }
        let line = doc.line_of_row(row);
        let col = if under {
            doc.col_under(line, units, tab)
        } else {
            doc.x_to_col(line, units, tab)
        };
        let pos = doc.text().line_col_to_pos(line, col);
        Some(winc_core::movement::snap_to_grapheme(doc.text(), pos))
    }

    /// 是否将键入送往编辑区：焦点位于编辑区，且窗口在前台。
    ///
    /// 返回 `false` 时选区按 `Palette::selection_inactive` 绘制。
    pub(crate) fn editor_focused(&self) -> bool {
        self.focus == Focus::Editor && self.window.focused
    }

    /// 返回编辑区水平滚动条的轨道：文字区，右端让出竖直滚动条。
    pub(crate) fn text_hscroll_track(&self) -> Rect {
        let t = self.layout.text;
        Rect::new(t.x, t.y, (t.w - SCROLLBAR_HIT).max(0.0), t.h)
    }

    /// 返回当前文档文字的最大横向滚动量（逻辑像素）；差异视图和自动换行时为 0。
    ///
    /// 范围只按可见行中最长的一行计算。
    pub(crate) fn text_max_scroll_x(&mut self) -> f32 {
        let width = self.layout.text.w;
        let pad = self.text_pad();
        let visible = self.visible_lines() + 1;
        let cell = self.metrics.cell;
        let tab_width = self.editor.active_tab_width();
        let Some(doc) = self.editor.active_mut() else {
            return 0.0;
        };
        if doc.diff.is_some() || doc.is_wrapping() {
            return 0.0;
        }

        let segments =
            doc.folds()
                .segments(doc.scroll_line as usize, visible, doc.text().line_count());
        // 绘制滚动条与限制滚动位置每帧都会调用，可见行、宽度和留白不变时可复用结果。
        // 每条超长行需测量前 `MAX_LINE_CHARS` 个字符，逐帧重算开销过大。
        let key = MaxScrollKey {
            doc: doc.id,
            revision: doc.revision,
            segments: segments.clone(),
            tab_width,
            width: width.to_bits(),
            pad: pad.to_bits(),
            cell: cell.to_bits(),
            advance: self.metrics.advance,
            epoch: doc.long_lines_epoch(),
            inlays: doc.inlay_epoch(),
        };
        if let Some((cached, max_x)) = &self.caches.max_scroll_x
            && *cached == key
        {
            return *max_x;
        }
        let mut widest = 0;
        // CSV 按列对齐时，行宽按最后一列的起始位置加上该行自身的宽度估算，结果可能偏大，
        // 仅用于限制滚动范围。
        let columns = doc.columns(tab_width);
        let shift = columns
            .as_ref()
            .map_or(0, |c| c.starts.last().copied().unwrap_or(0));

        // 行宽按行缓存：滚动时每帧通常只有少数行新进入可见范围。
        let widths = &mut self.caches.line_widths;
        let widths_key = (doc.id, doc.revision, tab_width, doc.inlay_epoch());
        if widths.0 != widths_key {
            // 编辑不影响改动之上的行，这些行宽仍然有效：在超长行中输入时无需每次按键重新测量整屏。
            let (id, revision, tab, inlays) = widths.0;
            let kept = match (id, tab, inlays) == (doc.id, tab_width, doc.inlay_epoch()) {
                true => doc.unchanged_lines_since(revision),
                false => 0,
            };
            widths.1.retain(|&line, _| line < kept);
            widths.0 = widths_key;
        }
        if widths.1.len() > LINE_WIDTHS_MAX {
            widths.1.clear();
        }
        // 截断的行之后有一句说明和「显示整行」，滚动范围为它们留出位置；遇到截断的行时才测量。
        let (renderer, size) = (&self.frame.renderer, self.fonts.ui_small);
        let mut note = None;
        let mut note_cells = || {
            *note.get_or_insert_with(|| {
                let note = t!("editor-line-truncated", count = MAX_LINE_CHARS);
                let text = format!("{note}{}", t!("editor-line-show-whole"));
                let estimate = text.chars().count() as f32 * size;
                let measured = renderer
                    .as_ref()
                    .map(|r| r.font_system().measure(Font::ui(size), &text));
                ((measured.unwrap_or(estimate) + 24.0) / cell).ceil() as usize
            })
        };
        for line in segments.into_iter().flatten() {
            let units = match widths.1.get(&line) {
                Some(&units) => units,
                None => {
                    let (units, exact) = match doc.whole_line_units(line, tab_width) {
                        Some(width) => width,
                        None => {
                            let content = doc.text().line_prefix(line, MAX_LINE_BYTES);
                            let slice = content.slice();
                            let cut = slice.len_chars() > MAX_LINE_CHARS;
                            let note = if cut { note_cells() } else { 0 };
                            let gaps = doc.inlay_gaps(line);
                            let mut rule = doc.cell_rule(tab_width);
                            if columns.is_some() {
                                rule = rule.with_advance(text::Advance::GRID);
                            }
                            let units = if gaps.is_empty() {
                                head_units(slice, rule)
                            } else {
                                use text::CellLayout;
                                text::Units { rule, gaps }.col_to_cell(slice, MAX_LINE_CHARS)
                                    + gaps.at(slice.len_chars()) * text::SUB
                            };
                            (units + note * text::SUB, true)
                        }
                    };
                    // 展开的行在列索引延伸到行尾之前只有估计的宽度，不缓存。
                    if exact {
                        widths.1.insert(line, units);
                    }
                    units
                }
            };
            widest = widest.max(shift * text::SUB + units);
        }
        let max_x = (self.metrics.text_x(0.0).x(widest) - width + pad + cell * 8.0).max(0.0);
        self.caches.max_scroll_x = Some((key, max_x));
        max_x
    }

    /// 把 `text` 写入剪贴板。
    ///
    /// `whole_line` 为 `true` 表示复制的是整行，粘贴到编辑区时插入当前行上方。
    pub(in crate::app) fn set_clipboard(&mut self, text: String, whole_line: bool) {
        self.set_clipboard_code(text, None, whole_line);
    }

    /// 同时把带语法高亮格式的 `html`（若有）和纯文本 `text` 写入剪贴板。
    pub(in crate::app) fn set_clipboard_code(
        &mut self,
        text: String,
        html: Option<String>,
        whole_line: bool,
    ) -> bool {
        let written = match html {
            Some(html) => self.clipboard.set_html(html, text, whole_line),
            None => self.clipboard.set_text(text, whole_line),
        };
        if written {
            self.forget_remote_copy();
        } else {
            self.notify(NoticeKind::Error, t!("editor-paste-clipboard-unavailable"));
        }
        written
    }

    /// 返回剪贴板中的文本；没有时返回 `None`。
    pub(in crate::app) fn clipboard_text(&mut self) -> Option<String> {
        self.clipboard.text()
    }

    /// 剪切光标到行尾的文字，光标在行尾时剪切换行符；有选区时剪切选区。剪贴板里放的是主光标处
    /// 剪下的文字。
    pub(in crate::app) fn cut_to_line_end(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        if !doc.edits_text() || self.preview_has_focus() {
            return;
        }
        // 就地重命名期间只删到名称的末尾，与行尾的文字不同，不写入剪贴板。
        if self.lsp_rename_doc() == Some(doc.id) {
            self.run(Command::DeleteToLineEnd);
            return;
        }
        if let Some(reason) = doc.edit_blocked(&Command::DeleteToLineEnd) {
            self.flash(reason);
            return;
        }
        let removed = winc_core::edit::delete_to_line_end(doc.text(), doc.selection)
            .and_then(|t| t.changes.into_iter().next())
            .map(|change| change.removed);
        let Some(removed) = removed else {
            return;
        };
        self.set_focus(Focus::Editor);
        if self.try_copy_text(removed) {
            self.run(Command::DeleteToLineEnd);
        }
    }

    /// 复制选区（`cut` 为 `true` 时剪切）；没有选区时操作光标所在的整行。
    pub(in crate::app) fn copy(&mut self, cut: bool) {
        // 三栏合并左右只读栏有选区时复制该选区（只读，剪切不修改）。
        if self.copy_merge_side() {
            return;
        }
        // 十六进制视图：复制选中的字节，写成十六进制；只读，不能剪切。
        if self.hex_active() {
            if !cut {
                self.copy_hex(false);
            }
            return;
        }
        // 日志标签：详情中有选中文字时复制选中的文字，否则复制选中提交的完整提交号，
        // 效果同点击详情中的提交号。
        if self.log_focused() {
            if cut {
                return;
            }
            match self.log_selected_text() {
                Some(text) => {
                    self.set_clipboard(text, false);
                    self.flash(t!("editor-selection-copied"));
                }
                None => self.press_log(crate::app::git::log::LogTarget::CopyOid),
            }
            return;
        }
        // 表格：复制选中的单元格（表格只读，剪切也只复制）。
        if self.table_focused() {
            self.copy_table();
            return;
        }
        // 预览中只复制选中的文字（预览只读，剪切也只复制）。
        if self.markdown_focused() {
            if let Some(text) = self.markdown_selected_text() {
                self.set_clipboard(text, false);
                self.flash(t!("editor-selection-copied"));
            }
            return;
        }
        if self.lsp_renaming() && self.editor.active().map(|d| d.id) == self.lsp_rename_doc() {
            self.copy_lsp_rename(cut);
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        if doc.has_cursors() {
            self.copy_each(cut);
            return;
        }
        let selection = doc.selection;
        let whole_line = selection.is_empty();
        let range = if whole_line {
            doc.text().line_span(doc.text().line_of(selection.head))
        } else {
            selection.range()
        };

        let Some(mut content) = doc.text_range(range.start, range.end) else {
            self.flash(t!(
                "editor-selection-too-large-to-copy",
                size = COPY_LIMIT >> 20
            ));
            return;
        };

        // 整行复制到文件最后一行（末尾没有换行符）时补上行尾换行符，使粘贴时仍是完整的一行；
        // 文件以换行符结尾时最后一行已经带着它，不再补。
        let ends_line = content.ends_with(['\n', '\r']);
        if whole_line && range.end == doc.text().end_pos() && !ends_line {
            content.push_str(doc.line_ending.as_str());
        }

        let html = self.build_copy_html(&[range], content.len());
        if self.set_clipboard_code(content, html, whole_line) && cut {
            self.run(if whole_line {
                Command::DeleteLine
            } else {
                Command::Delete { word: false }
            });
        }
    }

    /// 多光标时复制（`cut` 为 `true` 时剪切）：各选区的文字按位置顺序以换行符连接；
    /// 全部为光标时复制各光标所在的整行（同一行只复制一次）。
    ///
    /// 粘贴时若剪贴板的行数等于光标个数，每个光标各插入一行，见 `Document::execute`。
    fn copy_each(&mut self, cut: bool) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let (all, _) = doc.selections();
        let text = doc.text();
        let ending = doc.line_ending.as_str();
        let whole_line = all.iter().all(|s| s.is_empty());
        let mut parts = Vec::with_capacity(all.len());
        let mut ranges = Vec::with_capacity(all.len());
        let mut copied = 0;
        let mut last_line = None;
        for selection in &all {
            let range = if whole_line {
                let line = text.line_of(selection.head);
                if last_line.replace(line) == Some(line) {
                    continue;
                }
                text.line_span(line)
            } else {
                selection.range()
            };
            copied += text.byte_len(range.start, range.end);
            let part = (copied <= COPY_LIMIT)
                .then(|| doc.text_range(range.start, range.end))
                .flatten();
            let Some(mut part) = part else {
                self.flash(t!(
                    "editor-selection-too-large-to-copy",
                    size = COPY_LIMIT >> 20
                ));
                return;
            };
            if whole_line && range.end == text.end_pos() && !part.ends_with(['\n', '\r']) {
                part.push_str(ending);
            }
            ranges.push(range);
            parts.push(part);
        }

        // 整行各自带有行尾换行符，直接相连；选中的文字之间补充换行符。
        let content = parts.join(if whole_line { "" } else { ending });
        let html = self.build_copy_html(&ranges, content.len());
        if self.set_clipboard_code(content, html, whole_line) && cut {
            if !whole_line && self.markdown_live() && self.live_delete_selection() {
                return;
            }
            // 剪切只删除选中的文字：空选区（光标）替换为空串不算修改。
            self.run(if whole_line {
                Command::DeleteLine
            } else {
                Command::Insert(String::new())
            });
        }
    }

    /// 粘贴剪贴板内容。
    ///
    /// 焦点在输入框时插入文本；在编辑区时粘贴文件、文本或图片，在文件树中粘贴文件或图片
    /// （见 `paste` 模块）。
    pub(in crate::app) fn paste(&mut self) {
        if self.focus == Focus::PageField && self.paste_page_images() {
            self.request_redraw();
            return;
        }
        match self.focus {
            focus if focus.is_field() => {
                if let Some(content) = self.clipboard_text() {
                    self.insert_field_text(&content);
                }
            }
            Focus::Editor => self.paste_into_editor(),
            Focus::Tree => self.paste_into_tree(),
            Focus::Terminal => self.terminal_paste(),
            _ => {}
        }

        self.request_redraw();
    }

    /// 在编辑区粘贴文本 `content`。
    ///
    /// 没有选区且 `content` 等于最近一次整行复制的内容时，插入到当前行上方；否则在光标处插入。
    /// Markdown 中网址、图片网址和表格单元格按 [`App::markdown_paste`] 改写。
    pub(super) fn paste_text(&mut self, content: String) {
        self.paste_text_as(content, true);
    }

    /// 同 [`Self::paste_text`]；`rewrite` 为假时（粘贴为纯文本）不改写成 Markdown 的写法，
    /// 其余照常：整行复制的内容仍插入到当前行上方。
    pub(in crate::app) fn paste_text_as(&mut self, content: String, rewrite: bool) {
        // 空的未命名纯文本文档：按粘贴的内容识别语言（`editor.detectLanguageOnPaste`）。
        let blank = self.editor.active().is_some_and(|doc| {
            let untitled = doc.path.is_none() && doc.title.is_none();
            untitled && doc.text().end_pos() == 0 && doc.highlighter.language().id == "text"
        });
        if blank
            && self.config.detect_language_on_paste != Some(false)
            && let Some(language) = winc_editor::paste::sniffed_language(&content)
        {
            self.use_language(language);
        }
        if let Some(text) = self.markdown_paste(&content).filter(|_| rewrite) {
            self.vim_record_paste(false);
            self.paste_in_live_gaps(text, |app, text| app.run(Command::Insert(text)));
            return;
        }
        let empty_selection = self
            .editor
            .active()
            .is_some_and(|d| d.selections().0.iter().all(|s| s.is_empty()));
        let whole_line = empty_selection && self.clipboard.holds_line(&content);
        self.vim_record_paste(whole_line);
        if whole_line {
            self.run(Command::InsertLinesAbove(content));
        } else {
            self.paste_in_live_gaps(content, |app, text| app.run(Command::Paste(text)));
        }
    }

    /// 可编辑预览中光标停在块间空行上粘贴非空白文字时，先补齐与相邻块的分隔空行再执行 `paste`，
    /// 避免粘贴内容与下一块粘连；补行与粘贴合并为同一个撤销单元。
    fn paste_in_live_gaps(&mut self, text: String, paste: impl FnOnce(&mut Self, String)) {
        if !text.trim().is_empty()
            && let Some(mut gaps) = self.live_blank_gaps()
        {
            gaps.leading &= !text.starts_with(['\n', '\r']);
            gaps.trailing &= !text.ends_with(['\n', '\r']);
            if gaps.leading || gaps.trailing {
                self.with_live_gaps(gaps, |app| paste(app, text));
                return;
            }
        }
        paste(self, text);
    }

    /// 对当前文档执行编辑命令 `command`，并更新布局、滚动位置和光标闪烁状态。
    ///
    /// 文档不可编辑时在状态栏提示原因，不执行命令。
    pub(in crate::app) fn run(&mut self, command: Command) {
        if self.preview_has_focus() {
            return;
        }
        // 就地重命名期间编辑限制在名称之内并同步到各处出现；其他命令先确认重命名。
        if self.lsp_renaming() && self.lsp_rename_command(&command) {
            return;
        }
        let page = self.page_lines();
        let tab_width = self.editor.active_tab_width();
        let lines_before = self.line_count();

        let Some(doc) = self.editor.active_mut() else {
            return;
        };

        // 没有可编辑文本的文档（无法打开的文件、图片、SVG 的预览）不处理编辑命令；Markdown 的
        // 预览可以直接编辑。
        if !doc.edits_text() {
            return;
        }

        if let Some(reason) = doc.edit_blocked(&command) {
            self.flash(reason);
            return;
        }

        // Vim 的替换模式下键入的文字覆盖已有的字符，由 Vim 层执行。
        if self.vim.is_some() && self.vim_overtype(&command) {
            return;
        }
        // Vim 的插入模式记录执行的输入，供次数与点重复重放。
        let input = self.vim_input(&command);
        let history = matches!(command, Command::Undo | Command::Redo);
        // 全选保持当前的滚动位置，不滚到文末的光标。
        let select_all = matches!(command, Command::SelectAll);
        // 可编辑的预览中删空独立的一段后收回其后的分隔空行（见 `App::live_collapsible_line`）：
        // 删除从按键、快捷键命令和 Vim 都会走到这里，不在预览中时立即返回。
        let collapse = matches!(
            command,
            Command::Backspace { .. }
                | Command::Delete { .. }
                | Command::DeleteToLineStart
                | Command::DeleteToLineEnd
        )
        .then(|| self.live_collapsible_line())
        .flatten();
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let revision = doc.revision;
        doc.execute_with_auto_pairs(command, page, tab_width, self.config.auto_pairs);
        // 编辑使进行中的文本拖动失效：马上结束，指针形状随之恢复（见 `end_stale_text_drag`）。
        if doc.revision != revision {
            self.end_stale_text_drag();
            if let Some(line) = collapse {
                self.live_collapse_emptied_gap(line);
            }
        }
        if let Some(input) = input {
            self.vim_typed(input);
        }

        // 行数变化可能改变行号的位数，因此需要重新布局行号栏。
        if self.line_count() != lines_before {
            self.relayout();
            if !history {
                self.renumber_markdown_lists(revision);
            }
        }

        if !select_all {
            self.ensure_caret_visible();
        }
        self.reset_blink();
        self.request_redraw();
    }

    /// 按 `layout` 美化或压缩当前文档中的 JSON（见 [`Command::ReformatJson`]）。
    ///
    /// 任一选区无法转换时不修改文档，在状态栏说明原因。
    pub(in crate::app) fn reformat_json(&mut self, layout: JsonLayout) {
        let command = Command::ReformatJson(layout);
        let Some(doc) = self.editor.active() else {
            return;
        };
        if doc.is_large() && doc.selection.is_empty() && doc.can_format_large() {
            let id = doc.id;
            self.set_focus(Focus::Editor);
            self.format_large_json(id, layout == JsonLayout::Compact);
            return;
        }
        // 文档不可编辑时由 [`App::run`] 说明原因。
        if doc.edits_text()
            && doc.edit_blocked(&command).is_none()
            && let Some(problem) = doc.json_problem(layout)
        {
            let message = json_problem_message(doc, layout, problem);
            self.flash(message);
            return;
        }
        self.set_focus(Focus::Editor);
        self.run(command);
    }

    /// 把当前文档的选区设为从 `from` 到 `to`（字符偏移），并滚动到光标。
    pub(in crate::app) fn select(&mut self, from: usize, to: usize) {
        if let Some(doc) = self.editor.active_mut() {
            doc.selection = Selection::new(from, to);
            doc.goal_cell = None;
        }

        self.ensure_caret_visible();
        self.reset_blink();
        self.request_redraw();
    }

    /// 选中跳转到的目标 `from..to`（搜索结果的匹配、定义处的名字）。
    ///
    /// Vim 模式中（插入模式除外）只把光标放在起点：选区会使 Vim 层进入可视模式，跳转之后应当
    /// 停在原来的模式，与 Vim 中跳到匹配处相同。
    pub(in crate::app) fn select_target(&mut self, from: usize, to: usize) {
        let to = if self.vim_outside_insert() { from } else { to };
        self.select(from, to);
        self.reveal_in_preview(from);
    }
}

/// 返回在文档 `doc` 中按 `layout` 转换 JSON 失败的提示，`problem` 是原因。
fn json_problem_message(
    doc: &winc_editor::Document,
    layout: JsonLayout,
    problem: JsonError,
) -> String {
    let action = match layout {
        JsonLayout::Pretty => "pretty",
        JsonLayout::Compact => "compact",
    };
    match problem {
        JsonError::NotFound => t!("editor-json-not-found").to_owned(),
        JsonError::Invalid(pos) => {
            let (line, column) = doc.text().pos_to_line_col(pos);
            let (line, column) = (line + 1, column + 1);
            t!(
                "editor-json-invalid",
                action = action,
                line = line,
                column = column
            )
        }
        JsonError::Incomplete => t!("editor-json-incomplete", action = action),
        JsonError::TooDeep => t!(
            "editor-json-too-deep",
            action = action,
            depth = JSON_MAX_DEPTH
        ),
    }
}

/// [`App::text_max_scroll_x`] 的结果所依据的条件；条件相同时结果不变。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MaxScrollKey {
    doc: DocumentId,
    revision: u64,
    /// 可见的各段行（行号，左闭右开）。
    segments: Vec<std::ops::Range<usize>>,
    tab_width: usize,
    /// 文字区宽度、左侧留白和单元格宽度（逻辑像素）的位表示。
    width: u32,
    pad: u32,
    cell: u32,
    advance: text::Advance,
    /// 超长行列索引的计数：展开的行的宽度随之变化，见 `Document::long_lines_epoch`。
    epoch: u64,
    /// 内联提示的变化计数：提示改变行宽，见 `Document::inlay_epoch`。
    inlays: u64,
}

/// [`App::text_max_scroll_x`] 缓存行宽的最大行数（行）；超出时清空。
///
/// 只需覆盖近期滚动经过的行，取值远大于一屏的行数。
const LINE_WIDTHS_MAX: usize = 8192;

/// 各行的定点宽度以行号为键，文档、版本、制表位或虚拟宽度变化时更新。
pub(crate) type LineWidths = ((DocumentId, u64, usize, u64), HashMap<usize, usize>);
