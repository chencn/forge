//! 差异标题栏上的「打开文件」：在编辑区打开差异对应的工作区文件，停在差异中正在看的那一行。

use super::*;

impl App {
    /// 当前差异或选中的合并差异段所对应的文件。
    pub(in crate::app) fn diff_source_path(&self) -> Option<&Path> {
        let doc = self.editor.active()?;
        match doc.diff.as_deref() {
            Some(view) => {
                let side = view
                    .editing
                    .or_else(|| view.read_caret().map(|(side, _)| side));
                view.editable_path(side.unwrap_or(RIGHT))
                    .or_else(|| view.file_path())
            }
            None => self.combined_current_path(doc.id),
        }
    }

    /// 打开当前差异或选中的合并差异段对应的工作区文件。
    pub(in crate::app) fn open_diff_file(&mut self) {
        if self.combined_active() {
            if let Some(section) = self.combined_tab().and_then(|tab| tab.current) {
                self.open_combined_file(section);
            }
            return;
        }
        if let Some(path) = self.diff_source_path().map(Path::to_path_buf) {
            self.open_diff_source(&path, self.diff_spot());
        }
    }

    /// 打开工作区文件，定位到差异中的查看位置。
    ///
    /// 有对应光标时沿用行列，否则定位到该侧视口内第一行可见文本。历史快照按右侧行号定位。
    pub(in crate::app) fn open_diff_source(
        &mut self,
        path: &Path,
        spot: Option<(usize, usize, f32)>,
    ) {
        if !self.may_be_file(path) {
            self.flash(t!("git-commit-open-deleted"));
            return;
        }
        let Some((line, col, at)) = spot else {
            self.open_path(path);
            return;
        };
        self.open_path_then(path, move |app| {
            let Some(doc) = app.editor.active() else {
                return;
            };
            let text = doc.text();
            let line = line.min(text.line_count().saturating_sub(1));
            let col = col.min(text.line_content(line).slice().len_chars());
            let pos = text.line_col_to_pos(line, col);
            app.scroll_to_line(line, at, false);
            app.select(pos, pos);
        });
    }

    /// 当前文件侧正在看的位置：（行，列，行在屏幕上的相对高度）。
    pub(in crate::app) fn diff_spot(&self) -> Option<(usize, usize, f32)> {
        let index = self.editor.active?;
        let view = self.editor.documents[index].diff.as_deref()?;
        if view.image.is_some() {
            return None;
        }
        let side = if view.file_pair.is_some() {
            view.editing
                .or_else(|| view.read_caret().map(|(side, _)| side))
                .unwrap_or(RIGHT)
        } else {
            RIGHT
        };
        // 屏幕高度按光标所在的显示行计算。
        let caret = match self.diff_editing_doc(view) {
            Some(source) => Some(source.text().pos_to_line_col(source.selection.head)),
            None => (view
                .read_caret()
                .filter(|(caret_side, _)| *caret_side == side))
            .map(|(_, pos)| view.side(side).text.pos_to_line_col(pos)),
        };
        let (top, pos, visible) = self.diff_screen(index, side)?;
        let height_at = |row: usize| -> f32 {
            let offset = if view.shares_scroll() {
                view.pos_of(side, row as f64) - pos
            } else {
                row as f64 - view.side_scroll(side, pos, visible)
            };
            (offset / visible).clamp(0.0, 0.9) as f32
        };
        if let Some((line, col)) = caret {
            let row = view.rows[side].iter().position(|r| line_of(r) >= line);
            return Some((line, col, height_at(row.unwrap_or(top))));
        }
        let rows = &view.rows[side];
        let shown = (rows.iter().enumerate().skip(top)).find_map(|(row, r)| match r {
            SideRow::Line { line, .. } => Some((row, *line)),
            SideRow::Fold { .. } => None,
        });
        let (row, line) = shown.or_else(|| Some((top, line_of(rows.last()?))))?;
        Some((line, 0, height_at(row)))
    }

    /// 指定侧在屏幕上的首个显示行、滚动位置和可见行数。
    fn diff_screen(&self, index: usize, side: usize) -> Option<(usize, f64, f64)> {
        let doc = self.editor.documents.get(index)?;
        let view = doc.diff.as_deref()?;
        let visible =
            f64::from(diff_body_height(self.layout.editor, view) / self.fonts.line_height).max(1.0);
        let pos = doc.scroll_line.max(0.0);
        let top = view.side_scroll(side, pos, visible).floor().max(0.0) as usize;
        Some((top, pos, visible))
    }
}

/// 显示行 `row` 的起始行号，折叠行取所折叠的第一行。
fn line_of(row: &SideRow) -> usize {
    match row {
        SideRow::Line { line, .. } => *line,
        SideRow::Fold { lines, .. } => lines.start,
    }
}
