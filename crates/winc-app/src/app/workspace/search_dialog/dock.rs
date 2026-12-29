//! 辅助栏的搜索结果标签、固定的书签和位置列表，以及结果的复制与导出。

use super::*;

/// 复制或导出一次列表时从磁盘读取的内容。
#[derive(Default)]
struct DiskLines<'a> {
    /// 最近读取的文件和它的各行，没有读取成功时没有行。
    path: Option<&'a std::path::Path>,
    lines: Vec<String>,
    /// 累计读取的字节数。
    read: u64,
}

impl App {
    /// 返回正在显示的结果列表的区域、滚动量和全部行的高度，供滚动条使用；对话框和辅助栏的
    /// 「搜索」标签都没有显示时返回 `None`。
    pub(crate) fn search_results_extent(&self) -> Option<(Rect, f32, f32)> {
        if !self.search_dialog.open && !self.docked_search_shown() {
            return None;
        }
        let list = self.shown_list().list;
        let d = &self.search_dialog;
        Some((list, d.scroll, d.hits.len() as f32 * PICKER_ROW))
    }

    /// 正在显示的结果列表：对话框打开时是对话框中的，否则是辅助栏中的。
    pub(super) fn shown_list(&self) -> PickerParts {
        match self.docked_parts() {
            Some(dock) if !self.search_dialog.open => dock.list,
            _ => self.search_dialog_body_parts().list,
        }
    }

    /// 把结果放进面板的「搜索」标签并关闭对话框（`⌘↩`，Windows、Linux 上为 `Ctrl+↩`）。
    pub(in crate::app) fn dock_search_results(&mut self) {
        self.close_search_dialog();
        self.search_dialog.docked = true;
        self.reveal_result_tab();
    }

    /// 打开辅助标签所在的面板，显示列出的结果标签，焦点放进结果列表。
    fn reveal_result_tab(&mut self) {
        let dock = self.aux_tab_dock(crate::app::AuxTab::Result(self.search_dialog.pinned));
        self.yield_aux_panel(dock);
        self.reveal_aux_panel(dock);
        self.search_dialog.in_panel = true;
        self.set_focus(Focus::SearchDock);
        self.relayout();
        let selected = self.search_dialog.selected;
        self.search_dialog_select(selected);
        self.request_redraw();
    }

    /// 把位置浮窗列出的书签、用法或定义放进面板，关闭浮窗（浮窗中 `⌘↩`，Windows、Linux 上为
    /// `Ctrl+↩`）。每种条目一个标签，已有同种的标签时换掉其中的条目。
    ///
    /// 列出的是浮窗中的全部条目，不受筛选文字影响；之后的修改不再反映到列表中（书签除外），与
    /// 查找结果相同。
    pub(in crate::app) fn pin_places(&mut self) {
        let Some(places) = self.overlays.picker.places().cloned() else {
            return;
        };
        let kind = places.kind;
        // 浮窗中的书签按打开浮窗时的当前文档排列。
        let bookmarks = (kind == PlacesKind::Bookmarks).then(|| PinnedBookmarks {
            first: self.overlays.picker.doc,
            digest: Some(self.bookmarks_digest()),
        });
        self.close_picker();
        let list = Listed {
            // 用法和定义标出名字；书签没有标记，预览中只铺选中行的底色。
            lens: (places.items.iter())
                .map(|place| place.marks.first().map_or(0, |mark| mark.len()))
                .collect(),
            hits: (0..places.items.len()).collect(),
            places: Some(places),
            bookmarks,
            ..Listed::default()
        };
        self.list_results();
        let pins = &mut self.search_dialog.pins;
        match pins.iter_mut().find(|(k, _)| *k == kind) {
            Some(pin) => pin.1 = list,
            None => pins.push((kind, list)),
        }
        self.list_pinned(kind);
        self.reveal_result_tab();
    }

    /// 辅助栏列出的是书签时，工作区中的书签增删、有书签的文档修改，或文件打开、关闭之后重新
    /// 列出：行号随修改移动，选中项超出范围时停在最后一条。没有变化时不做任何事，每次唤醒时
    /// 调用。
    pub(super) fn refresh_pinned_bookmarks(&mut self) {
        let Some(pinned) = self.search_dialog.pinned_bookmarks else {
            return;
        };
        let digest = self.bookmarks_digest();
        if pinned.digest == Some(digest) {
            return;
        }
        let items = self.bookmark_places(pinned.first);
        let now = PinnedBookmarks {
            digest: Some(digest),
            ..pinned
        };
        let d = &mut self.search_dialog;
        d.lens = vec![0; items.len()];
        d.hits = (0..items.len()).collect();
        d.selected = d.selected.min(items.len().saturating_sub(1));
        // 预览按（路径，行号）缓存：书签的行号不变而文字改了时同样要重新取。
        d.preview.forget();
        if let Some(places) = &mut d.places {
            places.set_items(items);
        }
        d.pinned_bookmarks = Some(now);
        self.request_redraw();
    }

