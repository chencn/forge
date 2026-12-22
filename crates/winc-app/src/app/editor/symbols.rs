//! 转到文件中的符号（命令「转到符号」，或在快速打开中输入 `@`）。
//!
//! 在快速打开的卡片中列出当前文件的函数、类型、标题等符号，输入内容可筛选。上下移动选中项时，
//! 编辑区预览滚动到该符号；回车跳转到该符号，`Esc` 恢复打开前的滚动位置。
//!
//! 查询为空时列表保持文件中的顺序，符号是完整的树，名字按层级缩进（见 [`SymbolList::indented`]）；
//! 有查询时按匹配度重排，缩进失去意义，改用行尾淡色的上级符号表示归属。
//!
//! 差异中列出光标所在一侧的符号，按该侧的文字和语言提取；预览和跳转都在差异中进行。

use winc_editor::DocumentId;
use winc_editor::symbols::{self, Symbol};
use winc_i18n::t;

use super::*;

/// 当前文档的符号列表，进入 `@` 模式时提取一次。
pub struct SymbolList {
    /// 符号所属的文档。
    id: DocumentId,
    /// 差异中符号所在的一侧（[`LEFT`](winc_editor::diff_view::LEFT) 或右侧）；不是差异时为
    /// `None`。
    side: Option<usize>,
    /// 提取到的符号，按在文件中出现的顺序排列。
    pub items: Vec<Symbol>,
    /// 文档是否为大文件（全文没有读入内存）；为真时不提取符号，`items` 为空。
    pub too_large: bool,
    /// 列表是否按层级缩进各行的名字：查询为空、符号保持文件中的顺序时为真，有查询时为假。
    pub indented: bool,
    /// 打开列表时编辑区的滚动位置：首行（行，从 0 起）和横向偏移（逻辑像素）。
    ///
    /// 未选择符号就离开时据此恢复。
    scroll: (f64, f32),
}

impl App {
    /// 打开符号列表（命令「转到符号」）：在快速打开的卡片中列出当前文档的符号，不需要先打开
    /// 目录。
    ///
    /// 没有打开的文档，或当前标签不显示文本（差异除外）时，在状态栏提示并返回。
    pub(in crate::app) fn open_symbols(&mut self) {
        if !self.active_shows_text() && self.diff_caret_place().is_none() {
            self.flash(t!("editor-no-open-file"));
            return;
        }
        self.finish_name_input();
        self.overlays.picker.places = None;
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
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|d| d.id);
        self.overlays.picker.input.set_text("@");
        self.overlays.picker.input.set_caret(1, false);
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 是否正在列出符号，即快速打开的输入框以 `@` 开头。
    pub(crate) fn picker_lists_symbols(&self) -> bool {
        self.picker_in_text_mode() && self.overlays.picker.input.text().starts_with('@')
    }

