//! 推送和拉取表单的目标分支候选。查询只读取已加载的远程分支。

use std::sync::{Arc, OnceLock};

use cpui_render::Rect;
use winc_editor::git::Branch;
use winc_layout::DialogPart;
use winit::keyboard::{Key, NamedKey};

use super::{FormDialog, FormKind, split_upstream};
use crate::app::input::palette::{matched, needle, rate};
use crate::app::{App, PICKER_ROW, POPUP_PAD, UserEvent};

pub(crate) const VISIBLE: usize = 8;

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Suggestions {
    /// 查询时的分支列表，`hits` 是其中的下标。
    branches: Arc<Vec<Branch>>,
    query: Arc<Vec<char>>,
    prefix: usize,
    hits: Arc<OnceLock<Vec<usize>>>,
    pending: bool,
    pub(crate) selected: Option<usize>,
    pub(crate) hover: Option<usize>,
    pub(crate) first: usize,
    wheel: f32,
    pub(crate) card: Rect,
    pub(crate) rows: usize,
    pub(crate) labels: [Label; VISIBLE],
}

/// 只缓存可见行的截短结果和命中位置。
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Label {
    pub(crate) for_row: Option<(usize, f32, f32)>,
    pub(crate) shortened: Option<String>,
    pub(crate) marks: Vec<usize>,
}

impl Suggestions {
    pub(crate) fn hits(&self) -> &[usize] {
        self.hits.get().map_or(&[], Vec::as_slice)
    }

    pub(crate) fn name(&self, i: usize) -> &str {
        &self.branches[self.hits()[i]].name[self.prefix..]
    }

    pub(crate) fn marks(&self, name: &str) -> Vec<usize> {
        matched(&self.query, name)
    }

    /// 列表当前可见且至少有一条候选项。
    fn shown(&self) -> bool {
        !self.hits().is_empty() && self.rows > 0
    }

    fn row_at(&self, y: f32) -> Option<usize> {
        let row = ((y - self.card.y - POPUP_PAD) / PICKER_ROW).floor();
        (row >= 0.0 && row < self.rows as f32).then_some(self.first + row as usize)
    }
}

impl FormDialog {
    pub(in crate::app::git) fn fill_transfer_branch(&mut self, name: &str) {
        if let FormKind::Transfer(form) = &mut self.kind {
            form.edited = false;
            form.suggestions = None;
            self.name.set_text(name);
            self.name.set_caret(name.len(), false);
            self.error = None;
        }
    }
}

impl App {
    /// 设置表单起点或传输目标。新建分支和工作树时，`None` 表示当前提交。
    pub(in crate::app) fn choose_form_base(&mut self, base: Option<String>) {
        if let Some(dialog) = &mut self.overlays.form_dialog
            && dialog.base != base
        {
            dialog.base = base;
            dialog.error = None;
            if let FormKind::Transfer(form) = &dialog.kind
                && form.edited
            {
                self.suggest_branches();
            }
        }
        self.refresh_transfer_list();
        self.request_redraw();
    }

    fn suggestions_mut(&mut self) -> Option<&mut Suggestions> {
        let dialog = self.overlays.form_dialog.as_mut()?;
        let FormKind::Transfer(form) = &mut dialog.kind else {
            return None;
        };
        form.suggestions.as_deref_mut()
    }

    pub(in crate::app::git) fn refresh_branch_suggestions(&mut self) {
        if self.branch_suggestions().is_some() {
            self.suggest_branches();
        }
    }

    pub(in crate::app) fn suggest_branches(&mut self) {
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let FormKind::Transfer(form) = &mut dialog.kind else {
            return;
        };
        if form.is_multi_push() || dialog.running.is_some() {
            return;
        }
        dialog.focus = DialogPart::Branch;
        dialog.hover = None;
        form.edited = true;
        form.suggestions = None;
        let text = dialog.name.text().to_owned();
        let query = Arc::new(needle(&text));
        if query.is_empty() {
            return;
        }
        let remote = dialog.base.as_ref().unwrap_or(&form.remote).clone();
        let branches = Arc::clone(&self.git.branches);
        let list = Box::new(Suggestions {
            branches: Arc::clone(&branches),
            prefix: remote.len() + 1,
            query: Arc::clone(&query),
            pending: true,
            ..Default::default()
        });
        // 输入改变或列表关闭后，旧查询停止扫描，也不能覆盖新的结果。
        let slot = Arc::downgrade(&list.hits);
        form.suggestions = Some(list);
        let remotes = Arc::clone(&self.git.remotes);
        self.spawn_then(UserEvent::GitStatus, move || {
            let mut ranked = Vec::new();
            for (i, branch) in branches.iter().enumerate() {
                if i % 256 == 0 && slot.strong_count() == 0 {
                    return;
                }
                if branch.remote
                    && let Some((owner, name)) = split_upstream(&branch.name, &remotes)
                    && owner == remote
                    && let Some(score) = rate(&query, name)
                {
                    ranked.push((name != text, score, i));
                }
            }
            if matches!(ranked.as_slice(), [(false, ..)]) {
                ranked.clear();
            }
            ranked.sort_unstable();
            if let Some(slot) = slot.upgrade() {
                let _ = slot.set(ranked.into_iter().map(|(_, _, i)| i).collect());
            }
        });
    }

