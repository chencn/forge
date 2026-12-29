//! 用户为插件目标指定的快捷键，以及设置中「快捷键」页「插件」一组和插件设置页列出的行。
//!
//! `keyboard.shortcuts` 中插件目标的条目整组取代各插件为该目标指定的键。未安装或未开启的插件的
//! 条目不起作用，也不报告。已开启的插件没有提供所写的目标时，在该插件的问题中报告。

use std::collections::BTreeMap;

use winc_config::plugin::{KeybindingTarget, Platform};

use super::code::CodeTarget;
use super::*;
use winc_keymap::{Action, Keys, PluginTargetKind, RowId, Target, When};

/// 用户条目指向的、当前窗口中存在的插件目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Resolved {
    /// `Contributions::commands` 中该命令的第一项。
    Command(usize),
    /// 命名片段。
    Snippet,
    /// `Contributions::dialogs` 中的对话框。
    Dialog(usize),
    /// 可以使用的代码插件的页面或主进程动作。
    Code,
    /// `Contributions::pickers` 中的快速打开来源。
    Picker(usize),
}

/// 读入后起作用的用户快捷键。
#[derive(Debug, Default)]
pub(super) struct UserKeys<'c> {
    /// 内置命令和存在的插件目标的全部键，插件指定的键与其中任一个抢同一个键时不生效。
    pub(super) all: Vec<Keys>,
    /// 存在的插件目标：命令名、目标和键，按命令名排列。
    pub(super) targets: Vec<(&'c str, Resolved, Vec<Keys>)>,
}

impl<'c> UserKeys<'c> {
    /// 读入 `config` 中的 `keyboard.shortcuts`。插件目标按 `active` 中已开启插件的贡献判断，
    /// `plugins` 是已开启的插件，所写目标不存在且属于其中某个插件时记入该插件的 `notes`。
    pub(super) fn read<'a>(
        config: &'c Config,
        plugins: impl Iterator<Item = (usize, &'a Plugin)>,
        active: &Contributions,
        notes: &mut [Vec<String>],
    ) -> Self {
        let plugins: Vec<(usize, &Plugin)> = plugins.collect();
        let mut out = UserKeys::default();
        for (id, specs) in &config.shortcuts {
            let keys = parse_keys(specs);
            let target = match winc_keymap::parse_target(id) {
                Target::Action(_) => {
                    out.all.extend(keys);
                    continue;
                }
                Target::Plugin(target) => target,
                Target::Unknown | Target::Malformed => continue,
            };
            let resolved = match target.kind {
                PluginTargetKind::Command => (active.command_ids.get(id.as_str()))
                    .and_then(|indices| indices.first().copied())
                    .map(Resolved::Command),
                PluginTargetKind::Snippet => {
                    (active.snippets.names.contains_key(id.as_str())).then_some(Resolved::Snippet)
                }
                PluginTargetKind::Dialog => active
                    .dialog_ids
                    .get(id.as_str())
                    .copied()
                    .map(Resolved::Dialog),
                PluginTargetKind::Page | PluginTargetKind::Main => code_target(id)
                    .filter(|code| active.code_usable(code))
                    .map(|_| Resolved::Code),
                PluginTargetKind::Picker => active.picker_index(id).map(Resolved::Picker),
            };
            if let Some(resolved) = resolved {
                out.all.extend(keys.iter().copied());
                out.targets.push((id.as_str(), resolved, keys));
            } else if let Some(&(index, _)) = (plugins.iter())
                .filter(|(_, plugin)| target.owned_by(&plugin.id))
                .max_by_key(|(_, plugin)| plugin.id.len())
            {
                notes[index].push(t!("config-shortcut-unknown-command", name = id.as_str()));
            }
        }
        out
    }

    /// 返回插件目标 `id` 的用户条目中的键，没有条目时返回 `None`。
    pub(super) fn keys(&self, id: &str) -> Option<&[Keys]> {
        (self.targets.iter())
            .find(|(target, _, _)| *target == id)
            .map(|(_, _, keys)| keys.as_slice())
    }
}

/// 返回命令名 `id` 指向的页面或主进程动作，`id` 不是这两种时为 `None`。
pub(super) fn code_target(id: &str) -> Option<CodeTarget> {
    let target = if id.starts_with("page:") {
        KeybindingTarget::Page(id.to_owned())
    } else if id.starts_with("main:") {
        KeybindingTarget::Main(id.to_owned())
    } else {
        return None;
    };
    CodeTarget::of(&target)
}

