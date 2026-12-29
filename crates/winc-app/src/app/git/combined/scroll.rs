//! 合并差异的横向滚动：各段共用一个横向位置，范围按最宽的一段，滚动条位于正文底部。

use super::*;
use crate::app::diff::{DiffHScroll, DiffLayout};

impl App {
    /// 按各段的文字区宽度和当前字体断行，返回断行是否改变，滚动位置由调用方恢复。
    pub(super) fn sync_combined_wrap(&mut self) -> bool {
        if self.editor_covered() {
            return false;
        }
        let wrap = self.config.word_wrap == Some(true);
        let tab_width = self.editor.active_tab_width();
        let (body, cell) = (self.combined_parts().body, self.metrics.cell);
        let controls = self.render_control_characters();
        let line_numbers = self.line_numbers_shown();
        let share = self.diff.split_share;
        let status = self.git.status.as_ref();
        let staging = self.git.commit.staging();
        let Some(tab) = self.git.combined.as_mut() else {
            return false;
        };
        let mut changed = false;
        for section in &mut tab.sections {
            let Body::Ready(view) = &mut section.body else {
                continue;
            };
            view.set_render_controls(controls);
            changed |= view.cell_rule(tab_width).advance != self.metrics.advance;
            view.set_advance(self.metrics.advance);
            let layout = DiffLayout::for_view(cell, share, line_numbers, view, status, staging);
            let parts = diff_parts(body, view, layout);
            let cols = parts.wrap_columns(cell);
            changed |= view.set_wrap(wrap.then_some((cols, tab_width)));
        }
        changed
    }

    /// 返回合并差异标签的横向滚动范围和轨道；当前文档不是该标签或没有差异时返回 `None`。
    ///
    /// 换进某一段处理时（见 [`App::with_combined_section`]）范围仍取各段中最宽的，其中的滚动
    /// 限位不会使共用的横向位置缩回该段的宽度。
    pub(crate) fn combined_hscroll(&self) -> Option<DiffHScroll> {
        let tab = self.combined_tab()?;
        let doc = self.editor.active().filter(|doc| doc.id == tab.doc)?;
        // 差异的布局以含标题栏的区域计算；换进某一段时编辑区已是这样的区域。
        let area = if tab.inside.is_some() {
            self.layout.editor
        } else {
            let body = self.combined_parts().body;
            Rect::new(body.x, body.y - DIFF_HEADER, body.w, body.h + DIFF_HEADER)
        };
        let cell = self.metrics.cell;
        let tab_width = self.editor.active_tab_width();
        let sections = tab.sections.iter().filter(|section| !section.folded);
        let ready = sections.filter_map(|section| match &section.body {
            Body::Ready(view) => Some(view),
            _ => None,
        });
        ready
            .chain(doc.diff.as_ref())
            .map(|view| {
                let parts = self.diff_parts_in(area, view);
                DiffHScroll::of(&parts, view, cell, tab_width)
            })
            .max_by(|a, b| a.max.total_cmp(&b.max))
    }
}
