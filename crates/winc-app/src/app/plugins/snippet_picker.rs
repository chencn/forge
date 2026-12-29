//! 在快速打开面板中查询并插入当前语言的代码片段。

use super::*;
use crate::app::input::palette::{needle, rate};

impl App {
    pub(in crate::app) fn open_snippet_picker(&mut self) {
        self.dismiss_lsp_completion();
        if self.overlays.picker.open {
            self.close_picker();
        }
        self.finish_name_input();
        let doc = self.editor.active().map(|doc| doc.id);
        let picker = &mut self.overlays.picker;
        picker.log_choices = None;
        picker.tab_windows = None;
        picker.mode = crate::app::workspace::picker::PickerMode::Snippets;
        picker.open = true;
        picker.doc = doc;
        picker.input.set_text("");
        picker.selected = 0;
        picker.scroll = 0.0;
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    pub(in crate::app) fn snippet_picker_refresh(&mut self) {
        let query = needle(self.overlays.picker.input.text());
        let mut hits: Vec<_> = self
            .language_snippets()
            .enumerate()
            .filter_map(|(index, snippet)| {
                let score = if query.is_empty() {
                    Some(0)
                } else {
                    [
                        snippet.name.as_str(),
                        &snippet.prefix_label,
                        &snippet.description,
                        snippet.source(),
                    ]
                    .into_iter()
                    .filter_map(|text| rate(&query, text))
                    .min()
                };
                score.map(|score| (score, index))
            })
            .collect();
        hits.sort_unstable();
        self.overlays.picker.hits = hits.into_iter().map(|(_, index)| index).collect();
        self.overlays.picker.selected = self
            .overlays
            .picker
            .selected
            .min(self.overlays.picker.hits.len().saturating_sub(1));
    }

    pub(in crate::app) fn snippet_picker_accept(&mut self) {
        let picker = &self.overlays.picker;
        let Some(snippet) = picker
            .hits
            .get(picker.selected)
            .and_then(|&index| self.snippet_picker_entry(index))
            .cloned()
        else {
            return;
        };
        self.close_picker();
        self.insert_parsed_snippet(snippet.body(), None, Vec::new());
    }

    /// 选择器中按左右键：分支、位置选择器展开、收起目录或打开操作菜单，片段选择器按右键打开
    /// 选中片段的菜单。返回是否处理了按键。
    pub(in crate::app) fn picker_side(&mut self, right: bool) -> bool {
        self.branch_picker_side(right)
            || self.location_picker_side(right)
            || (right && self.open_snippet_picker_menu())
    }

    /// 片段选择器的光标在输入框末尾且没有选区时，为选中的片段打开菜单。返回是否打开了菜单。
    fn open_snippet_picker_menu(&mut self) -> bool {
        let picker = &self.overlays.picker;
        let input = &picker.input;
        if !picker.snippets() || input.caret() != input.text().len() || input.selected_text() != ""
        {
            return false;
        }
        let selected = picker.selected;
        let Some(entry) = (picker.hits.get(selected))
            .and_then(|&index| self.snippet_picker_entry(index))
            .cloned()
        else {
            return false;
        };
        let parts = crate::app::workspace::picker::picker_parts(self, self.layout.picker);
        let rect = parts.row(selected, self.overlays.picker.scroll);
        self.open_context_menu(
            MenuTarget::Snippet(entry),
            (rect.right() - 14.0, rect.bottom()),
        );
        true
    }
}
