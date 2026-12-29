//! 运行清单解析并把每个问题定位到清单文字中的键或值。

use std::ops::Range;

use crate::plugin::issue::{Reason, Report, Spot, Step};
use crate::plugin::variables::plugin_files;
use crate::plugin::{Plugin, locale_reference};

use super::tree::{self, Node};
use super::{Lines, Problem};

/// 检查清单文字，返回按位置排序的问题。不带点号的命令名都当作内置命令，见 [`check_with`]。
pub fn check(text: &str, winc_version: &str) -> Vec<Problem> {
    check_targets(text, winc_version, None)
}

/// 检查清单文字，返回按位置排序的问题。`builtin` 判断名称是否为内置命令，`editor_command` 判断
/// 内置命令能否用作快捷键的步骤。
///
/// 每个解析问题对应一项，位于问题所指的键或值。路径中途缺少的部分无法定位时，问题位于已找到的
/// 最深一层的开头。菜单、按钮、快捷键与对话框按钮指向不存在的命令或对话框时另报告一项。
pub fn check_with(
    text: &str,
    winc_version: &str,
    builtin: &dyn Fn(&str) -> bool,
    editor_command: &dyn Fn(&str) -> bool,
) -> Vec<Problem> {
    check_targets(text, winc_version, Some((builtin, editor_command)))
}

/// 与 [`check_with`] 相同。`commands` 为 `None` 时不知道内置命令，不带点号的命令名都当作内置命令。
fn check_targets(
    text: &str,
    winc_version: &str,
    commands: Option<(super::targets::Check<'_>, super::targets::Check<'_>)>,
) -> Vec<Problem> {
    let lines = Lines::new(text);
    let found = match Plugin::parse_located(text, winc_version) {
        Ok((plugin, report)) => {
            let invalid = report.invalid_names();
            let mut found = report.found;
            if let Ok((root, _)) = crate::Json::parse_jsonc_detailed(text) {
                found.extend(super::targets::unknown(&root, &plugin, &invalid, commands));
            }
            found
        }
        Err(found) => vec![found],
    };
    let tree = tree::parse(text);
    let mut problems: Vec<Problem> = found
        .into_iter()
        .map(|found| {
            let span = locate(text, tree.as_ref(), &found.spot);
            lines.problem(span, found.error, found.message)
        })
        .collect();
    problems.sort_by_key(|problem| (problem.start, problem.end));
    problems
}

/// 返回清单文字中整段写作 `%<key>%` 的字符串值：引用的键，以及位于该值处、说明这个键没有
/// 译文的警告。说明与其他问题一样带有所在的条目和字段。被后面同名键覆盖的值不计。
pub fn locale_references(text: &str) -> Vec<(String, Problem)> {
    let (Ok((root, _)), Some(tree)) = (crate::Json::parse_jsonc_detailed(text), tree::parse(text))
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    collect_references(&tree, &mut Vec::new(), &mut found);
    let lines = Lines::new(text);
    let mut out = Vec::new();
    for (steps, key) in found {
        let mut report = Report::default();
        let reason = Reason::MissingLocaleKey(key.clone());
        report.path(&root, steps, false, reason, false);
        if let Some(found) = report.found.pop() {
            let span = locate(text, Some(&tree), &found.spot);
            out.push((key, lines.problem(span, false, found.message)));
        }
    }
    out
}

