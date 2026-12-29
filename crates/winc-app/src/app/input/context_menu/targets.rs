//! 右键点中的是什么：各区域按指针位置返回菜单的目标，需要时先选中点到的项。

use super::*;

impl App {
    /// 返回右键点击的最近列表条目。
    pub(super) fn recent_context_target(&self, x: f32, y: f32) -> Option<MenuTarget> {
        let entry = if self.overlays.picker.open {
            if !self.overlays.picker.folders() {
                return self.snippet_context_target(x, y);
            }
            let parts = crate::app::workspace::picker::picker_parts(self, self.layout.picker);
            if !parts.list.contains(x, y) {
                return None;
            }
            let row = parts.row_at(y, winc_layout::drawn_scroll(self.overlays.picker.scroll))?;
            self.recent_entry(*self.overlays.picker.hits.get(row)?)?
        } else {
            if self.blocks_context_menu(x, y) {
                return self.snippet_context_target(x, y);
            }
            match hit(&self.hits.start, x, y)? {
                StartAction::Recent(i) | StartAction::Forget(i) => {
                    Recent::Folder(self.state.recent.get(i)?)
                }
                StartAction::RecentFile(i) | StartAction::ForgetFile(i) => {
                    Recent::File(self.state.recent_files.get(i)?)
                }
                _ => return None,
            }
        };
        Some(match entry {
            Recent::Folder(path) => MenuTarget::Recent(path.to_path_buf(), true),
            Recent::File(path) => MenuTarget::Recent(path.to_path_buf(), false),
        })
    }

    /// 右键点在搜索面板的一个结果行上（含写全名时伸出侧栏的一段）：选中这一行，焦点给结果
    /// 列表，返回它（文件路径，第几处匹配）。
    pub(super) fn search_context_target(
        &mut self,
        x: f32,
        y: f32,
    ) -> Option<(PathBuf, Option<usize>)> {
        if !self.panel_shown() {
            return None;
        }
        let in_list = self.panel_parts().results.contains(x, y) && self.panel_rect().contains(x, y);
        if !in_list && !self.in_result_overflow(x, y) {
            return None;
        }
        let index = self.result_row_at(y)?;
        self.panels.global.select_row(index);
        self.set_focus(Focus::Results);
        self.panels.global.selected.clone()
    }

    /// 右键点在底部面板「搜索」结果列表的一行上：选中这一行，焦点给结果列表，返回行号。
    pub(super) fn search_dock_context_target(&mut self, x: f32, y: f32) -> Option<usize> {
        let Some(crate::app::workspace::search_dialog::DialogPart::Row(index)) =
            self.docked_part_at(x, y)
        else {
            return None;
        };
        if self.search_dialog.stale {
            return None;
        }
        self.search_dialog.picked = true;
        self.search_dialog_select(index);
        self.set_focus(Focus::SearchDock);
        Some(index)
    }

    /// 右键点在提交视图里的一条储藏上：返回它是第几条储藏。
    pub(super) fn stash_context_target(&self, x: f32, y: f32) -> Option<usize> {
        if !self.commit_shown() || self.git.commit.hits_generation != self.git.generation {
            return None;
        }
        match hit(&self.hits.commit, x, y)? {
            CommitTarget::Stash(i) | CommitTarget::StashApply(i) | CommitTarget::StashMenu(i) => {
                Some(i)
            }
            _ => None,
        }
    }

    /// 右键点在提交视图里一个仓库的标题行上（标题、折叠箭头、分支或勾选框）：返回该仓库的
    /// 根目录。多仓库时才有这些行；当前仓库与其他仓库、没有更改的仓库都一样，不切换当前仓库。
    pub(super) fn commit_repository_target(&self, x: f32, y: f32) -> Option<PathBuf> {
        if !self.commit_shown() || self.git.commit.hits_generation != self.git.generation {
            return None;
        }
        match hit(&self.hits.commit, x, y)? {
            CommitTarget::CurrentRepository
            | CommitTarget::CurrentFold
            | CommitTarget::CurrentBranch
            | CommitTarget::CurrentCheck => self.git.root.clone(),
            CommitTarget::OtherRepository(i)
            | CommitTarget::OtherFold(i)
            | CommitTarget::OtherBranch(i)
            | CommitTarget::OtherGroupCheck(i) => self.git.repositories.get(i).cloned(),
            _ => None,
        }
    }

