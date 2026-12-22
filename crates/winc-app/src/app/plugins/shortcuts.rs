//! 合并插件快捷键，并按编辑文档的语言与条目的 `when` 选择对应的绑定。
//!
//! 用户在 `keyboard.shortcuts` 中为插件目标指定的键先于插件快捷键加入，取代插件为该目标指定的
//! 全部键，不受插件条目的 `language` 和 `when` 限制。

use std::collections::{BTreeSet, HashMap};

use winc_config::plugin::{KeybindingTarget, Platform, When};
use winc_syntax::Language;

use super::interface::{Conditions, MatchInput, PluginTarget, add_patterns};
use super::key_rows::{Assigned, KeyRows, Resolved, UserKeys};
use super::snippets::SnippetBody;
use super::*;
use crate::keymap::{self, Action, Context, KeyCode, Mods, Stroke};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum PluginKey {
    Action(Action),
    Command(usize),
    Snippet(usize),
    Dialog(usize),
    Chord,
}

/// 按第一段按键查到的一个绑定。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Binding {
    /// 两段组合键的第二段，单段按键为 `None`。
    second: Option<Stroke>,
    target: PluginKey,
    /// 条目所属插件在收集顺序中的序号。
    plugin: usize,
    /// 条目的 `when` 在 [`Shortcuts::conditions`] 中的位置，没有写 `when` 时为 `None`。
    when: Option<usize>,
}

#[derive(Debug, Default, PartialEq)]
struct Bindings {
    global: Vec<Binding>,
    languages: BTreeMap<&'static str, Vec<Binding>>,
}

/// [`Bindings::insert`] 的结果。
#[derive(Debug, Default)]
struct Inserted {
    /// 至少在一组中加入了绑定。
    any: bool,
    /// 不限语言的一组中有冲突。
    global: bool,
    /// 有冲突的语言。
    languages: BTreeSet<&'static str>,
}

impl Bindings {
    /// 在各语言的组中分别加入绑定，与组中已有绑定冲突时该组不加入。`separate` 为真的已有绑定
    /// 不参与冲突判定。
    fn insert(
        &mut self,
        keys: (Stroke, Option<Stroke>),
        binding: Binding,
        languages: Option<BTreeSet<&'static str>>,
        separate: &dyn Fn(&Binding) -> bool,
    ) -> Inserted {
        let add = |bindings: &mut Vec<Binding>| {
            if bindings
                .iter()
                .any(|other| !separate(other) && keymap::clashes(keys, (keys.0, other.second)))
            {
                return false;
            }
            bindings.push(binding);
            true
        };
        let mut inserted = Inserted::default();
        let mut record = |language: Option<&'static str>, added: bool| {
            if added {
                inserted.any = true;
            } else if let Some(language) = language {
                inserted.languages.insert(language);
            } else {
                inserted.global = true;
            }
        };
        if let Some(languages) = languages {
            for language in languages {
                let bindings = self
                    .languages
                    .entry(language)
                    .or_insert_with(|| self.global.clone());
                record(Some(language), add(bindings));
            }
        } else {
            record(None, add(&mut self.global));
            for (&language, bindings) in &mut self.languages {
                record(Some(language), add(bindings));
            }
        }
        inserted
    }

    fn for_language(&self, language: Option<&str>) -> &[Binding] {
        language
            .and_then(|id| self.languages.get(id))
            .unwrap_or(&self.global)
    }
}

/// 快捷键插入的片段：内联片段的正文，或按文档语言选取正文的命名片段。
#[derive(Debug, PartialEq)]
enum KeyBody {
    Inline(SnippetBody),
    /// 命名片段的标识 `snippet:<插件标识>.<名称>`。
    Named(String),
}

#[derive(Debug, Default, PartialEq)]
pub(super) struct Shortcuts {
    keys: HashMap<Stroke, Bindings>,
    bodies: Vec<KeyBody>,
    /// 与 `bodies` 一一对应：命名片段的键只在这些语言的文档中插入，`None` 表示不限。
    body_languages: Vec<Option<BTreeSet<&'static str>>>,
    /// 写了 `when` 的条目预先整理好的条件，按键时只比较，不读取文件。
    conditions: Vec<Conditions>,
    /// 设置中列出的插件快捷键行。
    pub(super) rows: KeyRows,
}