/// 返回清单中指向插件目录内文件、而 `missing` 认为不存在的字段：文件的相对路径，以及位于该
/// 字段、说明文件不存在的错误。
///
/// 查看的字段为 `themes` 与 `grammarFragments` 的各项、`languages` 的 `grammar`、`snippets` 的
/// `path`、主进程的相对入口、按钮和页面中不以 `winc:` 开头的 `icon`、`fileIcons` 的 `icon`，
/// 以及各命令和进程权限以 `${plugin:dir}/` 引用的路径。同一文件被多处引用时每一处各报告一次。
pub fn missing_files(text: &str, missing: &dyn Fn(&str) -> bool) -> Vec<(String, Problem)> {
    let (Ok((root, _)), Some(tree)) = (crate::Json::parse_jsonc_detailed(text), tree::parse(text))
    else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let contributes = tree.get("contributes");
    for (field, key) in [
        ("themes", None),
        ("localizations", Some("path")),
        ("grammarFragments", None),
        ("languages", Some("grammar")),
        ("snippets", Some("path")),
        ("buttons", Some("icon")),
        ("pages", Some("icon")),
        ("fileIcons", Some("icon")),
    ] {
        for (index, item) in entries(contributes, field) {
            let value = match key {
                Some(key) => item.get(key),
                None => Some(item),
            };
            let Some(path) = value.and_then(Node::as_str) else {
                continue;
            };
            if path.starts_with("winc:") {
                continue;
            }
            let mut steps = vec![
                Step::Key("contributes".to_owned()),
                Step::Key(field.to_owned()),
                Step::Index(index),
            ];
            steps.extend(key.map(|key| Step::Key(key.to_owned())));
            found.push((steps, path.to_owned()));
        }
    }
    found.extend(command_files(text, &tree));
    report_missing(text, &root, &tree, found, missing)
}

/// 返回 `node` 中数组 `field` 的各项及其序号，`node` 或字段不存在时为空。
fn entries<'a>(node: Option<&'a Node>, field: &str) -> impl Iterator<Item = (usize, &'a Node)> {
    let items = node.and_then(|node| node.get(field)).and_then(Node::items);
    items.into_iter().flatten().enumerate()
}

/// 为 `found` 中 `missing` 认为不存在的文件各生成一个问题。
fn report_missing(
    text: &str,
    root: &crate::Json,
    tree: &Node,
    found: Vec<(Vec<Step>, String)>,
    missing: &dyn Fn(&str) -> bool,
) -> Vec<(String, Problem)> {
    let lines = Lines::new(text);
    let mut out = Vec::new();
    for (steps, path) in found.into_iter().filter(|(_, path)| missing(path)) {
        let mut report = Report::default();
        report.path(root, steps, false, Reason::MissingFile(path.clone()), true);
        if let Some(found) = report.found.pop() {
            let span = locate(text, Some(tree), &found.spot);
            out.push((path, lines.problem(span, true, found.message)));
        }
    }
    out
}

/// 返回主进程入口和各命令、进程权限引用的插件内路径及其所在字段。
fn command_files(text: &str, tree: &Node) -> Vec<(Vec<Step>, String)> {
    let mut found = Vec::new();
    let key = |name: &str| Step::Key(name.to_owned());
    for (index, item) in entries(tree.get("main"), "files") {
        if let Some(path) = item.as_str() {
            found.push((
                vec![key("main"), key("files"), Step::Index(index)],
                path.to_owned(),
            ));
        }
    }
    if let Some(command) = tree.get("main").and_then(|main| main.get("command")) {
        collect_paths(
            command,
            vec![key("main"), key("command")],
            &|line| crate::plugin::main::command_files(line, &mut |_, _| {}),
            &mut found,
        );
    }
    for (index, item) in entries(Some(tree), "permissions") {
        let steps = vec![key("permissions"), Step::Index(index)];
        collect_command(text, item, steps, false, &mut found);
    }
    let contributes = tree.get("contributes");
    for (index, item) in entries(contributes, "commands") {
        let steps = vec![key("contributes"), key("commands"), Step::Index(index)];
        collect_command(text, item, steps, true, &mut found);
    }
    for field in ["settings", "inputs"] {
        for (index, item) in entries(contributes, field) {
            let Some(command) = item.get("discover").and_then(|node| node.get("command")) else {
                continue;
            };
            let steps = vec![
                key("contributes"),
                key(field),
                Step::Index(index),
                key("discover"),
                key("command"),
            ];
            collect_command(text, command, steps, true, &mut found);
        }
    }
    found
}

