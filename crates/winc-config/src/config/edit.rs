//! 在原配置的字节范围内修改服务器配置，保留其他条目和注释。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::ops::Range;
use std::path::PathBuf;

use winc_i18n::t;

use super::{Config, Json, fields::servers};
use crate::LspCommand;
use crate::plugin::authoring::tree::{self, Node};

type Edit = (Range<usize>, String);

/// [`Config::save_to`] 的结果。
#[derive(Debug, PartialEq)]
pub struct Saved {
    /// 写入后文件中的配置：修改过的项是新值，其余项取自文件，可能刚在其他位置被手动修改过。
    ///
    /// 调用方改用写入后的配置，并以它作为下次写回时的 `base`。
    pub config: Config,
    /// 写入前另存的原文件：位置和原因；没有另存时为 `None`。
    pub backup: Option<Backup>,
}

/// 写回之前另存的原文件（同目录下的 `config.json.bak`）。
#[derive(Debug, PartialEq)]
pub struct Backup {
    /// 另存的位置。
    pub path: PathBuf,
    /// 原文件可以解析且含有注释时为真，普通保存会丢失注释。原文件无法解析时为假。
    pub comments: bool,
}

/// 服务器命令的修改与磁盘上的内容冲突，是 [`Config::save_to`] 返回的错误的内层错误。
#[derive(Debug)]
pub struct CommandConflict {
    message: String,
    disk: Box<Config>,
}

impl std::fmt::Display for CommandConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CommandConflict {}

impl CommandConflict {
    /// 给 [`prepare_command_save`] 的错误附上文件 `text` 中的配置。
    pub(super) fn wrap(error: &io::Error, text: &str) -> io::Error {
        io::Error::other(Self {
            message: error.to_string(),
            disk: Box::new(Config::parse(text).0),
        })
    }

    /// 返回写入错误 `error` 中的冲突，其他错误返回 `None`。
    pub fn of(error: &io::Error) -> Option<&Self> {
        error.get_ref()?.downcast_ref()
    }

    /// 放弃 `config` 相对 `base` 对服务器命令的修改，两者都改用磁盘上的值，其他修改保留。
    ///
    /// 主机表整体写回，因此主机的命令冲突时整个主机表都改用磁盘上的值，以免覆盖文件中的主机。
    pub fn discard(&self, config: &mut Config, base: &mut Config) {
        if config.lsp_commands != base.lsp_commands {
            config.lsp_commands.clone_from(&self.disk.lsp_commands);
            base.lsp_commands.clone_from(&self.disk.lsp_commands);
        }
        if !host_commands(config).eq(host_commands(base)) {
            config.remote_hosts.clone_from(&self.disk.remote_hosts);
            base.remote_hosts.clone_from(&self.disk.remote_hosts);
        }
    }
}

fn quoted(key: &str) -> String {
    Json::String(key.to_owned()).compact()
}

/// 跳过注释中的逗号。
fn comma(text: &str, from: usize, to: usize) -> Option<usize> {
    let mut rest = text.get(from..to)?.trim_start();
    loop {
        if rest.starts_with(',') {
            return Some(to - rest.len());
        }
        rest = if rest.starts_with("//") {
            rest.split_once(['\n', '\r'])?.1
        } else {
            rest.strip_prefix("/*")?.split_once("*/")?.1
        }
        .trim_start();
    }
}

fn remove(text: &str, object: &Node, keys: &[&str], edits: &mut Vec<Edit>) -> Option<()> {
    let members = object.members()?;
    let last = members
        .iter()
        .rposition(|m| !keys.contains(&m.key.as_str()));
    for (index, m) in members.iter().enumerate() {
        let end = m.value.as_ref()?.end;
        let removed = keys.contains(&m.key.as_str());
        if removed {
            edits.push((m.key_start..end, String::new()));
        }
        if removed || last == Some(index) && index + 1 < members.len() {
            let next = members
                .get(index + 1)
                .map_or(object.end - 1, |m| m.key_start);
            if let Some(at) = comma(text, end, next) {
                edits.push((at..at + 1, String::new()));
            }
        }
    }
    Some(())
}

