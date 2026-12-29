//! Vim 模式与编辑区之外的部分的配合：列表中的移动、焦点在侧栏、编辑区与辅助栏之间的移动、
//! 上一个活动的文档、跨文件的大写标记，以及由命令表生成的帮助页。

use std::fmt::Write as _;
use std::path::PathBuf;

use winc_core::Lines;
use winc_editor::DocumentId;
use winc_i18n::t;
use winc_vim::command::ENTRIES;
use winc_vim::{Focusing, Kind, Mode, Support};
use winit::keyboard::{Key, ModifiersState, NamedKey};

use super::shared;
use crate::app::{App, Focus};
use winc_keymap::Action;

/// Vim 模式下文件树中的文件操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TreeAction {
    /// 在选中的目录（选中文件时为其所在的目录）中新建文件。
    NewFile,
    /// 在选中的目录中新建目录。
    NewFolder,
    /// 重命名选中的项。
    Rename,
    /// 删除选中的各项（先询问）。
    Delete,
    /// 在选中的目录中查找。
    FindInFolder,
    /// 打开文件树的过滤框。
    Filter,
    /// 开始或结束可视选择：之后的移动扩展选区。
    Visual,
}

impl TreeAction {
    /// 返回命令一览中的说明，与右键菜单中的同一项相同。
    fn label(self) -> &'static str {
        use crate::app::input::context_menu::MenuCommand;
        match self {
            TreeAction::NewFile => MenuCommand::NewFile.label(),
            TreeAction::NewFolder => MenuCommand::NewFolder.label(),
            TreeAction::Rename => MenuCommand::Rename.label(),
            TreeAction::Delete => MenuCommand::Delete.label(),
            TreeAction::FindInFolder => MenuCommand::FindInFolder.label(),
            TreeAction::Filter => t!("workspace-tree-filter"),
            TreeAction::Visual => t!("workspace-tree-visual"),
        }
    }
}

/// 文件树中文件操作的按键，沿用 netrw 的约定：`%` 新建文件、`d` 新建目录、`R` 重命名、
/// `D` 删除；`/` 在选中的目录中查找。`f` 按名称筛选，同 nvim-tree；`v` `V` 可视选择，之后的
/// 文件操作作用于选中的各项。
const TREE_KEYS: [(char, TreeAction); 8] = [
    ('%', TreeAction::NewFile),
    ('d', TreeAction::NewFolder),
    ('R', TreeAction::Rename),
    ('D', TreeAction::Delete),
    ('/', TreeAction::FindInFolder),
    ('f', TreeAction::Filter),
    ('v', TreeAction::Visual),
    ('V', TreeAction::Visual),
];

/// Vim 模式下按方向键移动的位置：列表与只读的视图。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listed {
    /// 文件树。
    Tree,
    /// 搜索结果。
    Results,
    /// 大纲。
    Outline,
    /// 改动列表。
    Changes,
    /// Git 日志与文件历史：在标签页中或 Git 面板中。
    Log,
    /// 普通模式中的「在文件中查找」对话框：字母键在结果中移动，不输入查询。
    Dialog,
    /// 辅助栏的「搜索」标签中的查找结果。
    Dock,
    /// 插件页面中的树形列表。
    PageTree,
    /// 编辑区中不显示文字、Vim 层不处理的视图：只读的预览、PDF、表格、十六进制视图等。只上下
    /// 移动和翻页。
    View,
}