    /// 右键点在提交视图分组标题行上（勾选式下的默认列表或自定义列表，含空列表与其他仓库）：
    /// 返回所属仓库根目录和分组。
    pub(super) fn commit_group_target(
        &self,
        x: f32,
        y: f32,
    ) -> Option<(PathBuf, crate::app::CommitGroup)> {
        if !self.commit_shown()
            || self.git.commit.staging()
            || self.git.commit.hits_generation != self.git.generation
        {
            return None;
        }
        match hit(&self.hits.commit, x, y)? {
            CommitTarget::Group(group) | CommitTarget::GroupCheck(group)
                if matches!(
                    group,
                    crate::app::CommitGroup::Changes | crate::app::CommitGroup::Custom(_)
                ) =>
            {
                Some((self.git.root.clone()?, group))
            }
            CommitTarget::OtherGroup(repo, group) | CommitTarget::OtherGroupFiles(repo, group) => {
                let mapped = match group {
                    crate::app::OtherGroup::Changes => crate::app::CommitGroup::Changes,
                    crate::app::OtherGroup::Custom(id) => crate::app::CommitGroup::Custom(id),
                    _ => return None,
                };
                Some((self.git.repositories.get(repo)?.clone(), mapped))
            }
            _ => None,
        }
    }

    /// 右键点在提交视图改动列表里的一个文件上：选中它（不打开预览），返回它的路径。
    ///
    /// 点击目录或组标题时选中其下的各个文件，返回第一个文件的路径。
    pub(super) fn commit_context_target(&mut self, x: f32, y: f32) -> Option<PathBuf> {
        if !self.panels.sidebar.visible
            || self.panels.sidebar.view != SidebarView::Commit
            || self.git.commit.hits_generation != self.git.generation
        {
            return None;
        }
        let (index, path) = match hit(&self.hits.commit, x, y)? {
            target @ (CommitTarget::OtherFile(..)
            | CommitTarget::OtherStagedFile(..)
            | CommitTarget::OtherCheck(..)) => {
                return self.select_other_file(target, true);
            }
            CommitTarget::File(i) | CommitTarget::Check(i) => {
                (i, self.git.status.as_ref()?.entries.get(i)?.path.clone())
            }
            // 目录：菜单作用于它下面的各个文件（都已在选区里时作用于整个选区）。
            CommitTarget::Dir(row) | CommitTarget::DirCheck(row) => {
                let files = self.commit_dir_files(row);
                let first = files.first()?.clone();
                if !files.iter().all(|f| self.commit_is_selected(f)) {
                    self.select_commit_files(files);
                }
                self.set_focus(Focus::CommitList);
                return Some(first);
            }
            // 组标题的处理方式同目录：菜单作用于组内的各个文件，组收起时同样适用。
            CommitTarget::Group(group) | CommitTarget::GroupCheck(group) => {
                let root = self.git.root.as_deref();
                let files: Vec<PathBuf> = self
                    .git
                    .status
                    .as_ref()?
                    .entries
                    .iter()
                    .filter(|e| self.git.commit.group_holds(root, group, e))
                    .map(|e| e.path.clone())
                    .collect();
                let first = files.first()?.clone();
                if !files.iter().all(|f| self.commit_is_selected(f)) {
                    self.select_commit_files(files);
                }
                self.set_focus(Focus::CommitList);
                return Some(first);
            }
            _ => return None,
        };
        // 点在选区里的文件上时菜单作用于选中的各个文件，否则只选这一个。
        if !self.commit_is_selected(&path) {
            self.git.commit.clear_selection();
            self.set_commit_cursor(&path, self.commit_file_row_at(y, index));
            self.git.commit.selected = Some(path.clone());
        }
        self.set_focus(Focus::CommitList);
        Some(path)
    }

    /// 返回右键点击处所在的编辑区文档；该位置不应弹出编辑区菜单时返回 `None`。
    ///
    /// 点在选区外时光标先移到点击处；点在选区内时保留选区，菜单作用于该选区。不显示文本的
    /// 文档没有菜单。
    pub(super) fn editor_context_target(&mut self, x: f32, y: f32) -> Option<DocumentId> {
        let l = self.layout;
        if !l.editor.contains(x, y) {
            return None;
        }

        if self.hex_active() {
            if let Some(at) = self.hex_byte_at(x, y) {
                let inside = (self.editor.active().and_then(|d| d.hex.as_deref()))
                    .is_some_and(|v| v.selection().contains(&at));
                if !inside {
                    self.hex_press(x, y);
                    self.pointer.drag = Drag::None;
                }
            }
            return self.editor.active().map(|d| d.id);
        }
        let pos = self.pos_at(x.max(l.text.x), y)?;
        let doc = self.editor.active_mut()?;
        if !doc.shows_text() {
            return None;
        }
        let inside = (doc.selections().0.iter()).any(|s| (s.from()..=s.to()).contains(&pos));
        if !inside {
            doc.selection = Selection::point(pos);
            doc.goal_cell = None;
        }
        let id = doc.id;

        self.set_focus(Focus::Editor);
        self.ime.preedit.clear();
        Some(id)
    }