/// 插件快捷键在页面中归属的行。
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Assigned {
    /// 插件命令、命名片段、对话框、页面、主进程动作或快速打开来源，参数是目标的命令名。
    Target(String),
    /// 内置命令，不能在页面中修改，参数是声明快捷键的插件。
    Action(usize, Action),
    /// 内联片段或多步操作，不能在页面中修改，参数是声明快捷键的插件和它在 `keybindings` 中的位置。
    Inline(usize, usize),
}

/// 「快捷键」页「插件」一组或插件设置页中的一行。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PluginKeyRow {
    /// 行所属的插件在安装列表中的序号。
    pub(crate) plugin: usize,
    /// 「<插件名称>: <标题>」。
    pub(crate) title: Arc<str>,
    /// 可以修改时为目标的命令名，插件为内置命令或内联片段指定的键为 `None`。
    pub(crate) target: Option<String>,
    /// 生效范围，片段只在编辑区中插入。
    pub(crate) when: When,
    /// 生效的键：有用户条目时为条目中的键，否则为插件指定并在冲突判定后生效的键。
    pub(crate) keys: Vec<Keys>,
    /// 是否有用户条目。
    pub(crate) customized: bool,
}

/// 当前窗口中已开启插件的快捷键行，以及「快捷键」页使用的对应行。
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct KeyRows {
    /// 按插件名称、再按清单顺序排列的行。
    pub(crate) rows: Arc<[PluginKeyRow]>,
    /// 与 `rows` 一一对应的「快捷键」页的行。
    pub(crate) page: Arc<[winc_keymap::Row]>,
    /// 已开启并在当前窗口中生效的插件在安装列表中的序号。
    pub(crate) enabled: Vec<usize>,
}

/// 返回插件 `name` 的一行标题。
fn row_title(name: &str, title: &str) -> Arc<str> {
    Arc::from(t!("settings-keys-plugin-row", plugin = name, title = title))
}

/// 打开页面 `title` 的行在插件名称之后的标题，与命令面板中的说法一致。
fn open_title(title: &str) -> String {
    t!("settings-keys-plugin-page", title = title).to_string()
}

/// 插件快捷键指向内联片段时的标题。
fn inline_title() -> &'static str {
    t!("completion-kind-snippet")
}

/// 按执行顺序列出各步的标题，命名片段由调用方按可用的插件信息查找。
pub(super) fn steps_title(steps: &[KeybindingTarget], snippet: impl Fn(&str) -> String) -> String {
    steps
        .iter()
        .map(|step| match step {
            KeybindingTarget::Command(id) => Action::editor_step(id)
                .map_or_else(|| id.clone(), |action| action.title().to_owned()),
            KeybindingTarget::NamedSnippet(id) => snippet(id),
            KeybindingTarget::InlineSnippet(_) => inline_title().to_owned(),
            KeybindingTarget::Dialog(_)
            | KeybindingTarget::Steps(_)
            | KeybindingTarget::Page(_)
            | KeybindingTarget::Main(_)
            | KeybindingTarget::Picker(_) => step.id().to_owned(),
        })
        .collect::<Vec<_>>()
        .join(t!("settings-list-separator"))
}

/// 一个插件的行：先是清单中的命令，其后是快捷键依次指向的片段、对话框和不能修改的键，最后
/// 是只有用户条目的片段和对话框。
struct Builder<'r> {
    rows: Vec<PluginKeyRow>,
    user: &'r UserKeys<'r>,
}

impl Builder<'_> {
    /// 加入目标 `target` 的一行，已有该行时只补上 `assigned` 中的键。
    fn target(&mut self, plugin: usize, title: Arc<str>, target: &str, assigned: &[Keys]) {
        let when = if target.starts_with("snippet:") {
            When::Editor
        } else {
            When::Global
        };
        let user = self.user.keys(target);
        if let Some(row) = (self.rows.iter_mut()).find(|r| r.target.as_deref() == Some(target)) {
            if user.is_none() {
                extend(&mut row.keys, assigned);
            }
            return;
        }
        self.rows.push(PluginKeyRow {
            plugin,
            title,
            target: Some(target.to_owned()),
            when,
            keys: user.unwrap_or(assigned).to_vec(),
            customized: user.is_some(),
        });
    }

    /// 加入不能修改的一行，同一插件为同一内置命令指定的键合为一行。
    fn fixed(&mut self, plugin: usize, title: Arc<str>, when: When, keys: &[Keys], merge: bool) {
        if merge
            && let Some(row) = (self.rows.iter_mut())
                .find(|r| r.target.is_none() && r.plugin == plugin && r.title == title)
        {
            extend(&mut row.keys, keys);
            return;
        }
        self.rows.push(PluginKeyRow {
            plugin,
            title,
            target: None,
            when,
            keys: keys.to_vec(),
            customized: false,
        });
    }
}