fn insert(object: &Node, mut fields: String, edits: &mut Vec<Edit>) -> Option<()> {
    let at = object.start + 1;
    if !object.members()?.is_empty() {
        fields.push_str(", ");
    }
    edits.push((at..at, fields));
    Some(())
}

fn checked(text: &str, edits: &mut [Edit]) -> Option<String> {
    edits.sort_by_key(|(span, _)| std::cmp::Reverse((span.start, span.end)));
    let mut out = text.to_owned();
    let mut end = text.len();
    for (span, value) in edits {
        if span.end > end {
            return None;
        }
        end = span.start;
        out.replace_range(span.clone(), value);
    }
    Json::parse_jsonc(&out)?;
    Some(out)
}

/// 在 JSONC 原文中选择服务器键；指定子键时，把光标放在相应对象的起始花括号后。
#[must_use]
pub fn server_settings_span(text: &str, server: &str, inside: &[&str]) -> Option<Range<usize>> {
    let root = tree::parse(text)?;
    let entry = root.get("lsp")?.get("servers")?.member(server)?;
    if inside.is_empty() {
        return Some(entry.key_start..entry.key_end);
    }
    let object = inside
        .iter()
        .try_fold(entry.value.as_ref()?, |node, key| node.get(key))?;
    object.members()?;
    let start = object.start + 1;
    Some(start..start)
}

/// 移动指定服务器的选项，返回按字节位置倒序排列的修改。目标已存在时保留原项。
pub fn move_server_options(text: &str, server: &str, project: bool) -> Vec<Edit> {
    move_options_into(text, server, project, servers::section(server).as_deref())
}

pub(super) fn move_options_into(
    text: &str,
    server: &str,
    project: bool,
    section: Option<&str>,
) -> Vec<Edit> {
    let plan = || -> Option<Vec<Edit>> {
        Json::parse_jsonc(text)?;
        let root = tree::parse(text)?;
        let entry = root.get("lsp")?.get("servers")?.get(server)?;
        let settings = entry.get("settings");
        let target = match section {
            Some(name) => settings.and_then(|s| s.get(name)),
            None => settings,
        };
        let members = entry.members()?;
        let mut fields = Vec::new();
        let mut keys = Vec::new();
        for m in members {
            let key = m.key.as_str();
            if servers::USER.contains(&key)
                || matches!(key, "command" | "args")
                || project && super::user_only(key)
                || target.is_some_and(|t| t.member(key).is_some())
                || members.iter().filter(|other| other.key == key).count() != 1
            {
                continue;
            }
            keys.push(key);
            fields.push(&text[m.key_start..m.value.as_ref()?.end]);
        }
        if keys.is_empty() {
            return None;
        }
        let mut edits = Vec::new();
        let mut content = fields.join(", ");
        if let Some(target) = target {
            insert(target, content, &mut edits)?;
            remove(text, entry, &keys, &mut edits)?;
        } else {
            if let Some(section) = section {
                content = format!("{}: {{{content}}}", quoted(section));
            }
            if let Some(settings) = settings {
                insert(settings, content, &mut edits)?;
                remove(text, entry, &keys, &mut edits)?;
            } else {
                let first = entry.member(keys.remove(0))?;
                edits.push((
                    first.key_start..first.value.as_ref()?.end,
                    format!("\"settings\": {{{content}}}"),
                ));
                remove(text, entry, &keys, &mut edits)?;
            }
        }
        checked(text, &mut edits)?;
        Some(edits)
    };
    plan().unwrap_or_default()
}

type Commands = std::collections::BTreeMap<String, Vec<LspCommand>>;

#[derive(Clone, Copy)]
struct CommandChange<'a> {
    host: Option<&'a str>,
    language: &'a str,
    old: Option<&'a Vec<LspCommand>>,
    new: Option<&'a Vec<LspCommand>>,
}

