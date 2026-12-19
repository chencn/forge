//! 表格预览中的查找：在单元格文字里查找，供查找条（`⌘F`）使用。
//!
//! 与文本查找共用查找条的查询与选项（区分大小写、全字、正则），但以单元格为单位计数：一个
//! 单元格里有几处命中都算一处，上一处、下一处按行、列顺序移动。只查找当前显示的行（筛选、
//! 排序之后），与画面上看到的一致。超大的表格按时间片推进，按键时不会长时间阻塞界面。

use std::time::{Duration, Instant};

use cpui_render::Rect;
use winc_editor::{DocumentId, TextSearch};
use winc_preview::table::Sheet;

use crate::app::App;

/// 一次查找所依据的文档、表格与条件；变化时从头查找。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TableSearchKey {
    pub(crate) doc: DocumentId,
    pub(crate) revision: u64,
    /// 表格的 `Arc` 指针地址，区分同一版本的两份结果。
    pub(crate) table: usize,
    pub(crate) sheet: usize,
    /// 可见行映射的变化次数：筛选、排序后结果按新的显示行重新计算。
    pub(crate) generation: u64,
    pub(crate) query: String,
    pub(crate) case_sensitive: bool,
    pub(crate) whole_word: bool,
    pub(crate) regex: bool,
}

/// 表格查找的状态：匹配的单元格、当前一处，以及尚未扫描完的位置。
#[derive(Debug, Default)]
pub(crate) struct TableSearch {
    key: Option<TableSearchKey>,
    /// 按条件编译好的匹配器；查询为空或正则有误时为 `None`。
    matcher: Option<TextSearch>,
    /// 查询无法编译时的错误说明。
    error: Option<String>,
    /// 命中的单元格（显示行号，列号），按行、列升序。
    matches: Vec<(usize, usize)>,
    /// 当前命中在 `matches` 中的下标。
    current: Option<usize>,
    /// 下一次扫描开始的位置（显示行号，列号）；扫完时为 `None`。
    resume: Option<(usize, usize)>,
    /// 条件变化后还没有开始扫描：第一次只用 `FIRST_SLICE`。
    fresh: bool,
    /// 本帧已经扫描过一次。
    scanned: bool,
    /// 本帧只处理变化，不续查（见 [`TableSearch::begin_frame`]）。
    holding: bool,
    /// 扫描尚未完成时等待执行的跳转：（起点，是否反向）。
    pending: Option<((usize, usize), bool)>,
    /// 命中数是否已达到保存上限：计数是下限，不再继续扫描。
    capped: bool,
}

impl TableSearch {
    /// 命中的单元格（显示行号，列号）。
    pub(crate) fn matches(&self) -> &[(usize, usize)] {
        &self.matches
    }

    /// 当前命中的单元格。
    pub(crate) fn current_match(&self) -> Option<(usize, usize)> {
        self.current.map(|i| self.matches[i])
    }

    /// 当前命中在全部命中中的序号（从 0 起）。
    pub(crate) fn current_index(&self) -> Option<usize> {
        self.current
    }

    /// 命中总数。
    pub(crate) fn total(&self) -> usize {
        self.matches.len()
    }

    /// 查询的错误说明（正则语法错误）。
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// 是否已经扫描完当前表格。
    pub(crate) fn is_complete(&self) -> bool {
        self.resume.is_none()
    }

    /// 是否有等待执行的跳转。
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// 命中数是否已达到保存上限，此时计数是下限。
    pub(crate) fn exceeds_limit(&self) -> bool {
        self.capped
    }

