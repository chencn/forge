//! 键位方案和改过的快捷键：切换方案、导入，在「快捷键」页中修改、添加、移除一个命令的快捷键
//! 和恢复默认。
//!
//! 改动写入配置文件的 `keyboard` 一节，随即重新安装键位表（[`winc_keymap::install_from`]）。

use super::*;
use winc_keymap::{Action, Custom, Keys, Preset, RowId};
use winc_layout::KeyRows;

/// 「快捷键」页中正在修改快捷键的一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyEdit {
    /// 修改的一行。
    pub row: RowId,
    /// 保留的已有快捷键；点击键帽上的 × 去掉。
    pub keys: Vec<Keys>,
    /// 新按下的快捷键，保存时加在保留的键之后；还没有按时为 `None`。
    pub recorded: Option<Keys>,
}

impl App {
    /// 键位表换过之后：重算与 Vim 冲突的键，重排「快捷键」页并重绘，菜单中的快捷键随之更新。
    pub(crate) fn keymap_changed(&mut self) {
        if self.plugins_enabled() {
            self.refresh_plugins();
        }
        self.refresh_vim_key_rows();
        self.code_keymap_changed(false);
        self.relayout();
        self.request_redraw();
    }

    /// 返回「快捷键」页顶部和列表中窗口坐标 (`x`, `y`) 处的部件。
    pub(super) fn keys_part_at(
        &self,
        layout: &SettingsLayout,
        x: f32,
        y: f32,
    ) -> Option<SettingsPart> {
        let header = KeysLayout::header(layout);
        if header.record.contains(x, y) {
            return Some(SettingsPart::Record);
        }
        if header.search.contains(x, y) {
            return Some(SettingsPart::KeySearch);
        }
        if header.value.contains(x, y) {
            return Some(SettingsPart::Keymap);
        }
        let keys = self.keys_layout();
        if !keys.list.contains(x, y) {
            return None;
        }
        let drawn = (self.hits.keys_parts.iter()).find(|(rect, _)| rect.contains(x, y));
        if let Some(&(_, part)) = drawn {
            return Some(part);
        }
        (keys.rows())
            .find(|(rect, _)| rect.contains(x, y))
            .map(|(_, row)| SettingsPart::KeyRow(row.id))
    }

    /// 处理「快捷键」页列表中的点击 `part`：点击一行或「编辑」展开该行开始修改，展开后点击 ×
    /// 去掉一个已有的键，「保存」「取消」结束修改。
    pub(in crate::app) fn click_keys_part(&mut self, part: SettingsPart) {
        let editing = self.settings.key_edit.as_ref().map(|edit| edit.row);
        self.settings.key_spot = None;
        match part {
            SettingsPart::KeyRow(row) | SettingsPart::KeyEdit(row) if editing != Some(row) => {
                self.start_key_edit(row, true);
            }
            SettingsPart::KeyReset(row) => self.reset_shortcuts(row),
            SettingsPart::KeyVim(_, c) => self.show_setting(Setting::VimKey(c)),
            SettingsPart::KeyRemove(index) => {
                if let Some(edit) = &mut self.settings.key_edit
                    && index < edit.keys.len()
                {
                    edit.keys.remove(index);
                }
            }
            SettingsPart::KeySave => self.commit_key_edit(),
            SettingsPart::KeyCancel => self.cancel_key_edit(),
            _ => {}
        }
        self.request_redraw();
    }

    /// 点击 `part` 时是否保留正在进行的修改：点在展开的那一行和其中的按钮上。
    pub(in crate::app) fn keeps_key_edit(&self, part: Option<SettingsPart>) -> bool {
        let editing = self.settings.key_edit.as_ref().map(|edit| edit.row);
        match part {
            Some(SettingsPart::KeyRemove(_) | SettingsPart::KeySave | SettingsPart::KeyCancel) => {
                true
            }
            Some(SettingsPart::KeyRow(row)) => editing == Some(row),
            _ => false,
        }
    }