/// 先按磁盘现状合并单条服务器编辑；不能就地写回时不覆盖同时修改过的配置项。
pub(super) fn prepare_command_save(
    config: &Config,
    base: &Config,
    root: &BTreeMap<String, Json>,
    text: &str,
) -> io::Result<Option<String>> {
    let global = config.lsp_commands != base.lsp_commands;
    let remote = !host_commands(config).eq(host_commands(base));
    if !global && !remote {
        return Ok(None);
    }
    let disk = Config::parse(text).0;
    if let Some(change) = command_change(config, base) {
        if let Some(host) = change.host {
            check_raw_host_commands(root, Some(host), Some(change.language))?;
        } else {
            check_raw_global_commands(root, Some(change.language))?;
        }
        if let Some(edited) = change.apply(text, &disk)? {
            return Ok(Some(edited));
        }
    }
    if global {
        check_raw_global_commands(root, None)?;
        if disk.lsp_commands != base.lsp_commands && disk.lsp_commands != config.lsp_commands {
            return Err(conflict("lsp.commands"));
        }
    }
    if remote {
        check_raw_host_commands(root, None, None)?;
        if disk.remote_hosts != base.remote_hosts && disk.remote_hosts != config.remote_hosts {
            return Err(conflict("remote.hosts"));
        }
    }
    Ok(None)
}

fn check_raw_global_commands(
    root: &BTreeMap<String, Json>,
    language: Option<&str>,
) -> io::Result<()> {
    let lsp = object_or_absent(root.get("lsp"), "lsp")?;
    check_raw_command_table(
        lsp.and_then(|lsp| lsp.get("commands")),
        language,
        "lsp.commands",
    )
}

fn check_raw_host_commands(
    root: &BTreeMap<String, Json>,
    host: Option<&str>,
    language: Option<&str>,
) -> io::Result<()> {
    let remote = object_or_absent(root.get("remote"), "remote")?;
    let hosts = object_or_absent(
        remote.and_then(|remote| remote.get("hosts")),
        "remote.hosts",
    )?;
    for (name, value) in hosts.into_iter().flatten() {
        if host.is_some_and(|host| host != name.trim()) {
            continue;
        }
        let field = format!("remote.hosts.{name}");
        let entry = object_or_absent(Some(value), &field)?;
        check_raw_command_table(
            entry.and_then(|entry| entry.get("lspCommands")),
            language,
            &format!("{field}.lspCommands"),
        )?;
    }
    Ok(())
}

fn object_or_absent<'a>(
    value: Option<&'a Json>,
    field: &str,
) -> io::Result<Option<&'a BTreeMap<String, Json>>> {
    value
        .map(|value| value.as_object().ok_or_else(|| conflict(field)))
        .transpose()
}

/// 类型化结果会跳过未完成的命令；写回前检查实际要替换的原始范围。
fn check_raw_command_table(
    raw: Option<&Json>,
    language: Option<&str>,
    field: &str,
) -> io::Result<()> {
    let readable = |value: &Json| {
        value.as_str().is_some()
            || value.as_object().is_some()
                && LspCommand::parse(value, &mut crate::problem::Pending::default().root())
                    .is_some()
    };
    for (name, value) in object_or_absent(raw, field)?.into_iter().flatten() {
        if language
            .is_some_and(|language| winc_syntax::find(name).is_none_or(|lang| lang.id != language))
        {
            continue;
        }
        if !(matches!(value, Json::Bool(false))
            || value
                .as_array()
                .map_or_else(|| readable(value), |list| list.iter().all(readable)))
        {
            return Err(conflict(&format!("{field}.{name}")));
        }
    }
    Ok(())
}

fn host_commands(config: &Config) -> impl Iterator<Item = (&str, &Commands)> {
    config.remote_hosts.iter().filter_map(|(name, host)| {
        (!host.lsp_commands.is_empty()).then_some((name.as_str(), &host.lsp_commands))
    })
}

fn conflict(field: &str) -> io::Error {
    io::Error::other(t!("config-lsp-edit-conflict", field = field))
}