/// 把 `keys` 中尚未出现的键加到 `list` 末尾。
fn extend(list: &mut Vec<Keys>, keys: &[Keys]) {
    for &keys in keys {
        if !list.contains(&keys) {
            list.push(keys);
        }
    }
}

/// 按已开启插件 `plugins` 的贡献 `active`、用户条目 `user` 和在本机生效的插件快捷键 `assigned`
/// 整理出各行，`assigned` 按清单顺序排列。
pub(super) fn collect<'a>(
    plugins: impl Iterator<Item = (usize, &'a Plugin)>,
    active: &Contributions,
    user: &UserKeys<'_>,
    assigned: &[(Assigned, Keys)],
) -> KeyRows {
    let mut plugins: Vec<(usize, &Plugin)> = plugins.collect();
    let enabled = plugins.iter().map(|&(index, _)| index).collect();
    plugins.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(&b.0)));
    let owner = |target: &str| -> Option<&str> {
        match winc_keymap::parse_target(target) {
            Target::Plugin(parsed) => match parsed.kind {
                PluginTargetKind::Command => (active.command_ids.get(target))
                    .and_then(|indices| indices.first())
                    .map(|&index| active.commands[index].plugin_id.as_str()),
                PluginTargetKind::Dialog => (active.dialog_ids.get(target))
                    .map(|&index| active.dialogs[index].plugin_id.as_str()),
                PluginTargetKind::Snippet => {
                    (active.snippets.scopes.get(target)).map(|(plugin, _)| plugin.as_str())
                }
                PluginTargetKind::Page | PluginTargetKind::Main => {
                    let code = code_target(target).filter(|code| active.code_usable(code))?;
                    (active.code.get_key_value(code.plugin())).map(|(id, _)| id.as_str())
                }
                PluginTargetKind::Picker => (active.picker_index(target))
                    .map(|index| active.pickers[index].plugin_id.as_str()),
            },
            _ => None,
        }
    };
    let title_of = |target: &str| -> String {
        if let Some(&index) = active.command_ids.get(target).and_then(|i| i.first()) {
            active.commands[index].command.run.name.clone()
        } else if let Some(&index) = active.dialog_ids.get(target) {
            active.dialogs[index].dialog.title.clone()
        } else if let Some(code) = code_target(target) {
            match code {
                CodeTarget::Page { .. } => open_title(active.code_title(&code)),
                CodeTarget::Main { .. } => active.code_title(&code).to_owned(),
            }
        } else if let Some(index) = active.picker_index(target) {
            active.pickers[index].title.clone()
        } else {
            (active.snippets.names.get(target)).map_or_else(String::new, |named| named.name.clone())
        }
    };
    let keys_for = |target: &str| -> Vec<Keys> {
        (assigned.iter())
            .filter(|(at, _)| matches!(at, Assigned::Target(t) if t == target))
            .map(|&(_, keys)| keys)
            .collect()
    };
    let mut builder = Builder {
        rows: Vec::new(),
        user,
    };
    for &(index, plugin) in &plugins {
        let name = plugin.name.as_str();
        for command in &plugin.commands {
            let id = format!("{}.{}", plugin.id, command.id);
            if active.command_ids.contains_key(&id) {
                let title = row_title(name, &title_of(&id));
                builder.target(index, title, &id, &keys_for(&id));
            }
        }
        for dialog in &plugin.dialogs {
            let id = format!("dialog:{}.{}", plugin.id, dialog.id);
            if active.dialog_ids.contains_key(&id) {
                let title = row_title(name, &title_of(&id));
                builder.target(index, title, &id, &keys_for(&id));
            }
        }
        for picker in &plugin.pickers {
            let id = format!("picker:{}.{}", plugin.id, picker.id);
            if active.picker_index(&id).is_some() {
                let title = row_title(name, &picker.title);
                builder.target(index, title, &id, &keys_for(&id));
            }
        }
        if let Some(code) = active.code.get(plugin.id.as_str()) {
            for page in &code.pages {
                let id = format!("page:{}.{}", plugin.id, page.id);
                let title = row_title(name, &open_title(&page.title));
                builder.target(index, title, &id, &keys_for(&id));
            }
            // 动作没有单独的清单，按清单中指向它的快捷键列出，键与其他插件冲突而未生效时也列出。
            for binding in &plugin.keybindings {
                if let KeybindingTarget::Main(id) = &binding.target
                    && code_target(id).is_some_and(|code| code.plugin() == plugin.id)
                {
                    builder.target(index, row_title(name, &title_of(id)), id, &keys_for(id));
                }
            }
        }
        for (at, keys) in assigned {
            match at {
                Assigned::Target(target) if owner(target) == Some(plugin.id.as_str()) => {
                    let title = row_title(name, &title_of(target));
                    builder.target(index, title, target, &keys_for(target));
                }
                &Assigned::Action(from, action) if from == index => {
                    let title = row_title(name, action.title());
                    builder.fixed(index, title, action.unbound_scope(), &[*keys], true);
                }
                &Assigned::Inline(from, row) if from == index => {
                    let title = match &plugin.keybindings[row].target {
                        KeybindingTarget::Steps(steps) => {
                            row_title(name, &steps_title(steps, title_of))
                        }
                        _ => row_title(name, inline_title()),
                    };
                    builder.fixed(index, title, When::Editor, &[*keys], false);
                }
                _ => {}
            }
        }
        for (target, _, _) in &user.targets {
            if owner(target) == Some(plugin.id.as_str()) {
                let title = row_title(name, &title_of(target));
                builder.target(index, title, target, &[]);
            }
        }
    }
    let rows: Arc<[PluginKeyRow]> = builder.rows.into();
    let page = page_rows(&rows);
    KeyRows {
        rows,
        page,
        enabled,
    }
}