    /// 在「键位方案」的值下方弹出菜单：各方案、从本机找到的编辑器导入和恢复全部默认。
    pub(in crate::app) fn open_keymap_menu(&mut self) {
        let header = KeysLayout::header(&self.settings_layout());
        self.open_keymap_menu_at(header.value);
    }

    /// 在值 `value` 的下方弹出键位方案和导入的菜单。
    pub(in crate::app) fn open_keymap_menu_at(&mut self, value: Rect) {
        self.cancel_key_edit();
        self.settings.import_sources = winc_keymap::import::find_sources();
        self.open_context_menu(MenuTarget::Keymap, menu_below(value));
    }

    /// 在「快捷键」页中查看与设置搜索框中的文字相符的命令：该页的搜索框换成这段文字。
    pub(in crate::app) fn show_key_matches(&mut self) {
        let query = self.settings.search.text().trim().to_owned();
        self.settings_show_page(SettingsPage::Keys);
        self.set_recording(false);
        self.settings.keys_query.set_text(&query);
        self.settings.keys_query.select_all();
        self.settings.scroll = 0.0;
    }

    /// 改用键位方案 `preset`；改过的键保留。
    pub(in crate::app) fn set_keymap_preset(&mut self, preset: Preset) {
        if winc_keymap::current_preset() == preset {
            return;
        }
        self.config.keymap = Some(preset.key().to_owned());
        self.save_config();
        self.reinstall_keymap();
    }

    /// 按 `change` 修改改过的快捷键，写入配置文件并重新安装键位表。
    pub(in crate::app) fn change_shortcuts(&mut self, change: impl FnOnce(&mut Custom)) {
        let (mut custom, _) = Custom::from_config(&self.config.shortcuts);
        change(&mut custom);
        self.config.shortcuts = custom.to_config(Os::CURRENT);
        self.save_config();
        self.reinstall_keymap();
    }

    /// 按配置重新安装键位表。
    fn reinstall_keymap(&mut self) {
        for problem in winc_keymap::install_from(&self.config) {
            eprintln!("winc: {problem}");
        }
        self.keymap_changed();
    }

    /// 命令 `action` 是否有改过的快捷键。
    pub(crate) fn shortcut_customized(&self, action: Action) -> bool {
        self.config.shortcuts.contains_key(&action.id())
    }

    /// 开始修改 `row` 一行的快捷键：`keep` 为真时保留已有的键，否则从空白开始。插件指定而不能
    /// 修改的行不处理。
    ///
    /// 修改期间按键都记作新键，不执行；macOS 上菜单栏的快捷键暂停。
    pub(in crate::app) fn start_key_edit(&mut self, row: RowId, keep: bool) {
        if self.row_fixed(row) {
            return;
        }
        self.set_recording(false);
        self.settings.key_spot = None;
        let closing = (self.settings.key_edit.as_ref())
            .map(|edit| edit.row)
            .filter(|&r| r != row);
        self.slide_key_rows(closing);
        let keys = if keep { self.row_keys(row) } else { Vec::new() };
        self.settings.key_edit = Some(KeyEdit {
            row,
            keys,
            recorded: None,
        });
        self.suspend_menu_keys(true);
        self.set_focus(Focus::Settings);
        self.reveal_key_row(
            row,
            KeyRows {
                open: Some(row),
                closing: None,
                t: 1.0,
            },
        );
        self.request_redraw();
    }

    /// 滚动「快捷键」页的列表，使 `id` 一行按 `rows` 的高度整个可见。
    pub(super) fn reveal_key_row(&mut self, id: RowId, rows: KeyRows) {
        let keys = self.keys_layout_with(rows);
        let Some((row, _)) = keys.rows().find(|(_, row)| row.id == id) else {
            return;
        };
        let list = keys.list;
        let shift = if row.bottom() > list.bottom() {
            (row.bottom() - list.bottom()).min(row.y - list.y)
        } else {
            (row.y - list.y).min(0.0)
        };
        self.settings.scroll = (self.settings.scroll + shift).clamp(0.0, keys.max_scroll());
    }