/// 对 `lsp.servers` 按服务器合并，保留文件中其他服务器以及原有的未知字段。
pub(super) fn merge_lsp_server_settings(
    config: &Config,
    base: &Config,
    root: &BTreeMap<String, Json>,
) -> io::Result<Option<BTreeMap<String, Json>>> {
    if config.lsp_servers == base.lsp_servers {
        return Ok(None);
    }
    let lsp = object_or_absent(root.get("lsp"), "lsp")?;
    let mut merged = object_or_absent(lsp.and_then(|lsp| lsp.get("servers")), "lsp.servers")?
        .cloned()
        .unwrap_or_default();
    let names: BTreeSet<_> = base
        .lsp_servers
        .keys()
        .chain(config.lsp_servers.keys())
        .collect();
    for name in names {
        let before = base.lsp_servers.get(name);
        let after = config.lsp_servers.get(name);
        if before == after {
            continue;
        }
        let before = before.map(servers::server_json);
        let after = after.map(servers::server_json);
        let current = match merged.get(name) {
            Some(Json::Object(fields)) => {
                Some(Json::object(servers::USER.iter().filter_map(|&key| {
                    let value = fields.get(key)?;
                    // 空的环境变量表与省略该字段等价；其他原始值用于发现无效但仍存在的编辑。
                    if key == "env" && value.as_object().is_some_and(BTreeMap::is_empty) {
                        return None;
                    }
                    Some((key, value.clone()))
                })))
            }
            Some(_) => return Err(conflict(&format!("lsp.servers.{name}"))),
            None => None,
        };
        if current == after {
            continue;
        }
        if current != before {
            return Err(conflict(&format!("lsp.servers.{name}")));
        }
        let mut raw = match merged.remove(name) {
            Some(Json::Object(fields)) => fields,
            _ => BTreeMap::new(),
        };
        let Some(after) = after else { continue };
        for &field in servers::USER {
            let value = after.get(field);
            if before.as_ref().and_then(|value| value.get(field)) == value {
                continue;
            }
            match value {
                Some(value) => {
                    raw.insert(field.to_owned(), value.clone());
                }
                None => {
                    raw.remove(field);
                }
            }
        }
        merged.insert(name.clone(), Json::Object(raw));
    }
    Ok(Some(merged))
}

/// 设置页每次只修改一种语言。文件中的主机名和语言名沿用原文。
fn command_change<'a>(config: &'a Config, base: &'a Config) -> Option<CommandChange<'a>> {
    if config.lsp_commands == base.lsp_commands && config.remote_hosts == base.remote_hosts {
        return None;
    }
    let mut restored = config.clone();
    let host = if config.lsp_commands != base.lsp_commands {
        restored.lsp_commands.clone_from(&base.lsp_commands);
        None
    } else {
        let name = config
            .remote_hosts
            .keys()
            .chain(base.remote_hosts.keys())
            .find(|name| config.remote_hosts.get(*name) != base.remote_hosts.get(*name))?;
        let old = base.remote_hosts.get(name);
        let entry = restored.remote_hosts.entry(name.clone()).or_default();
        entry.lsp_commands = old
            .map(|host| host.lsp_commands.clone())
            .unwrap_or_default();
        if old.is_none() && *entry == Default::default() {
            restored.remote_hosts.remove(name);
        }
        Some(name.as_str())
    };
    if restored != *base {
        return None;
    }
    let commands = |c: &'a Config| -> Option<&'a Commands> {
        match host {
            None => Some(&c.lsp_commands),
            Some(h) => Some(&c.host(h)?.lsp_commands),
        }
    };
    let before = commands(base);
    let after = commands(config);
    let mut changes = before
        .into_iter()
        .chain(after)
        .flat_map(Commands::keys)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter_map(|language| {
            let old = before.and_then(|map| map.get(language));
            let new = after.and_then(|map| map.get(language));
            (old != new).then_some(CommandChange {
                host,
                language,
                old,
                new,
            })
        });
    let change = changes.next()?;
    changes.next().is_none().then_some(change)
}