impl App {
    /// 返回焦点所在、可以用 Vim 的按键移动的位置；不是这类位置时返回 `None`。
    fn vim_listed(&self) -> Option<Listed> {
        match self.focus {
            Focus::Tree => Some(Listed::Tree),
            Focus::Results => Some(Listed::Results),
            Focus::Outline => Some(Listed::Outline),
            Focus::CommitList => Some(Listed::Changes),
            Focus::SearchDialog | Focus::SearchMask | Focus::SearchExclude
                if self.search_dialog_normal() =>
            {
                Some(Listed::Dialog)
            }
            Focus::SearchDock => Some(Listed::Dock),
            Focus::SidebarPage
            | Focus::SectionPage(_)
            | Focus::PanelPage
            | Focus::DockPage
            | Focus::Editor
                if self.page_tree_focused() =>
            {
                Some(Listed::PageTree)
            }
            Focus::GitPanel if self.log_active() => Some(Listed::Log),
            Focus::Editor if self.log_active() && !self.git.panel.docked => Some(Listed::Log),
            Focus::Editor
                if self
                    .editor
                    .active()
                    .is_some_and(|doc| !doc.shows_text() && !doc.terminal)
                    && !self.vim_applies()
                    && !self.diff_active()
                    && !self.combined_active()
                    && !self.canvas_focused() =>
            {
                Some(Listed::View)
            }
            _ => None,
        }
    }

    /// Vim 模式下把列表或只读视图中的按键 `key` 换成对应的方向键并交给原有的处理，返回按键
    /// 是否已处理。
    ///
    /// `j` `k` 上下移动，`gg` `G` 到首尾，`Ctrl-D` `Ctrl-U` `Ctrl-F` `Ctrl-B` 翻页；列表中另有
    /// `o` 打开，可以折叠的列表中另有 `h` `l` 收起展开，文件树中另有文件操作（见
    /// [`TREE_KEYS`]）。普通模式中的查找对话框里 `i` `a` 回到输入，`I` `A` 回到输入的开头、
    /// 末尾，其余字符不输入。`Ctrl-W` 之后的 `h` `l` `j` `k` `w` 移动焦点。其余的按键不处理。
    pub(in crate::app) fn vim_list_key(&mut self, key: &Key, base: &str) -> bool {
        let modifiers = self.pointer.modifiers;
        let listed = self.vim_listed();
        let mac = cfg!(target_os = "macos");
        let handle = &self.config.vim_handle_keys;
        let claims = |c: char| super::claims(winc_vim::Key::ctrl(c), mac, handle);
        let Some(state) = &mut self.vim else {
            return false;
        };
        let prefix = state.list_prefix.take();
        let Some(listed) = listed.filter(|_| !modifiers.super_key() && !modifiers.alt_key()) else {
            return false;
        };
        let Key::Character(text) = key else {
            return false;
        };
        let typed = text.chars().next().unwrap_or(' ');
        let ctrl = modifiers.control_key();
        if listed == Listed::Tree
            && prefix.is_none()
            && !ctrl
            && let Some(&(_, action)) = TREE_KEYS.iter().find(|(key, _)| *key == typed)
        {
            self.vim_tree_action(action);
            return true;
        }
        if listed == Listed::Dialog
            && prefix.is_none()
            && !ctrl
            && matches!(typed, 'i' | 'a' | 'I' | 'A')
        {
            let query = &mut self.search_dialog.query;
            match typed {
                'I' => query.set_caret(0, false),
                'A' => query.set_caret(query.text().len(), false),
                _ => {}
            }
            self.search_dialog.vim_normal = false;
            self.reset_blink();
            self.request_redraw();
            return true;
        }
        let list = listed != Listed::View;
        let folds = !matches!(listed, Listed::View | Listed::Dialog | Listed::Dock);
        let named = match (prefix, ctrl, base) {
            (Some('w'), ..) => {
                let focusing = match base {
                    "h" => Some(Focusing::Left),
                    "l" => Some(Focusing::Right),
                    "j" => Some(Focusing::Down),
                    "k" => Some(Focusing::Up),
                    "w" => Some(Focusing::Next),
                    _ => None,
                };
                if let Some(focusing) = focusing {
                    self.vim_focus(focusing);
                }
                return true;
            }
            // `Ctrl` 键的归属与编辑区相同。
            (_, true, "w") if claims('w') => {
                state.list_prefix = Some('w');
                return true;
            }
            (None, true, "d") if claims('d') => NamedKey::PageDown,
            (None, true, "f") if claims('f') => NamedKey::PageDown,
            (None, true, "u") if claims('u') => NamedKey::PageUp,
            (None, true, "b") if claims('b') => NamedKey::PageUp,
            (_, true, _) => return false,
            (Some('g'), _, _) if typed == 'g' => NamedKey::Home,
            (Some('g'), ..) => return true,
            (None, ..) if typed == 'g' => {
                state.list_prefix = Some('g');
                return true;
            }
            (None, ..) => match typed {
                'j' => NamedKey::ArrowDown,
                'k' => NamedKey::ArrowUp,
                'G' => NamedKey::End,
                'h' if folds => NamedKey::ArrowLeft,
                'l' if folds => NamedKey::ArrowRight,
                'o' if list => NamedKey::Enter,
                // 普通模式中的对话框不输入查询。
                _ => return listed == Listed::Dialog,
            },
            _ => return false,
        };
        let key = Key::Named(named);
        // 换成的方向键不带原按键的修饰键（例如 `G` 带来的 `Shift` 不应扩选，
        // `Ctrl-D` 带来的 `Ctrl` 不应算作组合键）；文件树的可视选择中带 `Shift`，扩展选区。
        let visual = listed == Listed::Tree && state.tree_visual;
        self.pointer.modifiers = match visual {
            true => ModifiersState::SHIFT,
            false => ModifiersState::empty(),
        };
        match listed {
            Listed::Tree => self.on_key_tree(&key, false),
            Listed::Results => self.results_key(&key),
            Listed::Outline => self.outline_key(&key),
            Listed::Changes => self.commit_list_key(&key),
            Listed::Log => self.log_key(&key),
            Listed::Dialog | Listed::Dock => self.search_list_key(&key),
            Listed::PageTree => {
                self.page_key(&key);
            }
            Listed::View => {
                let event = crate::app::input::keyboard::EditorKey {
                    key: &key,
                    text: None,
                    repeat: false,
                };
                self.on_key_editor(&event, false);
            }
        }
        self.pointer.modifiers = modifiers;
        self.request_redraw();
        true
    }