    /// 列出查找结果：列出的是放进面板的条目时换下来存回它的标签。面板显示着该标签而没有「搜索」
    /// 标签时改为显示终端。
    pub(super) fn list_results(&mut self) {
        let d = &mut self.search_dialog;
        let Some(kind) = d.pinned.take() else {
            return;
        };
        if let Some(at) = d.pins.iter().position(|(k, _)| *k == kind) {
            let mut list = std::mem::take(&mut d.pins[at].1);
            d.swap_list(&mut list);
            d.pins[at].1 = list;
        }
        if !d.docked {
            d.in_panel = false;
        }
        d.version = None;
        self.sync_search_dialog(false);
    }

    /// 列出放进面板的 `kind` 条目，查找结果换下来存着。
    pub(super) fn list_pinned(&mut self, kind: PlacesKind) {
        if self.search_dialog.pinned == Some(kind) {
            return;
        }
        self.list_results();
        let d = &mut self.search_dialog;
        let Some(at) = d.pins.iter().position(|(k, _)| *k == kind) else {
            return;
        };
        let mut list = std::mem::take(&mut d.pins[at].1);
        d.swap_list(&mut list);
        d.pins[at].1 = list;
        d.pinned = Some(kind);
        self.refresh_pinned_bookmarks();
    }

    /// 面板里的结果标签，按标签栏上的顺序：「搜索」标签在前，其余按放进来的先后。
    pub(crate) fn result_tabs(&self) -> Vec<ResultTab> {
        let d = &self.search_dialog;
        let pins = d.pins.iter().map(|(kind, _)| Some(*kind));
        d.docked.then_some(None).into_iter().chain(pins).collect()
    }

    /// 在面板中显示结果标签 `tab`，焦点放进结果列表。显示放进来的条目时关闭对话框：对话框只列出
    /// 查找结果。
    pub(in crate::app) fn show_result_tab(&mut self, tab: ResultTab) {
        match tab {
            None => self.list_results(),
            Some(kind) => {
                if self.search_dialog.open {
                    self.close_search_dialog();
                }
                self.list_pinned(kind);
            }
        }
        self.reveal_result_tab();
    }

    /// 关闭结果标签 `tab`。关闭的是正在显示的标签时改为显示余下的最后一个辅助标签；没有了时
    /// 显示终端，面板里也没有终端时一起收起（见 [`App::after_aux_tab_closed`]）。
    pub(in crate::app) fn close_result_tab(&mut self, tab: ResultTab) {
        let shown = self.docked_search_shown() && self.search_dialog.pinned == tab;
        match tab {
            None => self.search_dialog.docked = false,
            Some(kind) => {
                if self.search_dialog.pinned == Some(kind) {
                    self.list_results();
                }
                self.search_dialog.pins.retain(|(k, _)| *k != kind);
            }
        }
        let dock = self.aux_tab_dock(crate::app::AuxTab::Result(tab));
        if shown {
            self.search_dialog.in_panel = false;
        }
        if shown && !self.search_dialog.open {
            return self.after_aux_tab_closed(dock);
        }
        if shown || !self.has_aux_tabs_in(dock) {
            if self.focus_in_docked_search() {
                self.set_focus(Focus::Editor);
            }
            if !self.terminal.dock_has_tabs(dock) && !self.has_aux_tabs_in(dock) {
                self.set_dock_open(dock, false);
            }
        }
        self.relayout();
        self.request_redraw();
    }

    /// 辅助标签所在的面板正在显示结果标签。
    pub(crate) fn docked_search_shown(&self) -> bool {
        let d = &self.search_dialog;
        let dock = self.aux_tab_dock(crate::app::AuxTab::Result(d.pinned));
        (d.docked || d.pinned.is_some()) && d.in_panel && self.terminal.dock_visible(dock)
    }

    /// 显示结果标签的面板的卡片。
    pub(crate) fn results_card(&self) -> Rect {
        let tab = crate::app::AuxTab::Result(self.search_dialog.pinned);
        self.terminal_dock_card(self.aux_tab_dock(tab))
    }

