//! 合并差异视图的文件选区和按文件跳转。

use super::*;

impl CombinedTab {
    /// 把按键交给选中的段，清掉上一段的选区和光标。
    pub(super) fn select_section(&mut self, index: usize) {
        if self.current == Some(index) || index >= self.sections.len() {
            return;
        }
        if let Some(previous) = self.current.replace(index)
            && let Body::Ready(view) = &mut self.sections[previous].body
        {
            view.read_selection = None;
            view.editing = None;
        }
    }
}

impl App {
    /// 鼠标在 `(x, y)` 下面的那一段成为当前段（见 [`Self::combined_pointer_section`]），之后
    /// 按键、编辑的命令交给它。不在某一段的差异正文上时不变。
    pub(in crate::app) fn select_combined_section_at(&mut self, x: f32, y: f32) {
        let Some(i) = self.combined_pointer_section(x, y) else {
            return;
        };
        if let Some(tab) = self.git.combined.as_mut() {
            tab.select_section(i);
        }
    }

    /// 正在按着鼠标拖选的合并差异段：所在的区域、差异，以及整页还能否上下滚动。
    pub(in crate::app) fn combined_drag_diff_view(&self) -> Option<crate::app::diff::DragView<'_>> {
        if !self.combined_active() {
            return None;
        }
        let tab = self.combined_tab()?;
        let i = tab.pressed?;
        let (area, pos, _) = self.combined_section_frame(i)?;
        let Body::Ready(view) = &tab.sections.get(i)?.body else {
            return None;
        };
        let page_scroll = self.combined_scroll();
        let page_max = self.max_scroll_line();
        let section_max = crate::layout::editor_max_scroll(
            view.scroll_rows(),
            (area.h - crate::app::diff::diff_top(view)).max(0.0),
            self.fonts.line_height,
        );
        Some(crate::app::diff::DragView {
            area,
            view,
            up: pos > 0.0 && page_scroll > 0.0,
            down: pos < section_max && page_scroll < page_max,
            scroll_x: self.editor.active()?.scroll_x,
        })
    }

    /// 指定标签里选中的文件。打开其他标签或滚动视口不会更改这个选区。
    pub(in crate::app) fn combined_current_path(&self, document: DocumentId) -> Option<&Path> {
        let tab = self.combined_tab().filter(|tab| tab.doc == document)?;
        Some(tab.sections.get(tab.current?)?.path.as_path())
    }

    /// 滚到 `path` 那一段（比较 `kind` 的那一段，没有时取这个文件的第一段），段头在视口顶边。
    pub(in crate::app) fn combined_reveal_file(&mut self, path: &Path, kind: DiffKind) {
        let Some(tab) = self.git.combined.as_mut() else {
            return;
        };
        let sections = &tab.sections;
        let found = (sections
            .iter()
            .position(|s| s.path == path && s.kind == kind))
        .or_else(|| sections.iter().position(|s| s.path == path));
        if let Some(i) = found {
            tab.select_section(i);
            let head = self.combined_heads()[i];
            self.set_combined_scroll(head);
        }
    }

    /// 跳到下一个（`forward`）或上一个文件的段头。
    pub(in crate::app) fn step_combined_file(&mut self, forward: bool) {
        let scroll = self.combined_scroll();
        let heads = self.combined_heads();
        // 多个文件同处一屏时，段头可能滚不到顶边，仍从当前段继续。手动滚出当前段后，
        // 从视口顶边找上一段或下一段。
        let bottom = scroll + f64::from(self.combined_parts().body.h / self.fonts.line_height);
        let current = self
            .combined_tab()
            .and_then(|tab| tab.current)
            .filter(|&i| heads[i] < bottom && heads.get(i + 1).is_none_or(|&next| scroll < next));
        let target = match (current, forward) {
            (Some(i), true) => (i + 1 < heads.len()).then_some(i + 1),
            (Some(i), false) => i.checked_sub(1),
            (None, true) => heads.iter().position(|&s| s > scroll + 0.01),
            (None, false) => heads.iter().rposition(|&s| s < scroll - 0.01),
        };
        if let (Some(i), Some(tab)) = (target, self.git.combined.as_mut()) {
            tab.select_section(i);
            self.set_combined_scroll(heads[i]);
            self.glide_scroll(scroll);
        }
    }
}
