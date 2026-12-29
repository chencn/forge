//! 命令行的输入条与交给应用执行的命令：历史、补全、寄存器的插入，文件与标签的命令、选项、
//! 列表，以及配置中的映射。

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use winc_config::{RenderWhitespace, VimMapMode};
use winc_core::{Lines, Selection};
use winc_editor::{DocumentId, editorconfig};
use winc_i18n::t;
use winc_vim::ex::{Completing, complete};
use winc_vim::{AppCommand, HostOption, Listing, Mapped, Mapping, Mode, Prompt, Vim, notation};
use winit::keyboard::{Key, NamedKey};

use super::shared;
use crate::app::NoticeKind;
use crate::app::{App, CloseRequest, Focus, PromptKind, SavePrompt, UserEvent};
use crate::field::TextField;
use winc_keymap::Action;

/// 补全路径时列出的目录项上限（项）。
///
/// 取自调参：候选逐个轮换，更多的候选没有意义。
const MAX_PATHS: usize = 200;

/// 列表中一行预览文字的长度上限（字符）。
const PREVIEW_CHARS: usize = 120;

/// 映射等待后续按键的默认时间（毫秒）。
const TIMEOUT_LEN: u32 = 1000;

/// 复制之后高亮的默认时间（毫秒）。
const YANK_HIGHLIGHT: u32 = 150;

/// 输入条中进行中的历史翻阅与补全。
#[derive(Debug, Default)]
pub(super) struct Line {
    /// 翻阅历史时输入的前缀，以及当前条目在历史中的下标。
    recall: Option<(String, usize)>,
    /// 进行中的补全。
    completion: Option<Completion>,
    /// 在后台列出的远端路径，读好后开始补全。
    listing: Option<PathListing>,
    /// 是否已按下 `Ctrl-R`，等待寄存器名。
    register: bool,
}

/// 在后台为补全列出的远端路径，由 [`App::poll_vim_paths`] 取走。
#[derive(Debug)]
struct PathListing {
    /// 按下补全键时输入条的文字，读好时已改变则丢弃结果。
    text: String,
    /// 被补全部分在 `text` 中的起点（字节偏移）。
    start: usize,
    candidates: mpsc::Receiver<Vec<String>>,
}

/// 输入条中进行中的补全。
#[derive(Debug)]
struct Completion {
    /// 被补全部分在输入条文字中的起点（字节偏移）。
    start: usize,
    /// 候选。
    candidates: Vec<String>,
    /// 当前候选的下标。
    index: usize,
    /// 填入当前候选之后输入条的文字。
    shown: String,
}

/// `:set` 改动过的选项在配置文件中的值：保存配置时写入这些值，改动只在本次运行中生效。
#[derive(Debug, Clone, Default)]
pub(crate) struct Kept {
    /// 是否显示行号。
    line_numbers: Option<Option<bool>>,
    /// 是否自动换行。
    word_wrap: Option<Option<bool>>,
    /// 何时显示空白字符。
    whitespace: Option<Option<RenderWhitespace>>,
    /// 相对行号在本次运行中的值；`None` 表示按配置。
    relative: Option<bool>,
}

/// 列表中的一行选中之后的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VimTarget {
    /// 粘贴寄存器。
    Register(char),
    /// 跳转到标记。
    Mark(char),
    /// 切换到文档。
    Tab(DocumentId),
}

/// 列表中的一行。
#[derive(Debug, Clone)]
pub(crate) struct VimRow {
    /// 名字：寄存器名、标记名或文档的序号。
    pub label: String,
    /// 内容的预览。
    pub text: String,
    /// 选中之后的动作。
    pub target: VimTarget,
}

/// `:reg`、`:marks`、`:ls` 在列表浮层中显示的内容。
#[derive(Debug, Clone)]
pub(crate) struct VimList {
    /// 种类。
    pub kind: Listing,
    /// 各行。
    pub rows: Vec<VimRow>,
}

/// 由 Vim 的 `/`、`?` 打开的查找条（见 `App::vim_open_find`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) struct VimFind {
    /// 是否向后文查找。
    pub forward: bool,
    /// 打开时按 Vim 的选项设好的是否区分大小写。
    pub case_sensitive: bool,
}

/// 把查找条中的查找内容和选项写成 Vim 的查找输入：纯文本中有 Vim 模式的特殊字符时用 `\V`
/// （只有反斜杠有特殊含义），没有时原样；正则用 `\v`，其中在 `\v` 下另有含义的
/// `< > = @ % & ~` 转义成字面；全字匹配时两端加词边界。大小写选项改过时加 `\C` 或 `\c`，
/// 没改过时按 Vim 的选项（含 `vim.smartCase`）。查找方向的分隔符（`/` 或 `?`）转义，不被当作
/// 偏移的开头。查找内容为空时为空，Vim 沿用上一次的模式。
fn vim_pattern(search: &winc_editor::Search, find: VimFind) -> String {
    let query = &search.query;
    if query.is_empty() {
        return String::new();
    }
    let separator = if find.forward { '/' } else { '?' };
    let mut body = String::with_capacity(query.len() + 8);
    let mut escaped = false;
    for c in query.chars() {
        let literal = if search.regex {
            !escaped && "<>=@%&~".contains(c)
        } else {
            c == '\\'
        };
        if literal || (c == separator && !escaped) {
            body.push('\\');
        }
        body.push(c);
        escaped = search.regex && c == '\\' && !escaped;
    }
    let plain = !search.regex && !query.contains(['\\', '^', '$', '.', '*', '[', '~']);
    let (magic, open, close) = match (search.regex, search.whole_word) {
        (true, true) => ("\\v", "<(", ")>"),
        (true, false) => ("\\v", "", ""),
        (false, true) => ("\\V", "\\<", "\\>"),
        (false, false) if plain => ("", "", ""),
        (false, false) => ("\\V", "", ""),
    };
    let case = match search.case_sensitive {
        _ if search.case_sensitive == find.case_sensitive => "",
        true => "\\C",
        false => "\\c",
    };
    format!("{magic}{case}{open}{body}{close}")
}

