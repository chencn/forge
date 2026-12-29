//! Vim 模式的接入：按键的归属与转换、宿主接口、与 Vim 层之外的选区变化的同步。
//!
//! Vim 模式关闭时 [`App::vim`] 为 `None`，按键路径上只多这一次判断，不创建任何状态。寄存器、
//! 上一次修改等各窗口共用的状态保存在进程内的 [`shared`] 中，首次使用时创建。

mod command;
mod host;
mod keys;
mod preview;
mod side;
mod workspace;

use crate::app::scroll::set_scroll_line;
use std::sync::{Mutex, MutexGuard, PoisonError};

use winc_config::{CursorStyle, VimClipboard};
use winc_core::{Lines, Selection};
use winc_editor::{Command, Document, DocumentId, ModalPattern};
use winc_i18n::t;
use winc_vim::{Clipboard, Input, Message, Mode, Place, Prompt, Query, Shared, Vim, VisualKind};

pub(crate) use command::VimList;
pub(in crate::app) use command::{VimFind, named_action};
use host::{Clip, Deferred, DocHost, View, visible_lines};
use preview::{PreviewView, preview_row};
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use crate::app::{App, Focus, PromptKind};
use cpui_render::Rect;

/// 返回各窗口共用的 Vim 状态，首次调用时创建。
fn shared() -> MutexGuard<'static, Shared> {
    #[cfg(not(test))]
    let shared = {
        static SHARED: std::sync::OnceLock<Mutex<Shared>> = std::sync::OnceLock::new();
        SHARED.get_or_init(Mutex::default)
    };
    // 测试并行运行，各线程使用各自的状态。
    #[cfg(test)]
    let shared = {
        thread_local!(static SHARED: &'static Mutex<Shared> = Box::leak(Box::default()));
        SHARED.with(|shared| *shared)
    };
    // 持有锁期间 panic 不会使状态不一致到无法继续使用：按键之间没有跨调用的中间状态。
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// 生成一份隔离的共享状态：只继承大小写与选项设置，不共享寄存器、历史与宏。
fn isolated_shared() -> Shared {
    let current = shared();
    let mut local = Shared::default();
    local.ignore_case = current.ignore_case;
    local.smart_case = current.smart_case;
    local.options = current.options;
    local
}

/// 一个窗口的 Vim 状态；Vim 模式关闭时不存在。
#[derive(Debug, Default)]
pub(crate) struct VimState {
    /// 模式、未完成的按键等。
    vim: Vim,
    /// 插件经 `winc/sendKeys` 回放按键时隔离出的共享状态（寄存器、历史、宏）。
    sandbox_shared: Option<Box<Shared>>,
    /// 状态所属的文档；切换文档时回到普通模式。
    doc: Option<DocumentId>,
    /// Vim 层最近一次处理或核对之后该文档的选区与版本号；与当前的不同时说明选区或文本被
    /// Vim 层之外的操作改动过。
    seen: Option<(Selection, u64)>,
    /// 最近一次查找的模式及其编译结果。
    pattern: Option<(Query, ModalPattern)>,
    /// 是否高亮最近一次查找的匹配。
    highlight: bool,
    /// 查找输入框中最近一次用于即时跳转的文本。
    previewed: Option<String>,
    /// 命令行输入条中进行中的历史翻阅与补全。
    line: command::Line,
    /// 映射等待后续按键超时的时刻。
    map_deadline: Option<std::time::Instant>,
    /// `:set` 改动过的选项在配置文件中的值，以及相对行号在本次运行中的值。
    kept: command::Kept,
    /// 刚被复制的范围：所在的文档、范围与高亮结束的时刻。
    yanked: Option<(DocumentId, Selection, std::time::Instant)>,
    /// 上一个活动的文档。
    previous: Option<DocumentId>,
    /// 已从状态文件取得大写标记的文档。
    marked: Option<DocumentId>,
    /// 差异中只读光标所在一侧的副本。
    side: Option<Box<side::Side>>,
    /// 同一个差异中上一次离开的副本。
    parked: Option<Box<side::Side>>,
    /// 最近一次按键中 Vim 层在只读一侧滚动的行数。
    side_scrolled: f64,
    /// 列表中已输入的前缀键：`g` 或 `Ctrl-W`。
    list_prefix: Option<char>,
    /// 文件树是否在可视选择中（`v`）。
    tree_visual: bool,
}

/// 光标的形状。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CaretShape {
    /// 覆盖所在字符的实心块：普通与可视模式。
    Block,
    /// 所在字符下方的横线：等待动作与替换模式。
    Underline,
    /// 空心块：编辑区没有键盘焦点。
    Hollow,
}

/// 一次按键在位置历史中最多移动的步数（步）；次数更大时按该值执行。
///
/// 取自调参：不小于位置历史保留的条数。
const MAX_JUMP_STEPS: usize = 64;

/// Windows、Linux 上默认留给应用的 `Ctrl` 组合：保存、撤销、新建、快速打开。
const APP_KEYS: &str = "sznp";

/// 按键 `key` 在模式 `mode` 下是否交给 Vim 层。
///
/// 带 `Command` 的组合属于应用。`Ctrl` 与字符的组合先查 `overrides`（按键名与是否交给 Vim 层），
/// 其次按默认规则：macOS 上全部交给 Vim 层；其他系统上 [`APP_KEYS`] 属于应用，其余交给 Vim
/// 层。交给 Vim 层的按键在当前模式下没有定义时仍然回到应用。
pub(crate) fn claims(key: winc_vim::Key, mac: bool, overrides: &[(String, bool)]) -> bool {
    use winc_vim::{Code, Mods};
    let mods = key.mods();
    if mods.contains(Mods::CMD) {
        return false;
    }
    let Code::Char(c) = key.code() else {
        return true;
    };
    if !mods.contains(Mods::CTRL) {
        return true;
    }
    let name = format!("ctrl+{c}");
    if let Some((_, vim)) = overrides.iter().find(|(key, _)| *key == name) {
        return *vim;
    }
    if mac {
        return true;
    }
    !APP_KEYS.contains(c)
}

/// 按键 `key` 是否为「复制选区到系统剪贴板」：macOS 之外的系统上，可视模式下的 `Ctrl+C`。
pub(crate) fn copies(key: winc_vim::Key, mode: Mode, mac: bool) -> bool {
    !mac && mode == Mode::Visual && key == winc_vim::Key::ctrl('c')
}