/// 返回与 `rows` 一一对应的「快捷键」页的行。
fn page_rows(rows: &[PluginKeyRow]) -> Arc<[winc_keymap::Row]> {
    (rows.iter().enumerate())
        .map(|(index, row)| winc_keymap::Row {
            id: RowId::Plugin(index),
            when: row.when,
            keys: (row.keys.iter())
                .map(|&keys| winc_keymap::keys_label(keys, winc_keymap::Os::CURRENT))
                .collect(),
            title: Some(Arc::clone(&row.title)),
        })
        .collect()
}

/// 按清单列出未开启的插件 `plugin`（安装列表中的第 `index` 项）的行：键取自用户条目，没有条目时
/// 取自该插件在本机适用的快捷键，不经过冲突判定。
pub(super) fn manifest_rows(index: usize, plugin: &Plugin, config: &Config) -> Vec<PluginKeyRow> {
    let name = plugin.name.as_str();
    let mut user = UserKeys::default();
    for (id, specs) in &config.shortcuts {
        if let Target::Plugin(parsed) = winc_keymap::parse_target(id)
            && parsed.owned_by(&plugin.id)
        {
            user.targets
                .push((id.as_str(), Resolved::Snippet, parse_keys(specs)));
        }
    }
    let commands: BTreeMap<String, &str> = (plugin.commands.iter())
        .map(|c| (format!("{}.{}", plugin.id, c.id), c.run.name.as_str()))
        .collect();
    let short = |id: &str| -> String {
        let body = id.split_once(':').map_or(id, |(_, body)| body);
        let name = (body.strip_prefix(plugin.id.as_str())).and_then(|rest| rest.strip_prefix('.'));
        match (id.split_once(':').map(|(kind, _)| kind), name) {
            (Some("dialog"), Some(name)) => (plugin.dialogs.iter())
                .find(|dialog| dialog.id == name)
                .map_or_else(|| name.to_owned(), |dialog| dialog.title.clone()),
            (Some("page"), Some(name)) => (plugin.pages.iter())
                .find(|page| page.id == name)
                .map_or_else(|| name.to_owned(), |page| open_title(&page.title)),
            (Some("picker"), Some(name)) => (plugin.pickers.iter())
                .find(|picker| picker.id == name)
                .map_or_else(|| name.to_owned(), |picker| picker.title.clone()),
            (_, Some(name)) => name.to_owned(),
            (_, None) => body.to_owned(),
        }
    };
    let own = |target: &str| match winc_keymap::parse_target(target) {
        Target::Plugin(parsed) => parsed.owned_by(&plugin.id),
        _ => false,
    };
    let mut builder = Builder {
        rows: Vec::new(),
        user: &user,
    };
    for command in &plugin.commands {
        let id = format!("{}.{}", plugin.id, command.id);
        builder.target(index, row_title(name, &command.run.name), &id, &[]);
    }
    if plugin.main.is_some() {
        for page in &plugin.pages {
            let id = format!("page:{}.{}", plugin.id, page.id);
            builder.target(index, row_title(name, &page.title), &id, &[]);
        }
    }
    for picker in &plugin.pickers {
        let id = format!("picker:{}.{}", plugin.id, picker.id);
        builder.target(index, row_title(name, &picker.title), &id, &[]);
    }
    for binding in &plugin.keybindings {
        let Some(keys) = (binding.platforms.contains(Platform::LOCAL))
            .then(|| winc_keymap::parse_spec(&binding.key))
            .flatten()
        else {
            continue;
        };
        match &binding.target {
            KeybindingTarget::Command(id) if commands.contains_key(id) => {
                builder.target(index, row_title(name, commands[id]), id, &[keys]);
            }
            KeybindingTarget::Command(id) => {
                if let Some(action) = Action::from_id(id) {
                    let title = row_title(name, action.title());
                    builder.fixed(index, title, action.unbound_scope(), &[keys], true);
                }
            }
            KeybindingTarget::NamedSnippet(id)
            | KeybindingTarget::Dialog(id)
            | KeybindingTarget::Page(id)
            | KeybindingTarget::Main(id)
            | KeybindingTarget::Picker(id)
                if own(id) =>
            {
                builder.target(index, row_title(name, &short(id)), id, &[keys]);
            }
            KeybindingTarget::Steps(steps) => {
                let title = row_title(name, &steps_title(steps, short));
                builder.fixed(index, title, When::Editor, &[keys], false);
            }
            KeybindingTarget::InlineSnippet(_) => {
                let title = row_title(name, inline_title());
                builder.fixed(index, title, When::Editor, &[keys], false);
            }
            _ => {}
        }
    }
    for &(target, _, _) in &user.targets {
        if !commands.contains_key(target) && !target.contains(':') {
            continue;
        }
        let title = commands
            .get(target)
            .map_or_else(|| short(target), |t| (*t).to_owned());
        builder.target(index, row_title(name, &title), target, &[]);
    }
    builder.rows
}