/// 返回文字 `text` 的第一行，过长时截短。
fn preview(text: &str) -> String {
    let line = text.lines().next().unwrap_or("");
    let mut shown: String = line.chars().take(PREVIEW_CHARS).collect();
    if text.contains('\n') || line.chars().count() > PREVIEW_CHARS {
        shown.push('…');
    }
    shown
}

/// 返回目录 `folder` 中名字以 `prefix` 开头的路径，写成以 `typed` 开头，按名字排序，取前
/// [`MAX_PATHS`] 个。目录以 `/` 结尾。
fn list_paths(folder: &Path, typed: &str, prefix: &str) -> Vec<String> {
    let Ok(entries) = winc_backend::fs::read_dir(folder) else {
        return Vec::new();
    };
    let matched: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.name.clone().into_string().ok()?;
            let hidden = name.starts_with('.') && !prefix.starts_with('.');
            if !name.starts_with(prefix) || hidden {
                return None;
            }
            Some((entry, name))
        })
        .collect();
    // 各个符号链接指向的内容一次查完：远端的目录只需一次往返。
    let links: Vec<PathBuf> = matched
        .iter()
        .filter(|(entry, _)| entry.kind.is_symlink())
        .map(|(entry, _)| entry.path())
        .collect();
    let mut targets = winc_backend::fs::metadata_many(&links).into_iter();
    let mut found: Vec<String> = matched
        .into_iter()
        .map(|(entry, name)| {
            let is_dir = if entry.kind.is_symlink() {
                targets
                    .next()
                    .and_then(Result::ok)
                    .is_some_and(|meta| meta.is_dir())
            } else {
                entry.kind.is_dir()
            };
            let slash = if is_dir { "/" } else { "" };
            format!("{typed}{name}{slash}")
        })
        .collect();
    found.sort();
    found.truncate(MAX_PATHS);
    found
}

impl App {
    /// 输入条是否为 Vim 模式的命令行或查找。
    pub(crate) fn vim_prompt_open(&self) -> bool {
        self.bars.goto_input.is_some() && self.bars.prompt_kind.is_vim()
    }

    /// 打开命令行或查找模式的输入条；开启 `vim.findBar` 时查找改用查找条，当前文档不能打开
    /// 查找条时仍用输入条。
    pub(super) fn vim_open_prompt(&mut self, prompt: Prompt) {
        if let Prompt::Search { forward } = prompt
            && self.config.vim_find_bar == Some(true)
            && self.vim_open_find(forward)
        {
            return;
        }
        let mut field = TextField::default();
        let kind = match prompt {
            Prompt::Search { forward } => PromptKind::VimSearch { forward },
            Prompt::Command => PromptKind::VimCommand,
        };
        if let Some(state) = &mut self.vim {
            let prefill = state.vim.prompt_prefill().to_owned();
            field.set_text(&prefill);
            field.set_caret(prefill.len(), false);
            state.previewed = Some(String::new());
            state.highlight |= kind != PromptKind::VimCommand;
            state.line = Line::default();
        }
        self.open_prompt(kind, field);
    }

    /// 为 Vim 的 `/`、`?` 打开查找条，返回是否已打开：输入时由查找条显示匹配，回车时把查找内容
    /// 写成 Vim 的模式交给等着的查找，`n` `N`、`*`、操作符等照常按 Vim 的规则执行。
    ///
    /// 查找条与 Vim 的查找共用一份状态：每次从空白的纯文本查找开始，是否区分大小写按 Vim 的
    /// 选项（`vim.ignoreCase`）。
    fn vim_open_find(&mut self, forward: bool) -> bool {
        self.open_find(false, false);
        if !self.bars.find.open || self.focus != Focus::Search {
            return false;
        }
        let case_sensitive = self.config.vim_ignore_case != Some(true);
        let search = &mut self.bars.search;
        (search.regex, search.whole_word, search.case_sensitive) = (false, false, case_sensitive);
        self.bars.find.vim = Some(VimFind {
            forward,
            case_sensitive,
        });
        self.search_changed();
        true
    }

    /// 处理由 Vim 打开的查找条中的按键，返回是否已处理：查找输入框中回车交给 Vim 查找，`Esc`
    /// 放弃查找，光标回到原处；其余按键照常交给查找条。
    pub(in crate::app) fn vim_find_key(&mut self, key: &Key, replacing: bool) -> bool {
        let Some(find) = self.bars.find.vim else {
            return false;
        };
        match key {
            Key::Named(NamedKey::Enter) if !replacing => {
                let pattern = vim_pattern(&self.bars.search, find);
                self.close_search();
                self.vim_prompt_submit(&pattern);
            }
            Key::Named(NamedKey::Escape) => {
                self.close_search();
                self.vim_prompt_cancel();
            }
            _ => return false,
        }
        true
    }