/// 返回美式布局上按住 `Shift` 时字符 `c` 所在的键产生的字符。
fn us_shifted(c: char) -> char {
    const PLAIN: &str = "`1234567890-=[]\\;',./";
    const SHIFTED: &str = "~!@#$%^&*()_+{}|:\"<>?";
    match PLAIN.find(c) {
        Some(index) => SHIFTED[index..].chars().next().unwrap_or(c),
        None => c.to_ascii_uppercase(),
    }
}

/// 把窗口的按键转换成 Vim 层的按键；不属于 Vim 层处理的范围（单独的修饰键、功能键 `F1` 等）
/// 时返回 `None`。
///
/// `logical` 是按键产生的键，`plain` 是不计修饰键时产生的键，`physical` 是物理键位。`Ctrl`
/// 组合按不含修饰键的字符识别。`latin` 为真时（普通与可视模式下的命令），产生非 ASCII 字符的键
/// 按物理键位取美式布局的字符，使非拉丁布局下命令仍然可用。
pub(crate) fn convert(
    logical: &Key,
    plain: &Key,
    physical: PhysicalKey,
    modifiers: ModifiersState,
    latin: bool,
) -> Option<winc_vim::Key> {
    use winc_vim::{Code, Mods, Named};
    let mut mods = Mods::NONE;
    for (pressed, flag) in [
        (modifiers.control_key(), Mods::CTRL),
        (modifiers.shift_key(), Mods::SHIFT),
        (modifiers.alt_key(), Mods::ALT),
        (modifiers.super_key(), Mods::CMD),
    ] {
        if pressed {
            mods = mods.with(flag);
        }
    }
    let named = |named: Named| Some(winc_vim::Key::new(Code::Named(named), mods));
    match logical {
        Key::Named(key) => match key {
            NamedKey::Escape => named(Named::Esc),
            NamedKey::Enter => named(Named::Enter),
            NamedKey::Tab => named(Named::Tab),
            NamedKey::Backspace => named(Named::Backspace),
            NamedKey::Delete => named(Named::Delete),
            NamedKey::Insert => named(Named::Insert),
            NamedKey::ArrowUp => named(Named::Up),
            NamedKey::ArrowDown => named(Named::Down),
            NamedKey::ArrowLeft => named(Named::Left),
            NamedKey::ArrowRight => named(Named::Right),
            NamedKey::Home => named(Named::Home),
            NamedKey::End => named(Named::End),
            NamedKey::PageUp => named(Named::PageUp),
            NamedKey::PageDown => named(Named::PageDown),
            NamedKey::Space => Some(winc_vim::Key::new(Code::Char(' '), mods)),
            _ => None,
        },
        Key::Character(text) => {
            let typed = text.chars().next()?;
            let ctrl = modifiers.control_key() && !modifiers.alt_key();
            if ctrl || modifiers.super_key() {
                // 带 `Ctrl` 或 `Command` 时取不含修饰键的字符，非拉丁布局下取物理键位的字符。
                let base = match plain {
                    Key::Character(text) => text.chars().next().filter(char::is_ascii),
                    _ => None,
                };
                let c = base.or_else(|| winc_keymap::us_char(physical))?;
                // `Ctrl` 与 `6` 的组合等同于 `Ctrl-^`，不论是否按住 `Shift`。
                if ctrl && c == '6' {
                    return Some(winc_vim::Key::ctrl('^'));
                }
                return Some(winc_vim::Key::new(Code::Char(c), mods.without(Mods::ALT)));
            }
            // 其余的按键以产生的字符识别，`Shift` 与 `Alt` 已体现在字符中；`Alt` 产生的非 ASCII
            // 字符不是布局所致，不按物理键位取字符。
            let c = if latin && !typed.is_ascii() && !modifiers.alt_key() {
                match winc_keymap::us_char(physical) {
                    Some(c) if modifiers.shift_key() => us_shifted(c),
                    Some(c) => c,
                    None => typed,
                }
            } else {
                typed
            };
            Some(winc_vim::Key::char(c))
        }
        _ => None,
    }
}

impl App {
    /// 按键是否作为输入写进文字：没有开 Vim 模式，或者在插入模式中。
    pub(in crate::app) fn vim_typing(&self) -> bool {
        self.vim
            .as_ref()
            .is_none_or(|state| state.vim.mode() == Mode::Insert)
    }

    /// 使 Vim 状态的有无与配置一致：开启时创建，关闭时结束未完成的撤销分组并销毁。
    pub(in crate::app) fn vim_apply_config(&mut self) {
        let enabled = self.config.vim_enabled == Some(true);
        if enabled && self.vim.is_none() {
            self.vim = Some(Box::default());
            self.vim_restore_history();
        } else if !enabled && self.vim.is_some() {
            self.vim_persist();
            // `:set` 的改动随 Vim 模式的关闭还原。
            self.vim_swap_options();
            if let Some(mut state) = self.vim.take() {
                self.vim_leave(&mut state);
            }
            self.relayout();
            self.request_redraw();
        }
        if enabled {
            let mut shared = shared();
            shared.clipboard = match self.config.vim_clipboard.unwrap_or_default() {
                VimClipboard::Register => Clipboard::Register,
                VimClipboard::Yank => Clipboard::Yank,
                VimClipboard::Always => Clipboard::Always,
            };
            shared.ignore_case = self.config.vim_ignore_case == Some(true);
            shared.smart_case = self.config.vim_smart_case == Some(true);
            shared.set_mappings(self.vim_mappings());
        }
        self.refresh_vim_key_rows();
        self.code_keymap_changed(true);
    }

    /// 是否高亮 Vim 层最近一次查找的匹配：查找条没有打开，且查找内容仍是该模式。
    pub(crate) fn vim_highlights(&self) -> bool {
        let Some(state) = &self.vim else {
            return false;
        };
        state.highlight
            && shared().options.hlsearch
            && !self.bars.find.open
            && self.bars.search.regex
            && (state.pattern.as_ref())
                .is_some_and(|(query, _)| query.regex == self.bars.search.query)
    }

    /// 返回输入条的位置：Vim 模式的命令行与查找占状态栏所在的一行，其余位于右上角浮层所在区域
    /// （[`App::overlay_area`]）的顶部居中。
    pub(crate) fn prompt_bar(&self) -> Rect {
        if self.bars.prompt_kind.is_vim() {
            self.layout.status
        } else {
            winc_layout::goto_bar(self.overlay_area(), self.bars.prompt_kind.takes_text())
        }
    }

    /// 当前焦点与文档是否适用 Vim 模式：焦点在编辑区，文档以文本显示或以可编辑的 Markdown
    /// 预览显示，或者光标在差异中只读的一侧。
    fn vim_applies(&self) -> bool {
        // 就地重命名期间按键照常输入名称，Vim 层暂不作用。
        self.focus == Focus::Editor
            && !self.lsp_renaming()
            && (self.vim_document().is_some_and(Document::shows_text)
                || self.vim_in_preview()
                || self.vim_side().is_some())
    }

