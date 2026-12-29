//! 检查菜单、按钮、快捷键与对话框按钮运行的目标是否存在。

use crate::Json;
use crate::plugin::dialogs::button_targets;
use crate::plugin::issue::{Declared, Found, Reason, Report, Step};
use crate::plugin::{Plugin, invalid_target, valid_local_id};

/// 判断名称是否符合条件。
pub(super) type Check<'a> = &'a dyn Fn(&str) -> bool;

/// 返回清单中指向不存在的命令或对话框的目标。`commands` 依次判断名称是否为内置命令、能否用作
/// 快捷键的步骤，为 `None` 时不带点号的名称都符合，也不报告遮住内置命令的目标。
///
/// 以本插件标识和点号开头的目标须是本插件中有效的命令或对话框。不含点号的命令目标须是本插件的
/// 命令或内置命令。其他带点号的命令可能来自别的插件，不报告。片段目标所在的片段文件不在清单中，
/// 不检查。不含点号的命令目标同时是内置命令和本插件的命令时运行本插件的命令，报告为警告。
/// 指向 `invalid` 中因无效而去掉的命令或对话框的目标已在解析时报告，这里不再报告。页面、
/// 主进程动作和快速打开来源的目标在解析时已全部检查，这里不检查。
pub(super) fn unknown(
    root: &Json,
    plugin: &Plugin,
    invalid: &[(Declared, String, String)],
    commands: Option<(Check<'_>, Check<'_>)>,
) -> Vec<Found> {
    let known = commands.is_some();
    let builtin = |id: &str| commands.map_or(!id.contains('.'), |(builtin, _)| builtin(id));
    let prefix = format!("{}.", plugin.id);
    let local = |id: &str| plugin.commands.iter().any(|command| command.id == id);
    let command = |id: &str| {
        builtin(id)
            || id
                .strip_prefix(&prefix)
                .map_or(id.contains('.') || local(id), local)
    };
    let dialog = |id: &str| {
        id.strip_prefix(&prefix)
            .is_none_or(|local| plugin.dialogs.iter().any(|dialog| dialog.id == local))
    };
    let mut report = Report::default();
    let mut check = |steps: Vec<Step>, target: &str| {
        let reason = if invalid_target(target, &plugin.id, invalid).is_some() {
            None
        } else if let Some(id) = target.strip_prefix("dialog:") {
            (!dialog(id)).then(|| (Reason::UnknownDialog(target.to_owned()), true))
        } else if ["snippet:", "page:", "main:", "picker:"]
            .iter()
            .any(|prefix| target.starts_with(prefix))
        {
            None
        } else if known && builtin(target) && local(target) {
            Some((Reason::ShadowsBuiltin(target.to_owned()), false))
        } else {
            (!command(target)).then(|| (Reason::UnknownCommand(target.to_owned()), true))
        };
        if let Some((reason, error)) = reason {
            report.path(root, steps, false, reason, error);
        }
    };
    let entries = |field: &str| {
        let items = (root.as_object())
            .and_then(|root| root.get("contributes")?.as_object()?.get(field)?.as_array());
        items.into_iter().flatten().enumerate()
    };
    let base = |field: &str, index: usize| {
        vec![
            Step::Key("contributes".to_owned()),
            Step::Key(field.to_owned()),
            Step::Index(index),
        ]
    };
    for field in ["menus", "buttons", "keybindings"] {
        for (index, item) in entries(field) {
            if let Some(target) = target(item) {
                let mut steps = base(field, index);
                steps.push(Step::Key("command".to_owned()));
                check(steps, target);
            }
        }
    }
    for (index, item) in entries("dialogs") {
        for (path, target) in button_targets(item) {
            let mut steps = base("dialogs", index);
            steps.extend(path);
            check(steps, target);
        }
    }
    for (index, item) in entries("keybindings") {
        let list = item.get("steps").and_then(Json::as_array);
        for (at, step) in list.into_iter().flatten().enumerate() {
            let Some(id) = target(step).filter(|id| !id.contains([':', '.'])) else {
                continue;
            };
            if commands.is_none_or(|(_, editor_command)| editor_command(id)) {
                continue;
            }
            let mut steps = base("keybindings", index);
            steps.extend([
                Step::Key("steps".to_owned()),
                Step::Index(at),
                Step::Key("command".to_owned()),
            ]);
            report.path(root, steps, false, Reason::StepTarget(id.to_owned()), true);
        }
    }
    let mut install = |steps: Vec<Step>, requires: Option<&Json>| {
        let items = requires.and_then(Json::as_array).into_iter().flatten();
        for (index, item) in items.enumerate() {
            let Some(id) = item.get("install").and_then(Json::as_str) else {
                continue;
            };
            if !valid_local_id(id) || local(id) {
                continue;
            }
            let mut steps = steps.clone();
            steps.extend([
                Step::Key("requires".to_owned()),
                Step::Index(index),
                Step::Key("install".to_owned()),
            ]);
            report.path(
                root,
                steps,
                false,
                Reason::UnknownInstall(id.to_owned()),
                true,
            );
        }
    };
    install(Vec::new(), root.get("requires"));
    for (index, item) in entries("commands") {
        install(base("commands", index), item.get("requires"));
    }
    for (index, item) in entries("pickerProviders") {
        let mut steps = base("pickerProviders", index);
        steps.push(Step::Key("accept".to_owned()));
        let accept = item.as_object().and_then(|item| item.get("accept"));
        install(
            steps,
            accept.and_then(|accept| accept.as_object()?.get("requires")),
        );
    }
    report.found
}

/// 返回条目的 `command` 字符串。
fn target(item: &Json) -> Option<&str> {
    item.as_object()?.get("command")?.as_str()
}
