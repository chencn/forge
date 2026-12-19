//! 插件为各语言给出的编辑器默认值：合并、按用户设置筛选，以及交给文档。

use std::collections::BTreeSet;

use winc_config::plugin::EditorDefaults;
use winc_editor::Document;
use winc_syntax::Language;

use super::*;
use crate::layout::Setting;

/// 已启用插件给出的各语言编辑器默认值，键为语言标识。
pub(super) type EditorTable = BTreeMap<&'static str, EditorDefaults>;

/// 把插件 `plugin` 为各语言给出的编辑器默认值并入 `table`。
///
/// `own` 是该插件在本窗口生效的语言定义，`lookup` 按标识查找本窗口的语言，`indented` 是指定了
/// 缩进单位的插件语言。同一语言的同一项已由先处理的条目给出时，后一条目的该项不生效并记入
/// `problems`。插件按标识的字典序处理，因此字典序在前的插件生效。指定了缩进单位的语言不采用
/// `insertSpaces`。
pub(super) fn add(
    table: &mut EditorTable,
    plugin: &Plugin,
    own: &[&'static Language],
    lookup: impl Fn(&str) -> Option<&'static Language>,
    indented: &BTreeSet<&'static str>,
    problems: &mut Vec<String>,
) {
    let defined = plugin.definitions.iter().filter_map(|spec| {
        let id = spec.definition.id.as_str();
        let language = own.iter().copied().find(|language| language.id == id)?;
        Some((language, spec.editor.clone()))
    });
    let added = (plugin.languages.iter())
        .filter_map(|files| Some((lookup(&files.language)?, files.editor.clone())));
    // 本插件已给出的项，用来区分插件内的重复与插件之间的冲突。
    let mut given_here = EditorTable::new();
    for (language, mut defaults) in defined.chain(added) {
        if has_indent_unit(language, indented) {
            defaults.insert_spaces = None;
        }
        if defaults.is_empty() {
            continue;
        }
        let repeated = given_here.entry(language.id).or_default().merge(&defaults);
        let entry = table.entry(language.id).or_default();
        for key in entry.merge(&defaults) {
            let field = format!("editor.{key}");
            let (field, target) = (field.as_str(), language.id);
            problems.push(if repeated.contains(&key) {
                t!("settings-plugin-repeated", field = field, target = target)
            } else {
                t!("settings-plugin-conflict", field = field, target = target)
            });
        }
    }
}

/// 语言是否指定了缩进单位。插件语言按清单和语法定义判断，内置语言的缩进单位与纯文本不同时
/// 视为已指定。
fn has_indent_unit(language: &Language, indented: &BTreeSet<&'static str>) -> bool {
    indented.contains(language.id)
        || winc_syntax::by_id("text").is_some_and(|plain| language.indent_unit != plain.indent_unit)
}

/// 返回文档 `doc` 显示的长行参考线。用户设置了参考线时用用户的，否则取文档语言的编辑器默认值。
pub(crate) fn rulers<'a>(config: &'a Config, doc: &'a Document) -> &'a [usize] {
    if config.editor_rulers.is_empty() {
        doc.editor_defaults().rulers.as_deref().unwrap_or_default()
    } else {
        &config.editor_rulers
    }
}

impl App {
    /// 按插件贡献、本窗口中按语言切换的自动换行和用户设置重建各语言的编辑器默认值表，并交给
    /// 编辑器中的文档。
    ///
    /// 在插件贡献或设置改变后调用。按语言切换的自动换行取代插件给出的值，用户在配置中设置了的
    /// 项不进入表中。文档查得的默认值改变时重新排版，使自动换行和制表符宽度随之生效。
    pub(in crate::app) fn refresh_language_defaults(&mut self) {
        let config = &self.config;
        let mut table: BTreeMap<String, EditorDefaults> = (self.contributions().into_iter())
            .flat_map(|active| &active.editor)
            .map(|(id, defaults)| ((*id).to_owned(), defaults.clone()))
            .collect();
        for (id, on) in self.plugins.iter().flat_map(|plugins| &plugins.wraps) {
            table.entry((*id).to_owned()).or_default().word_wrap = Some(*on);
        }
        let table: BTreeMap<String, EditorDefaults> = (table.into_iter())
            .map(|(id, defaults)| (id, defaults.unset_in(config)))
            .filter(|(_, defaults)| !defaults.is_empty())
            .collect();
        let table = (!table.is_empty()).then(|| Arc::new(table));
        if self.editor.set_language_defaults(table) {
            self.scroll.glide = None;
            self.relayout();
            self.request_redraw();
        }
    }

    /// 当前文档是否自动换行。用户设置优先，没有设置时取文档语言的编辑器默认值。
    pub(in crate::app) fn word_wrap_on(&self) -> bool {
        let defaults = || self.editor.active()?.editor_defaults().word_wrap;
        self.config.word_wrap.or_else(defaults) == Some(true)
    }

    /// 切换自动换行，以当前视图生效的值为起点。
    ///
    /// 用户没有设置自动换行而插件为某些语言给出了自动换行的默认值时，只切换当前文档的语言，
    /// 记在本窗口中，不写入用户设置。差异视图和其他情况下写入用户设置。
    pub(in crate::app) fn toggle_word_wrap(&mut self) {
        let doc = self.editor.active();
        let diff = self.combined_active() || doc.is_some_and(|doc| doc.diff.is_some());
        let on = match diff {
            true => self.config.word_wrap == Some(true),
            false => self.word_wrap_on(),
        };
        let by_language = !diff
            && self.config.word_wrap.is_none()
            && (self.contributions().into_iter())
                .flat_map(|active| active.editor.values())
                .any(|defaults| defaults.word_wrap.is_some());
        if let Some(id) = doc
            .map(|doc| doc.highlighter.language().id)
            .filter(|_| by_language)
        {
            let plugins = self.plugins.get_or_insert_with(Box::default);
            plugins.wraps.insert(id, !on);
            self.refresh_language_defaults();
            self.word_wrap_changed();
            return;
        }
        self.config.word_wrap.get_or_insert(on);
        self.settings_toggle(Setting::WordWrap);
    }
}