    /// Vim 层是否作用于可编辑的 Markdown 预览：预览占满编辑区、可以编辑且已经排版。
    fn vim_in_preview(&self) -> bool {
        self.markdown_live() && self.preview.markdown.layout.is_some() && !self.diff_active()
    }

    /// 「快捷键」页的一行中是否有被 Vim 层占用的键，见 [`Self::vim_taken_key`]。
    pub(crate) fn vim_takes_keys(&self, labels: &[String]) -> bool {
        self.vim_taken_key(labels).is_some()
    }

    /// 返回「快捷键」页的一行中第一个被 Vim 层占用的键：`Ctrl` 加一个字符，归 Vim 层处理，且命令
    /// 表中有以该键开头的命令；返回其中的字符（小写）。Vim 模式关闭时返回 `None`。
    pub(crate) fn vim_taken_key(&self, labels: &[String]) -> Option<char> {
        self.vim.as_ref()?;
        let mac = cfg!(target_os = "macos");
        labels.iter().find_map(|label| {
            let rest = label
                .strip_prefix('⌃')
                .or_else(|| label.strip_prefix("Ctrl+"));
            let mut chars = rest.unwrap_or("").chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            let c = c.to_ascii_lowercase();
            let key = winc_vim::Key::ctrl(c);
            let notation = winc_vim::notation::write(&[key]);
            // 普通或可视模式下有定义的键才会被占用。
            let defined = |entry: &winc_vim::Entry| {
                let modes = entry.modes;
                (modes.contains(Mode::Normal) || modes.contains(Mode::Visual))
                    && entry.keys.starts_with(&notation)
            };
            let taken = claims(key, mac, &self.config.vim_handle_keys)
                && winc_vim::command::ENTRIES.iter().any(defined);
            taken.then_some(c)
        })
    }

    /// 返回 Vim 层操作的文档在标签中的序号：当前文档；当前标签是差异且光标在可编辑的一侧时，
    /// 是该侧对应的文档。
    pub(in crate::app) fn vim_target(&self) -> Option<usize> {
        let index = self.editor.active?;
        let view = match self.editor.documents.get(index)?.diff.as_deref() {
            None => return Some(index),
            Some(view) => view,
        };
        self.editor.index_of(self.diff_editing_doc(view)?.id)
    }

    /// 返回 Vim 层操作的文档，见 [`App::vim_target`]。
    fn vim_document(&self) -> Option<&Document> {
        self.editor.documents.get(self.vim_target()?)
    }

    /// Vim 模式是否开着且不在插入模式：不论 Vim 层眼下是否作用于当前焦点。
    pub(in crate::app) fn vim_outside_insert(&self) -> bool {
        (self.vim.as_ref()).is_some_and(|state| state.vim.mode() != Mode::Insert)
    }

    /// 返回 Vim 层的模式；Vim 模式关闭或不适用于当前文档时返回 `None`。
    pub(crate) fn vim_mode(&self) -> Option<Mode> {
        let state = self.vim.as_ref()?;
        self.vim_applies().then(|| state.vim.mode())
    }

    /// 返回 Vim 层，Vim 模式关闭或不适用于当前文档时返回 `None`。
    pub(in crate::app) fn vim_engine(&self) -> Option<&Vim> {
        let state = self.vim.as_ref()?;
        self.vim_applies().then_some(&state.vim)
    }

    #[cfg(test)]
    pub(in crate::app) fn vim_prompt_active(&self) -> bool {
        self.vim.as_ref().is_some_and(|s| s.vim.prompt().is_some())
    }

    /// 是否正在等待用户逐处确认替换。
    pub(in crate::app) fn vim_confirming(&self) -> bool {
        self.vim
            .as_ref()
            .is_some_and(|s| s.vim.confirming().is_some())
    }

    pub(in crate::app) fn vim_set_sandboxed(&mut self, on: bool) {
        if let Some(state) = &mut self.vim {
            state.vim.set_sandboxed(on);
            state.sandbox_shared = on.then(|| Box::new(isolated_shared()));
        }
    }

    /// 返回 `editor.cursorStyle` 设定的光标形状；竖线为 `None`。
    ///
    /// 只用于未开启 Vim 模式时与 Vim 的插入模式；其余模式使用 Vim 自身的形状，返回 `None`。
    pub(crate) fn styled_caret(&self) -> Option<CaretShape> {
        let modal = self.vim.as_ref().is_some_and(|state| {
            self.vim_applies() && (state.vim.mode() != Mode::Insert || state.vim.is_replace())
        });
        match self.config.cursor_style.unwrap_or_default() {
            _ if modal => None,
            CursorStyle::Line => None,
            CursorStyle::Block => Some(CaretShape::Block),
            CursorStyle::Underline => Some(CaretShape::Underline),
        }
    }

    /// 返回 Vim 模式下光标的位置与形状；使用普通的竖线光标时（关闭、不适用、插入模式）返回
    /// `None`。
    pub(crate) fn vim_caret(&self) -> Option<(usize, CaretShape)> {
        let state = self.vim.as_ref().filter(|_| !self.lsp_renaming())?;
        let shown = |doc: &&Document| doc.shows_text() || self.vim_in_preview();
        let doc = self.editor.active().filter(shown)?;
        if state.doc != Some(doc.id) || state.side.is_some() {
            return None;
        }
        self.vim_caret_in(state, doc)
    }

    /// 当前文档的 Vim 行选择中实际光标的位置，供编辑区滚动使用。
    pub(in crate::app) fn vim_linewise_caret(&self) -> Option<usize> {
        let state = self.vim.as_ref().filter(|_| !self.lsp_renaming())?;
        let doc = self.editor.active()?;
        if state.doc != Some(doc.id) || state.side.is_some() {
            return None;
        }
        Self::linewise_caret(state, doc)
    }

    /// 只使用与宿主当前选区、文本版本一致的 Vim 光标。
    fn linewise_caret(state: &VimState, doc: &Document) -> Option<usize> {
        if state.seen != Some((doc.selection, doc.revision)) {
            return None;
        }
        state.vim.linewise_caret()
    }