/// 解析一个条目中的按键写法，去掉写法不对和重复的键。
fn parse_keys(specs: &[String]) -> Vec<Keys> {
    let mut keys: Vec<Keys> = Vec::new();
    for parsed in specs
        .iter()
        .filter_map(|spec| winc_keymap::parse_spec(spec))
    {
        if !keys.contains(&parsed) {
            keys.push(parsed);
        }
    }
    keys
}

impl App {
    /// 返回当前窗口中已开启插件的快捷键行，插件模块关闭时为空。
    pub(crate) fn plugin_key_rows(&self) -> KeyRows {
        self.contributions()
            .map(|active| active.shortcuts.rows.clone())
            .unwrap_or_default()
    }

    /// 返回安装列表中第 `index` 项插件在其设置页中列出的行，以及插件是否未开启。已开启的插件
    /// 返回其在「快捷键」页中的行和序号，未开启的插件按清单列出，序号为 `None`。
    pub(crate) fn plugin_page_key_rows(
        &self,
        index: usize,
    ) -> (bool, Vec<(Option<usize>, PluginKeyRow)>) {
        let all = self.plugin_key_rows();
        if all.enabled.contains(&index) {
            let rows = all.rows;
            let mine = (rows.iter().enumerate())
                .filter(|(_, row)| row.plugin == index)
                .map(|(at, row)| (Some(at), row.clone()))
                .collect();
            return (false, mine);
        }
        let Some(plugin) = self.plugin_at(index).and_then(|p| p.manifest.as_ref().ok()) else {
            return (true, Vec::new());
        };
        let rows = manifest_rows(index, plugin, &self.config);
        (true, rows.into_iter().map(|row| (None, row)).collect())
    }
}