    /// 执行文件树中的文件操作 `action`，作用于选中的行。
    fn vim_tree_action(&mut self, action: TreeAction) {
        match action {
            TreeAction::NewFile => self.start_new_entry(false),
            TreeAction::NewFolder => self.start_new_entry(true),
            TreeAction::Rename => {
                self.run_action(Action::RenameFile);
            }
            TreeAction::Delete => {
                self.end_tree_visual();
                self.run_action(Action::DeleteFile);
            }
            TreeAction::FindInFolder => {
                self.run_action(Action::FindInFolder);
            }
            TreeAction::Filter => self.open_tree_filter(),
            TreeAction::Visual if self.end_tree_visual() => {}
            TreeAction::Visual => {
                // 从选中的行开始：它成为扩展选区的起点。
                if let Some(ws) = &mut self.editor.workspace {
                    ws.select(ws.selected.or((!ws.rows().is_empty()).then_some(0)));
                }
                if let Some(state) = &mut self.vim {
                    state.tree_visual = true;
                }
            }
        }
        self.request_redraw();
    }

    /// 结束文件树的可视选择，选区收回到当前行；返回之前是否在可视选择中。
    pub(in crate::app) fn end_tree_visual(&mut self) -> bool {
        let Some(state) = self.vim.as_mut().filter(|state| state.tree_visual) else {
            return false;
        };
        state.tree_visual = false;
        if let Some(ws) = &mut self.editor.workspace {
            ws.select(ws.selected);
        }
        true
    }