    /// 返回 Vim 层在文档 `doc` 上的光标位置与形状；插入模式（替换模式除外）返回 `None`。
    fn vim_caret_in(&self, state: &VimState, doc: &Document) -> Option<(usize, CaretShape)> {
        let replace = state.vim.is_replace();
        if state.vim.mode() == Mode::Insert && !replace {
            return None;
        }
        let end = doc.text().end_pos();
        let pos =
            Self::linewise_caret(state, doc).unwrap_or_else(|| match state.vim.visual_kind() {
                // 可视模式的光标在选区的光标一端所含的字符上。
                Some(_) if doc.selection.head > doc.selection.anchor => {
                    winc_core::movement::prev_grapheme(doc.text(), doc.selection.head.min(end))
                }
                _ => doc.selection.head.min(end),
            });
        let shape = if self.focus != Focus::Editor || !self.window.focused {
            CaretShape::Hollow
        } else if state.vim.is_operator_pending() || replace {
            CaretShape::Underline
        } else {
            CaretShape::Block
        };
        Some((pos, shape))
    }

    /// 返回状态栏上显示的 Vim 状态：模式（普通模式不显示）与未完成的按键；没有内容时返回
    /// `None`。
    pub(crate) fn vim_status(&self) -> Option<String> {
        let state = self.vim.as_ref()?;
        if self.focus == Focus::Tree && state.tree_visual {
            return Some(t!("workspace-status-vim-visual").to_owned());
        }
        if !self.vim_applies() {
            return None;
        }
        let mode = match (state.vim.mode(), state.vim.visual_kind()) {
            (Mode::Insert, _) if state.vim.is_replace() => t!("workspace-status-vim-replace"),
            (Mode::Insert, _) => t!("workspace-status-vim-insert"),
            (_, Some(VisualKind::Char)) => t!("workspace-status-vim-visual"),
            (_, Some(VisualKind::Line)) => t!("workspace-status-vim-visual-line"),
            (_, Some(VisualKind::Block)) => t!("workspace-status-vim-visual-block"),
            _ => "",
        };
        // 插入模式中执行一条普通模式的命令期间，模式写在括号里。
        let mode = if state.vim.is_suspended() && mode.is_empty() {
            format!("({})", t!("workspace-status-vim-insert"))
        } else {
            mode.to_owned()
        };
        let mut pending = winc_vim::notation::write(state.vim.pending());
        // 逐处确认时显示替换之后的文本与可用的回答；记录宏时显示寄存器名。
        if let Some(replacement) = state.vim.confirming() {
            pending = t!("workspace-status-vim-confirm", text = replacement);
        } else if let Some(name) = state.vim.recording() {
            let recording = t!("workspace-status-vim-recording", name = name.to_string());
            pending = format!("{recording}  {pending}").trim_end().to_owned();
        }
        let text = match (mode.is_empty(), pending.is_empty()) {
            (true, true) => return None,
            (false, true) => format!("-- {mode} --"),
            (true, false) => pending,
            (false, false) => format!("-- {mode} --  {pending}"),
        };
        Some(text)
    }

    /// 返回宿主所需的视图参数。
    fn vim_view(&self) -> View {
        let tab_width = self.editor.active_tab_width();
        let rows = self.visible_lines();
        // 只读一侧的副本由 [`App::vim_with`] 按其滚动位置另行计算。
        let visible = match self.vim_document() {
            Some(doc) => visible_lines(doc, rows),
            None => 0..1,
        };
        View {
            tab_width,
            auto_pairs: self.config.auto_pairs,
            page: rows.saturating_sub(1).max(1),
            visible,
            text_width: ((self.layout.text.w / self.metrics.cell.max(1.0)) as usize).max(1),
            rows,
            max_scroll: self.max_scroll_line(),
            cell: self.metrics.cell,
            scroll_off: self.vim_scroll_off(),
            numbers: self.line_numbers_shown(),
            whitespace: self.config.render_whitespace == Some(winc_config::RenderWhitespace::All),
            relative: self.vim_relative(),
        }
    }

    /// 返回光标与窗口上下边缘之间保留的行数：`:set` 设置的值优先于配置。
    fn vim_scroll_off(&self) -> usize {
        let configured = self.config.vim_scroll_off.unwrap_or(0);
        shared().options.scrolloff.unwrap_or(configured)
    }

    /// 在文档 `doc` 上回到普通模式并结束未完成的撤销分组；文档已不存在时只丢弃状态。
    fn vim_leave(&mut self, state: &mut VimState) {
        let view = self.vim_view();
        let allow_clip = !self.code_sending_keys();
        let clip = Clip(&mut self.clipboard, allow_clip);
        let documents = &mut self.editor.documents;
        let doc = match &mut state.side {
            Some(held) => Some(&mut held.doc),
            None => documents.iter_mut().find(|doc| Some(doc.id) == state.doc),
        };
        match doc {
            Some(doc) => {
                let mut host = DocHost {
                    doc,
                    view,
                    clip,
                    messages: Vec::new(),
                    pattern: &mut state.pattern,
                    matched: None,
                    deferred: Vec::new(),
                    preview: None,
                };
                state.vim.reset(&mut host);
            }
            None => state.vim.detach(),
        }
        state.doc = None;
        state.seen = None;
        state.highlight = false;
        state.previewed = None;
        state.map_deadline = None;
    }