    /// 返回面板中结果标签各部件的位置；没有显示时返回 `None`。
    pub(crate) fn docked_parts(&self) -> Option<DockParts> {
        if !self.docked_search_shown() {
            return None;
        }
        let card = self.results_card();
        let top = card.y + crate::app::terminal::header_height(card);
        let body = Rect::new(card.x, top, card.w, (card.bottom() - top).max(0.0));
        use crate::app::{PICKER_PAD, PICKER_TEXT_X};
        use winc_theme::{BAR_HEIGHT, BUTTON_GAP, BUTTON_SMALL};
        let summary = Rect::new(body.x, body.y, body.w, BAR_HEIGHT);
        let side = BUTTON_SMALL;
        let square = |right: f32| {
            let y = summary.y + (summary.h - side) / 2.0;
            Rect::new(right - side, y, side, side)
        };
        let open_in_editor = square(summary.right() - 12.0);
        let copy_all = square(open_in_editor.x - BUTTON_GAP);
        let actions_divider = Rect::new(
            copy_all.x - 6.0,
            summary.y + (summary.h - 14.0) / 2.0,
            1.0,
            14.0,
        );
        let regex = square(actions_divider.x - 6.0);
        let word = square(regex.x - BUTTON_GAP);
        let case = square(word.x - BUTTON_GAP);
        let x = body.x + PICKER_TEXT_X;
        let d = &self.search_dialog;
        let stop = if d.pinned.is_none() && d.engine.is_running() {
            square(case.x - BUTTON_GAP)
        } else {
            Rect::new(case.x, summary.y, 0.0, 0.0)
        };
        let query = Rect::new(x, summary.y, (stop.x - 12.0 - x).max(0.0), summary.h);
        let split = (body.x + body.w * 0.55).round();
        // 列表放整数行，第一行与预览的第一行齐平。
        let top = summary.bottom();
        let room = (body.bottom() - top - 2.0 * PICKER_PAD).max(0.0);
        let rows = (room / PICKER_ROW).floor().max(1.0);
        let list = PickerParts {
            bar: summary,
            actions: Rect::new(body.x, top, 0.0, 0.0),
            list: Rect::new(body.x, top + PICKER_PAD, split - body.x, rows * PICKER_ROW),
            footer: Rect::new(body.x, body.bottom(), 0.0, 0.0),
        };
        let preview = Rect::new(
            split,
            top,
            body.right() - split,
            (body.bottom() - top).max(0.0),
        );
        Some(DockParts {
            summary,
            query,
            stop,
            options: [case, word, regex],
            actions_divider,
            copy_all,
            open_in_editor,
            list,
            preview,
        })
    }

    /// 返回辅助栏的「搜索」标签中 (`x`, `y`) 处的部位。没有显示、不在其中或被最大化的 Git 面板
    /// 盖住时返回 `None`。列出的是位置浮窗放进来的条目时，顶部一行只是标题，没有查询框和搜索选项。
    pub(crate) fn docked_part_at(&self, x: f32, y: f32) -> Option<DialogPart> {
        let dock = self.docked_parts()?;
        let card = self.results_card();
        if !card.contains(x, y) || y < dock.summary.y {
            return None;
        }
        if dock.open_in_editor.contains(x, y) {
            return Some(DialogPart::OpenInEditor);
        }
        if dock.copy_all.contains(x, y) {
            return Some(DialogPart::CopyAll);
        }
        if dock.stop.contains(x, y) {
            return Some(DialogPart::Stop);
        }
        let searching = self.search_dialog.pinned.is_none();
        if let Some(i) = (dock.options.iter().position(|r| r.contains(x, y))).filter(|_| searching)
        {
            return Some(DialogPart::Option(i));
        }
        if dock.summary.contains(x, y) {
            return Some(if searching {
                DialogPart::Query
            } else {
                DialogPart::Body
            });
        }
        let row = (dock.list.list.contains(x, y))
            .then(|| dock.list.row_at(y, self.search_dialog.scroll))
            .flatten()
            .filter(|&i| i < self.search_dialog.hits.len());
        Some(row.map_or(DialogPart::Body, DialogPart::Row))
    }