    /// 结果是否属于文档 `doc` 的第 `sheet` 张工作表。
    pub(crate) fn is_for(&self, doc: DocumentId, sheet: usize) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| key.doc == doc && key.sheet == sheet)
    }

    /// 清空查找结果并释放匹配列表与编译好的匹配器。
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    /// 记录等待执行的跳转：扫描还没找到 `pos` 之后（或之前）的命中。
    pub(crate) fn set_pending(&mut self, pos: (usize, usize), backwards: bool) {
        self.pending = Some((pos, backwards));
    }

    /// 开始绘制一帧前的查找，须与 [`TableSearch::end_frame`] 成对调用。
    ///
    /// 上一帧之后已经查过（按键时的查找）时，本帧只处理条件的变化，不续查：一次按键到出帧
    /// 只占一个时间片。
    pub(crate) fn begin_frame(&mut self) {
        self.holding = std::mem::take(&mut self.scanned);
    }

    /// 结束绘制一帧前的查找。
    pub(crate) fn end_frame(&mut self) {
        self.holding = false;
        self.scanned = false;
    }

    /// 按 `key` 的条件查找，最多耗时 `slice`；条件变化时从头查找。
    pub(crate) fn update(
        &mut self,
        key: TableSearchKey,
        sheet: &Sheet,
        visible: Option<&[usize]>,
        slice: Duration,
    ) {
        if self.key.as_ref() != Some(&key) {
            self.reset(key);
        }
        self.scan(sheet, visible, slice);
    }

    /// 条件变化：重新编译匹配器、清空结果，下次扫描从头开始。
    fn reset(&mut self, key: TableSearchKey) {
        self.matcher = None;
        self.error = None;
        if !key.query.is_empty() {
            match TextSearch::new(&key.query, key.case_sensitive, key.whole_word, key.regex) {
                Ok(matcher) => self.matcher = Some(matcher),
                Err(error) => self.error = Some(error),
            }
        }
        self.matches.clear();
        self.current = None;
        self.pending = None;
        self.capped = false;
        self.fresh = true;
        self.resume = self.matcher.is_some().then_some((0, 0));
        self.key = Some(key);
    }

    /// 从断点起扫描一个时间片，命中的单元格追加到 `matches`。
    fn scan(&mut self, sheet: &Sheet, visible: Option<&[usize]>, slice: Duration) {
        if self.holding && !self.fresh {
            return;
        }
        let slice = if std::mem::take(&mut self.fresh) {
            winc_editor::FIRST_SEARCH_SLICE
        } else {
            slice
        };
        let Some((mut row, mut column)) = self.resume else {
            return;
        };
        let Some(matcher) = self.matcher.as_ref() else {
            self.resume = None;
            self.scanned = true;
            return;
        };
        let rows = visible.map_or(sheet.row_count(), <[usize]>::len);
        let started = Instant::now();
        let mut cells = 0usize;
        while row < rows {
            let raw = visible.map_or(row, |rows| rows[row]);
            while column < sheet.columns {
                cells += 1;
                if cells.is_multiple_of(CLOCK_CELLS) && started.elapsed() >= slice {
                    self.resume = Some((row, column));
                    self.scanned = true;
                    return;
                }
                let text = sheet.cell(raw, column);
                if !text.is_empty() && matcher.is_match(text) {
                    // 命中太多时只留前一批：计数是下限，导航在其中绕回，不再继续扫描。
                    if self.matches.len() >= winc_editor::MAX_MATCHES {
                        self.capped = true;
                        self.resume = None;
                        self.scanned = true;
                        return;
                    }
                    self.matches.push((row, column));
                }
                column += 1;
            }
            row += 1;
            column = 0;
        }
        self.resume = None;
        self.scanned = true;
    }

    /// 返回从 `pos` 起的下一处命中（`backwards` 时是上一处）并设为当前命中；到一端后绕回。
    ///
    /// 扫描尚未完成，且已经找到的命中里没有下一处时返回 `None`，由调用方记下等待的跳转，
    /// 扫描推进后再试。
    pub(crate) fn next_from(&mut self, pos: (usize, usize), backwards: bool) -> Option<usize> {
        let len = self.matches.len();
        if len == 0 {
            return None;
        }
        let complete = self.is_complete();
        // 当前命中正好是选区所在的格时，上一处、下一处都要离开这一格。
        let skip = self.current_match() == Some(pos);
        let index = if backwards {
            // 反向查找总是找严格在选区之前的命中：选中的格里有一处命中时反向要跳过它。
            let before = self.matches.partition_point(|&cell| cell < pos);
            if before > 0 {
                before - 1
            } else if complete {
                len - 1
            } else {
                return None;
            }
        } else {
            let at = if skip {
                self.matches.partition_point(|&cell| cell <= pos)
            } else {
                self.matches.partition_point(|&cell| cell < pos)
            };
            if at < len {
                at
            } else if complete {
                0
            } else {
                return None;
            }
        };
        self.current = Some(index);
        Some(index)
    }

    /// 扫描推进后执行等待的跳转：找到下一处时返回它在 `matches` 中的下标。
    ///
    /// 扫描已经完成仍没有命中时放弃这次跳转。
    pub(crate) fn resolve_pending(&mut self) -> Option<usize> {
        let (pos, backwards) = self.pending?;
        let found = self.next_from(pos, backwards);
        if found.is_some() || self.is_complete() {
            self.pending = None;
        }
        found
    }
}