    pub(in crate::app::git) fn take_branch_suggestions(&mut self) {
        if let Some(list) = self.suggestions_mut()
            && list.pending
            && list.hits.get().is_some()
        {
            list.pending = false;
            self.request_redraw();
        }
    }

    fn finish_branch_suggestions(&mut self, choice: Option<usize>) {
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let FormKind::Transfer(form) = &mut dialog.kind else {
            return;
        };
        let Some(list) = form.suggestions.take() else {
            return;
        };
        if let Some(i) = choice {
            dialog.fill_transfer_branch(list.name(i));
            dialog.focus = DialogPart::Branch;
            self.refresh_transfer_list();
            self.reset_blink();
        }
        self.request_redraw();
    }

    pub(in crate::app) fn branch_suggestion_key(&mut self, key: &Key) -> bool {
        let Some(list) = self.suggestions_mut() else {
            return false;
        };
        let shown = list.shown();
        let n = list.hits().len();
        match key {
            Key::Named(NamedKey::ArrowDown | NamedKey::ArrowUp) if shown => {
                let down = *key == Key::Named(NamedKey::ArrowDown);
                let i = match (list.selected, down) {
                    (None, true) => list.first,
                    (None, false) => n - 1,
                    (Some(i), true) => (i + 1).min(n - 1),
                    (Some(i), false) => i.saturating_sub(1),
                };
                list.selected = Some(i);
                list.hover = None;
                self.request_redraw();
            }
            Key::Named(NamedKey::Enter | NamedKey::Tab) => {
                let choice = list.selected.filter(|&i| shown && i < n);
                self.finish_branch_suggestions(choice);
                return choice.is_some();
            }
            Key::Named(NamedKey::Escape) if shown => self.finish_branch_suggestions(None),
            _ => return false,
        }
        true
    }

    pub(crate) fn branch_suggestions(&self) -> Option<&Suggestions> {
        let dialog = self.overlays.form_dialog.as_ref()?;
        let FormKind::Transfer(form) = &dialog.kind else {
            return None;
        };
        form.suggestions.as_deref()
    }

    pub(in crate::app) fn click_branch_suggestions(&mut self, x: f32, y: f32, left: bool) -> bool {
        let Some(list) = self.suggestions_mut() else {
            return false;
        };
        if list.card.contains(x, y) {
            if left && let Some(i) = list.row_at(y) {
                self.finish_branch_suggestions(Some(i));
            }
            return true;
        }
        self.finish_branch_suggestions(None);
        false
    }

    pub(super) fn hover_branch_suggestions(&mut self, x: f32, y: f32) -> bool {
        let Some(list) = self.suggestions_mut() else {
            return false;
        };
        let over = list.card.contains(x, y);
        let hover = if over { list.row_at(y) } else { None };
        if list.hover != hover {
            list.hover = hover;
            self.request_redraw();
        }
        if over {
            if let Some(dialog) = &mut self.overlays.form_dialog
                && dialog.hover.take().is_some()
            {
                self.request_redraw();
            }
            self.update_cursor_icon();
        }
        over
    }

    pub(in crate::app) fn scroll_branch_suggestions(
        &mut self,
        (x, y): (f32, f32),
        dy: f32,
    ) -> bool {
        let Some(list) = self.suggestions_mut() else {
            return false;
        };
        if !list.card.contains(x, y) {
            return false;
        }
        list.wheel -= dy;
        let steps = (list.wheel / PICKER_ROW).trunc();
        list.wheel -= steps * PICKER_ROW;
        let max = list.hits().len().saturating_sub(list.rows);
        let first = list.first.saturating_add_signed(steps as isize).min(max);
        if list.first != first {
            list.first = first;
            list.selected = None;
            list.hover = list.row_at(y);
            self.request_redraw();
        }
        true
    }
}