    /// 右键点在终端的标签上：它成为正在看的标签，返回它的编号。
    pub(super) fn aux_tab_context_target(&self, x: f32, y: f32) -> Option<crate::app::AuxTab> {
        use crate::app::terminal::HeaderHit;
        match winc_layout::hit(self.terminal_hits_at(x, y), x, y)? {
            HeaderHit::AuxTab(tab) | HeaderHit::AuxClose(tab) => Some(tab),
            _ => None,
        }
    }

    /// 右键点在文件树下方大纲的标题行上。
    pub(super) fn outline_header_context_target(&self, x: f32, y: f32) -> bool {
        !self.outline_docked()
            && winc_layout::hit(&self.hits.outline, x, y) == Some(crate::app::OutlineTarget::Header)
    }

    /// 右键点在终端标签栏的标签上：切换到它，返回它的编号和是否为拆分出的终端那一行。
    pub(super) fn terminal_tab_context_target(&mut self, x: f32, y: f32) -> Option<(u16, bool)> {
        use crate::app::terminal::HeaderHit;
        // 右键点在正在改名的输入框上：焦点和输入框都不动，也没有标签菜单。
        if self.field_at(x, y) == Some(Focus::TerminalRename) {
            return None;
        }
        let (index, pane) = match winc_layout::hit(self.terminal_hits_at(x, y), x, y)? {
            HeaderHit::Tab(i) | HeaderHit::Close(i) => (i, false),
            // 拆分出的终端：先换到前台，菜单作用于它。
            HeaderHit::Pane(i, at) | HeaderHit::ClosePane(i, at) => {
                self.select_terminal_pane(i, at);
                (i, true)
            }
            _ => return None,
        };
        self.activate_terminal_tab(index);
        self.set_focus(Focus::Terminal);
        self.terminal.tabs.get(index).map(|t| (t.id, pane))
    }

    /// 右键点在终端工具栏的「+」按钮上且存在可选 Shell / SSH 时，弹出 Shell 菜单。
    pub(super) fn terminal_new_context_target(&mut self, x: f32, y: f32) -> bool {
        use crate::app::terminal::HeaderHit;
        winc_layout::hit(self.terminal_hits_at(x, y), x, y) == Some(HeaderHit::New)
            && self.terminal_menu_shown()
    }

    /// 右键点在终端面板的网格上（标签栏以下）：焦点给终端，弹终端的菜单；返回点着的命令块。
    ///
    /// 程序要了鼠标时右键已经上报给程序了，到不了这里（按着 `⇧` 时才到）。
    pub(super) fn terminal_context_target(&mut self, x: f32, y: f32) -> Option<(u16, Option<u32>)> {
        let hit = self.terminal_contains(x, y)
            && y >= self.terminal_view().y
            && self.terminal.tab().is_some();
        if !hit {
            return None;
        }
        self.set_focus(Focus::Terminal);
        Some((self.terminal.tab()?.id, self.terminal_block_under(x, y)))
    }
}

/// 页面下拉框和预览提供者菜单的 `count` 个选项。
pub(super) fn page_options(count: usize) -> Vec<MenuEntry> {
    (0..count)
        .map(|i| MenuEntry::Item(MenuCommand::PageOption(i), true))
        .collect()
}

/// 按分组组织页面下拉框选项：同组归并到同一分组标题下（按首次出现顺序），保留原始选项序号。
pub(super) fn page_grouped_options(
    count: usize,
    groups: Option<&[Option<String>]>,
) -> Vec<MenuEntry> {
    let Some(groups) = groups.filter(|g| g.len() == count && g.iter().any(Option::is_some)) else {
        return page_options(count);
    };
    let mut order: Vec<Option<&str>> = Vec::new();
    let mut buckets: Vec<Vec<usize>> = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        let key = group.as_deref().filter(|s| !s.trim().is_empty());
        if let Some(pos) = order.iter().position(|&k| k == key) {
            buckets[pos].push(i);
        } else {
            order.push(key);
            buckets.push(vec![i]);
        }
    }
    let mut entries = Vec::with_capacity(count + order.len() * 2);
    for (at, (group, indices)) in order.into_iter().zip(buckets).enumerate() {
        if at > 0 {
            entries.push(MenuEntry::Separator);
        }
        if let Some(title) = group {
            entries.push(MenuEntry::Header(title.to_owned()));
        }
        for i in indices {
            entries.push(MenuEntry::Item(MenuCommand::PageOption(i), true));
        }
    }
    entries
}
