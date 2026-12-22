//! 「快捷键」页中的插件行：按行取键、判断能否修改、与其他行的冲突，以及从插件设置页跳到某一行。

use super::*;
use winc_keymap::{Action, Keys, RowId, When};
use winc_layout::KeyRows;

impl App {
    /// `row` 是否为插件为内置命令或内联片段指定、不能在页面中修改的行。
    pub(crate) fn row_fixed(&self, row: RowId) -> bool {
        match row {
            RowId::Action(_) => false,
            RowId::Plugin(index) => {
                (self.plugin_key_rows().rows.get(index)).is_none_or(|row| row.target.is_none())
            }
        }
    }

    /// 返回 `row` 一行当前生效的全部键。
    pub(crate) fn row_keys(&self, row: RowId) -> Vec<Keys> {
        match row {
            RowId::Action(action) => self.current_keys(action),
            RowId::Plugin(index) => (self.plugin_key_rows().rows.get(index))
                .map_or_else(Vec::new, |row| row.keys.clone()),
        }
    }

    /// `row` 一行是否有用户改过的快捷键。
    pub(crate) fn row_customized(&self, row: RowId) -> bool {
        match row {
            RowId::Action(action) => self.shortcut_customized(action),
            RowId::Plugin(index) => {
                (self.plugin_key_rows().rows.get(index)).is_some_and(|row| row.customized)
            }
        }
    }

    /// 返回插件行在 `keyboard.shortcuts` 中的命令名，内置命令和不能修改的行返回 `None`。
    pub(super) fn row_target(&self, row: RowId) -> Option<String> {
        match row {
            RowId::Action(_) => None,
            RowId::Plugin(index) => self.plugin_key_rows().rows.get(index)?.target.clone(),
        }
    }

    /// 返回插件行的生效范围。
    pub(super) fn row_scope(&self, row: RowId) -> When {
        match row {
            RowId::Action(action) => action.unbound_scope(),
            RowId::Plugin(index) => {
                (self.plugin_key_rows().rows.get(index)).map_or(When::Global, |row| row.when)
            }
        }
    }

    /// 返回「插件」一组中可以修改的各行的命令名。
    pub(super) fn plugin_row_targets(&self) -> Vec<String> {
        let rows = self.plugin_key_rows().rows;
        rows.iter().filter_map(|row| row.target.clone()).collect()
    }

    /// 返回新按下的快捷键会取代的插件行在插件快捷键行列表中的序号：这些行的键与新键抢同一个键，
    /// 保存后不再生效。
    pub(crate) fn key_edit_plugin_conflicts(&self) -> Vec<usize> {
        let Some(edit) = self.settings.key_edit.as_ref() else {
            return Vec::new();
        };
        let Some(new) = edit.recorded else {
            return Vec::new();
        };
        let rows = self.plugin_key_rows().rows;
        let scopes = self.row_scopes(&winc_keymap::current(), edit.row);
        (rows.iter().enumerate())
            .filter(|&(index, row)| {
                edit.row != RowId::Plugin(index)
                    && row.keys.iter().any(|&keys| {
                        scopes
                            .iter()
                            .any(|&when| winc_keymap::conflicts((keys, row.when), (new, when)))
                    })
            })
            .map(|(index, _)| index)
            .collect()
    }

    /// 返回与新键冲突、有用户条目的插件行的命令名：保存时从这些条目中去掉新键。
    pub(super) fn key_edit_plugin_targets(&self) -> Vec<String> {
        let rows = self.plugin_key_rows().rows;
        (self.key_edit_plugin_conflicts().into_iter())
            .filter_map(|index| rows.get(index))
            .filter(|row| row.customized)
            .filter_map(|row| row.target.clone())
            .collect()
    }

    /// 返回新按下的快捷键会取代的命令和插件行的名称，供冲突说明使用。
    pub(crate) fn key_edit_conflict_names(&self) -> Vec<String> {
        let rows = self.plugin_key_rows().rows;
        let plugins = self.key_edit_plugin_conflicts().into_iter();
        let plugins = plugins.filter_map(|index| Some(rows.get(index)?.title.to_string()));
        (self.key_edit_conflicts().into_iter())
            .map(|action: Action| action.title().to_owned())
            .chain(plugins)
            .collect()
    }

    /// 返回「键位方案」一行说明中的改过的命令数：改过的内置命令和「插件」一组中改过的行。
    pub(crate) fn customized_shortcut_count(&self) -> usize {
        let shortcuts = self.config.shortcuts.keys();
        let actions = shortcuts.filter(|id| Action::from_id(id).is_some()).count();
        let rows = self.plugin_key_rows().rows;
        actions + rows.iter().filter(|row| row.customized).count()
    }

    /// 返回窗口坐标 (`x`, `y`) 处可以弹出快捷键菜单的部件：插件指定而不能修改的行没有菜单。
    pub(in crate::app) fn key_menu_part_at(&self, x: f32, y: f32) -> Option<SettingsPart> {
        let part = self.settings_part_at(x, y)?;
        match part {
            SettingsPart::KeyRow(row) if self.row_fixed(row) => None,
            part => Some(part),
        }
    }

    /// 打开「快捷键」页，清空页内的搜索，滚动到插件快捷键行列表中的第 `index` 行并标出该行。
    pub(in crate::app) fn show_plugin_key_row(&mut self, index: usize) {
        let row = RowId::Plugin(index);
        self.settings_show_page(SettingsPage::Keys);
        self.set_recording(false);
        self.settings.keys_query.set_text("");
        self.settings.keys_recorded = false;
        self.settings.scroll = 0.0;
        self.reveal_key_row(
            row,
            KeyRows {
                open: None,
                closing: None,
                t: 1.0,
            },
        );
        self.settings.key_spot = Some(row);
        self.request_redraw();
    }
}