    /// 把焦点移到侧栏、编辑区或辅助栏。
    pub(super) fn vim_focus(&mut self, focusing: Focusing) {
        use crate::app::AuxTab;
        use crate::app::terminal::Dock;

        let editor = self.editor.active.is_some();
        let to_editor = |app: &mut App| {
            if editor {
                app.set_focus(Focus::Editor);
            }
        };
        let in_terminal = self.focus.in_terminal();
        let in_editor = self.focus == Focus::Editor;
        let covered = self.terminal.fullscreen_dock().is_some();
        let right = Dock::ALL
            .into_iter()
            .find(|&dock| self.dock_right(dock) && self.terminal.dock_visible(dock));
        match focusing {
            Focusing::Left => {
                let tab = right.and_then(|dock| self.shown_aux_tab_in(dock));
                let in_right = matches!(
                    (self.focus, tab),
                    (Focus::SearchDock, Some(AuxTab::Result(_)))
                        | (Focus::Outline, Some(AuxTab::Outline))
                );
                if in_right && editor && !covered {
                    self.set_focus(Focus::Editor);
                } else {
                    self.run_action(Action::FocusSidebar);
                }
            }
            Focusing::Right if in_editor => {
                if let Some(dock) = right {
                    match self.shown_aux_tab_in(dock) {
                        Some(tab) => self.show_aux_tab(tab),
                        None => self.focus_terminal_dock(dock),
                    }
                }
            }
            Focusing::Right if covered => {}
            Focusing::Right | Focusing::Up => to_editor(self),
            Focusing::Down if !in_terminal => {
                self.run_action(Action::ToggleTerminal);
            }
            Focusing::Down => {}
            // 依次轮换：侧栏、编辑区、可见的默认面板和另一侧面板。
            Focusing::Next if in_editor && self.terminal.dock_visible(Dock::Primary) => {
                self.run_action(Action::ToggleTerminal);
            }
            Focusing::Next
                if self.terminal.dock_visible(Dock::Other)
                    && (in_editor
                        || (in_terminal && self.terminal_action_dock() == Dock::Primary)) =>
            {
                self.focus_terminal_dock(Dock::Other);
            }
            Focusing::Next if in_editor || in_terminal => {
                self.run_action(Action::FocusSidebar);
            }
            Focusing::Next => to_editor(self),
        }
        self.reset_blink();
        self.request_redraw();
    }

    /// 切换到上一个活动的文档；没有或已关闭时提示。
    pub(super) fn vim_alternate(&mut self) {
        let previous = self.vim.as_ref().and_then(|state| state.previous);
        match previous.and_then(|id| self.editor.index_of(id)) {
            Some(index) => self.activate_tab(index),
            None => self.flash(t!("editor-vim-no-buffer")),
        }
    }

    /// 大写标记 `name` 设在了当前文档的位置 `pos`：记下路径与行列，其他文档中的同名标记作废。
    pub(super) fn vim_set_global_mark(&mut self, name: char, pos: usize) {
        let Some(doc) = self.vim_document() else {
            return;
        };
        let (id, path) = (doc.id, doc.path.clone());
        let (line, col) = doc.text().pos_to_line_col(pos.min(doc.text().end_pos()));
        for other in &mut self.editor.documents {
            if other.id != id {
                other.clear_modal_mark(name);
            }
        }
        // 没有保存过的文档没有路径，标记只在该文档中有效。
        let Some(path) = path else {
            return;
        };
        self.vim_store_mark(name, path, line, col);
    }

    /// 把大写标记写入状态文件；内容没有变化时不写。
    fn vim_store_mark(&mut self, name: char, path: PathBuf, line: usize, col: usize) {
        let entry = (name, path, line, col);
        if self.state.vim_marks.contains(&entry) {
            return;
        }
        self.update_state(move |state| {
            state.vim_marks.retain(|mark| mark.0 != name);
            state.vim_marks.push(entry);
            state.vim_marks.sort();
        });
    }

    /// 把状态文件中属于 Vim 层操作的文档的大写标记设到该文档上，之后随编辑移动；文档尚未
    /// 读入时返回假。
    pub(super) fn vim_attach_marks(&mut self) -> bool {
        let Some(index) = self.vim_target().or(self.editor.active) else {
            return true;
        };
        let doc = &mut self.editor.documents[index];
        if doc.is_pending() {
            return false;
        }
        let Some(path) = doc.path.clone() else {
            return true;
        };
        for (name, at, line, col) in &self.state.vim_marks {
            if *at == path && doc.modal_mark(*name).is_none() {
                let pos = doc.text().line_col_to_pos(*line, *col);
                doc.set_modal_mark(*name, pos);
            }
        }
        true
    }