    /// 处理在辅助栏的「搜索」标签中部位 `part` 上按下鼠标左键：查询框放进焦点，开关切换，单击
    /// 一行选中，双击打开。
    pub(in crate::app) fn press_docked_search(&mut self, part: DialogPart, x: f32, y: f32) {
        match part {
            DialogPart::Query => {
                // 对话框与查询框共用同一段文字，先关掉对话框，点击按这里的框定位。
                if self.search_dialog.open {
                    self.close_search_dialog();
                }
                self.set_focus(Focus::SearchDialog);
                self.click_field(x, y);
                return self.request_redraw();
            }
            DialogPart::Option(i) => {
                let buttons = [PanelButton::Case, PanelButton::Word, PanelButton::Regex];
                self.toggle_search_dialog_option(buttons[i]);
                return;
            }
            DialogPart::Stop => {
                self.search_dialog.engine.stop();
                return self.request_redraw();
            }
            DialogPart::CopyAll => {
                self.copy_all_docked_results();
                return;
            }
            DialogPart::OpenInEditor => {
                self.open_docked_results_in_editor();
                return;
            }
            DialogPart::Row(i) => {
                self.set_focus(Focus::SearchDock);
                let double = self.click_count(x, y) == 2;
                self.search_dialog.picked = true;
                self.search_dialog_select(i);
                if double {
                    self.search_dialog_accept();
                }
            }
            _ => self.set_focus(Focus::SearchDock),
        }
        self.request_redraw();
    }

    /// 辅助栏结果标签中是否有可复制/可导出的结果。
    pub(crate) fn docked_has_results(&self) -> bool {
        let d = &self.search_dialog;
        !d.stale && !d.hits.is_empty()
    }

    /// 复制辅助栏结果列表中当前选中项所在行的完整文字。
    pub(in crate::app) fn copy_docked_search_line(&mut self) {
        let d = &self.search_dialog;
        if d.stale {
            return;
        }
        let Some(place) = d.places.as_ref().and_then(|p| p.items.get(d.selected)) else {
            return;
        };
        let text = self
            .place_line_text(place)
            .unwrap_or_else(|| place.preview.clone());
        self.copy_search_text(text);
    }

    /// 复制辅助栏结果列表中的全部匹配行（同一行多处匹配仅输出一次）。
    pub(in crate::app) fn copy_all_docked_results(&mut self) {
        if !self.docked_has_results() {
            return;
        }
        let text = if self.search_dialog.pinned.is_none() {
            self.collect_engine_lines(&self.search_dialog.engine)
        } else {
            self.collect_docked_places_lines()
        };
        self.copy_search_text(text);
    }

    /// 将辅助栏结果列表整理后打开到新的可编辑未命名标签页，便于复制、筛选或保存。
    pub(in crate::app) fn open_docked_results_in_editor(&mut self) {
        if !self.docked_has_results() {
            return;
        }
        if self.search_dialog.pinned.is_none() {
            let query = self.search_dialog.query.text().to_owned();
            let (text, targets) = self.format_engine_results(&self.search_dialog.engine, &query);
            self.open_formatted_search_results(&query, &text, targets);
            return;
        }
        let Some(places) = self.search_dialog.places.as_ref() else {
            return;
        };
        let title = places.name.clone();
        let (text, targets) = self.format_docked_places_results(places);
        self.open_formatted_search_results(&title, &text, targets);
    }

