//! 表格预览的列筛选与排序弹窗的状态与交互处理。

use cpui_render::Rect;
use winc_editor::DocumentId;
use winc_preview::table::{SheetFilter, SortOrder, contains_ignore_case, unique_values};
use winit::keyboard::{Key, NamedKey};

use crate::app::App;

/// 列筛选与排序弹窗的状态与当帧命中矩形。
#[derive(Debug)]
pub(crate) struct TableFilterPopover {
    /// 所属文档与工作表。
    pub(crate) doc: DocumentId,
    pub(crate) sheet: usize,
    /// 当前打开筛选弹窗的列号（从 0 起）。
    pub(crate) column: usize,
    /// 搜索框文字（同步写入该列的 `ColumnFilter::keyword`）。
    pub(crate) search: String,
    /// 本列候选唯一值列表 `(单元格文字, 出现行数)`。
    pub(crate) items: Vec<(String, usize)>,
    /// 唯一值列表是否因超出上限而截断。
    pub(crate) truncated: bool,
    /// 候选列表的纵向滚动距离（逻辑像素）。
    pub(crate) scroll: f32,
    /// 以下命中矩形由绘制阶段每帧写入。
    pub(crate) rect: Rect,
    pub(crate) sort_asc: Rect,
    pub(crate) sort_desc: Rect,
    pub(crate) search_rect: Rect,
    pub(crate) toggle_all_rect: Rect,
    pub(crate) reset_rect: Rect,
    pub(crate) list_rect: Rect,
    pub(crate) list_max_scroll: f32,
    /// 当前可见的复选框行 `(行矩形, 在 items 中的下标)`。
    pub(crate) item_rects: Vec<(Rect, usize)>,
}

impl TableFilterPopover {
    /// 返回符合当前搜索关键字的 `items` 下标列表。
    pub(crate) fn filtered_indices(&self) -> Vec<usize> {
        if self.search.is_empty() {
            return (0..self.items.len()).collect();
        }
        let kw = self.search.to_lowercase();
        self.items
            .iter()
            .enumerate()
            .filter_map(|(i, (val, _))| contains_ignore_case(val, &kw).then_some(i))
            .collect()
    }
}