    /// 把输入条的文字换成 `text`，光标放在末尾。
    fn vim_line_set(&mut self, text: &str) {
        if let Some(field) = &mut self.bars.goto_input {
            field.set_text(text);
            field.set_caret(text.len(), false);
        }
        self.request_redraw();
    }

    /// 处理命令行输入条特有的按键：上下键按前缀翻阅历史，`Tab` 补全，`Ctrl-R` 之后的按键插入
    /// 寄存器或光标处的词。返回按键是否已处理。
    pub(in crate::app) fn vim_prompt_key(&mut self, key: &Key, base: &str) -> bool {
        let Some(mut line) = self
            .vim
            .as_mut()
            .map(|state| std::mem::take(&mut state.line))
        else {
            return false;
        };
        let ctrl = self.pointer.modifiers.control_key();
        let mut remote = None;
        let handled = if std::mem::take(&mut line.register) {
            let name = base.chars().next().filter(|_| base.chars().count() == 1);
            if let Some(text) = name.and_then(|name| self.vim_insertion(name, ctrl)) {
                self.edit_field(|field| field.insert(&text));
            }
            true
        } else if ctrl && base == "r" {
            line.register = true;
            true
        } else {
            match key {
                Key::Named(NamedKey::ArrowUp | NamedKey::ArrowDown) => {
                    let older = *key == Key::Named(NamedKey::ArrowUp);
                    self.vim_recall(&mut line, older);
                    true
                }
                Key::Named(NamedKey::Tab) if self.bars.prompt_kind == PromptKind::VimCommand => {
                    remote = self.vim_complete(&mut line, self.pointer.modifiers.shift_key());
                    true
                }
                // 单独的修饰键不打断翻阅与补全。
                Key::Named(NamedKey::Shift | NamedKey::Control | NamedKey::Alt) => true,
                _ => {
                    line.recall = None;
                    line.completion = None;
                    line.listing = None;
                    false
                }
            }
        };
        if let Some(state) = &mut self.vim {
            state.line = line;
        }
        if let Some((text, start)) = remote {
            self.vim_list_remote_paths(text, start);
        }
        handled
    }

    /// 返回 `Ctrl-R` 之后的按键要插入的文字：`Ctrl-W` 是光标处的词，其余是该寄存器的第一行。
    fn vim_insertion(&mut self, name: char, ctrl: bool) -> Option<String> {
        let mut state = self.vim.take()?;
        let result = self.vim_with(&mut state, |vim, shared, host| {
            if ctrl && name == 'w' {
                vim.word_at_cursor(host)
            } else {
                Vim::register_text(shared, host, name)
            }
        });
        self.vim = Some(state);
        let text = result?.0?;
        Some(text.lines().next().unwrap_or("").to_owned())
    }

    /// 翻阅历史：只取以开始翻阅时输入的文字为前缀的条目；`older` 为真时取更早的一条。
    fn vim_recall(&mut self, line: &mut Line, older: bool) {
        let history: Vec<String> = match self.bars.prompt_kind {
            PromptKind::VimCommand => shared().command_history().to_vec(),
            _ => shared().search_history().to_vec(),
        };
        let typed = (self.bars.goto_input.as_ref()).map_or(String::new(), |f| f.text().to_owned());
        let (prefix, index) = line.recall.take().unwrap_or((typed, history.len()));
        let fits = |at: &usize| history[*at].starts_with(&prefix);
        let found = if older {
            (0..index.min(history.len())).rev().find(fits)
        } else {
            (index + 1..history.len()).find(fits)
        };
        match found {
            Some(at) => {
                self.vim_line_set(&history[at]);
                line.recall = Some((prefix, at));
            }
            // 越过最新的一条时回到输入的文字。
            None if !older => self.vim_line_set(&prefix),
            None => line.recall = Some((prefix, index)),
        }
    }

    /// 补全命令名、选项名或路径；连续按下时轮换候选，`back` 为真时取上一个。
    ///
    /// 输入条的文字不是上一次补全的结果时重新开始补全。远端的路径不能在界面线程上列出，此时返回
    /// 输入条的文字和被补全部分的起点，交给 [`App::vim_list_remote_paths`]。正在为同样的文字列出时
    /// 返回 `None`，不重复列出。
    fn vim_complete(&mut self, line: &mut Line, back: bool) -> Option<(String, usize)> {
        let text = (self.bars.goto_input.as_ref()).map_or(String::new(), |f| f.text().to_owned());
        let resumed = line.completion.take().filter(|last| last.shown == text);
        let (start, candidates, index) = match resumed {
            Some(last) => {
                let count = last.candidates.len();
                let step = if back { count - 1 } else { 1 };
                (last.start, last.candidates, (last.index + step) % count)
            }
            None => {
                let found = complete(&text)?;
                let partial = text.get(found.start..).unwrap_or("");
                let candidates = match found.kind {
                    Completing::Path => {
                        let (folder, typed, prefix) = self.vim_paths_in(partial);
                        if winc_backend::is_remote(&folder) {
                            let listing = line.listing.as_ref();
                            let started = listing.is_some_and(|listing| listing.text == text);
                            return (!started).then_some((text, found.start));
                        }
                        list_paths(&folder, typed, prefix)
                    }
                    Completing::Buffer => {
                        let names = self.editor.tabs().iter().map(|doc| doc.name());
                        let mut names: Vec<String> = names
                            .filter(|name| name.starts_with(partial))
                            .map(|name| name.into_owned())
                            .collect();
                        names.sort();
                        names.dedup();
                        names
                    }
                    _ => found.candidates,
                };
                (found.start, candidates, 0)
            }
        };
        self.vim_show_candidate(line, &text, start, candidates, index);
        None
    }