    /// 按当前查询刷新符号列表。
    ///
    /// 查询为空时保持符号在文件中的顺序，并选中光标所在的符号，各行按层级缩进；
    /// 否则按名字的匹配度（见 [`input::palette::rate`]）排序，匹配度相同时保持文件中的顺序，
    /// 各行不再缩进。
    pub(in crate::app) fn symbols_refresh(&mut self) {
        self.ask_lsp_symbols();
        let Some(doc) = self.editor.active() else {
            self.overlays.picker.symbols = None;
            self.overlays.picker.hits.clear();
            return;
        };
        let diff = self.diff_caret_place();
        if self
            .overlays
            .picker
            .symbols
            .as_ref()
            .is_none_or(|l| l.id != doc.id)
            && let Some(((side, _), view)) = diff.zip(doc.diff.as_deref())
        {
            let side_text = view.side(side);
            let items = symbols::symbols(&side_text.text, side_text.highlighter.language());
            self.overlays.picker.symbols = Some(SymbolList {
                id: doc.id,
                side: Some(side),
                items,
                too_large: false,
                indented: true,
                scroll: (doc.scroll_line, doc.scroll_x),
            });
        }
        if self
            .overlays
            .picker
            .symbols
            .as_ref()
            .is_none_or(|l| l.id != doc.id)
        {
            let items = self.lsp_symbols(doc).map_or_else(
                || {
                    doc.text().rope().map_or_else(Vec::new, |rope| {
                        symbols::symbols(rope, doc.highlighter.language())
                    })
                },
                <[Symbol]>::to_vec,
            );
            self.overlays.picker.symbols = Some(SymbolList {
                id: doc.id,
                side: None,
                items,
                too_large: doc.is_large(),
                indented: true,
                scroll: (doc.scroll_line, doc.scroll_x),
            });
        }

        let needle =
            input::palette::needle(self.overlays.picker.input.text().trim_start_matches('@'));
        // 查询为空时符号保持文件中的顺序，缩进能读出层级；有查询时按匹配度重排，缩进会显得浮空。
        if let Some(list) = self.overlays.picker.symbols.as_mut() {
            list.indented = needle.is_empty();
        }
        let Some(list) = &self.overlays.picker.symbols else {
            return;
        };

        let caret_line = match diff {
            Some((_, line)) => Some(line),
            None => (self.editor.active()).map(|d| d.text().pos_to_line_col(d.selection.head).0),
        };
        let mut scored: Vec<(u32, usize)> = list
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, s)| {
                let score = if needle.is_empty() {
                    0
                } else {
                    input::palette::rate(&needle, &s.name)?
                };
                Some((score, i))
            })
            .collect();
        scored.sort();
        // 查询为空时选中光标所在的符号，即起始行不晚于光标行的最后一个符号，
        // 使列表打开时就定位在当前位置。
        if needle.is_empty()
            && let Some(caret) = caret_line
        {
            self.overlays.picker.selected = list
                .items
                .iter()
                .rposition(|s| s.line <= caret)
                .unwrap_or(0);
        }
        self.overlays.picker.hits = scored.into_iter().map(|(_, i)| i).collect();
        self.symbols_preview();
    }

    /// 用当前服务器符号替换已经打开的列表，同时保留打开前的滚动位置。
    pub(in crate::app) fn replace_lsp_symbols(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(items) = self.lsp_symbols(doc).map(<[Symbol]>::to_vec) else {
            return;
        };
        if let Some(list) = self
            .overlays
            .picker
            .symbols
            .as_mut()
            .filter(|list| list.id == doc.id)
        {
            list.items = items;
            self.symbols_refresh();
        }
    }

    /// 将编辑区滚动到选中的符号并预览，光标位置不变；该行已经可见时不滚动。
    pub(in crate::app) fn symbols_preview(&mut self) {
        let Some(line) = self.selected_symbol().map(|s| s.line) else {
            return;
        };
        if let Some(side) = self.overlays.picker.symbols.as_ref().and_then(|l| l.side) {
            self.diff_reveal(side, line);
            return;
        }
        self.scroll_to_line(line, 1.0 / 3.0, true);
        self.request_redraw();
    }

    fn selected_symbol(&self) -> Option<&Symbol> {
        let list = self.overlays.picker.symbols.as_ref()?;
        list.items.get(
            *self
                .overlays
                .picker
                .hits
                .get(self.overlays.picker.selected)?,
        )
    }

    /// 跳转到选中的符号并选中其名字，同时关闭面板。
    pub(in crate::app) fn symbols_accept(&mut self) {
        let Some(symbol) = self.selected_symbol().cloned() else {
            return;
        };
        // 先清空 `Picker::symbols`，使关闭面板时 `drop_symbols` 不恢复打开前的滚动位置。
        let side = self
            .overlays
            .picker
            .symbols
            .take()
            .and_then(|list| list.side);
        self.close_picker();
        let len = symbol.name.chars().count();
        match side {
            Some(side) => self.diff_select(side, (symbol.line, symbol.col), len),
            None => self.jump_to(symbol.line, symbol.col, len),
        }
    }

    /// 离开 `@` 模式（关闭面板或删除 `@`）时清理符号列表。
    ///
    /// 未跳转到符号时，编辑区恢复到打开列表时的滚动位置。
    pub(in crate::app) fn drop_symbols(&mut self) {
        let Some(list) = self.overlays.picker.symbols.take() else {
            return;
        };
        if let Some(doc) = self.editor.document_mut(list.id) {
            (doc.scroll_line, doc.scroll_x) = list.scroll;
        }
    }
}
