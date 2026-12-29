//! 日志标签的键盘操作：在提交列表与改动文件列表之间移动，以及后退、前进。

use super::*;

use crate::app::scroll::set_scroll_line;

impl App {
    /// 处理日志标签有焦点时的按键。
    ///
    /// `↑` `↓` 选择提交，`PageUp` `PageDown` 翻页，`Home` `End` 移到首尾，按住 `Shift` 时选中经过
    /// 的一段提交；回车打开第一个改动文件的差异，`Tab` 进入详情中的文件列表（见
    /// [`App::log_file_key`]）。`←` `→` 转到子提交、父提交是可改键的命令，见
    /// [`App::go_to_log_relative`]。
    pub(in crate::app) fn log_key(&mut self, key: &Key) {
        if self.git.log.file.is_some() {
            self.log_file_key(key);
            return;
        }
        if *key == Key::Named(NamedKey::Tab) && !self.pointer.modifiers.shift_key() {
            if self.state.log_details.unwrap_or(true)
                && let Some(&first) = self.log_file_order().first()
            {
                self.git.log.file = Some(first);
                self.reveal_log_file(first);
                self.request_redraw();
            }
            return;
        }
        let Some(view) = self.log_view() else {
            return;
        };
        let count = view.commits.len();
        if count == 0 {
            return;
        }
        let page = ((self.log_parts().list.h - self.log_list_top()) / self.fonts.line_height)
            .floor()
            .max(2.0) as usize
            - 1;
        let at = view.selected.unwrap_or(0);
        let ranged = view.multi_selected();
        let row = match key {
            Key::Named(NamedKey::ArrowUp) => at.saturating_sub(1),
            Key::Named(NamedKey::ArrowDown) => (at + 1).min(count - 1),
            Key::Named(NamedKey::PageUp) => at.saturating_sub(page),
            Key::Named(NamedKey::PageDown) => (at + page).min(count - 1),
            Key::Named(NamedKey::Home) => 0,
            // `Esc` 退出比较，详情区域恢复显示选中的提交；选中几个时只留下当前的提交。
            Key::Named(NamedKey::Escape) => {
                self.clear_log_compare();
                if ranged {
                    self.select_log_row(at);
                }
                return;
            }
            Key::Named(NamedKey::End) => count - 1,
            Key::Named(NamedKey::Enter) => {
                if let Some(first) = self.log_first_file() {
                    self.open_log_file(first);
                }
                return;
            }
            _ => return,
        };
        if self.pointer.modifiers.shift_key() {
            self.clear_log_compare();
            self.extend_log_selection(row);
        } else {
            // 离开选中的几个提交时，它们的合并差异一起退出。
            if ranged {
                self.clear_log_compare();
            }
            self.browse_log_row(row);
        }
    }

    /// 把选中的一段提交延伸到第 `row` 行：一端留在原来选中的提交（已选中一段时留在这一段的
    /// 起点；`⌘` 单击选中了几个时留在最后点的一个），另一端是 `row`，详情显示 `row` 的提交。
    pub(in crate::app) fn extend_log_selection(&mut self, row: usize) {
        let view = self.log_view();
        let anchor = view.and_then(|v| v.anchor.or(v.selected));
        self.select_log_row(row);
        if let Some(view) = self.log_doc_mut().and_then(|d| d.log.as_deref_mut()) {
            view.anchor =
                anchor.filter(|&anchor| anchor != row && view.same_repository(&[anchor, row]));
        }
        self.compare_selected_range();
        self.request_redraw();
    }

    /// 处理焦点位于详情文件列表时的按键。
    ///
    /// `↑` `↓` `Home` `End` 选择文件，回车打开该文件的差异，`←`、`Shift+Tab`、`Esc` 返回提交列表。
    fn log_file_key(&mut self, key: &Key) {
        // 按详情里从上到下的顺序移动（排成树时与文件列表的下标不同）。
        let order = self.log_file_order();
        let Some(at) = self.git.log.file.filter(|_| !order.is_empty()) else {
            self.git.log.file = None;
            return;
        };
        let last = order.len() - 1;
        let pos = order.iter().position(|&i| i == at).unwrap_or(0);
        let at = order[pos];
        let file = match key {
            Key::Named(NamedKey::ArrowUp) => order[pos.saturating_sub(1)],
            Key::Named(NamedKey::ArrowDown) => order[(pos + 1).min(last)],
            Key::Named(NamedKey::Home) => order[0],
            Key::Named(NamedKey::End) => order[last],
            Key::Named(NamedKey::Enter) => {
                self.open_log_file(at);
                return;
            }
            Key::Named(NamedKey::ArrowLeft | NamedKey::Escape | NamedKey::Tab) => {
                self.git.log.file = None;
                self.request_redraw();
                return;
            }
            _ => return,
        };
        self.git.log.file = Some(file);
        self.reveal_log_file(file);
        self.request_redraw();
    }

