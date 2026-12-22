//! 最近的提示：在快速打开面板中列出本窗口显示过的提示，键入文字按消息筛选。
//!
//! 结果列表的各行是 [`Notices::history`] 中的下标，较新的在前。选中后执行该提示的按钮；
//! 没有按钮时复制消息。打开列表即清除状态栏上错过提示的提醒。

use std::time::Instant;

use winc_i18n::t;

use super::*;
use crate::app::input::palette::{matched, needle, rate};

impl App {
    /// 命令「最近的提示」：在面板中列出本窗口显示过的提示，并清除错过的记录。
    pub(in crate::app) fn open_notice_history(&mut self) {
        self.finish_name_input();
        let picker = &mut self.overlays.picker;
        picker.places = None;
        picker.log_choices = None;
        picker.branch_rows = None;
        picker.location_rows = None;
        picker.folders = false;
        picker.vim_list = None;
        picker.remote = None;
        picker.languages = false;
        picker.wsl_distros = false;
        picker.tab_windows = None;
        picker.snippets = false;
        picker.python = None;
        picker.notices = true;
        picker.recent_files = false;
        picker.open = true;
        picker.doc = self.editor.active().map(|d| d.id);
        picker.input.set_text("");
        self.set_focus(Focus::Picker);
        self.notices.reviewed();
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 按查询筛选历史：没有查询时按显示的先后列出，较新的在前；有查询时按 [`rate`] 排列。
    pub(in crate::app) fn notice_history_refresh(&mut self) {
        let needle = needle(self.overlays.picker.input.text());
        let history = self.notices.history();
        self.overlays.picker.hits = if needle.is_empty() {
            (0..history.len()).collect()
        } else {
            let mut ranked: Vec<(u32, usize)> = (history.iter().enumerate())
                .filter_map(|(i, logged)| Some((rate(&needle, &logged.text)?, i)))
                .collect();
            ranked.sort_unstable();
            ranked.into_iter().map(|(_, i)| i).collect()
        };
    }

    /// 第 `row` 行（`Picker::hits` 中的下标）的消息中命中查询的字符下标，绘制时标出。
    pub(crate) fn notice_history_matched(&self, row: usize) -> Vec<usize> {
        let needle = needle(self.overlays.picker.input.text());
        (self.overlays.picker.hits.get(row))
            .and_then(|&i| self.notices.history().get(i))
            .map_or_else(Vec::new, |logged| matched(&needle, &logged.text))
    }

    /// 执行选中的提示上的按钮；没有按钮时复制消息。
    pub(in crate::app) fn notice_history_accept(&mut self) {
        let hit = self.overlays.picker.hits.get(self.overlays.picker.selected);
        let Some(logged) = hit.and_then(|&i| self.notices.history().get(i)).cloned() else {
            return;
        };
        self.close_picker();
        match logged.action {
            Some(action) => self.perform_notice_action(action),
            None => {
                self.set_clipboard(logged.text, false);
                self.flash(t!("workspace-notices-copied"));
            }
        }
    }
}

impl Logged {
    /// 返回提示显示的时刻距 `now` 的说法：刚刚、几分钟前或几小时前。
    pub fn ago(&self, now: Instant) -> String {
        let minutes = now.saturating_duration_since(self.at).as_secs() / 60;
        match minutes {
            0 => t!("workspace-notices-just-now").to_owned(),
            1..60 => t!("workspace-notices-minutes-ago", count = minutes),
            _ => t!("workspace-notices-hours-ago", count = minutes / 60),
        }
    }
}