impl CommandChange<'_> {
    fn entries<'a>(&self, config: &'a Config) -> Option<&'a Vec<LspCommand>> {
        let commands = match self.host {
            None => &config.lsp_commands,
            Some(host) => &config.host(host)?.lsp_commands,
        };
        commands.get(self.language)
    }

    fn conflict(&self) -> io::Error {
        let field = match self.host {
            None => format!("lsp.commands.{}", self.language),
            Some(host) => format!("remote.hosts.{host}.lspCommands.{}", self.language),
        };
        conflict(&field)
    }

    fn apply(&self, text: &str, disk: &Config) -> io::Result<Option<String>> {
        let current = self.entries(disk);
        let merged;
        let change = if current == self.old {
            *self
        } else if current == self.new {
            return Ok(Some(text.to_owned()));
        } else {
            merged = self.merge_entries(current).ok_or_else(|| self.conflict())?;
            CommandChange {
                old: current,
                new: Some(&merged),
                ..*self
            }
        };
        let Some(out) = change.edit_text(text) else {
            return if current == self.old {
                Ok(None)
            } else {
                Err(self.conflict())
            };
        };
        let parsed = Config::parse(&out).0;
        match (change.new, change.entries(&parsed)) {
            (None, None) => Ok(Some(out)),
            (Some(expected), Some(actual))
                if expected
                    .iter()
                    .map(|e| (&e.line, &e.env))
                    .eq(actual.iter().map(|e| (&e.line, &e.env))) =>
            {
                Ok(Some(out))
            }
            _ => Err(self.conflict()),
        }
    }

    /// 命令及原写法可唯一对应时，合并互不冲突的环境变量编辑。
    fn merge_entries(&self, disk: Option<&Vec<LspCommand>>) -> Option<Vec<LspCommand>> {
        let (before, disk, after) = (self.old?, disk?, self.new?);
        if before.len() != disk.len() || (before.len() != after.len() && !after.starts_with(before))
        {
            return None;
        }
        let mut lines = HashSet::new();
        if !before
            .iter()
            .zip(disk)
            .all(|(old, current)| old.same_command(current) && lines.insert(old.line.as_str()))
        {
            return None;
        }
        let mut merged = after.clone();
        for ((old, current), entry) in before.iter().zip(disk).zip(&mut merged) {
            if entry.line != old.line && lines.contains(entry.line.as_str()) {
                return None;
            }
            if entry.env == old.env {
                entry.env.clone_from(&current.env);
            } else if current.env != old.env && current.env != entry.env {
                return None;
            }
        }
        Some(merged)
    }

    fn edit_text(&self, text: &str) -> Option<String> {
        let root = tree::parse(text)?;
        let mut path = if let Some(host) = self.host {
            let name = root
                .get("remote")
                .and_then(|r| r.get("hosts"))
                .and_then(Node::members)
                .and_then(|ms| {
                    ms.iter()
                        .filter(|m| m.key.trim() == host)
                        .map(|m| m.key.as_str())
                        .min()
                })
                .unwrap_or(host);
            vec!["remote", "hosts", name, "lspCommands"]
        } else {
            vec!["lsp", "commands"]
        };
        let mut object = &root;
        let mut edits = Vec::new();
        while let Some(&key) = path.first() {
            if let Some(next) = object.get(key) {
                object = next;
                path.remove(0);
            } else {
                break;
            }
        }
        let members = object.members()?;
        let aliases: Vec<_> = members
            .iter()
            .filter(|member| {
                path.is_empty()
                    && winc_syntax::find(&member.key)
                        .is_some_and(|language| language.id == self.language)
            })
            .map(|member| member.key.as_str())
            .collect();
        let language = aliases.iter().copied().max().unwrap_or(self.language);
        let old = path.is_empty().then(|| object.get(language)).flatten();
        if let Some(new) = self.new {
            if let Some(old) = old {
                if let Some(before) = self.old
                    && update_value(text, old, before, new, &mut edits).is_some()
                    && let Some(out) = checked(text, &mut edits)
                {
                    return Some(out);
                }
                edits.clear();
            }
            let value = if new.is_empty() {
                "false".to_owned()
            } else {
                let entries = entries_text(new, text, old);
                if new.len() == 1 && (self.old.is_none() || old.is_none_or(|v| v.items().is_none()))
                {
                    entries
                } else {
                    format!("[{entries}]")
                }
            };
            if let Some(old) = old {
                edits.push((old.start..old.end, value));
            } else {
                let mut field = format!("{}: {value}", quoted(language));
                for name in path.iter().rev() {
                    field = format!("{}: {{{field}}}", quoted(name));
                }
                insert(object, field, &mut edits)?;
            }
        } else if !aliases.is_empty() {
            remove(text, object, &aliases, &mut edits)?;
        }
        checked(text, &mut edits)
    }
}