    /// 结束修改快捷键，不保存。
    pub(in crate::app) fn cancel_key_edit(&mut self) {
        if let Some(edit) = self.settings.key_edit.take() {
            self.slide_key_rows(Some(edit.row));
            self.suspend_menu_keys(false);
            self.return_to_key_search();
            self.request_redraw();
        }
    }

    /// 修改快捷键结束后，键盘焦点回到「快捷键」页的搜索框；已离开该页或在搜索设置时不变。
    fn return_to_key_search(&mut self) {
        if self.settings.open
            && self.focus == Focus::Settings
            && self.settings.selected.page() == SettingsPage::Keys
            && !self.settings_searching()
        {
            self.set_focus(Focus::KeySearch);
            self.reset_blink();
        }
    }

    /// 开始一行展开、收起的过渡，同时收起的是 `closing` 一行。
    fn slide_key_rows(&mut self, closing: Option<RowId>) {
        let clock = self.clock(super::super::animation::TREE_ANIMATION);
        self.settings.key_slide = clock.map(|clock| (closing, clock));
    }

    /// 处理修改快捷键时的一次按键 `stroke`：`↩` 保存，`Esc` 放弃，其余按键记作新键。
    ///
    /// 新键最多两段（组合键）；已有两段时再按一次重新开始。
    pub(in crate::app) fn key_edit_stroke(&mut self, stroke: Stroke) {
        use winc_keymap::{KeyCode, Mods};
        let Some(edit) = &mut self.settings.key_edit else {
            return;
        };
        let plain = stroke.mods == Mods::NONE;
        match stroke.key {
            KeyCode::Escape if plain => return self.cancel_key_edit(),
            KeyCode::Enter if plain => return self.commit_key_edit(),
            _ => {}
        }
        edit.recorded = match edit.recorded {
            Some((first, None)) => Some((first, Some(stroke))),
            _ => Some((stroke, None)),
        };
        self.request_redraw();
    }

    /// 保存正在修改的快捷键：保留的已有键加上新按下的键；没有变化时只结束修改。与新键冲突的
    /// 命令和插件行中，改过的那些也在配置中去掉该键。
    fn commit_key_edit(&mut self) {
        let conflicts = self.key_edit_conflicts();
        let plugin_conflicts = self.key_edit_plugin_targets();
        let Some(edit) = self.settings.key_edit.take() else {
            return;
        };
        self.slide_key_rows(Some(edit.row));
        self.suspend_menu_keys(false);
        self.return_to_key_search();
        self.request_redraw();
        let mut keys = edit.keys;
        if let Some(new) = edit.recorded
            && !keys.contains(&new)
        {
            keys.push(new);
        }
        if keys == self.row_keys(edit.row) {
            return;
        }
        let target = self.row_target(edit.row);
        self.change_shortcuts(|custom| {
            if let Some(new) = edit.recorded {
                for other in conflicts {
                    custom.release(other, new);
                }
                for other in &plugin_conflicts {
                    custom.release_plugin(other, new, Os::CURRENT);
                }
            }
            match (edit.row, target) {
                (RowId::Action(action), _) => custom.set(action, keys),
                (RowId::Plugin(_), Some(target)) => custom.set_plugin(&target, &keys, Os::CURRENT),
                (RowId::Plugin(_), None) => {}
            }
        });
    }

    /// 返回命令 `action` 当前的全部键（去掉重复）。
    pub(crate) fn current_keys(&self, action: Action) -> Vec<Keys> {
        let mut keys: Vec<Keys> = Vec::new();
        for b in winc_keymap::current().iter().filter(|b| b.action == action) {
            if !keys.contains(&(b.first, b.second)) {
                keys.push((b.first, b.second));
            }
        }
        keys
    }