    /// 对选中的一条执行辅助栏结果列表的右键菜单命令：弹出菜单时已选中点到的一行，菜单打开期间
    /// 插入新结果时它的序号会变。
    pub(in crate::app) fn run_docked_search_command(
        &mut self,
        command: crate::app::input::context_menu::MenuCommand,
    ) {
        use crate::app::input::context_menu::MenuCommand;
        let path = self
            .search_dialog
            .places
            .as_ref()
            .and_then(|p| p.items.get(self.search_dialog.selected))
            .map(|place| place.path.clone());
        match command {
            MenuCommand::OpenFiles => self.search_dialog_accept(),
            MenuCommand::Copy => self.copy_docked_search_line(),
            MenuCommand::CopyAllSearchResults => self.copy_all_docked_results(),
            MenuCommand::CopyPath | MenuCommand::CopyRelativePath => {
                if let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) {
                    self.copy_path(&path, command == MenuCommand::CopyRelativePath);
                }
            }
            MenuCommand::CopyFileName => {
                if let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) {
                    self.copy_file_names(&[path]);
                }
            }
            MenuCommand::RevealInTree => {
                if let Some(path) = path.filter(|p| !p.as_os_str().is_empty()) {
                    self.show_files();
                    self.reveal_path(&path);
                }
            }
            MenuCommand::OpenSearchInEditor => self.open_docked_results_in_editor(),
            _ => {}
        }
    }

    fn place_line_text(&self, place: &Place) -> Option<String> {
        if place.path.as_os_str().is_empty() {
            let id = self.search_dialog.pinned_bookmarks.and_then(|p| p.first)?;
            let doc = self.editor.document(id)?;
            let rope = doc.text().rope()?;
            return (place.line < rope.len_lines())
                .then(|| winc_core::text::line_slice(rope, place.line).to_string());
        }
        self.line_text(&place.path, place.line)
    }

    /// 同 [`App::place_line_text`]，从磁盘读取的文件按行缓存在 `disk` 中：同一文件相邻的各条只读
    /// 一次，单个文件或累计读取超过上限时返回 `None`。
    fn export_place_line<'a>(&self, place: &'a Place, disk: &mut DiskLines<'a>) -> Option<String> {
        use crate::app::workspace::global::{EXPORT_MAX_FILE_BYTES, EXPORT_MAX_TOTAL_BYTES};
        let path = place.path.as_path();
        if path.as_os_str().is_empty() || self.result_document(path).is_some() {
            return self.place_line_text(place);
        }
        if disk.path != Some(path) {
            let left = EXPORT_MAX_TOTAL_BYTES.saturating_sub(disk.read);
            disk.path = Some(path);
            disk.lines = (!winc_backend::is_remote(path))
                .then(|| winc_backend::fs::metadata(path).ok())
                .flatten()
                .filter(|m| m.len <= EXPORT_MAX_FILE_BYTES.min(left))
                .and_then(|m| {
                    let bytes = winc_backend::fs::read(path).ok()?;
                    disk.read += m.len;
                    let (decoded, _) = winc_editor::encoding::decode_unknown(&bytes);
                    Some(decoded.lines().map(str::to_owned).collect())
                })
                .unwrap_or_default();
        }
        disk.lines.get(place.line).cloned()
    }

    fn collect_docked_places_lines(&self) -> String {
        let Some(places) = self.search_dialog.places.as_ref() else {
            return String::new();
        };
        let mut out = String::new();
        let mut last: Option<(&std::path::Path, usize)> = None;
        let mut disk = DiskLines::default();
        for place in &places.items {
            if last == Some((place.path.as_path(), place.line)) {
                continue;
            }
            last = Some((place.path.as_path(), place.line));
            let text =
                (self.export_place_line(place, &mut disk)).unwrap_or_else(|| place.preview.clone());
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&text);
        }
        out
    }

    fn format_docked_places_results(
        &self,
        places: &Places,
    ) -> (
        String,
        Vec<Option<crate::app::workspace::global::SearchEditorTarget>>,
    ) {
        use crate::app::workspace::global::SearchEditorTarget;
        use std::fmt::Write;
        let mut out = String::new();
        let mut targets = Vec::new();
        let _ = writeln!(out, "# {} ({})", places.name, places.items.len());
        targets.push(None);
        let mut last_path: Option<&std::path::Path> = None;
        let mut last_line: Option<(&std::path::Path, usize)> = None;
        let mut disk = DiskLines::default();
        let untitled = self
            .search_dialog
            .pinned_bookmarks
            .and_then(|p| p.first)
            .map(winc_editor::untitled_key);
        for place in &places.items {
            if last_line == Some((place.path.as_path(), place.line)) {
                continue;
            }
            last_line = Some((place.path.as_path(), place.line));
            let target_path = if place.path.as_os_str().is_empty() {
                untitled.clone()
            } else {
                Some(place.path.clone())
            };
            if last_path != Some(place.path.as_path()) {
                let label = if place.relative.is_empty() {
                    place.path.to_string_lossy()
                } else {
                    std::borrow::Cow::Borrowed(place.relative.as_str())
                };
                out.push('\n');
                targets.push(None);
                let _ = writeln!(out, "{label}:");
                targets.push(target_path.as_ref().map(|path| SearchEditorTarget {
                    path: path.clone(),
                    line: None,
                    text_col: None,
                }));
                last_path = Some(place.path.as_path());
            }
            let full = self.export_place_line(place, &mut disk);
            let text = full.as_deref().unwrap_or(&place.preview);
            let prefix = format!("  {:>4}: ", place.line + 1);
            let _ = writeln!(out, "{prefix}{text}");
            targets.push(target_path.map(|path| SearchEditorTarget {
                path,
                line: Some(place.line),
                text_col: full.is_some().then_some(prefix.len()),
            }));
        }
        (out, targets)
    }
}