/// 只修改有变化的部分，无法逐项修改时由调用方替换这一种语言的值。
fn update_value(
    text: &str,
    old: &Node,
    before: &[LspCommand],
    after: &[LspCommand],
    edits: &mut Vec<Edit>,
) -> Option<()> {
    if let Some(items) = old.items() {
        return update_array(text, old, items, before, after, edits);
    }
    if let [first] = before
        && let [head, rest @ ..] = after
        && first == head
        && !rest.is_empty()
        && Json::parse_jsonc(&text[old.start..old.end]).is_some_and(|(value, _)| {
            LspCommand::parse(&value, &mut crate::problem::Pending::default().root()).is_some()
        })
    {
        edits.push((old.start..old.start, "[".into()));
        edits.push((
            old.end..old.end,
            format!(", {}]", entries_text(rest, text, None)),
        ));
        return Some(());
    }
    if let [entry] = after {
        return update_entry(text, old, before.first(), entry, edits);
    }
    None
}

/// 拼接命令列表，重排时按命令匹配原对象，保留其中的未识别字段。
fn entries_text(entries: &[LspCommand], text: &str, old: Option<&Node>) -> String {
    let mut originals = Vec::new();
    if let Some(old) = old {
        for node in old.items().unwrap_or_else(|| std::slice::from_ref(old)) {
            let source = &text[node.start..node.end];
            if let Some((value, _)) = Json::parse_jsonc(source)
                && let Some(command) =
                    LspCommand::parse(&value, &mut crate::problem::Pending::default().root())
                && !originals.iter().any(|(other, _, _)| *other == command)
            {
                originals.push((command, source, value));
            }
        }
    }
    entries
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            if let Some((_, source, _)) = originals.iter().find(|(old, _, _)| old == entry) {
                return (*source).to_owned();
            }
            let original = originals
                .get(index)
                .filter(|(old, _, _)| !entries.contains(old))
                .map(|(_, _, value)| value);
            command_text(entry, original)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// 按字段顺序生成单条命令的紧凑文本。
fn command_text(entry: &LspCommand, original: Option<&Json>) -> String {
    let mut value = entry.json();
    if let Json::Object(fields) = &mut value
        && let Some(Json::Object(previous)) = original
    {
        for (name, field) in previous {
            if !crate::run::SERVER_FIELDS.contains(&name.as_str()) {
                fields.insert(name.clone(), field.clone());
            }
        }
    }
    if value.as_object().is_none() {
        return value.compact();
    }
    let fields = command_fields(&value)
        .map(|(name, v)| format!("{}:{}", quoted(name), v.compact()))
        .collect::<Vec<_>>();
    format!("{{{}}}", fields.join(","))
}

/// 依次列出命令、参数、环境变量和未识别字段。
fn command_fields(value: &Json) -> impl Iterator<Item = (&str, &Json)> {
    let names = crate::run::SERVER_FIELDS;
    let known = names
        .iter()
        .filter_map(|&name| Some((name, value.get(name)?)));
    let other = value
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, _)| !names.contains(&name.as_str()))
        .map(|(name, v)| (name.as_str(), v));
    known.chain(other)
}

/// 只在语言服务器命令对象中按命令、参数、环境变量的顺序写出字段。
pub(super) fn write_field(out: &mut String, section: &str, key: &str, value: &Json, indent: usize) {
    let path: &[Option<&str>] = match (section, key) {
        ("lsp", "commands") => &[None],
        ("remote", "hosts") => &[None, Some("lspCommands"), None],
        _ => return value.write_into(out, indent),
    };
    write_commands(out, value, indent, path);
}