    /// 返回会挡住新按下的快捷键的其他命令（见 [`winc_keymap::Binding::yields_to`]）：保存后这些命令
    /// 不再使用该键。
    pub(crate) fn key_edit_conflicts(&self) -> Vec<Action> {
        let Some(KeyEdit {
            row,
            recorded: Some((first, second)),
            ..
        }) = self.settings.key_edit.as_ref().cloned()
        else {
            return Vec::new();
        };
        let table = winc_keymap::current();
        let mut found = Vec::new();
        let scopes = self.row_scopes(&table, row);
        let edited_action = match row {
            RowId::Action(action) => Some(action),
            RowId::Plugin(_) => None,
        };
        for b in table.iter() {
            let blocks = scopes.iter().any(|&when| {
                winc_keymap::conflicts(((b.first, b.second), b.when), ((first, second), when))
            });
            if Some(b.action) != edited_action && blocks && !found.contains(&b.action) {
                found.push(b.action);
            }
        }
        found
    }

    /// 新按下的快捷键是否会取代文字输入：单段、不带 Ctrl、Alt、⌘ 的按键（功能键等除外），且该
    /// 命令在编辑区或输入框中生效。
    pub(crate) fn key_edit_takes_typing(&self) -> bool {
        use winc_keymap::{KeyCode, Mods, When};
        let Some(KeyEdit {
            row,
            recorded: Some((first, None)),
            ..
        }) = self.settings.key_edit.as_ref().cloned()
        else {
            return false;
        };
        let plain = [Mods::CTRL, Mods::ALT, Mods::META]
            .into_iter()
            .all(|bit| !first.mods.has(bit));
        let typing = !matches!(
            first.key,
            KeyCode::F(_) | KeyCode::Escape | KeyCode::Insert | KeyCode::Tap
        ) && !first.key.is_mouse();
        let scopes = self.row_scopes(&winc_keymap::current(), row);
        let input =
            (scopes.iter()).any(|w| w.overlaps(When::EditorOrFind) || w.overlaps(When::Panel));
        plain && typing && input
    }

    /// 从「键位方案」菜单中第 `index` 处来源导入快捷键（见 [`App::import_keymap_from`]）。
    pub(in crate::app) fn import_keymap(&mut self, index: usize) {
        if let Some(source) = self.settings.import_sources.get(index).cloned() {
            self.import_keymap_from(&source);
        }
    }

    /// 从来源 `source` 导入快捷键：改用其键位方案，改过的键全部换成它的；结果用提示说明。
    pub(in crate::app) fn import_keymap_from(&mut self, source: &winc_keymap::import::Source) {
        let result = winc_keymap::import::read(source, Os::CURRENT);
        self.finish_keymap_import(&source.name, result);
    }

    /// 从独立的键位方案文件 `path`（`JetBrains` XML 或 VS Code `keybindings.json`）导入快捷键。
    pub(in crate::app) fn import_keymap_file(&mut self, path: &std::path::Path) {
        let name = winc_editor::display_name(path);
        let result = winc_keymap::import::read_file(path, Os::CURRENT);
        self.finish_keymap_import(&name, result);
    }

    /// 应用导入结果：无跳过项时给出完成提示；存在跳过项时给出带「查看跳过项」按钮的通知，
    /// 点击后在只读标签页中展示完整清单（支持滚动、搜索与复制）。
    fn finish_keymap_import(
        &mut self,
        name: &str,
        result: Result<winc_keymap::import::Imported, String>,
    ) {
        match result {
            Ok(imported) => {
                self.adopt_imported_keymap(&imported);
                if imported.skipped.is_empty() {
                    self.notify(NoticeKind::Done, t!("settings-keys-imported", name = name));
                    return;
                }
                let count = imported.skipped.len();
                let summary = t!("settings-keys-imported-skipped", name = name, count = count);
                let report = format!("{summary}\n\n{}\n", imported.skipped.join("\n"));
                self.notify_with(
                    NoticeKind::Warning,
                    summary,
                    NoticeAction::ShowSkippedKeymap(report),
                );
            }
            Err(reason) => self.notify(NoticeKind::Error, reason),
        }
    }