/// 扫描时检查一次时钟之间处理的单元格数。
const CLOCK_CELLS: usize = 4096;

impl App {
    /// 当前标签显示着表格，并且查找应作用于表格：只看表格，或分栏时最近一次点在表格上。
    pub(crate) fn table_find_subject(&self) -> bool {
        self.editor.active().is_some_and(|doc| {
            doc.table
                .as_deref()
                .is_some_and(|view| view.table().is_some())
                && (!doc.shows_text() || self.preview.table_layout.focused)
        })
    }

    /// 查找条正开着，并且查找作用于表格。
    pub(crate) fn table_find_active(&self) -> bool {
        self.bars.find.open && self.table_find_subject()
    }

    /// 表格查找是否还要继续推进：查找条开着但没扫完，或等着跳到尚未找到的下一处。
    pub(crate) fn table_find_scanning(&self) -> bool {
        self.table_find_subject()
            && (self.preview.table_search.has_pending()
                || (self.bars.find.open && !self.preview.table_search.is_complete()))
    }

    /// 当前表格中选中的单元格（显示行号，列号）。
    fn table_find_cell(&self) -> Option<(usize, usize)> {
        let view = self.editor.active()?.table.as_deref()?;
        view.table().map(|_| view.selection.1)
    }

    /// 用查找条当前的条件推进表格查找，最多耗时 `slice`。
    fn update_table_search(&mut self, slice: Duration) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(view) = doc.table.as_deref() else {
            return;
        };
        let Some(table) = view.table() else {
            return;
        };
        if view.sheet >= table.sheets.len() {
            return;
        }
        let key = TableSearchKey {
            doc: doc.id,
            revision: view.revision,
            table: std::sync::Arc::as_ptr(table) as usize,
            sheet: view.sheet,
            generation: view.generation,
            query: self.bars.search.query.clone(),
            case_sensitive: self.bars.search.case_sensitive,
            whole_word: self.bars.search.whole_word,
            regex: self.bars.search.regex,
        };
        self.preview.table_search.update(
            key,
            &table.sheets[view.sheet],
            view.visible_rows.as_deref(),
            slice,
        );
    }

    /// 表格查找的上一处（`backwards`）、下一处命中。
    pub(crate) fn table_find_step(&mut self, backwards: bool) {
        self.update_table_search(winc_editor::SEARCH_SLICE);
        let Some(pos) = self.table_find_cell() else {
            return;
        };
        match self.preview.table_search.next_from(pos, backwards) {
            Some(index) => self.reveal_table_match(index),
            None if !self.preview.table_search.is_complete() => {
                self.preview.table_search.set_pending(pos, backwards);
            }
            None => {}
        }
        self.request_redraw();
    }

    /// 每帧绘制之前推进表格查找，并执行扫描期间等待的跳转。
    pub(crate) fn advance_table_search(&mut self) {
        // 文本查找中的等待跳转属于之前的文档，换到表格后丢弃。
        self.bars.find.pending_jump = None;
        // 表格只读：从文本标签切换过来时收起替换行。
        if self.bars.find.replace_open {
            self.bars.find.replace_open = false;
            if self.focus == crate::app::Focus::Replace {
                self.set_focus(crate::app::Focus::Search);
            }
            self.relayout();
        }
        let active_doc = self.editor.active().map(|doc| doc.id);
        let doc_changed = self.preview.table_search.key.as_ref().map(|k| k.doc) != active_doc;
        self.update_table_search(winc_editor::SEARCH_SLICE);
        if let Some(index) = self.preview.table_search.resolve_pending() {
            self.reveal_table_match(index);
            self.request_redraw();
            return;
        }
        // 查找条开着切到刚加载好的表格标签时，自动跳到第一处命中；同表筛选/排序时不强行跳走。
        if doc_changed
            && !self.bars.search.query.is_empty()
            && !self.preview.table_search.has_pending()
            && self.preview.table_search.current_index().is_none()
        {
            if !self.preview.table_search.matches().is_empty() {
                self.reveal_table_match(0);
                self.request_redraw();
            } else if !self.preview.table_search.is_complete() {
                self.preview.table_search.set_pending((0, 0), false);
            }
        }
    }

    /// 选中第 `index` 处命中的单元格，滚动到完整可见。
    fn reveal_table_match(&mut self, index: usize) {
        let Some(&cell) = self.preview.table_search.matches().get(index) else {
            return;
        };
        self.preview.table_search.current = Some(index);
        self.set_table_selection(cell, cell, true);
        self.clear_table_match_of_bar(cell);
    }

    /// 命中的格被右上角的查找条遮住时，把表格再往下滚一点，让整格露出来。
    fn clear_table_match_of_bar(&mut self, (row, column): (usize, usize)) {
        let bar = self.layout.search;
        let layout = &self.preview.table_layout;
        if bar.h <= 0.0 || layout.row_h <= 0.0 {
            return;
        }
        let (Some(&left), Some(&right)) = (layout.edges.get(column), layout.edges.get(column + 1))
        else {
            return;
        };
        let (Some(view), body) = (
            self.editor.active().and_then(|doc| doc.table.as_deref()),
            layout.body,
        ) else {
            return;
        };
        let cell = Rect::new(
            body.x + left - view.scroll.0,
            body.y + (row as f64 * f64::from(layout.row_h) - view.scroll.1) as f32,
            right - left,
            layout.row_h,
        );
        if cell.right() <= bar.x || cell.y >= bar.bottom() || cell.bottom() <= bar.y {
            return;
        }
        // 减小 `scroll.1` 让命中格往下移出右上角查找条的遮挡范围。
        let push = (bar.bottom() - cell.y).max(0.0);
        if let Some(view) = self
            .editor
            .active_mut()
            .and_then(|doc| doc.table.as_deref_mut())
        {
            view.scroll.1 = (view.scroll.1 - f64::from(push)).max(0.0);
        }
        self.request_redraw();
    }

    /// 当前单元格的文字，用作查找内容的预填；单元格为空或文字过长时返回 `None`。
    pub(crate) fn table_search_seed(&self) -> Option<String> {
        let view = self.editor.active()?.table.as_deref()?;
        let table = view.table()?;
        let sheet = table.sheets.get(view.sheet)?;
        let (row, column) = view.selection.1;
        let text = sheet.cell(view.sheet_row(row), column).trim();
        (!text.is_empty() && !text.contains(['\n', '\r']) && text.chars().count() < 200)
            .then(|| text.to_owned())
    }
}

#[cfg(test)]
mod tests;