    /// 在后台列出输入条文字 `text` 从 `start` 起的远端路径，结果由 [`App::poll_vim_paths`] 处理。
    fn vim_list_remote_paths(&mut self, text: String, start: usize) {
        let (folder, typed, prefix) = self.vim_paths_in(text.get(start..).unwrap_or(""));
        let (typed, prefix) = (typed.to_owned(), prefix.to_owned());
        let (sender, candidates) = mpsc::channel();
        if let Some(state) = &mut self.vim {
            state.line.listing = Some(PathListing {
                text,
                start,
                candidates,
            });
        }
        self.spawn_blocking_then(UserEvent::VimPathsListed, move || {
            let _ = sender.send(list_paths(&folder, &typed, &prefix));
        });
    }

    /// 收下后台列出的远端路径：输入条仍是命令行且文字没有变化时填入第一个候选。
    pub(in crate::app) fn poll_vim_paths(&mut self) {
        let Some(state) = &mut self.vim else {
            return;
        };
        let Some(listing) = &state.line.listing else {
            return;
        };
        let Ok(candidates) = listing.candidates.try_recv() else {
            return;
        };
        let mut line = std::mem::take(&mut state.line);
        if let Some(PathListing { text, start, .. }) = line.listing.take()
            && self.bars.prompt_kind == PromptKind::VimCommand
            && (self.bars.goto_input.as_ref()).is_some_and(|field| field.text() == text)
        {
            self.vim_show_candidate(&mut line, &text, start, candidates, 0);
        }
        if let Some(state) = &mut self.vim {
            state.line = line;
        }
    }

    /// 把输入条文字 `text` 从 `start` 起的部分换成第 `index` 个候选，并记入 `line`，没有候选时
    /// 不做处理。
    fn vim_show_candidate(
        &mut self,
        line: &mut Line,
        text: &str,
        start: usize,
        candidates: Vec<String>,
        index: usize,
    ) {
        let (Some(kept), Some(candidate)) = (text.get(..start), candidates.get(index)) else {
            return;
        };
        let shown = format!("{kept}{candidate}");
        self.vim_line_set(&shown);
        line.completion = Some(Completion {
            start,
            candidates,
            index,
            shown,
        });
    }

    /// 返回命令行中的路径 `path` 所指的位置：相对路径从已打开的目录算起，没有时从当前文档
    /// 所在的目录算起；`~` 是用户目录。
    fn vim_path(&self, path: &str) -> PathBuf {
        if let Some(rest) = path.strip_prefix("~/")
            && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        {
            return Path::new(&home).join(rest);
        }
        let path = Path::new(path);
        if path.is_absolute() {
            return path.to_path_buf();
        }
        let folder = self.editor.root().map(Path::to_path_buf).or_else(|| {
            let doc = self.editor.active()?;
            Some(doc.path.as_ref()?.parent()?.to_path_buf())
        });
        folder.map_or_else(|| path.to_path_buf(), |folder| folder.join(path))
    }