    /// 改用导入的键位方案和改过的键，写入配置文件并重新安装键位表。插件目标的条目保留。
    pub(in crate::app) fn adopt_imported_keymap(
        &mut self,
        imported: &winc_keymap::import::Imported,
    ) {
        self.config.keymap = Some(imported.preset.key().to_owned());
        let (old, _) = Custom::from_config(&self.config.shortcuts);
        let mut shortcuts = imported.custom.to_config(Os::CURRENT);
        shortcuts.extend(old.plugin_entries().to_config(Os::CURRENT));
        self.config.shortcuts = shortcuts;
        self.save_config();
        self.reinstall_keymap();
    }

    /// 移除 `row` 一行的全部快捷键。
    pub(in crate::app) fn remove_shortcuts(&mut self, row: RowId) {
        let target = self.row_target(row);
        self.change_shortcuts(|custom| match (row, target) {
            (RowId::Action(action), _) => custom.set(action, Vec::new()),
            (RowId::Plugin(_), Some(target)) => custom.set_plugin(&target, &[], Os::CURRENT),
            (RowId::Plugin(_), None) => {}
        });
    }

    /// 恢复 `row` 一行的默认快捷键：内置命令为键位方案中的键，插件行为插件指定的键。
    pub(in crate::app) fn reset_shortcuts(&mut self, row: RowId) {
        let target = self.row_target(row);
        self.change_shortcuts(|custom| match (row, target) {
            (RowId::Action(action), _) => custom.reset(action),
            (RowId::Plugin(_), Some(target)) => custom.reset_plugin(&target),
            (RowId::Plugin(_), None) => {}
        });
    }

    /// 恢复全部命令和「插件」一组各行的默认快捷键。未开启的插件的条目保留。
    pub(in crate::app) fn reset_all_shortcuts(&mut self) {
        let shown = self.plugin_row_targets();
        self.change_shortcuts(|custom| {
            let mut kept = custom.plugin_entries();
            for target in &shown {
                kept.reset_plugin(target);
            }
            *custom = kept;
        });
    }

    /// 返回快捷键页某一行（内置命令或插件行）的生效范围。
    pub(super) fn row_scopes(
        &self,
        table: &[winc_keymap::Binding],
        row: RowId,
    ) -> Vec<winc_keymap::When> {
        match row {
            RowId::Action(action) => action_scopes(table, action),
            RowId::Plugin(_) => vec![self.row_scope(row)],
        }
    }

    /// 暂停（`on` 为真）或恢复 macOS 菜单栏中的快捷键，使按键送到窗口。
    fn suspend_menu_keys(&self, on: bool) {
        // 没有窗口（测试中）时没有菜单栏，也不在主线程上。
        #[cfg(target_os = "macos")]
        if self.window.handle.is_some() {
            crate::macos::suspend_menu_shortcuts(on);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = on;
    }
}

/// 返回命令 `action` 在键位表 `table` 中的生效范围；当前没有键时沿用方案中的范围（与
/// [`winc_keymap::Custom::apply`] 一致）。
fn action_scopes(table: &[winc_keymap::Binding], action: Action) -> Vec<winc_keymap::When> {
    let mut scopes: Vec<winc_keymap::When> = Vec::new();
    for b in table.iter().filter(|b| b.action == action) {
        if !scopes.contains(&b.when) {
            scopes.push(b.when);
        }
    }
    if scopes.is_empty() {
        return winc_keymap::action_scopes(action, winc_keymap::current_preset(), Os::CURRENT);
    }
    scopes
}