    /// 各窗口共用的历史为空时，读入状态文件中的命令行历史与查找历史；Vim 模式关闭时不做任何事。
    pub(crate) fn vim_restore_history(&mut self) {
        if self.vim.is_none() {
            return;
        }
        let mut shared = shared();
        if shared.search_history().is_empty() && shared.command_history().is_empty() {
            let (searches, commands) = (&self.state.vim_searches, &self.state.vim_commands);
            shared.restore_history(searches.clone(), commands.clone());
        }
    }

    /// 把各文档中大写标记移动后的位置、命令行历史与查找历史写入状态文件；内容没有变化时
    /// 不写。窗口关闭、退出与关闭 Vim 模式之前调用，Vim 模式关闭时不做任何事。
    pub(in crate::app) fn vim_persist(&mut self) {
        if self.vim.is_none() {
            return;
        }
        let ids: Vec<DocumentId> = self.editor.documents.iter().map(|doc| doc.id).collect();
        for id in ids {
            self.vim_store_marks(id);
        }
        let (searches, commands) = {
            let shared = shared();
            let (searches, commands) = (shared.search_history(), shared.command_history());
            (searches.to_vec(), commands.to_vec())
        };
        if self.state.vim_searches != searches || self.state.vim_commands != commands {
            self.update_state(move |state| {
                state.vim_searches = searches;
                state.vim_commands = commands;
            });
        }
    }

    /// 文档 `id` 中的大写标记随编辑移动过时，把新的位置写入状态文件；离开或关闭该文档时
    /// 调用。
    pub(in crate::app) fn vim_store_marks(&mut self, id: DocumentId) {
        let Some(doc) = self.editor.documents.iter().find(|doc| doc.id == id) else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            return;
        };
        let text = doc.text();
        let moved: Vec<(char, usize, usize)> = (doc.modal_marks().into_iter())
            .filter(|(name, _)| name.is_ascii_uppercase())
            .map(|(name, pos)| {
                let (line, col) = text.pos_to_line_col(pos);
                (name, line, col)
            })
            .collect();
        for (name, line, col) in moved {
            let owned = (self.state.vim_marks.iter()).any(|mark| mark.0 == name && mark.1 == path);
            if owned {
                self.vim_store_mark(name, path.clone(), line, col);
            }
        }
    }

    /// 跳转到大写标记 `name`：打开所在的文件并把光标放到标记处；`whole_line` 为真时落在所在
    /// 行的第一个非空白字符上。
    pub(super) fn vim_goto_global_mark(&mut self, name: char, whole_line: bool) {
        let found = self.state.vim_marks.iter().find(|mark| mark.0 == name);
        let Some((_, path, line, col)) = found.cloned() else {
            return self.flash(t!("editor-vim-no-mark", name = name.to_string()));
        };
        let open = (self.editor.documents.iter()).position(|doc| doc.path.as_ref() == Some(&path));
        match open {
            Some(index) => self.activate_tab(index),
            None if self.may_be_file(&path) => self.open_path(&path),
            None => return self.flash(t!("editor-vim-no-file")),
        }
        self.jumps.navigation.mark_jump();
        self.set_focus(Focus::Editor);
        self.when_loaded(move |app| {
            let Some(doc) = app.editor.active_mut() else {
                return;
            };
            let text = doc.text();
            let marked = text.line_col_to_pos(line, col);
            let row = text.line_of(marked);
            let pos = if whole_line {
                let indent = text.line_content(row).slice().to_string();
                let blanks = indent.chars().take_while(|c| matches!(c, ' ' | '\t'));
                text.line_start(row) + blanks.count()
            } else {
                marked
            };
            // 标记之后随该文档的编辑移动。
            doc.set_modal_mark(name, marked);
            app.scroll_to_line(row, 1.0 / 3.0, true);
            app.select(pos, pos);
        });
    }

    /// 返回不在当前文档中的大写标记：名字、路径与行号，供 `:marks` 列出。
    pub(super) fn vim_other_marks(&self) -> Vec<(char, String)> {
        let current = self.vim_document().and_then(|doc| doc.path.as_ref());
        (self.state.vim_marks.iter())
            .filter(|mark| Some(&mark.1) != current)
            .map(|(name, path, line, _)| (*name, format!("{}:{}", path.display(), line + 1)))
            .collect()
    }

    /// `:help`：在只读标签中显示由命令表生成的命令一览。
    pub(super) fn vim_show_help(&mut self) {
        let text = help_text();
        self.editor.show_output(t!("editor-vim-help-title"), &text);
        self.set_focus(Focus::Editor);
        self.relayout();
        self.ensure_caret_visible();
    }
}