impl App {
    /// 打开或切换第 `column` 列的筛选与排序弹窗。
    pub(crate) fn toggle_table_filter(&mut self, column: usize) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let doc_id = doc.id;
        let Some(view) = doc.table.as_deref() else {
            return;
        };
        let sheet_index = view.sheet;
        if self
            .preview
            .table_layout
            .filter_popover
            .as_ref()
            .is_some_and(|p| p.doc == doc_id && p.sheet == sheet_index && p.column == column)
        {
            self.close_table_filter();
            return;
        }
        let Some(table) = view.table() else {
            return;
        };
        let Some(sheet) = table.sheets.get(sheet_index) else {
            return;
        };
        if column >= sheet.columns {
            return;
        }
        let empty = SheetFilter::default();
        let filter = view.active_filter().unwrap_or(&empty);
        let unique = unique_values(sheet, column, filter);
        let search = filter
            .columns
            .get(&column)
            .map(|c| c.keyword.clone())
            .unwrap_or_default();
        self.preview.table_layout.filter_popover = Some(TableFilterPopover {
            doc: doc_id,
            sheet: sheet_index,
            column,
            search,
            items: unique.items,
            truncated: unique.truncated,
            scroll: 0.0,
            rect: Rect::default(),
            sort_asc: Rect::default(),
            sort_desc: Rect::default(),
            search_rect: Rect::default(),
            toggle_all_rect: Rect::default(),
            reset_rect: Rect::default(),
            list_rect: Rect::default(),
            list_max_scroll: 0.0,
            item_rects: Vec::new(),
        });
        self.request_redraw();
    }

    /// 关闭列筛选弹窗。
    pub(crate) fn close_table_filter(&mut self) {
        if self.preview.table_layout.filter_popover.take().is_some() {
            self.request_redraw();
        }
    }

    /// 清除当前工作表的全部筛选与排序。
    pub(crate) fn clear_table_filters(&mut self) {
        self.preview.table_layout.filter_popover = None;
        let Some(view) = self.active_table_mut() else {
            return;
        };
        let sheet = view.sheet;
        view.filters.remove(&sheet);
        view.rebuild_visible_rows();
        view.scroll.1 = 0.0;
        self.request_redraw();
    }

    /// 当前活动文档与工作表是否正打开着列筛选弹窗。
    pub(crate) fn table_filter_open(&self) -> bool {
        let Some(popover) = self.preview.table_layout.filter_popover.as_ref() else {
            return false;
        };
        self.editor.active().is_some_and(|doc| {
            doc.id == popover.doc
                && doc
                    .table
                    .as_deref()
                    .is_some_and(|view| view.sheet == popover.sheet)
        })
    }

    /// 列筛选弹窗是否接收按键和输入法的文字：弹窗打开，并且没有被设置、对话框、快速打开、菜单
    /// 或标签页切换列表盖住。
    pub(crate) fn table_filter_takes_input(&self) -> bool {
        self.preview.table_layout.filter_popover.is_some()
            && !self.settings.open
            && !self.overlays.has_dialog()
            && !self.overlays.picker.open
            && !self.search_dialog.open
            && !self.modal_open()
            && self.tab_switch.list.is_none()
    }

    /// 返回当前活动文档与工作表上打开的筛选弹窗列号；若弹窗已过期（切换了标签或工作表），
    /// 自动关闭并返回 `None`。
    fn active_table_filter_column(&mut self) -> Option<usize> {
        if self.table_filter_open() {
            self.preview
                .table_layout
                .filter_popover
                .as_ref()
                .map(|p| p.column)
        } else {
            self.preview.table_layout.filter_popover = None;
            None
        }
    }

    /// 处理列筛选弹窗打开时的左键按下：点在弹窗内返回 `true`（已消费），点在弹窗外关闭弹窗。
    pub(crate) fn press_table_filter(&mut self, x: f32, y: f32) -> bool {
        let Some(col) = self.active_table_filter_column() else {
            return false;
        };
        let Some(popover) = self.preview.table_layout.filter_popover.as_ref() else {
            return false;
        };
        if !popover.rect.contains(x, y) {
            let same_trigger = self
                .preview
                .table_layout
                .header_filters
                .iter()
                .any(|&(c, r)| c == col && r.contains(x, y));
            self.close_table_filter();
            return same_trigger;
        }
        if popover.sort_asc.contains(x, y) {
            self.apply_table_filter(|f| f.toggle_sort(col, SortOrder::Ascending));
            return true;
        }
        if popover.sort_desc.contains(x, y) {
            self.apply_table_filter(|f| f.toggle_sort(col, SortOrder::Descending));
            return true;
        }
        if popover.toggle_all_rect.contains(x, y) {
            let all_checked = self
                .editor
                .active()
                .and_then(|d| d.table.as_deref())
                .and_then(|v| v.active_filter())
                .and_then(|f| f.columns.get(&col))
                .is_none_or(|cf| popover.items.iter().all(|(v, _)| cf.is_selected(v)));
            self.apply_table_filter(|f| {
                let entry = f.columns.entry(col).or_default();
                if all_checked {
                    entry.clear_all();
                } else {
                    entry.select_all();
                }
            });
            return true;
        }
        if popover.reset_rect.contains(x, y) {
            if let Some(p) = self.preview.table_layout.filter_popover.as_mut() {
                p.search.clear();
                p.scroll = 0.0;
            }
            self.apply_table_filter(|f| f.clear_column(col));
            return true;
        }
        if let Some(&(_, idx)) = popover.item_rects.iter().find(|(r, _)| r.contains(x, y))
            && let Some((value, _)) = popover.items.get(idx).cloned()
        {
            self.apply_table_filter(|f| {
                f.columns.entry(col).or_default().toggle_value(&value);
            });
            return true;
        }
        // 点在弹窗空白或搜索框区域：保持弹窗打开并消费点击。
        true
    }

    /// 处理输入法提交到列筛选搜索框的文字；未打开弹窗时返回 `false`。
    pub(crate) fn table_filter_commit(&mut self, text: &str) -> bool {
        let Some(col) = self.active_table_filter_column() else {
            return false;
        };
        self.append_table_filter_search(col, text);
        true
    }

    /// 右键点击表格列名行时打开对应列的筛选与排序弹窗；未命中列名行时返回 `false`。
    pub(crate) fn right_click_table_header(&mut self, x: f32, y: f32) -> bool {
        if !self.table_at(x, y) {
            return false;
        }
        let Some(scroll) = self
            .editor
            .active()
            .and_then(|d| d.table.as_deref())
            .map(|v| v.scroll)
        else {
            return false;
        };
        if let Some(super::TableHit::Column(col)) =
            self.preview.table_layout.hit(x, y, scroll, false)
        {
            self.toggle_table_filter(col);
            return true;
        }
        false
    }

    /// 处理列筛选弹窗打开时的键盘事件，返回是否已消费。
    pub(crate) fn table_filter_key(&mut self, key: &Key, cmd: bool) -> bool {
        let Some(col) = self.active_table_filter_column() else {
            return false;
        };
        match key {
            Key::Named(NamedKey::Escape | NamedKey::Enter) => {
                self.close_table_filter();
                true
            }
            Key::Named(NamedKey::Backspace) => {
                let changed = self
                    .preview
                    .table_layout
                    .filter_popover
                    .as_mut()
                    .is_some_and(|p| {
                        let edited = if cmd {
                            let had = !p.search.is_empty();
                            p.search.clear();
                            had
                        } else {
                            p.search.pop().is_some()
                        };
                        if edited {
                            p.scroll = 0.0;
                        }
                        edited
                    });
                if changed {
                    self.sync_table_filter_keyword(col);
                }
                true
            }
            Key::Character(s) if cmd && s.eq_ignore_ascii_case("v") => {
                if let Some(text) = self.clipboard_text() {
                    self.append_table_filter_search(col, &text);
                }
                true
            }
            Key::Character(s) if !cmd && !s.chars().any(char::is_control) => {
                self.append_table_filter_search(col, s);
                true
            }
            Key::Named(NamedKey::Space) if !cmd => {
                self.append_table_filter_search(col, " ");
                true
            }
            // 弹窗打开时拦截导航键，避免背后表格选区随按键移动。
            Key::Named(
                NamedKey::ArrowUp
                | NamedKey::ArrowDown
                | NamedKey::ArrowLeft
                | NamedKey::ArrowRight
                | NamedKey::Tab
                | NamedKey::Home
                | NamedKey::End
                | NamedKey::PageUp
                | NamedKey::PageDown,
            ) => true,
            _ => false,
        }
    }

    /// 向筛选搜索框追加首行非空文本，重置列表滚动并同步列筛选条件。
    fn append_table_filter_search(&mut self, col: usize, text: &str) {
        let first_line = text.lines().next().unwrap_or("");
        if first_line.is_empty() {
            return;
        }
        if let Some(p) = self.preview.table_layout.filter_popover.as_mut() {
            p.search.push_str(first_line);
            p.scroll = 0.0;
        }
        self.sync_table_filter_keyword(col);
    }

    /// 将弹窗中的搜索关键字同步到当前列的 `ColumnFilter` 并重建可见行。
    fn sync_table_filter_keyword(&mut self, col: usize) {
        let keyword = self
            .preview
            .table_layout
            .filter_popover
            .as_ref()
            .map(|p| p.search.clone())
            .unwrap_or_default();
        self.apply_table_filter(|f| {
            f.columns.entry(col).or_default().keyword = keyword;
        });
    }

    /// 修改当前工作表的筛选与排序条件并重建可见行映射。
    fn apply_table_filter(&mut self, mutate: impl FnOnce(&mut SheetFilter)) {
        let Some(view) = self.active_table_mut() else {
            return;
        };
        let sheet = view.sheet;
        let filter = view.filters.entry(sheet).or_default();
        mutate(filter);
        filter.prune();
        if !filter.is_active() {
            view.filters.remove(&sheet);
        }
        view.rebuild_visible_rows();
        view.scroll.1 = 0.0;
        self.request_redraw();
    }
}