/// 沿配置路径写出命令，其他字段按原规则序列化。
fn write_commands(out: &mut String, value: &Json, indent: usize, path: &[Option<&str>]) {
    use crate::json::{write_block, write_object};
    match (value, path.split_first()) {
        (Json::Object(map), Some((field, rest))) => {
            let pairs = map.iter().map(|(k, v)| (k.as_str(), (k, v)));
            write_object(out, indent, pairs, |out, (name, v), indent| {
                if field.is_none_or(|f| f == name) {
                    write_commands(out, v, indent, rest);
                } else {
                    v.write_into(out, indent);
                }
            });
        }
        (Json::Array(items), None) => write_block(out, indent, ['[', ']'], items, |out, item| {
            write_commands(out, item, indent + 1, &[]);
        }),
        (Json::Object(_), None) => {
            write_object(out, indent, command_fields(value), |out, v, indent| {
                v.write_into(out, indent)
            })
        }
        _ => value.write_into(out, indent),
    }
}

/// 修改命令和参数；仅在本次明确修改环境变量时写回 `env`，保留其他字段和注释。
fn update_entry(
    text: &str,
    node: &Node,
    before: Option<&LspCommand>,
    entry: &LspCommand,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    let json = entry.json();
    if node.members().is_none() || json.as_object().is_none() {
        edits.push((node.start..node.end, command_text(entry, None)));
        return Some(());
    }
    let env_changed = before.is_none_or(|old| old.env != entry.env);
    let mut removed = Vec::new();
    let mut inserted = Vec::new();
    for name in ["command", "args"]
        .into_iter()
        .chain(env_changed.then_some("env"))
    {
        match (node.get(name), json.get(name)) {
            (Some(old), Some(value)) => {
                if Json::parse_jsonc(&text[old.start..old.end])?.0 != *value {
                    edits.push((old.start..old.end, value.compact()));
                }
            }
            (Some(_), None) => removed.push(name),
            (None, Some(value)) => inserted.push(format!("{}: {}", quoted(name), value.compact())),
            _ => {}
        }
    }
    if !removed.is_empty() {
        remove(text, node, &removed, edits)?;
    }
    if !inserted.is_empty() {
        insert(node, inserted.join(", "), edits)?;
    }
    Some(())
}

/// 保留未编辑的数组元素及其间的注释。
fn update_array(
    text: &str,
    array: &Node,
    items: &[Node],
    before: &[LspCommand],
    after: &[LspCommand],
    edits: &mut Vec<Edit>,
) -> Option<()> {
    // 数组中可能含有已被解析器跳过的空行和重复命令。
    let mut slots = Vec::new();
    let mut seen = Vec::new();
    for node in items {
        let value = Json::parse_jsonc(&text[node.start..node.end])?.0;
        let command = LspCommand::parse(&value, &mut crate::problem::Pending::default().root());
        let slot = command.map(|command| {
            if let Some(index) = seen.iter().position(|old| *old == command) {
                index
            } else {
                seen.push(command);
                seen.len() - 1
            }
        });
        slots.push(slot);
    }
    if seen != before {
        return None;
    }
    if after.len() == before.len() {
        for (node, slot) in items.iter().zip(slots) {
            if let Some(i) = slot
                && before[i] != after[i]
            {
                update_entry(text, node, Some(&before[i]), &after[i], edits)?;
            }
        }
    } else if let Some(added) = after.strip_prefix(before) {
        let mut entries = entries_text(added, text, None);
        let at = if let Some(last) = items.last() {
            entries.insert_str(0, ", ");
            last.end
        } else {
            array.start + 1
        };
        edits.push((at..at, entries));
    } else {
        let index = before
            .iter()
            .zip(after)
            .position(|(a, b)| a != b)
            .unwrap_or(after.len());
        if before.get(index + 1..) != after.get(index..) {
            return None;
        }
        let removed = |slot: &Option<usize>| after.is_empty() || *slot == Some(index);
        let last = slots.iter().rposition(|slot| !removed(slot));
        for (i, node) in items.iter().enumerate() {
            if removed(&slots[i]) {
                edits.push((node.start..node.end, String::new()));
            }
            if removed(&slots[i]) || last == Some(i) && i + 1 < items.len() {
                let end = items.get(i + 1).map_or(array.end - 1, |next| next.start);
                if let Some(at) = comma(text, node.end, end) {
                    edits.push((at..at + 1, String::new()));
                }
            }
        }
    }
    Some(())
}
