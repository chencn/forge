//! macOS 菜单栏中的命令菜单的内容：常用命令按「文件」「编辑」「查找」「视图」「帮助」排列，
//! 快捷键取当前键位表中的键；键位、界面语言或模块的开关变化时重建（菜单见
//! `crate::macos::set_command_menus`）。完整的命令列表仍在命令面板中。

use std::cell::Cell;

use winc_i18n::{Revision, t};

use super::*;
use crate::macos::{CommandItem, CommandMenu, CommandMenuKind};
use winc_keymap::{Action, Context, Lookup, Module, Stroke};

/// 各命令菜单和其中的命令，`None` 是分隔线；关掉的模块的命令不列出。
const MENUS: [(CommandMenuKind, &[Option<Action>]); 5] = {
    use Action::*;
    [
        (
            CommandMenuKind::Plain,
            &[
                Some(NewFile),
                Some(NewWindow),
                None,
                Some(OpenFile),
                Some(OpenFolder),
                Some(OpenRecent),
                None,
                Some(Save),
                Some(SaveAs),
                Some(SaveAll),
                None,
                Some(CloseTab),
                Some(CloseFolder),
                Some(CloseWindow),
            ],
        ),
        (
            CommandMenuKind::Edit,
            &[
                Some(Undo),
                Some(Redo),
                None,
                Some(Cut),
                Some(Copy),
                Some(Paste),
                Some(SelectAll),
                None,
                Some(ToggleComment),
                Some(ToggleBlockComment),
                Some(Format),
            ],
        ),
        (
            CommandMenuKind::Plain,
            &[
                Some(Find),
                Some(Replace),
                Some(FindNext),
                Some(FindPrevious),
                None,
                Some(FindInFiles),
                Some(ReplaceInFiles),
                None,
                Some(QuickOpen),
                Some(GoToLine),
                Some(GoToSymbol),
                Some(GoToDefinition),
                Some(GoToDefinitionBeside),
            ],
        ),
        // 全屏在「窗口」菜单中（系统的标准项）。
        (
            CommandMenuKind::Plain,
            &[
                Some(ShowCommands),
                None,
                Some(ToggleSidebar),
                Some(ShowFiles),
                Some(ShowOutline),
                Some(ToggleTerminal),
                Some(ShowDebugPanel),
                Some(GitShowLog),
                None,
                Some(SplitRight),
                Some(SplitDown),
                None,
                Some(ToggleWordWrap),
                Some(ToggleMinimap),
                None,
                Some(ZoomIn),
                Some(ZoomOut),
                Some(ResetZoom),
            ],
        ),
        (
            CommandMenuKind::Help,
            &[Some(KeyboardShortcuts), Some(ReleaseNotes)],
        ),
    ]
};

/// 菜单项编号中菜单的序号所占的倍数：编号为菜单的序号乘以它，加上项的序号。
const TAG_STRIDE: isize = 100;

/// 建菜单时的状态：键位表、界面文字的版本和各模块的开关；与上次相同时不重建。
type Built = (usize, Revision, [bool; 5]);

thread_local! {
    /// 上次建菜单时的状态；还没建过时为 `None`。只在主线程上使用。
    static BUILT: Cell<Option<Built>> = const { Cell::new(None) };
    /// 上次计算组合键按键时的键位表、焦点所在的区域和已按下的第一段；尚未计算时为 `None`。
    /// 只在主线程上使用。
    static CHORDS: Cell<Option<(usize, Context, Option<Stroke>)>> = const { Cell::new(None) };
}

impl App {
    /// 使菜单栏的命令菜单与当前的键位、界面语言和模块的开关一致，有变化时重建。没有窗口时
    /// （测试中）不建。
    pub(crate) fn sync_command_menus(&self) {
        if self.window.handle.is_none() {
            return;
        }
        let modules = [
            Module::Git,
            Module::Terminal,
            Module::Remote,
            Module::Lsp,
            Module::Debug,
        ]
        .map(|module| self.module_enabled(Some(module)));
        let table = std::sync::Arc::as_ptr(&winc_keymap::current()).cast::<()>() as usize;
        let state = (table, winc_i18n::revision(), modules);
        if BUILT.get() == Some(state) {
            return;
        }
        BUILT.set(Some(state));
        crate::macos::set_command_menus(&self.command_menus());
    }