    /// 焦点在日志的提交列表上：不在详情的文件列表里，也没有在比较两个提交。
    pub(in crate::app) fn log_list_focused(&self) -> bool {
        let view = self.log_view();
        self.focus == self.log_focus()
            && self.git.log.file.is_none()
            && view.is_some_and(|v| v.compare.is_none())
    }

    /// 转到选中提交的父提交（`parent`）或子提交，记入后退历史；不在列表里时说明。
    ///
    /// 合并提交转到第一个父提交。子提交有几个时，先取以它为第一个父提交的（同一条线上的），
    /// 再取列表里离它最近的。
    pub(in crate::app) fn go_to_log_relative(&mut self, parent: bool) {
        let Some(view) = self.log_view() else {
            return;
        };
        let Some(at) = view.selected else {
            return;
        };
        let commit = &view.commits[at];
        let row = if parent {
            let first = commit.parents.first();
            first.and_then(|p| view.commit_row(p))
        } else {
            let children = (view.commits[..at].iter().enumerate().rev()).filter(|(_, c)| {
                c.repository == commit.repository && c.parents.contains(&commit.oid)
            });
            let mut nearest = None;
            for (row, child) in children {
                if child.parents.first() == Some(&commit.oid) {
                    nearest = Some(row);
                    break;
                }
                nearest = nearest.or(Some(row));
            }
            nearest
        };
        // 父提交尚未读取到时继续读取；子提交按 `--date-order` 排在前面，总在已读取的部分里。
        if let Some(row) = row {
            self.jump_log_row(row);
        } else if !parent {
            self.flash(t!("git-log-no-child"));
        } else if let Some(oid) = commit.parents.first() {
            let key = CommitKey {
                oid: oid.clone(),
                repository: commit.repository.clone(),
            };
            self.seek_log(SeekGoal::Parent(key), LOG_SEEK_LIMIT);
        } else {
            self.flash(t!("git-log-no-parent"));
        }
    }

    /// 跳转到第 `row` 个提交（沿提交图的连线或点击详情中的父提交时使用）并选中。
    ///
    /// 跳转前选中的提交记入后退历史（见 [`App::log_navigate`]）。目标行不可见时滚动到距列表
    /// 顶部约三分之一处，使目标前后的提交都可见。
    pub(super) fn jump_log_row(&mut self, row: usize) {
        let visible = ((self.log_parts().list.h - self.log_list_top()) / self.fonts.line_height)
            .floor()
            .max(1.0) as f64;
        let Some((from, shown)) = self.log_doc().and_then(|d| {
            let view = d.log.as_deref()?;
            let r = row as f64;
            let shown = r >= d.scroll_line && r + 1.0 <= d.scroll_line + visible;
            Some((view.selected_key(), shown))
        }) else {
            return;
        };
        self.select_log_row(row);
        let to = self
            .log_doc()
            .and_then(|d| d.log.as_deref()?.selected_key());
        if let Some(from) = from
            && to.as_ref() != Some(&from)
        {
            self.git.log.back.push(from);
            if self.git.log.back.len() > LOG_HISTORY {
                self.git.log.back.remove(0);
            }
            self.git.log.forward.clear();
        }
        if !shown && let Some(doc) = self.log_doc_mut() {
            set_scroll_line(doc, (row as f64 - (visible / 3.0).floor()).max(0.0));
            self.clamp_log_scroll();
        }
        self.request_redraw();
    }

    /// 日志标签中是否有可后退（`forward` 为 `false`）或可前进的提交历史。
    pub(in crate::app) fn can_log_navigate(&self, forward: bool) -> bool {
        if !self.log_focused() {
            return false;
        }
        if forward {
            !self.git.log.forward.is_empty()
        } else {
            !self.git.log.back.is_empty()
        }
    }

    /// 在日志中后退（`forward` 为 `false`）或前进到跳转前、后选中的提交。
    ///
    /// 日志标签不是当前标签，或者没有可用的历史时返回 `false`，由编辑区处理后退、前进。
    /// 历史中的提交已不在列表中时（更换了筛选或刷新后消失）跳过该提交。
    pub(in crate::app) fn log_navigate(&mut self, forward: bool) -> bool {
        if !self.log_focused() {
            return false;
        }
        loop {
            let popped = if forward {
                self.git.log.forward.pop()
            } else {
                self.git.log.back.pop()
            };
            let Some(key) = popped else {
                return false;
            };
            let Some((row, current)) = self.log_doc().and_then(|d| {
                let view = d.log.as_deref()?;
                let row = view.commits.iter().position(|c| key.matches(c))?;
                Some((row, view.selected_key()))
            }) else {
                continue;
            };
            if let Some(current) = current {
                if forward {
                    self.git.log.back.push(current);
                } else {
                    self.git.log.forward.push(current);
                }
            }
            self.clear_log_compare();
            self.set_focus(self.log_focus());
            self.select_log_row(row);
            return true;
        }
    }
}