/// 返回命令一览的文本：命令表中的每条记录一行，其后是命令行的命令与 `:set` 的选项。
fn help_text() -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{}\n", t!("editor-vim-help-title"));
    let _ = writeln!(out, "{}\n", t!("editor-vim-help-modes"));
    let header = (
        t!("editor-vim-help-keys"),
        t!("editor-vim-help-mode"),
        t!("editor-vim-help-kind"),
        t!("editor-vim-help-status"),
    );
    let _ = writeln!(
        out,
        "{:<14}{:<10}{:<14}{}",
        header.0, header.1, header.2, header.3
    );
    for entry in ENTRIES {
        let modes: String = [
            (Mode::Normal, "N "),
            (Mode::Visual, "V "),
            (Mode::OperatorPending, "O "),
            (Mode::Insert, "I "),
        ]
        .iter()
        .filter(|(mode, _)| entry.modes.contains(*mode))
        .map(|(_, letter)| *letter)
        .collect();
        let (keys, kind) = match entry.kind {
            Kind::Motion(_) => (entry.keys, t!("editor-vim-help-motion")),
            Kind::TextObject(_) => (entry.keys, t!("editor-vim-help-object")),
            Kind::Register | Kind::Force(_) => (entry.keys, t!("editor-vim-help-prefix")),
            // 成对符号在等待动作时接在 `y` `d` `c` 之后。
            Kind::Surround if entry.modes.contains(Mode::OperatorPending) => {
                ("ys ds cs", t!("editor-vim-help-operator"))
            }
            Kind::Operator(_)
            | Kind::LineOperator(_)
            | Kind::WideOperator(..)
            | Kind::SmallDelete
            | Kind::Synonym(..)
            | Kind::Surround => (entry.keys, t!("editor-vim-help-operator")),
            Kind::Action(_) => (entry.keys, t!("editor-vim-help-command")),
        };
        let status = match entry.support {
            Support::Supported => t!("editor-vim-help-supported"),
            _ => t!("editor-vim-help-unsupported"),
        };
        let _ = writeln!(out, "{keys:<14}{modes:<10}{kind:<14}{status}");
    }
    let _ = writeln!(out, "\n{}\n", t!("editor-vim-help-ex"));
    for (name, min) in winc_vim::ex::command_names() {
        let (short, rest) = name.split_at(min.min(name.len()));
        let _ = if rest.is_empty() {
            writeln!(out, ":{short}")
        } else {
            writeln!(out, ":{short}[{rest}]")
        };
    }
    let _ = writeln!(out, ":>  :<  :&  :&&  :#");
    let _ = writeln!(out, "\n{}\n", t!("editor-vim-help-lists"));
    let lists = [
        ("j k", t!("editor-vim-help-list-move")),
        ("gg G", t!("editor-vim-help-list-ends")),
        ("<C-d> <C-u>", t!("editor-vim-help-list-page")),
        ("h l", t!("editor-vim-help-list-fold")),
        ("o <CR>", t!("editor-vim-help-list-open")),
        ("<C-w>{hjklw}", t!("editor-vim-help-list-focus")),
    ];
    for (keys, what) in lists {
        let _ = writeln!(out, "{keys:<14}{what}");
    }
    let _ = writeln!(out, "\n{}\n", t!("editor-vim-help-tree"));
    for (key, action) in TREE_KEYS {
        let _ = writeln!(out, "{key:<14}{}", action.label());
    }
    let _ = writeln!(out, "\n{}\n", t!("editor-vim-help-options"));
    for (name, short) in winc_vim::option_list() {
        let _ = if name == short {
            writeln!(out, "{name}")
        } else {
            writeln!(out, "{name}  ({short})")
        };
    }
    out
}