/// 收集命令对象 `node` 的 `command` 与 `args` 中引用的路径。`shell_default` 是对象没有写
/// `shell` 时命令行是否交给 shell。
fn collect_command(
    text: &str,
    node: &Node,
    steps: Vec<Step>,
    shell_default: bool,
    out: &mut Vec<(Vec<Step>, String)>,
) {
    let shell = match node.get("shell") {
        Some(value) => text.get(value.start..value.end) != Some("false"),
        None => shell_default,
    };
    for (field, shell) in [("command", shell), ("args", false)] {
        if let Some(value) = node.get(field) {
            let mut at = steps.clone();
            at.push(Step::Key(field.to_owned()));
            collect_paths(
                value,
                at,
                &|line| {
                    plugin_files(line, shell)
                        .into_iter()
                        .map(str::to_owned)
                        .collect()
                },
                out,
            );
        }
    }
}

/// 收集 `node` 中各字符串引用的路径，字符串可以在数组或按系统分组的对象之内。
fn collect_paths(
    node: &Node,
    steps: Vec<Step>,
    paths: &dyn Fn(&str) -> Vec<String>,
    out: &mut Vec<(Vec<Step>, String)>,
) {
    if let Some(text) = node.as_str() {
        for path in paths(text) {
            out.push((steps.clone(), path));
        }
    } else if let Some(members) = node.members() {
        for member in members
            .iter()
            .filter_map(|member| Some((member, member.value.as_ref()?)))
        {
            let mut at = steps.clone();
            at.push(Step::Key(member.0.key.clone()));
            collect_paths(member.1, at, paths, out);
        }
    } else if let Some(items) = node.items() {
        for (index, item) in items.iter().enumerate() {
            let mut at = steps.clone();
            at.push(Step::Index(index));
            collect_paths(item, at, paths, out);
        }
    }
}

fn collect_references(node: &Node, path: &mut Vec<Step>, out: &mut Vec<(Vec<Step>, String)>) {
    if let Some(key) = node.as_str().and_then(locale_reference) {
        out.push((path.clone(), key.to_owned()));
    } else if let Some(members) = node.members() {
        for (index, member) in members.iter().enumerate() {
            let overridden = members[index + 1..]
                .iter()
                .any(|later| later.key == member.key);
            if let (false, Some(value)) = (overridden, &member.value) {
                path.push(Step::Key(member.key.clone()));
                collect_references(value, path, out);
                path.pop();
            }
        }
    } else if let Some(items) = node.items() {
        for (index, item) in items.iter().enumerate() {
            path.push(Step::Index(index));
            collect_references(item, path, out);
            path.pop();
        }
    }
}

/// 返回位置在清单文字中的字节范围。
pub(crate) fn locate(text: &str, tree: Option<&Node>, spot: &Spot) -> Range<usize> {
    if let Some(offset) = spot.offset {
        return tree
            .and_then(|tree| key_at(tree, offset))
            .unwrap_or(offset..offset);
    }
    let Some(mut node) = tree else {
        return 0..0;
    };
    for (index, step) in spot.steps.iter().enumerate() {
        let last = index + 1 == spot.steps.len();
        node = match step {
            Step::Key(key) => {
                let Some(member) = node.member(key) else {
                    break;
                };
                match &member.value {
                    Some(value) if !(last && spot.key) => value,
                    _ => return member.key_start..member.key_end,
                }
            }
            Step::Index(at) => match node.items().and_then(|items| items.get(*at)) {
                Some(item) => item,
                None => break,
            },
        };
        if last
            && let Some(needle) = &spot.needle
            && let Some(at) = text
                .get(node.start..node.end)
                .and_then(|raw| raw.find(needle))
        {
            let start = node.start + at;
            return start..start + needle.len();
        }
    }
    node.start..node.end
}

/// 返回从字节位置 `offset` 开始的键的范围。
fn key_at(node: &Node, offset: usize) -> Option<Range<usize>> {
    if let Some(members) = node.members() {
        return members.iter().find_map(|member| {
            if member.key_start == offset {
                return Some(member.key_start..member.key_end);
            }
            key_at(member.value.as_ref()?, offset)
        });
    }
    node.items()?.iter().find_map(|item| key_at(item, offset))
}