    /// 在当前文档上以 `f` 操作 Vim 层，返回 `f` 的结果、期间产生的提示与留待应用执行的动作；
    /// 没有文档时返回 `None`。
    fn vim_with<R>(
        &mut self,
        state: &mut VimState,
        f: impl FnOnce(&mut Vim, &mut Shared, &mut DocHost<'_>) -> R,
    ) -> Option<(R, Vec<Message>, Vec<Deferred>)> {
        let mut view = self.vim_view();
        let top = match &mut state.side {
            Some(held) => {
                let top = self.vim_side_top(held);
                view.visible = visible_lines(&held.doc, view.rows);
                top
            }
            None => 0.0,
        };
        let index = self.vim_target();
        let in_preview = state.side.is_none() && self.vim_in_preview();
        let caret = self.vim_document().and_then(|doc| {
            let rope = doc.text().rope()?;
            let head = rope.char_to_byte(doc.selection.head.min(rope.len_chars()));
            Some((doc.revision, head))
        });
        let allow_clip = !self.code_sending_keys();
        let clip = Clip(&mut self.clipboard, allow_clip);
        let markdown = &self.preview.markdown;
        let preview = (markdown.layout.as_ref())
            .zip(caret)
            .filter(|_| in_preview)
            .map(|(laid, (revision, head))| PreviewView {
                laid,
                revision,
                scroll: markdown.scroll(),
                height: markdown.area.h,
                max_scroll: markdown.max_scroll(),
                row: preview_row(laid, head),
                goal: std::cell::Cell::new(markdown.goal),
            });
        let doc = match &mut state.side {
            Some(held) => &mut held.doc,
            None => self.editor.documents.get_mut(index?)?,
        };
        let mut host = DocHost {
            doc,
            view,
            clip,
            messages: Vec::new(),
            pattern: &mut state.pattern,
            matched: None,
            deferred: Vec::new(),
            preview,
        };
        let result = if allow_clip {
            f(&mut state.vim, &mut shared(), &mut host)
        } else if let Some(local) = state.sandbox_shared.as_deref_mut() {
            f(&mut state.vim, local, &mut host)
        } else {
            let mut local = isolated_shared();
            f(&mut state.vim, &mut local, &mut host)
        };
        state.seen = Some((host.doc.selection, host.doc.revision));
        let goal = host.preview.as_ref().map(|preview| preview.goal.get());
        let (messages, deferred) = (host.messages, host.deferred);
        if let Some(goal) = goal {
            self.preview.markdown.goal = goal;
        }
        if let Some(held) = &state.side {
            state.side_scrolled = self.vim_side_push(held, top);
        }
        Some((result, messages, deferred))
    }

    /// 返回 Vim 层操作的文档的选区与版本号：只读一侧的副本，或 [`App::vim_document`]。
    fn vim_seen(&self, state: &VimState) -> Option<(Selection, u64)> {
        let doc = match &state.side {
            Some(held) => Some(&held.doc),
            None => self.vim_document(),
        };
        doc.map(|doc| (doc.selection, doc.revision))
    }

    /// 使 Vim 层的状态与当前文档一致：切换文档时回到普通模式；选区或文本被 Vim 层之外的操作
    /// （鼠标、应用的命令）改动之后，普通模式下按选区进入或离开可视模式，插入模式下另起一个
    /// 撤销单元。每次绘制之前与每次按键之前调用。
    pub(in crate::app) fn vim_sync(&mut self) {
        let Some(mut state) = self.vim.take() else {
            return;
        };
        let active = (self.vim_document().or(self.editor.active())).map(|doc| doc.id);
        let same_side = match &state.side {
            Some(held) => self.vim_side_holds(held),
            None => self.vim_side().is_none(),
        };
        if state.doc != active || !same_side {
            let left = state.doc;
            if let Some(left) = left {
                self.vim_store_marks(left);
            }
            self.vim_leave(&mut state);
            self.vim_side_switch(&mut state);
            if left != active {
                state.previous = left.or(state.previous);
            }
            state.doc = active;
        }
        self.vim_side_pull(&mut state);
        if state.marked != active && self.vim_attach_marks() {
            state.marked = active;
        }
        // 查找模式的输入条：输入的文本变化时即时跳转；输入条被其他操作关闭时放弃输入。由查找条
        // 输入时匹配由查找条显示，回车时才交给 Vim。
        let prompting = self.vim_prompt_open() && self.focus == Focus::Prompt;
        let finding = self.bars.find.vim.is_some() && self.focus == Focus::Search;
        if state.vim.prompt().is_some() && !finding {
            if prompting {
                let text = (self.bars.goto_input.as_ref()).map(|field| field.text().to_owned());
                let searching = self.bars.prompt_kind != PromptKind::VimCommand;
                if searching && state.previewed != text {
                    let typed = text.clone().unwrap_or_default();
                    let result = self.vim_with(&mut state, |vim, shared, host| {
                        vim.prompt_preview(shared, host, &typed);
                    });
                    let in_side = state.side.is_some();
                    for action in result.map(|(_, _, deferred)| deferred).unwrap_or_default() {
                        if let Deferred::Highlight(query) = action
                            && !in_side
                        {
                            self.vim_set_highlight(&query);
                            state.highlight = true;
                        }
                    }
                    state.previewed = text;
                    self.vim_show_caret(in_side);
                }
            } else {
                // 输入条被其他操作关闭：放弃输入，光标留在当前的位置。
                state.vim.prompt_abandon();
                state.previewed = None;
            }
        }
        if !finding {
            self.bars.find.vim = None;
        }
        if state.vim.prompt().is_some() {
            self.vim = Some(state);
            return;
        }
        if self.vim_applies() {
            if state.seen != self.vim_seen(&state) {
                self.vim_with(&mut state, |vim, _, host| {
                    if vim.mode() == Mode::Insert {
                        vim.insert_moved(host);
                    } else {
                        vim.sync(host);
                    }
                });
            }
        } else {
            // 焦点离开编辑区：未完成的按键取消，模式不变。
            state.vim.cancel_pending();
        }
        self.vim = Some(state);
    }

    /// 处理窗口的按键 `event`，返回是否已由 Vim 层处理。
    pub(in crate::app) fn vim_key_event(&mut self, event: &KeyEvent) -> bool {
        let in_diff = self.vim.is_some() && self.focus == Focus::Editor && self.diff_active();
        // 差异中还没有光标时，交给 Vim 层的按键先在窗口顶部的一行放上只读光标。
        if in_diff && self.vim_places_caret(event) {
            self.place_read_caret();
        }
        self.vim_sync();
        let Some(mode) = self.vim_mode() else {
            return false;
        };
        // 编辑区上方的改动卡片先由 `Esc` 关闭。
        let escape = event.logical_key == Key::Named(NamedKey::Escape);
        if escape && self.git.changes.popup.is_some() {
            return false;
        }
        let literal = (self.vim.as_ref()).is_some_and(|state| state.vim.awaits_text());
        let key = convert(
            &event.logical_key,
            &event.key_without_modifiers(),
            event.physical_key,
            self.pointer.modifiers,
            mode != Mode::Insert && !literal,
        );
        let Some(key) = key else {
            return false;
        };
        let mac = cfg!(target_os = "macos");
        if !claims(key, mac, &self.config.vim_handle_keys) {
            return false;
        }
        // 可视模式下的 `Ctrl+C` 复制选区到系统剪贴板并回到普通模式。
        if copies(key, mode, mac) {
            self.vim_copy_selection();
            return true;
        }
        let handled = self.vim_press(key);
        if handled {
            self.vim_notice_key(key);
        }
        // 普通模式下没有可取消的内容时，`Esc` 同时取消查找匹配的高亮。
        if !handled
            && escape
            && let Some(state) = &mut self.vim
            && state.highlight
        {
            state.highlight = false;
            self.request_redraw();
        }
        handled
    }

    /// 由片段插入进入插入模式，保留参照的文本。
    pub(in crate::app) fn vim_snippet_insert(&mut self) {
        self.vim_sync();
        if !self.vim_applies() {
            return;
        }
        let Some(mut state) = self.vim.take() else {
            return;
        };
        self.vim_with(&mut state, |vim, _, host| vim.insert_external(host));
        self.vim = Some(state);
    }

    /// 把按键 `key` 交给 Vim 层，返回是否已处理；不适用于当前文档时返回假。
    pub(in crate::app) fn vim_press(&mut self, key: winc_vim::Key) -> bool {
        self.vim_press_as(key, true)
    }

    /// 当前处于 Vim 插入模式时向 Vim 层发送 `Esc` 以退出插入模式。
    pub(in crate::app) fn vim_escape_insert(&mut self) {
        if self.vim_mode() == Some(Mode::Insert) {
            self.vim_press(winc_vim::Key::named(winc_vim::Named::Esc));
        }
    }

    /// `Esc` 取消尚未弹出列表的补全查询与签名卡片；Vim 插入模式下不截留该按键，使其继续交给
    /// Vim 层退出插入模式。返回此次 `Esc` 是否已完整消费。
    pub(in crate::app) fn dismiss_editor_completion_on_escape(&mut self) -> bool {
        let in_vim_insert = self.vim_mode() == Some(Mode::Insert);
        let completion = self.escape_lsp_completion();
        let signature = if completion && !in_vim_insert {
            false
        } else {
            self.dismiss_lsp_signature()
        };
        (completion || signature) && !in_vim_insert
    }

    /// [`Self::vim_press`] 的实现，`remap` 为真时按键经过用户的映射。
    fn vim_press_as(&mut self, key: winc_vim::Key, remap: bool) -> bool {
        self.vim_sync();
        if !self.vim_applies() {
            return false;
        }
        let Some(mut state) = self.vim.take() else {
            return false;
        };
        let was_insert = state.vim.mode() == Mode::Insert;
        let lines = self.vim_document().map_or(0, |doc| doc.text().line_count());
        if let Some(held) = &mut state.side {
            held.record(key, remap);
        }
        let result = self.vim_with(&mut state, |vim, shared, host| {
            if remap {
                vim.key(shared, host, key)
            } else {
                vim.key_unmapped(shared, host, key)
            }
        });
        let left_insert = was_insert && state.vim.mode() != Mode::Insert;
        let claimed = self.vim_finish(state, lines, result);
        if left_insert {
            self.escape_lsp_completion();
            self.dismiss_lsp_signature();
            self.dismiss_suggest();
        }
        claimed
    }

    /// Vim 层处理按键之后放回状态 `state` 并应用其结果 `result`：执行期间的提示与动作，打开等待
    /// 输入的输入条，记下映射超时的时刻。`lines` 是处理之前的行数，返回按键是否已处理。
    fn vim_finish(
        &mut self,
        mut state: Box<VimState>,
        lines: usize,
        result: Option<(bool, Vec<Message>, Vec<Deferred>)>,
    ) -> bool {
        let replay = (result.as_ref())
            .and_then(|(_, messages, _)| self.vim_side_refused(&mut state, messages));
        let prompt = state.vim.prompt();
        self.vim = Some(state);
        if let Some((start, keys)) = replay {
            self.vim_side_edit(start, &keys, None);
            return true;
        }
        let Some((claimed, messages, deferred)) = result else {
            return false;
        };
        if claimed {
            self.vim_after(lines, messages, deferred);
        }
        if let Some(prompt) = prompt {
            self.vim_open_prompt(prompt);
        }
        self.vim_await_mapping();
        claimed
    }

    /// 把插件给出的按键 `keys` 一次交给 Vim 层，见 [`Vim::feed`]。末尾没有提交的查找被放弃。
    pub(in crate::app) fn vim_type(&mut self, keys: &str) {
        self.vim_sync();
        if !self.vim_applies() {
            return;
        }
        let Some(mut state) = self.vim.take() else {
            return;
        };
        let lines = self.vim_document().map_or(0, |doc| doc.text().line_count());
        let keys = winc_vim::notation::parse(keys);
        let result = self.vim_with(&mut state, |vim, shared, host| {
            vim.feed(shared, host, &keys);
            vim.prompt_cancel(host);
        });
        self.vim = Some(state);
        if let Some(((), messages, deferred)) = result {
            self.vim_after(lines, messages, deferred);
        }
    }

    /// 输入条按下回车：以 `text` 为命令行或查找的模式，执行等待中的命令。
    pub(in crate::app) fn vim_prompt_submit(&mut self, text: &str) {
        let Some(mut state) = self.vim.take() else {
            return;
        };
        let lines = (self.editor.active()).map_or(0, |doc| doc.text().line_count());
        let result = self.vim_with(&mut state, |vim, shared, host| {
            vim.prompt_submit(shared, host, text);
        });
        let replay = (result.as_ref())
            .and_then(|(_, messages, _)| self.vim_side_refused(&mut state, messages));
        state.previewed = None;
        // 命令行中执行的宏可以再次等待输入。
        let prompt = state.vim.prompt();
        self.vim = Some(state);
        if let Some((start, keys)) = replay {
            self.vim_side_edit(start, &keys, Some(text));
            return;
        }
        if let Some(((), messages, deferred)) = result {
            self.vim_after(lines, messages, deferred);
        }
        if let Some(prompt) = prompt {
            self.vim_open_prompt(prompt);
        }
        self.vim_await_mapping();
    }

    /// 放弃输入：查找时光标回到输入之前的位置。
    pub(in crate::app) fn vim_prompt_cancel(&mut self) {
        let Some(mut state) = self.vim.take() else {
            return;
        };
        let searching = matches!(state.vim.prompt(), Some(Prompt::Search { .. }));
        self.vim_with(&mut state, |vim, _, host| vim.prompt_cancel(host));
        state.previewed = None;
        state.highlight &= !searching;
        let in_side = state.side.is_some();
        self.vim = Some(state);
        self.vim_show_caret(in_side);
        self.request_redraw();
    }

    /// 滚动到光标：差异中只读的一侧由差异视图滚动，其余由编辑区滚动。
    fn vim_show_caret(&mut self, in_side: bool) {
        if in_side {
            self.diff_read_caret_visible(0.0);
        } else {
            self.ensure_caret_visible();
        }
    }

    /// 按键 `event` 是否使没有光标的差异放上只读光标：交给 Vim 层的按键，`Esc` 除外。
    fn vim_places_caret(&self, event: &KeyEvent) -> bool {
        let key = convert(
            &event.logical_key,
            &event.key_without_modifiers(),
            event.physical_key,
            self.pointer.modifiers,
            true,
        );
        let mac = cfg!(target_os = "macos");
        event.logical_key != Key::Named(NamedKey::Escape)
            && key.is_some_and(|key| claims(key, mac, &self.config.vim_handle_keys))
    }

    /// 替换模式下键入文字的命令 `command` 由 Vim 层执行时返回真：文字覆盖光标处的字符。
    pub(in crate::app) fn vim_overtype(&mut self, command: &Command) -> bool {
        let Command::Insert(text) = command else {
            return false;
        };
        let replacing = (self.vim.as_ref()).is_some_and(|state| state.vim.is_replace());
        if !replacing || !self.vim_applies() {
            return false;
        }
        let Some(mut state) = self.vim.take() else {
            return false;
        };
        let lines = (self.editor.active()).map_or(0, |doc| doc.text().line_count());
        let result = self.vim_with(&mut state, |vim, _, host| vim.overtype(host, text));
        self.vim = Some(state);
        if let Some(((), messages, deferred)) = result {
            self.vim_after(lines, messages, deferred);
        }
        true
    }

    /// 取消未完成的按键，把可视模式的选区复制到系统剪贴板，回到普通模式。
    pub(in crate::app) fn vim_copy_selection(&mut self) {
        if let Some(state) = &mut self.vim {
            state.vim.cancel_pending();
        }
        self.vim_feed("\"+y");
    }

    /// 依次把按键记法 `keys` 中的按键交给 Vim 层，不经过用户的映射。应用的复制、剪切、粘贴、
    /// 撤销、重做经此执行。
    pub(in crate::app) fn vim_feed(&mut self, keys: &str) {
        for key in winc_vim::notation::parse(keys) {
            self.vim_press_as(key, false);
        }
    }

    /// Vim 层处理按键之后更新界面：执行留待应用执行的动作，显示提示，行数变化时重新布局，
    /// 滚动到光标。
    fn vim_after(&mut self, lines_before: usize, messages: Vec<Message>, deferred: Vec<Deferred>) {
        let mut revealed = false;
        // 差异中的滚动、折叠与格式化由差异视图自己管理。
        let in_diff = self.diff_active();
        let in_side = (self.vim.as_ref()).is_some_and(|state| state.side.is_some());
        let sending = self.code_sending_keys();
        for action in deferred {
            match action {
                Deferred::Format(..)
                | Deferred::Set(..)
                | Deferred::GlobalMark(..)
                | Deferred::Jump(..)
                    if sending => {}
                Deferred::Format(..) | Deferred::Reveal(..) | Deferred::Fold(..) if in_diff => {}
                // 只读一侧不高亮匹配与复制的范围，大写标记只在该侧的副本中有效。
                Deferred::Highlight(_) | Deferred::Yanked(..) | Deferred::GlobalMark(..)
                    if in_side => {}
                Deferred::Format(first, last) => self.vim_format(first, last),
                Deferred::Jump(back, count) => {
                    for _ in 0..count.min(MAX_JUMP_STEPS) {
                        self.navigate(!back);
                    }
                }
                Deferred::MarkJump => self.jumps.navigation.mark_jump(),
                Deferred::Reveal(line, place) => {
                    self.vim_reveal(line, place);
                    revealed = true;
                }
                Deferred::Fold(command, line) => self.run_fold_at(command, Some(line)),
                Deferred::Highlight(query) => {
                    self.vim_set_highlight(&query);
                    if let Some(state) = &mut self.vim {
                        state.highlight = true;
                    }
                }
                Deferred::Set(option, value) => self.vim_set_option(option, value),
                Deferred::App(command) => self.vim_run_app(command),
                Deferred::Yanked(from, to) => self.vim_flash_yank(from, to),
                Deferred::GlobalMark(name, pos) => self.vim_set_global_mark(name, pos),
                Deferred::PreviewScroll(y) => self.preview.markdown.scroll_to(y),
            }
        }
        if let Some(message) = messages.last() {
            let text = self.vim_message(message);
            self.flash(text);
        }
        if in_side {
            let state = self.vim.as_mut();
            let lines = state.map_or(0.0, |state| std::mem::take(&mut state.side_scrolled));
            self.diff_read_caret_visible(lines);
            self.reset_blink();
            return;
        }
        if in_diff {
            self.diff_source_changed();
            self.reset_blink();
            self.request_redraw();
            return;
        }
        if self
            .editor
            .active()
            .map_or(0, |doc| doc.text().line_count())
            != lines_before
        {
            self.relayout();
        }
        // 滚动命令已把所在行放到指定的位置，不再为光标调整滚动位置；预览在排版之后滚动到光标
        // （见 [`App::follow_live_caret`]）。
        if !revealed && !self.vim_in_preview() {
            self.ensure_caret_visible();
            self.vim_keep_margin();
        }
        self.reset_blink();
        self.request_redraw();
    }

    /// 返回提示 `message` 的文案。
    fn vim_message(&self, message: &Message) -> String {
        match message {
            Message::Unsupported => t!("editor-vim-unsupported").to_owned(),
            Message::TooLarge => t!("editor-vim-too-large").to_owned(),
            Message::ReadOnly if self.vim.as_ref().is_some_and(|state| state.side.is_some()) => {
                t!("editor-vim-diff-read-only").to_owned()
            }
            Message::ReadOnly => {
                let reason = self.vim_document().and_then(Document::readonly_reason);
                reason.unwrap_or(t!("workspace-status-readonly")).to_owned()
            }
            Message::EmptyRegister(name) => {
                t!("editor-vim-register-empty", name = name.to_string())
            }
            Message::ReadOnlyRegister(name) => {
                t!("editor-vim-register-read-only", name = name.to_string())
            }
            Message::NotFound => t!("editor-vim-not-found").to_owned(),
            Message::BadPattern(at) => {
                t!("editor-vim-bad-pattern", column = (at + 1).to_string())
            }
            Message::NoSearch => t!("editor-vim-no-search").to_owned(),
            Message::NoMark(name) => t!("editor-vim-no-mark", name = name.to_string()),
            Message::BadCommand => t!("editor-vim-bad-command").to_owned(),
            Message::BadArgument => t!("editor-vim-bad-argument").to_owned(),
            Message::BadRange => t!("editor-vim-bad-range").to_owned(),
            Message::NoSubstitute => t!("editor-vim-no-substitute").to_owned(),
            Message::NoCommand => t!("editor-vim-no-command").to_owned(),
            Message::Interrupted => t!("editor-vim-interrupted").to_owned(),
            Message::UnknownOption(name) => t!("editor-vim-unknown-option", name = name.as_str()),
            Message::Substituted { count: done, lines } if *lines > 0 => t!(
                "editor-vim-substituted-lines",
                count = *done,
                lines = *lines
            ),
            Message::Substituted { count: done, .. } => {
                t!("editor-vim-substituted", count = *done)
            }
            Message::Matched {
                count: found,
                lines,
            } => t!("editor-vim-matched", count = *found, lines = *lines),
            Message::LineDelta(delta) if *delta > 0 => {
                t!("editor-vim-more-lines", count = delta.to_string())
            }
            Message::LineDelta(delta) => {
                t!(
                    "editor-vim-fewer-lines",
                    count = delta.unsigned_abs().to_string()
                )
            }
            Message::Option(shown) => shown.clone(),
            Message::Char(c) => {
                let code = u32::from(*c);
                format!("<{c}> {code}, Hex {code:x}, Oct {code:o}")
            }
        }
    }

    /// 把 `query` 设为查找条的查找内容：查找条与 Vim 层的查找是同一份查找状态。
    fn vim_set_highlight(&mut self, query: &Query) {
        self.bars
            .search
            .set_include_empty_matches(self.bars.find.open);
        self.bars.search.query.clone_from(&query.regex);
        self.bars.search.regex = true;
        self.bars.search.case_sensitive = !query.ignore_case;
        self.bars.search.whole_word = false;
        self.bars.find.input.set_text(&query.regex);
        self.bars.find.filter_key = None;
    }

    /// 格式化第 `first` 至 `last` 行：复用格式化选区，之后选区收回为光标。
    fn vim_format(&mut self, first: usize, last: usize) {
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let original = doc.selection;
        let text = doc.text();
        let last = last.min(text.line_count().saturating_sub(1));
        let (from, to) = (text.line_start(first.min(last)), text.line_end(last));
        doc.selection = Selection::new(from, to);
        self.format_selection();
        if let Some(doc) = self.editor.active_mut() {
            doc.selection = original;
        }
    }

    /// 纵向滚动到第 `line` 行位于窗口的 `place`；窗口顶部被固定显示的行占用的部分不算。
    fn vim_reveal(&mut self, line: usize, place: Place) {
        if self.vim_in_preview() {
            return self.vim_reveal_in_preview(line, place);
        }
        let visible = self.visible_lines() as f64;
        let top = (self.sticky_depth(line) as f64).max(1.0);
        let max = self.max_scroll_line();
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let row = doc.row_of(line.min(doc.text().line_count().saturating_sub(1))) as f64;
        let before = doc.scroll_line;
        let target = match place {
            Place::Top => row - top,
            Place::Center => row - (visible / 2.0).floor(),
            Place::Bottom => row - visible + 2.0,
        };
        set_scroll_line(doc, target.clamp(0.0, max.max(0.0)));
        self.glide_scroll(before);
    }

    /// 按配置在光标与窗口上下边缘之间保留若干行。
    fn vim_keep_margin(&mut self) {
        let margin = self.vim_scroll_off();
        if margin == 0 {
            return;
        }
        let visible = self.visible_lines();
        let max = self.max_scroll_line();
        let caret = self.vim_linewise_caret();
        let margin = margin.min(visible.saturating_sub(1) / 2) as f64;
        let Some(doc) = self.editor.active_mut() else {
            return;
        };
        let row = doc.row_at(caret.unwrap_or(doc.selection.head)) as f64;
        let before = doc.scroll_line;
        let low = row - (visible as f64 - 1.0 - margin);
        let high = row - margin;
        set_scroll_line(
            doc,
            before.clamp(low.min(high), high).clamp(0.0, max.max(0.0)),
        );
        if doc.scroll_line != before {
            self.glide_scroll(before);
        }
    }

    /// 编辑命令 `command` 是插入模式中的一次输入时返回对应的输入，供执行之后记录。
    pub(in crate::app) fn vim_input(&self, command: &Command) -> Option<Input> {
        let state = self.vim.as_ref()?;
        if state.vim.mode() != Mode::Insert || !self.vim_applies() {
            return None;
        }
        Some(match command {
            Command::Insert(text) => Input::Text(text.clone()),
            Command::Paste(text) | Command::InsertLinesAbove(text) => Input::Paste(text.clone()),
            Command::Newline => Input::Newline,
            Command::Backspace { word } => Input::Backspace { word: *word },
            Command::Delete { word } => Input::Delete { word: *word },
            Command::DeleteToLineStart => Input::DeleteToLineStart,
            Command::Indent => Input::Indent,
            Command::Outdent => Input::Outdent,
            Command::IndentLines => Input::IndentLine,
            _ => return None,
        })
    }

    /// 记录插入模式中已经执行的输入 `input`，供次数与点重复重放。
    pub(in crate::app) fn vim_typed(&mut self, input: Input) {
        let now = self
            .editor
            .active()
            .map(|doc| (doc.selection, doc.revision));
        if let Some(state) = &mut self.vim {
            state.vim.typed(input);
            state.seen = now;
        }
    }

    /// 插入模式中的输入不经按键到达（输入法、粘贴）时，把对应的按键 `keys` 加入进行中的宏记录。
    pub(in crate::app) fn vim_record(&mut self, keys: impl IntoIterator<Item = winc_vim::Key>) {
        if self.vim_mode() == Some(Mode::Insert)
            && let Some(state) = &mut self.vim
        {
            state.vim.record_keys(keys);
        }
    }

    /// 把插入模式中的粘贴加入进行中的宏记录：回放时原样粘贴当时的剪贴板内容，与普通模式的粘贴
    /// 相同。`whole_line` 为真时粘贴在当前行上方，光标回到原来的字符处继续插入。
    pub(in crate::app) fn vim_record_paste(&mut self, whole_line: bool) {
        let keys = if whole_line { "<Esc>\"+Pgi" } else { "<C-r>+" };
        self.vim_record(winc_vim::notation::parse(keys));
    }

    /// Vim 模式下应用的复制、剪切、粘贴、撤销、重做改由 Vim 层执行时返回对应的按键，并取消
    /// 未完成的按键；插入模式与不适用时返回 `None`，由应用按原样执行。
    pub(in crate::app) fn vim_equivalent(
        &mut self,
        action: winc_keymap::Action,
    ) -> Option<&'static str> {
        use winc_keymap::Action;
        self.vim_sync();
        let visual = match self.vim_mode()? {
            Mode::Insert => return None,
            mode => mode == Mode::Visual,
        };
        let keys = match action {
            Action::Copy if visual => "\"+y",
            Action::Copy => "\"+yy",
            Action::Cut if visual => "\"+d",
            Action::Cut => "\"+dd",
            Action::Paste if visual => "\"+P",
            Action::Paste => "\"+gP",
            Action::Undo => "u",
            Action::Redo => "<C-r>",
            _ => return None,
        };
        // 等待动作或参数的按键不与应用的命令拼在一起。
        if let Some(state) = &mut self.vim {
            state.vim.cancel_pending();
        }
        Some(keys)
    }
}