impl Shortcuts {
    pub(super) fn collect<'a>(
        plugins: impl Iterator<Item = (usize, &'a InstalledPlugin, &'a Plugin)> + Clone,
        config: &Config,
        active: &Contributions,
        lookup: impl Fn(&str) -> Option<&'static Language>,
        notes: &mut [Vec<String>],
        patterns: &mut BTreeSet<String>,
    ) -> Self {
        let enabled = plugins.clone().map(|(index, _, plugin)| (index, plugin));
        let user = UserKeys::read(config, enabled.clone(), active, notes);
        let custom = &user.all;
        let mut out = Self::default();
        out.add_user_keys(&user, active);
        // 本机生效的插件快捷键及其归属的行，按清单顺序排列。
        let mut assigned: Vec<(Assigned, keymap::Keys)> = Vec::new();
        let mut other_hosts: HashMap<(u8, Stroke), Bindings> = HashMap::new();
        // 与 `out.conditions` 一一对应的清单条件，用于判断同一插件的两个条目是否条件不同。
        let mut sources: Vec<&When> = Vec::new();
        for (index, installed, plugin) in plugins {
            let problems = &mut notes[index];
            for (row, binding) in plugin.keybindings.iter().enumerate() {
                let local = binding.platforms.contains(Platform::LOCAL);
                let spec = binding.key.as_str();
                let invalid = |command: &str| {
                    t!(
                        "settings-plugin-invalid-binding",
                        key = spec,
                        command = command
                    )
                };
                let (target, label) = match &binding.target {
                    KeybindingTarget::Command(command) => {
                        let target = active
                            .command_ids
                            .get(command)
                            .and_then(|indices| indices.first().copied())
                            .map(PluginKey::Command)
                            .or_else(|| Action::from_id(command).map(PluginKey::Action));
                        (target, command.as_str())
                    }
                    KeybindingTarget::NamedSnippet(name) => {
                        let target = (active.snippets.names.contains_key(name)).then(|| {
                            let languages = snippet_languages(active, name);
                            out.add_body(KeyBody::Named(name.clone()), languages)
                        });
                        (target, name.as_str())
                    }
                    KeybindingTarget::InlineSnippet(_) => {
                        let Some(body) = installed.assets.snippets.inline.get(&row) else {
                            continue;
                        };
                        (
                            Some(out.add_body(KeyBody::Inline(body.clone()), None)),
                            t!("completion-kind-snippet"),
                        )
                    }
                    // 多步骤快捷键的执行尚未接线，先跳过该条目。
                    KeybindingTarget::Steps(_) => continue,
                    KeybindingTarget::Dialog(id) => {
                        let target = active.dialog_ids.get(id).copied().map(PluginKey::Dialog);
                        (target, id.as_str())
                    }
                };
                let (Some(keys), Some(target)) = (keymap::parse_spec(spec), target) else {
                    if local {
                        problems.push(invalid(label));
                    }
                    continue;
                };
                // 第一段是不带修饰键或只带 Shift 的字符键、小键盘键或空格键时，按下它用于输入文字。
                if Mods::SHIFT.has(keys.0.mods)
                    && matches!(
                        keys.0.key,
                        KeyCode::Char(_) | KeyCode::Numpad(_) | KeyCode::Space
                    )
                {
                    if local {
                        let command = label;
                        problems.push(t!(
                            "settings-plugin-typing-binding",
                            key = spec,
                            command = command
                        ));
                    }
                    continue;
                }
                let at = match (&binding.target, target) {
                    (_, PluginKey::Action(action)) => Assigned::Action(index, action),
                    (KeybindingTarget::InlineSnippet(_), _) => Assigned::Inline(index, row),
                    (target, _) => Assigned::Target(target.id().to_owned()),
                };
                // 用户为该目标写了条目时，插件指定的键都不生效。
                if let Assigned::Target(id) = &at
                    && user.keys(id).is_some()
                {
                    continue;
                }
                if custom.iter().any(|&binding| keymap::clashes(keys, binding)) {
                    continue;
                }
                let languages = binding.languages.as_ref().map(|ids| {
                    ids.iter()
                        .filter_map(|id| {
                            if let Some(language) = lookup(id) {
                                Some(language.id)
                            } else {
                                if local {
                                    problems.push(t!(
                                        "settings-plugin-unknown-language",
                                        id = id.as_str()
                                    ));
                                }
                                None
                            }
                        })
                        .collect::<BTreeSet<_>>()
                });
                if languages.as_ref().is_some_and(BTreeSet::is_empty) {
                    continue;
                }
                let when = (binding.when != When::default()).then(|| {
                    if local {
                        add_patterns(patterns, &binding.when);
                    }
                    out.conditions
                        .push(Conditions::of(&binding.when, plugin, config));
                    sources.push(&binding.when);
                    out.conditions.len() - 1
                });
                // 同一插件中条件不同的两个条目不冲突，按清单顺序依次判断。
                let separate = |other: &Binding| {
                    other.plugin == index
                        && other
                            .when
                            .zip(when)
                            .is_some_and(|(other, when)| sources[other] != sources[when])
                };
                let entry = Binding {
                    second: keys.1,
                    target,
                    plugin: index,
                    when,
                };
                let (mut everywhere, mut clashes) = (false, BTreeSet::new());
                for platform in binding.platforms.iter() {
                    let bindings = if platform == Platform::LOCAL {
                        out.keys.entry(keys.0).or_default()
                    } else {
                        other_hosts.entry((platform as u8, keys.0)).or_default()
                    };
                    let inserted = bindings.insert(keys, entry, languages.clone(), &separate);
                    // 只在部分语言中生效的键同样列在设置的行中。
                    if inserted.any && platform == Platform::LOCAL {
                        assigned.push((at.clone(), keys));
                    }
                    everywhere |= !inserted.any || inserted.global;
                    clashes.extend(inserted.languages);
                }
                if everywhere {
                    problems.push(t!(
                        "settings-plugin-conflict",
                        field = "keybindings",
                        target = spec
                    ));
                } else if !clashes.is_empty() {
                    let names: Vec<&str> = (clashes.into_iter())
                        .map(|id| lookup(id).map_or(id, |language| language.name))
                        .collect();
                    let languages = names.join(t!("settings-list-separator"));
                    problems.push(t!(
                        "settings-plugin-conflict-languages",
                        field = "keybindings",
                        target = spec,
                        languages = languages
                    ));
                }
            }
        }
        out.rows = super::key_rows::collect(enabled, active, &user, &assigned);
        out
    }

    /// 加入用户为存在的插件目标指定的键。两个用户条目抢同一个键时，按命令名排在前面的生效。
    fn add_user_keys(&mut self, user: &UserKeys<'_>, active: &Contributions) {
        for (id, resolved, keys) in &user.targets {
            let target = match *resolved {
                Resolved::Command(index) => PluginKey::Command(index),
                Resolved::Dialog(index) => PluginKey::Dialog(index),
                Resolved::Snippet => {
                    if !active.snippets.names.contains_key(*id) {
                        continue;
                    }
                    let languages = snippet_languages(active, id);
                    self.add_body(KeyBody::Named((*id).to_owned()), languages)
                }
            };
            for &keys in keys {
                let entry = Binding {
                    second: keys.1,
                    target,
                    plugin: usize::MAX,
                    when: None,
                };
                let bindings = self.keys.entry(keys.0).or_default();
                bindings.insert(keys, entry, None, &|_| false);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn has_key(&self, stroke: Stroke, second: Option<Stroke>) -> bool {
        self.keys
            .get(&stroke)
            .is_some_and(|bindings| bindings.global.iter().any(|b| b.second == second))
    }

    /// 记下快捷键插入的片段，`languages` 是可以插入该片段的语言。
    fn add_body(&mut self, body: KeyBody, languages: Option<BTreeSet<&'static str>>) -> PluginKey {
        let index = self.bodies.len();
        self.bodies.push(body);
        self.body_languages.push(languages);
        PluginKey::Snippet(index)
    }
}

/// 返回命名片段 `id` 有正文的语言，适用于所有语言时为 `None`。
fn snippet_languages(active: &Contributions, id: &str) -> Option<BTreeSet<&'static str>> {
    (active.snippets.scopes.get(id))
        .map(|(_, languages)| languages)
        .filter(|languages| !languages.contains("*"))
        .cloned()
}

impl App {
    pub(in crate::app) fn plugin_key(
        &self,
        stroke: Stroke,
        pending: Option<Stroke>,
    ) -> Option<PluginKey> {
        let first = pending.unwrap_or(stroke);
        let shortcuts = &self.contributions()?.shortcuts;
        let keys = shortcuts.keys.get(&first)?;
        let context = self.key_context();
        if context == Context::Terminal
            && !first.mods.has(Mods::META)
            && (cfg!(target_os = "macos")
                || !first.mods.has(Mods::CTRL | Mods::SHIFT)
                || self.config.terminal_application_priority == Some(true)
                || !self.terminal_at_prompt())
        {
            return None;
        }
        let language = if keys.languages.is_empty() || self.focus != Focus::Editor {
            None
        } else {
            self.editor
                .active()
                .map(|doc| doc.highlighter.language().id)
        };
        let mut input = None;
        for &Binding {
            second,
            target,
            when,
            ..
        } in keys.for_language(language)
        {
            if let Some(when) = when {
                let input = input.get_or_insert_with(|| self.plugin_key_input());
                if !shortcuts.conditions[when].matches(input) {
                    continue;
                }
            }
            let target = if let PluginKey::Command(index) = target {
                let context = self.plugin_command_context();
                let active = self.contributions()?;
                let id = &active.commands[index].id;
                let Some(&index) = active.command_ids[id]
                    .iter()
                    .find(|&&index| context.available(&active.commands[index]))
                else {
                    continue;
                };
                PluginKey::Command(index)
            } else {
                target
            };
            if let PluginKey::Action(action) = target
                && (!action.unbound_scope().covers(context) || !self.action_available(action))
            {
                continue;
            }
            if matches!(target, PluginKey::Snippet(_))
                && (self.focus != Focus::Editor || !self.can_insert_plugin_snippet())
            {
                continue;
            }
            if let PluginKey::Snippet(index) = target
                && !self.snippet_language_allows(shortcuts.body_languages[index].as_ref())
            {
                continue;
            }
            if let PluginKey::Dialog(index) = target {
                let platform = self.plugin_command_context().platform();
                let available = self
                    .contributions()
                    .and_then(|active| active.dialogs.get(index))
                    .is_some_and(|dialog| matches_platform(dialog.platforms, platform));
                if !available {
                    continue;
                }
            }
            match (pending, second) {
                (None, None) => return Some(target),
                (None, Some(_)) => return Some(PluginKey::Chord),
                (Some(_), Some(next)) if next == stroke => return Some(target),
                _ => {}
            }
        }
        None
    }

    /// 判断快捷键 `when` 时当前文档与项目的情况。焦点不在编辑区时没有目标文件。
    fn plugin_key_input(&self) -> MatchInput<'_> {
        let platform = self.plugin_command_context().platform();
        let input = self.interface_input(PluginTarget::Active, platform);
        if self.focus == Focus::Editor {
            input
        } else {
            input.without_file()
        }
    }

    /// 当前文档的语言是否在 `languages` 之中，`None` 表示不限语言。
    fn snippet_language_allows(&self, languages: Option<&BTreeSet<&'static str>>) -> bool {
        languages.is_none_or(|languages| {
            (self.editor.active())
                .is_some_and(|doc| languages.contains(doc.highlighter.language().id))
        })
    }

    pub(in crate::app) fn can_insert_plugin_snippet(&self) -> bool {
        !self.lsp_renaming()
            && self
                .editor
                .active()
                .is_some_and(|doc| doc.readonly_reason().is_none() && doc.text().rope().is_some())
    }

    pub(in crate::app) fn run_plugin_key(&mut self, key: PluginKey) -> Option<bool> {
        match key {
            PluginKey::Action(action) => Some(self.run_action(self.keyboard_action(action))),
            PluginKey::Command(index) => Some(self.run_plugin_command(index)),
            PluginKey::Snippet(index) => Some(self.run_plugin_snippet(index)),
            PluginKey::Dialog(index) => Some(self.open_plugin_dialog(index, PluginTarget::Active)),
            PluginKey::Chord => None,
        }
    }

    pub(in crate::app) fn run_plugin_snippet(&mut self, index: usize) -> bool {
        let Some(body) =
            self.contributions()
                .and_then(|active| match active.shortcuts.bodies.get(index)? {
                    KeyBody::Inline(body) => Some(body.clone()),
                    KeyBody::Named(id) => self.named_snippet_body(id),
                })
        else {
            return false;
        };
        self.dismiss_lsp_completion();
        self.insert_parsed_snippet(&body.0, None, Vec::new())
            .is_some()
    }
}