    /// 拆开要补全的路径 `partial`：所在的目录，其中到最后一个 `/` 为止的部分，以及之后的前缀。
    fn vim_paths_in<'a>(&self, partial: &'a str) -> (PathBuf, &'a str, &'a str) {
        let (typed, prefix) = partial.split_at(partial.rfind('/').map_or(0, |at| at + 1));
        let folder = self.vim_path(if typed.is_empty() { "." } else { typed });
        (folder, typed, prefix)
    }

    /// 执行 Vim 层交给应用的命令，插件输入的按键不能执行的命令（见 [`App::code_refuses_vim`]）
    /// 除外。
    pub(super) fn vim_run_app(&mut self, command: AppCommand) {
        if self.code_refuses_vim(&command) {
            return;
        }
        let active = self.editor.active().map(|doc| doc.id);
        match command {
            AppCommand::Write { path: None, .. } => self.vim_save(),
            AppCommand::Write {
                path: Some(path),
                force,
            } => self.vim_write_to(&path, force),
            AppCommand::WriteAll => self.vim_save_all(),
            AppCommand::Quit { write, force } => {
                // 差异中先保存可编辑一侧对应的文档，再关闭差异的标签。
                let target = self.vim_document().map(|doc| doc.id);
                if write && target.is_some() && target != active {
                    self.vim_save();
                }
                let dirty = self.editor.active().is_some_and(|doc| doc.is_dirty());
                match (force, active, self.editor.active) {
                    (_, Some(id), _) if write && dirty => self.vim_save_then_close(id),
                    // 只供该差异使用的文件文档一并关闭，其中未保存的修改同样丢弃，正在保存的除外。
                    (true, Some(id), _) if !write => {
                        let mut ids = vec![id];
                        let mut sources = self.unused_diff_documents(&ids);
                        sources.retain(|&id| !self.is_formatting(id) && !self.saving(id));
                        ids.extend(sources);
                        self.remove_tabs(&ids);
                    }
                    (_, _, Some(index)) => self.close_tab(index),
                    _ => {}
                }
            }
            AppCommand::QuitAll { write, .. } => {
                if write {
                    self.vim_save_all();
                }
                self.request_close_window();
            }
            AppCommand::Edit {
                path: Some(path), ..
            }
            | AppCommand::New { path: Some(path) } => {
                let path = self.vim_path(&path);
                self.open_path(&path);
            }
            // 重新读取当前文档没有对应的功能。
            AppCommand::Edit { path: None, .. } => self.flash(t!("editor-vim-unsupported")),
            AppCommand::New { path: None } => self.new_file(),
            AppCommand::BufferStep(step) => {
                let count = self.editor.tab_count();
                if count > 0 {
                    let current = self.editor.active.unwrap_or(0);
                    let offset = step.rem_euclid(count as isize) as usize;
                    self.activate_tab((current + offset) % count);
                }
            }
            AppCommand::BufferNumber(number) => self.vim_activate(number.checked_sub(1)),
            AppCommand::BufferName(name) => {
                let documents = self.editor.tabs().iter();
                let found = documents
                    .enumerate()
                    .find(|(_, doc)| doc.name().contains(&name));
                self.vim_activate(found.map(|(index, _)| index));
            }
            AppCommand::Only => {
                let others = self.editor.tabs().iter().map(|doc| doc.id);
                self.close_tabs(others.filter(|id| Some(*id) != active).collect());
            }
            AppCommand::List(listing) => self.vim_show_list(listing),
            AppCommand::Definition => self.go_to_definition(),
            AppCommand::Rename => self.show_lsp_rename(),
            AppCommand::Hover => self.show_lsp_hover(),
            AppCommand::SearchFiles => _ = self.run_action(Action::FindInFiles),
            AppCommand::OpenFile => self.vim_open_file(),
            AppCommand::NoHighlight => {
                if let Some(state) = &mut self.vim {
                    state.highlight = false;
                }
            }
            AppCommand::Focus(focusing) => self.vim_focus(focusing),
            AppCommand::Alternate => self.vim_alternate(),
            AppCommand::GlobalMark { name, line } => self.vim_goto_global_mark(name, line),
            AppCommand::Help => self.vim_show_help(),
            AppCommand::Run(name) => {
                let action = named_action(&name);
                if !action.is_some_and(|action| self.run_action(action)) {
                    self.flash(t!("editor-vim-unsupported"));
                }
            }
        }
        self.request_redraw();
    }

    /// 保存 Vim 层操作的文档：差异中是可编辑一侧对应的文档，其余情况是当前文档。
    fn vim_save(&mut self) {
        let active = self.editor.active().map(|doc| doc.id);
        match self.vim_document().map(|doc| doc.id) {
            Some(id) if Some(id) != active => {
                if !self.confirm_overwrite(id, false) {
                    self.save_by_id(id);
                }
            }
            _ => {
                self.run_action(winc_keymap::Action::Save);
            }
        }
    }

    /// 把 Vim 层操作的文档写到命令行中的路径 `path`，文档对应的路径不变；没有路径的文档以
    /// 该路径保存。目标上已有文件时只在 `force` 为真时覆盖。
    fn vim_write_to(&mut self, path: &str, force: bool) {
        let to = self.editor.document_path(&self.vim_path(path));
        let Some(doc) = self.vim_document() else {
            return;
        };
        let id = doc.id;
        if doc.path.as_ref() == Some(&to) {
            return self.vim_save();
        }
        // 远端的路径在界面线程上查不到是否已有文件：不加 `!` 时不写入，不会不经确认就覆盖。
        let unknown = winc_backend::is_remote(&to) && self.known_folder(&to).is_none();
        if unknown && !force {
            return self.flash(t!("editor-vim-file-unknown"));
        }
        if !unknown && self.may_exist(&to) && !force {
            return self.flash(t!("editor-vim-file-exists"));
        }
        // 界面线程不发出远端的请求：写到远端的在后台进行。
        let remote = winc_backend::is_remote(&to);
        if doc.path.is_none() {
            if remote {
                let at = to.clone();
                let find = move || {
                    (
                        winc_backend::fs::metadata(&at).ok(),
                        editorconfig::lookup(&at),
                    )
                };
                self.file_work(&to.clone(), find, move |app, (found, config)| {
                    app.save_to_remote(id, to, found.as_ref(), config);
                });
            } else {
                self.save_document(id, Some(to));
            }
            return;
        }
        if remote {
            let write = match doc.copy_job() {
                Ok(write) => write,
                Err(error) => return self.vim_copy_written(to, Err(error)),
            };
            let at = to.clone();
            self.file_work(
                &to.clone(),
                move || write(&at),
                move |app, written| {
                    app.vim_copy_written(to, written);
                },
            );
            return;
        }
        let private = self.is_user_config(&to);
        if private && !self.check_user_config_encoding(doc.encoding) {
            return;
        }
        let Some(doc) = self.vim_document() else {
            return;
        };
        let written = doc.write_copy(&to, private);
        self.vim_copy_written(to, written);
    }

    /// 文档的内容已写到 `to`，结果为 `written`：成功时更新文件树和文件表，并提示结果。
    fn vim_copy_written(&mut self, to: std::path::PathBuf, written: std::io::Result<()>) {
        let name = winc_editor::display_name(&to).into_owned();
        match written {
            Ok(()) => {
                if let Some(workspace) = &mut self.editor.workspace {
                    workspace.refresh_paths(std::slice::from_ref(&to));
                }
                self.picker_touched(vec![to]);
                self.flash(t!("editor-vim-written", name = name));
            }
            Err(error) => self.notify(
                NoticeKind::Error,
                t!(
                    "workspace-save-failed",
                    name = name,
                    error = error.to_string()
                ),
            ),
        }
    }

    /// 保存文档 `id` 之后关闭其标签；保存没有完成（失败、冲突、取消选择路径）时不关闭。
    fn vim_save_then_close(&mut self, id: DocumentId) {
        if self.close_dialog_pending() || self.page_request_pending(id) {
            return;
        }
        self.wait_for_saves();
        let request = CloseRequest::Tabs(self.editor.panes.focused, vec![id]);
        self.save_then_close(SavePrompt {
            request: Some(request),
            confirmed: Vec::new(),
            dirty: vec![(
                id,
                self.editor
                    .document(id)
                    .map_or((0, 0), |d| self.close_revision(d)),
            )],
        });
    }

    /// 切换到第 `index` 个文档；不存在时提示。
    fn vim_activate(&mut self, index: Option<usize>) {
        match index.filter(|index| *index < self.editor.tab_count()) {
            Some(index) => self.activate_tab(index),
            None => self.flash(t!("editor-vim-no-buffer")),
        }
    }

    /// 保存全部有路径且有未保存修改的文档。
    fn vim_save_all(&mut self) {
        let dirty: Vec<DocumentId> = (self.editor.documents.iter())
            .filter(|doc| doc.is_dirty() && doc.path.is_some())
            .map(|doc| doc.id)
            .collect();
        for id in dirty {
            self.save_document(id, None);
        }
    }

    /// `gf`：打开光标处的路径；不存在时提示。
    fn vim_open_file(&mut self) {
        let word = self.editor.active().and_then(|doc| {
            let text = doc.text();
            let (line, col) = text.pos_to_line_col(doc.selection.head.min(text.end_pos()));
            let content: Vec<char> = text.line_content(line).slice().chars().collect();
            // 路径由字母、数字与常见的路径符号组成。
            let part = |c: &char| c.is_alphanumeric() || "/\\._-~+".contains(*c);
            let col = col.min(content.len().checked_sub(1)?);
            if !part(&content[col]) {
                return None;
            }
            let start = (0..=col)
                .rev()
                .take_while(|at| part(&content[*at]))
                .last()?;
            let end = (col..content.len())
                .take_while(|at| part(&content[*at]))
                .last()?;
            Some(content[start..=end].iter().collect::<String>())
        });
        let path = word.map(|word| self.vim_path(&word));
        match path.filter(|path| self.may_be_file(path)) {
            Some(path) => self.open_path(&path),
            None => self.flash(t!("editor-vim-no-file")),
        }
    }

    /// 设置由应用保存的选项：改动只在本次运行中生效，配置文件中的值记在 [`Kept`] 里。
    pub(super) fn vim_set_option(&mut self, option: HostOption, value: usize) {
        let on = value != 0;
        let diff = self.diff_active() || self.combined_active();
        let tab_width = self.editor.active_tab_width();
        let config = &mut self.config;
        let Some(kept) = self.vim.as_mut().map(|state| &mut state.kept) else {
            return;
        };
        match option {
            HostOption::Number => {
                kept.line_numbers.get_or_insert(config.line_numbers);
                config.line_numbers = Some(on);
                self.relayout();
            }
            HostOption::Wrap => {
                if diff {
                    kept.word_wrap.get_or_insert(config.word_wrap);
                    config.word_wrap = Some(on);
                } else if let Some(doc) = self.editor.active_mut() {
                    doc.set_word_wrap_override(Some(on));
                }
                self.word_wrap_changed();
            }
            HostOption::List => {
                kept.whitespace.get_or_insert(config.render_whitespace);
                config.render_whitespace = Some(if on {
                    RenderWhitespace::All
                } else {
                    RenderWhitespace::Selection
                });
            }
            HostOption::RelativeNumber => kept.relative = Some(on),
            HostOption::TabStop | HostOption::ShiftWidth | HostOption::ExpandTab => {
                if let Some(doc) = self.editor.active_mut() {
                    match option {
                        HostOption::TabStop => doc.tab_width_override = Some(value),
                        HostOption::ShiftWidth => doc.set_indent_size(value),
                        _ => doc.use_indent(!on, tab_width),
                    }
                }
                self.relayout();
            }
        }
        self.request_redraw();
    }

    /// 把 `:set` 改动过的选项与配置文件中的值对调：保存配置之前与之后各调用一次。
    pub(in crate::app) fn vim_swap_options(&mut self) {
        let config = &mut self.config;
        let Some(kept) = self.vim.as_mut().map(|state| &mut state.kept) else {
            return;
        };
        if let Some(saved) = &mut kept.line_numbers {
            std::mem::swap(saved, &mut config.line_numbers);
        }
        if let Some(saved) = &mut kept.word_wrap {
            std::mem::swap(saved, &mut config.word_wrap);
        }
        if let Some(saved) = &mut kept.whitespace {
            std::mem::swap(saved, &mut config.render_whitespace);
        }
    }

    /// 新窗口采用了窗口 `from` 的配置之后，沿用其中配置文件的内容和 `:set` 改动过的选项。
    ///
    /// 只在本次运行中生效的值和尚未写入文件的修改因此不会被当作配置文件的内容。
    pub(crate) fn inherit_config(&mut self, from: &App) {
        self.store.saved_config = from.store.saved_config.clone();
        if let (Some(state), Some(from)) = (&mut self.vim, &from.vim) {
            state.kept = from.kept.clone();
        }
    }

    /// 返回 `:set` 改动过的选项在配置文件中的值，没有 Vim 状态时为空。
    pub(crate) fn vim_kept(&self) -> Kept {
        (self.vim.as_ref()).map_or_else(Kept::default, |state| state.kept.clone())
    }

    /// 采用另一窗口的配置之前，换成该窗口的 `kept`，使其与配置和配置文件的内容一致。
    ///
    /// 相对行号的值不在配置里，仍用本窗口的。
    pub(crate) fn vim_sync_kept(&mut self, kept: Kept) {
        if let Some(state) = &mut self.vim {
            let relative = state.kept.relative;
            state.kept = Kept { relative, ..kept };
        }
    }

    /// 设置页改动了 `setting`：该项不再保留 `:set` 之前的值。
    pub(in crate::app) fn vim_forget_option(&mut self, setting: winc_layout::Setting) {
        use winc_layout::Setting;
        let Some(kept) = self.vim.as_mut().map(|state| &mut state.kept) else {
            return;
        };
        match setting {
            Setting::LineNumbers => kept.line_numbers = None,
            Setting::WordWrap => kept.word_wrap = None,
            Setting::RenderWhitespace => kept.whitespace = None,
            Setting::VimRelativeNumber => kept.relative = None,
            _ => {}
        }
    }

    /// Vim 模式下是否显示相对行号：`:set` 设置的值优先于配置。
    pub(crate) fn vim_relative(&self) -> bool {
        let Some(state) = &self.vim else {
            return false;
        };
        let configured = self.config.vim_relative_number == Some(true);
        state.kept.relative.unwrap_or(configured)
    }

    /// 记下刚被复制的范围，高亮配置的时长；时长为 0 时不高亮。
    pub(super) fn vim_flash_yank(&mut self, from: usize, to: usize) {
        let wait = self.config.vim_yank_highlight.unwrap_or(YANK_HIGHLIGHT);
        let doc = self.editor.active().map(|doc| doc.id);
        if let (Some(state), Some(doc), true) = (&mut self.vim, doc, wait > 0) {
            let until = Instant::now() + Duration::from_millis(u64::from(wait));
            state.yanked = Some((doc, Selection::new(from, to), until));
        }
    }

    /// 返回文档 `doc` 中仍在高亮的刚被复制的范围。
    pub(crate) fn vim_yanked(&self, doc: DocumentId) -> Option<Selection> {
        let (owner, range, _) = self.vim.as_ref()?.yanked?;
        (owner == doc).then_some(range)
    }

    /// 用列表浮层显示寄存器、标记或已打开的文档。
    fn vim_show_list(&mut self, listing: Listing) {
        let rows: Vec<VimRow> = match listing {
            Listing::Registers => (shared().registers.iter())
                .map(|(name, content)| VimRow {
                    label: format!("\"{name}"),
                    text: preview(&content.text),
                    target: VimTarget::Register(name),
                })
                .collect(),
            Listing::Marks => {
                let Some(doc) = self.vim_document().or(self.editor.active()) else {
                    return;
                };
                let text = doc.text();
                let here = doc.modal_marks().into_iter().map(|(name, pos)| {
                    let line = text.line_of(pos);
                    let content = text.line_content(line).slice().to_string();
                    (
                        name,
                        format!("{}  {}", line + 1, preview(content.trim_start())),
                    )
                });
                // 其他文件中的大写标记显示路径与行号。
                (here.chain(self.vim_other_marks()))
                    .map(|(name, text)| VimRow {
                        label: format!("'{name}"),
                        text,
                        target: VimTarget::Mark(name),
                    })
                    .collect()
            }
            Listing::Buffers => (self.editor.tabs().iter().enumerate())
                .map(|(index, doc)| {
                    let mark = if doc.is_dirty() { " +" } else { "" };
                    VimRow {
                        label: (index + 1).to_string(),
                        text: format!("{}{mark}", doc.name()),
                        target: VimTarget::Tab(doc.id),
                    }
                })
                .collect(),
        };
        self.finish_name_input();
        self.overlays.picker.log_choices = None;
        self.overlays.picker.tab_windows = None;
        self.overlays.picker.mode = crate::app::workspace::picker::PickerMode::Vim(VimList {
            kind: listing,
            rows,
        });
        self.overlays.picker.open = true;
        self.overlays.picker.doc = self.editor.active().map(|doc| doc.id);
        self.overlays.picker.input.set_text("");
        self.overlays.picker.selected = 0;
        self.overlays.picker.scroll = 0.0;
        self.set_focus(Focus::Picker);
        self.picker_refresh();
        self.relayout();
        self.reset_blink();
        self.request_redraw();
    }

    /// 按查询筛选列表：名字或内容中含有查询的各行，不区分大小写。
    pub(in crate::app) fn vim_list_refresh(&mut self) {
        let needle = self.overlays.picker.input.text().to_lowercase();
        let Some(list) = self.overlays.picker.vim_list() else {
            return;
        };
        let fits = |row: &VimRow| {
            row.label.to_lowercase().contains(&needle) || row.text.to_lowercase().contains(&needle)
        };
        let rows = list.rows.iter().enumerate();
        self.overlays.picker.hits =
            (rows.filter(|(_, row)| fits(row)).map(|(index, _)| index)).collect();
    }

    /// 选中列表中的一行：粘贴寄存器、跳转到标记或切换到文档。
    pub(in crate::app) fn vim_list_accept(&mut self) {
        let row = (self.overlays.picker.hits.get(self.overlays.picker.selected))
            .and_then(|index| self.overlays.picker.vim_list()?.rows.get(*index));
        let Some(target) = row.map(|row| row.target) else {
            return;
        };
        self.close_picker();
        let keys = match target {
            VimTarget::Register(name) => ['"', name, 'p'],
            VimTarget::Mark(name) => ['`', name, ' '],
            VimTarget::Tab(id) => {
                if let Some(index) = self.editor.index_of(id) {
                    self.activate_tab(index);
                }
                return;
            }
        };
        for c in keys.into_iter().filter(|c| *c != ' ') {
            self.vim_press_as(winc_vim::Key::char(c), false);
        }
    }

    /// 执行按键测量的第 `step` 个按键（见 [`crate::bench`]）：移动、查找、修改和命令行轮流进行。
    pub(in crate::app) fn vim_bench_key(&mut self, step: usize) {
        const KEYS: [&str; 11] = [
            "j",
            "w",
            "/",
            "let",
            "<CR>",
            "n",
            "dd",
            ".",
            "ciwx<Esc>",
            "yi(",
            ":",
        ];
        if self.vim.is_none() {
            self.config.vim_enabled = Some(true);
            self.vim_apply_config();
        }
        // 测量默认的查找输入条，不受用户设置影响。
        self.config.vim_find_bar = None;
        let keys = KEYS[step % KEYS.len()];
        // `/` 打开输入条：之后的查找内容（样本中常见的词，匹配就在近处）和回车交给它。
        if self.vim_prompt_open() {
            if keys == "<CR>" {
                self.submit_prompt();
            } else {
                self.edit_field(|field| field.insert(keys));
            }
            return;
        }
        self.set_focus(Focus::Editor);
        self.vim_feed(keys);
        if keys == ":" {
            self.edit_field(|field| field.insert("s/e/E/g"));
            self.submit_prompt();
        }
    }

    /// 返回配置中的映射；`<Leader>` 换成配置的按键。
    pub(super) fn vim_mappings(&self) -> Vec<Mapping> {
        let leader = self.config.vim_leader.as_deref().unwrap_or("\\");
        let leader = notation::write(&notation::parse(leader));
        let expand = |text: &str| {
            text.replace("<Leader>", &leader)
                .replace("<leader>", &leader)
        };
        (self.config.vim_keys.iter())
            .map(|mapping| {
                let mode = match mapping.mode {
                    VimMapMode::Normal => Mode::Normal,
                    VimMapMode::Visual => Mode::Visual,
                    VimMapMode::Insert => Mode::Insert,
                    VimMapMode::Operator => Mode::OperatorPending,
                };
                let to = match named_action(&mapping.to) {
                    Some(action) => Mapped::Command(action.english().to_owned()),
                    None => Mapped::Keys(notation::parse(&expand(&mapping.to))),
                };
                Mapping {
                    mode,
                    keys: notation::parse(&expand(&mapping.keys)),
                    to,
                }
            })
            .collect()
    }

    /// 丢弃未完成的按键和等待后续按键的映射，之后不会因超时再执行。
    pub(in crate::app) fn vim_drop_pending(&mut self) {
        if let Some(state) = &mut self.vim {
            state.vim.cancel_pending();
            state.map_deadline = None;
        }
    }

    /// 按键处理之后调用：状态机在等待映射的后续按键时记下超时的时刻。
    pub(super) fn vim_await_mapping(&mut self) {
        let wait = (shared().options.timeoutlen)
            .or(self.config.vim_timeout_len)
            .unwrap_or(TIMEOUT_LEN);
        if let Some(state) = &mut self.vim {
            let waiting = state.vim.awaits_mapping();
            state.map_deadline =
                waiting.then(|| Instant::now() + Duration::from_millis(u64::from(wait)));
        }
    }

    /// 映射等待后续按键超时的时刻已到时通知状态机；返回下一次需要唤醒的时刻。
    pub(in crate::app) fn vim_tick(&mut self, now: Instant) -> Option<Instant> {
        // 复制的高亮到期。
        let state = self.vim.as_mut()?;
        let flash = state.yanked.map(|(_, _, until)| until);
        if flash.is_some_and(|until| now >= until) {
            state.yanked = None;
            self.request_redraw();
        }
        let flash = flash.filter(|until| now < *until);
        let Some(deadline) = self.vim.as_ref()?.map_deadline else {
            return flash;
        };
        if now < deadline {
            return Some(flash.map_or(deadline, |flash| flash.min(deadline)));
        }
        // 焦点离开编辑区之后保存的按键在同步时丢弃。
        self.vim_sync();
        let mut state = self.vim.take()?;
        state.map_deadline = None;
        if state.vim.awaits_mapping() {
            let lines = (self.editor.active()).map_or(0, |doc| doc.text().line_count());
            let result = self.vim_with(&mut state, |vim, shared, host| {
                vim.timeout(shared, host);
                true
            });
            self.vim_finish(state, lines, result);
        } else {
            self.vim = Some(state);
        }
        let state = self.vim.as_ref()?;
        let flash = state.yanked.map(|(_, _, until)| until);
        flash.into_iter().chain(state.map_deadline).min()
    }
}

/// 返回英文名或当前界面语言中的名称为 `name` 的命令，英文名优先，不区分大小写，不计末尾的省略号。
pub(in crate::app) fn named_action(name: &str) -> Option<Action> {
    let plain = |name: &str| name.trim().trim_end_matches(['…', '.']).to_lowercase();
    let name = plain(name);
    let find = |of: fn(Action) -> &'static str| {
        let mut actions = crate::app::palette().iter().copied();
        actions.find(|&action| plain(of(action)) == name)
    };
    find(Action::english).or_else(|| find(Action::title))
}
