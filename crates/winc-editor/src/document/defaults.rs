//! 按文档语言查得的编辑器默认值。
//!
//! 窗口把各语言的默认值表交给每个文档。文档在语言确定或改变时，以及换用新表时查表一次，
//! 绘制和编辑时只读取查得的结果。

use std::collections::BTreeMap;
use std::sync::Arc;

use winc_config::plugin::EditorDefaults;

use super::Document;
use crate::editing::scopes::{ImportRule, builtin_imports};

/// 窗口内各语言的编辑器默认值，键为语言标识。
pub type LanguageDefaults = Arc<BTreeMap<String, EditorDefaults>>;

/// 文档持有的默认值表、按当前语言查得的一项，以及用户在设置中指定的缩进默认值。
#[derive(Debug, Clone, Default)]
pub(crate) struct Defaults {
    table: Option<LanguageDefaults>,
    current: EditorDefaults,
    pub(crate) user_insert_spaces: Option<bool>,
    pub(crate) user_indent_width: Option<usize>,
}

impl Document {
    /// 返回当前语言的编辑器默认值。没有默认值时各项为 `None`。
    pub fn editor_defaults(&self) -> &EditorDefaults {
        &self.defaults.current
    }

    /// 返回文档持有的默认值表。
    pub(crate) fn language_defaults(&self) -> Option<&LanguageDefaults> {
        self.defaults.table.as_ref()
    }

    /// 返回用户在设置中指定的缩进默认值（是否用空格、空格数量）。
    pub(crate) fn indent_defaults(&self) -> (Option<bool>, Option<usize>) {
        (
            self.defaults.user_insert_spaces,
            self.defaults.user_indent_width,
        )
    }

    /// 设置用户在配置中指定的缩进默认值（`editor.insertSpaces` 与 `editor.tabWidth`）。
    pub(crate) fn set_indent_defaults(
        &mut self,
        insert_spaces: Option<bool>,
        width: Option<usize>,
    ) {
        self.defaults.user_insert_spaces = insert_spaces;
        self.defaults.user_indent_width = width;
    }

    /// 换用默认值表 `table` 并按当前语言重新查找，返回查得的默认值是否改变。
    pub(crate) fn set_language_defaults(&mut self, table: Option<LanguageDefaults>) -> bool {
        let same = match (&self.defaults.table, &table) {
            (Some(old), Some(new)) => Arc::ptr_eq(old, new),
            (old, new) => old.is_none() && new.is_none(),
        };
        if same {
            return false;
        }
        self.defaults.table = table;
        self.lookup_defaults()
    }

    /// 按当前语言查表，返回查得的默认值是否改变。
    pub(super) fn lookup_defaults(&mut self) -> bool {
        let id = self.highlighter.language().id;
        let found = (self.defaults.table.as_ref())
            .and_then(|table| table.get(id))
            .cloned()
            .unwrap_or_default();
        let changed = found != self.defaults.current;
        let imports = (found.fold_imports.as_deref()).or_else(|| builtin_imports(id));
        if imports != self.import_rule.as_ref().map(ImportRule::pattern) {
            self.import_rule = imports.and_then(ImportRule::new);
            self.fold_cache = None;
        }
        self.defaults.current = found;
        changed
    }
}