    /// 让菜单项让出组合键中即将按下的按键（见 `crate::macos::release_chord_keys`）：未按下第一段
    /// 时为焦点所在区域中各组合键的第一段，等待第二段时为可与第一段组合的第二段。
    ///
    /// 键位表、区域和等待状态与上次相同时不做任何事。没有窗口时（测试中）不做。
    pub(crate) fn sync_chord_menu_keys(&self) {
        if self.window.handle.is_none() {
            return;
        }
        let table = winc_keymap::current();
        let context = self.key_context();
        let pending = self.pending_stroke();
        let state = (
            std::sync::Arc::as_ptr(&table).cast::<()>() as usize,
            context,
            pending,
        );
        if CHORDS.get() == Some(state) {
            return;
        }
        CHORDS.set(Some(state));
        let mut keys: Vec<(String, usize)> = Vec::new();
        for b in table.iter() {
            let Some(second) = b.second else {
                continue;
            };
            let next = match pending {
                None => (winc_keymap::lookup(&table, b.first, None, context) == Lookup::Chord)
                    .then_some(b.first),
                Some(first) => (b.first == first
                    && matches!(
                        winc_keymap::lookup(&table, second, pending, context),
                        Lookup::Run(run) if !run.is_empty()
                    ))
                .then_some(second),
            };
            if let Some(key) = next.and_then(crate::macos::key_equivalent)
                && !keys.contains(&key)
            {
                keys.push(key);
            }
        }
        crate::macos::release_chord_keys(&keys);
    }

    /// 没有窗口时恢复为组合键去掉的菜单项快捷键：按键没有可送达的窗口，「退出」等菜单项仍须
    /// 处理。之后出现窗口时由 [`Self::sync_chord_menu_keys`] 重新计算。
    pub(crate) fn clear_chord_menu_keys() {
        CHORDS.set(None);
        crate::macos::release_chord_keys(&[]);
    }

    /// 返回各命令菜单的内容；关掉的模块的命令和它们留下的多余分隔线不列出。
    pub(in crate::app) fn command_menus(&self) -> Vec<CommandMenu> {
        let titles = [
            t!("menu-file"),
            t!("menu-edit"),
            t!("menu-find"),
            t!("menu-view"),
            t!("menu-help"),
        ];
        (MENUS.iter().zip(titles).enumerate())
            .map(|(m, (&(kind, actions), title))| {
                let mut items: Vec<Option<CommandItem>> = Vec::new();
                for (i, action) in actions.iter().enumerate() {
                    let Some(action) = action else {
                        if items.last().is_some_and(Option::is_some) {
                            items.push(None);
                        }
                        continue;
                    };
                    if self.module_enabled(action.module()) {
                        items.push(Some(CommandItem {
                            title: action.title().to_owned(),
                            tag: m as isize * TAG_STRIDE + i as isize,
                            key: menu_key(*action),
                        }));
                    }
                }
                if items.last().is_some_and(Option::is_none) {
                    items.pop();
                }
                CommandMenu {
                    title: title.to_owned(),
                    kind,
                    items,
                }
            })
            .collect()
    }

    /// 选中了命令菜单中编号为 `tag` 的项：与按下它的快捷键一样执行对应的命令。
    pub(in crate::app) fn run_command_menu(&mut self, tag: isize) {
        let (menu, item) = (tag / TAG_STRIDE, tag % TAG_STRIDE);
        let action = usize::try_from(menu)
            .ok()
            .and_then(|m| MENUS.get(m))
            .and_then(|(_, actions)| actions.get(usize::try_from(item).ok()?).copied()?);
        if let Some(action) = action {
            // 设置、对话框、提示框是模态的：菜单栏的命令不作用于它们下方的内容。
            let modal = self.settings.open
                || self.overlays.form_dialog.is_some()
                || self.overlays.alert.is_some();
            if modal && !matches!(action, Action::KeyboardShortcuts | Action::ReleaseNotes) {
                return;
            }
            self.run_action(self.keyboard_action(action));
            self.request_redraw();
        }
    }
}

/// 返回命令 `action` 在菜单中显示的快捷键：编辑区或其他位置生效的第一个单段按键；只能用组合键
/// 或鼠标键执行时不显示（菜单项的快捷键只有一段按键）。
fn menu_key(action: Action) -> Option<(String, usize)> {
    let table = winc_keymap::current();
    let shown = |b: &&winc_keymap::Binding| {
        b.action == action
            && b.second.is_none()
            && !b.first.key.is_mouse()
            && (b.when.covers(Context::Editor) || b.when.covers(Context::Other))
    };
    crate::macos::key_equivalent(table.iter().find(shown)?.first)
}
