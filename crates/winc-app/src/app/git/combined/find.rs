//! 「未提交的更改」中的查找：各段接成一份快照交给查找，选中的匹配交回它所在的那一段。

use super::*;
use winc_core::Lines;

/// 查找用的快照：各段可查的一侧（右侧；右侧已删除时为左侧）依次接成的文字，段与段之间隔一个
/// 换行，以及每段在其中的起点。
pub(super) struct FindText {
    /// 按它接成时各段内容的代数（见 [`CombinedTab::generation`]）。
    generation: u64,
    /// 接成的文字。
    text: Rope,
    /// 每段：（第几段，查的哪一侧，在文字中的起点）。
    parts: Vec<(usize, usize, usize)>,
}

/// 查找快照交给查找时用的「一侧」编号的起点：与差异两侧的编号（0、1）分开，后面加上内容的
/// 代数，内容变了查找重新开始。
const FIND_SIDE: usize = 2;

impl CombinedTab {
    /// 某一段的文字被编辑之后调用：查找用的快照作废。
    pub(super) fn section_edited(&mut self) {
        self.generation += 1;
        self.find = None;
    }
}

impl App {
    /// 在「未提交的更改」中推进一个时间片的查找，返回（标签的标识，当前匹配的选区）；当前标签
    /// 不是它时返回 `None`。
    ///
    /// 查找的是各段接成的快照（见 [`FindText`]），段的内容变了重新接、重新开始查找。编辑引起的变化
    /// 之后从光标处继续。
    pub(in crate::app) fn update_combined_find(&mut self) -> Option<(DocumentId, Selection)> {
        if !self.combined_active() {
            return None;
        }
        let tab = self.git.combined.as_mut()?;
        if tab
            .find
            .as_ref()
            .is_none_or(|f| f.generation != tab.generation)
        {
            let edited = tab.find.is_none() && tab.found.is_some();
            tab.find = Some(find_text(&tab.sections, tab.generation));
            tab.found = None;
            if edited {
                let caret = self.combined_find_caret(None);
                self.git.combined.as_mut()?.found = caret;
            }
        }
        let tab = self.git.combined.as_ref()?;
        let token = FIND_SIDE + tab.generation as usize;
        let selection = tab
            .found
            .map_or_else(Selection::default, |(a, b)| Selection::new(a, b));
        let doc = self.editor.document(tab.doc)?;
        if self.bars.search.snapshot_side(doc) != Some(token) {
            self.bars.find.pending_jump = None;
        }
        let text = &tab.find.as_ref()?.text;
        self.bars
            .search
            .update_snapshot(doc, token, tab.generation, text);
        Some((doc.id, selection))
    }

    /// 返回当前段的光标或选区在查找快照中的范围，光标不在查找的一侧时返回 `None`。
    /// 预填查找词时，起点改用该词在当前段内的起点。
    pub(in crate::app) fn combined_find_caret(
        &self,
        start: Option<usize>,
    ) -> Option<(usize, usize)> {
        let tab = self.git.combined.as_ref()?;
        let section = tab.current?;
        let parts = &tab.find.as_ref()?.parts;
        let at = parts.binary_search_by_key(&section, |part| part.0).ok()?;
        let (_, side, base) = parts[at];
        let Body::Ready(view) = &tab.sections[section].body else {
            return None;
        };
        let (from, to) = match view.read_selection {
            Some(read) if read.side == side => read.range,
            None if view.editing == Some(side) => {
                let selection = self.diff_editing_doc(view)?.selection;
                (selection.from(), selection.to())
            }
            _ => return None,
        };
        let len = view.side(side).text.len_chars();
        Some((base + start.unwrap_or(from).min(len), base + to.min(len)))
    }

    /// 返回该段查找的一侧及文字在快照中的起点。
    pub(crate) fn combined_search_start(&self, section: usize) -> Option<(usize, usize)> {
        let tab = self.combined_tab()?;
        let find = tab
            .find
            .as_ref()
            .filter(|f| f.generation == tab.generation)?;
        let doc = self.editor.document(tab.doc)?;
        if self.bars.search.snapshot_side(doc) != Some(FIND_SIDE + tab.generation as usize) {
            return None;
        }
        let i = find
            .parts
            .binary_search_by_key(&section, |part| part.0)
            .ok()?;
        let (_, side, start) = find.parts[i];
        Some((side, start))
    }

    /// 选中查找快照中 `start..end` 处的匹配：展开它所在的段和折叠的未更改内容，标为选区，看不见
    /// 时滚到视口上部三分之一处。
    pub(in crate::app) fn combined_reveal_match(&mut self, start: usize, end: usize) {
        // 匹配所在的段正在折叠：先结束过渡，下面再展开它。
        self.finish_combined_fold(true);
        let Some(tab) = self.git.combined.as_mut() else {
            return;
        };
        let Some(find) = tab.find.as_ref() else {
            return;
        };
        let at = find.parts.partition_point(|&(_, _, base)| base <= start);
        let Some(&(i, side, base)) = at.checked_sub(1).and_then(|at| find.parts.get(at)) else {
            return;
        };
        tab.found = Some((start, end));
        tab.select_section(i);
        let section = &mut tab.sections[i];
        section.folded = false;
        let Body::Ready(view) = &mut section.body else {
            return;
        };
        let range = (start - base, end - base);
        view.editing = None;
        view.read_selection = Some(winc_editor::diff_view::ReadSelection { side, range });
        let text = &view.side(side).text;
        let (line, col) = text.pos_to_line_col(range.0);
        view.reveal_line(side, line);
        let row = view.row_of_col(side, line, col) as f64;
        let map = view.unified_map();
        let local = if view.is_unified() {
            map.pos_of(side, row)
        } else {
            map.aligned_pos(side, row)
        };
        let pos = self.combined_starts()[i] + self.combined_header_rows(i) + local;
        let scroll = self.combined_scroll();
        let (body, lh) = (self.combined_parts().body, self.fonts.line_height);
        let visible = f64::from(body.h / lh);
        let search = self.layout.search;
        let covered = if search.h > 0.0 {
            f64::from((search.bottom() - body.y).max(0.0) / lh)
        } else {
            0.0
        };
        if pos < scroll + covered || pos + 1.0 > scroll + visible {
            self.set_combined_scroll((pos - (visible / 3.0).max(covered)).max(0.0));
        }
        self.request_redraw();
    }
}

/// 接成查找用的快照（见 [`FindText`]）：比较完的段按顺序接起来。
fn find_text(sections: &[Section], generation: u64) -> FindText {
    let mut text = Rope::new();
    let mut parts = Vec::new();
    for (i, section) in sections.iter().enumerate() {
        let Body::Ready(view) = &section.body else {
            continue;
        };
        let side = if view.new.missing { LEFT } else { RIGHT };
        if !parts.is_empty() {
            let end = text.len_chars();
            let separator = if text.get_char(end.saturating_sub(1)) == Some('\r') {
                "\r\n"
            } else {
                "\n"
            };
            text.insert(end, separator);
        }
        parts.push((i, side, text.len_chars()));
        text.append(view.side(side).text.clone());
    }
    FindText {
        generation,
        text,
        parts,
    }
}
