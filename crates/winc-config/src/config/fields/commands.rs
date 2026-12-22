//! 按语言给出命令的设置：格式化与修复命令（每种语言一条），语言服务器命令（每种语言一条或多条），
//! 以及调试适配器命令（每个适配器一条）。

use super::*;

/// 「调试」一节的设置。
pub(super) const DEBUG: &[Field] = &[
    bool_field!("enabled", debug_enabled),
    Field {
        key: "adapters",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            let Some(adapters) = value.as_object() else {
                problems.push(t!("config-not-object", name = name));
                return;
            };
            for (adapter, command) in adapters {
                let name = format!("{name}.{adapter}");
                if let Some(command) = read_string(command, &name, &mut problems.key(adapter)) {
                    config.debug_adapters.insert(adapter.clone(), command);
                }
            }
        },
        write: |config| commands_json(&config.debug_adapters),
    },
];

/// 把「语言 → 命令」的对象（`format.commands`、`format.fixCommands`）读入 `out`，无法理解的地方
/// 记入 `problems`，文案中用 `name` 指代这一项。
///
/// 命令去掉首尾空白，空字符串视为没写，自动选择工具。`false` 表示不用工具，读作 [`NO_TOOL`]。
/// 两个键指向同一种语言时（如 `JSON` 和 `json`），按键名排序后靠后的一条生效。
pub(super) fn read_commands(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, String>,
    problems: &mut Problems,
) {
    let Some(commands) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (language, command) in commands {
        let problems = &mut problems.key(language);
        let Some(id) = language_id(language, name, true, problems) else {
            continue;
        };
        let command = match command.as_str().map(str::trim) {
            Some("") => continue,
            Some(command) => command.to_owned(),
            None if command.as_bool() == Some(false) => NO_TOOL.to_owned(),
            None => {
                problems.push(t!(
                    "config-format-command-type",
                    name = format!("{name}.{language}")
                ));
                continue;
            }
        };
        if out.insert(id, command).is_some() {
            let language = language.as_str();
            problems.on_key(t!(
                "config-duplicate-language",
                name = name,
                language = language
            ));
        }
    }
}

/// 把「语言 → 服务器命令」的对象读入 `out`：值为一条命令，或按顺序排列的多条命令。
///
/// 空白的命令和重复的命令略过，一条都不剩的语言不写入。`false` 和空数组表示不启动服务器，读作
/// 空列表。无法理解的地方记入 `problems`。
pub(super) fn read_server_commands(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, Vec<crate::LspCommand>>,
    problems: &mut Problems,
) {
    let Some(commands) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (language, value) in commands {
        let problems = &mut problems.key(language);
        let Some(id) = language_id(language, name, true, problems) else {
            continue;
        };
        let entry = format!("{name}.{language}");
        let items = match value {
            Json::String(_) | Json::Object(_) => std::slice::from_ref(value),
            Json::Bool(false) => &[],
            Json::Array(items) => items.as_slice(),
            _ => {
                problems.push(t!("config-not-string-or-array", name = entry));
                continue;
            }
        };
        let mut list = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let read = |problems: &mut Problems| match item {
                Json::String(_) | Json::Object(_) => crate::LspCommand::parse(item, problems),
                _ => {
                    problems.push(t!("config-lsp-command-item", name = entry.as_str()));
                    None
                }
            };
            let command = if value.as_array().is_some() {
                read(&mut problems.index(index))
            } else {
                read(problems)
            };
            if let Some(command) = command
                && !list.contains(&command)
            {
                list.push(command);
            }
        }
        let off = matches!(value, Json::Bool(false))
            || matches!(value, Json::Array(items) if items.is_empty());
        if list.is_empty() && !off {
            continue;
        }
        if out.insert(id, list).is_some() {
            let language = language.as_str();
            problems.on_key(t!(
                "config-duplicate-language",
                name = name,
                language = language
            ));
        }
    }
}

/// 把「语言 → 命令」写成 JSON 对象，[`NO_TOOL`] 写成 `false`。没有命令时返回 `None`，不写出。
pub(super) fn commands_json(commands: &BTreeMap<String, String>) -> Option<Json> {
    let pairs = commands.iter().map(|(id, command)| {
        let value = match command.as_str() {
            NO_TOOL => Json::Bool(false),
            command => Json::String(command.to_owned()),
        };
        (id.as_str(), value)
    });
    (!commands.is_empty()).then(|| Json::object(pairs))
}

/// 把「语言 → 服务器命令」写成 JSON 对象：只有一条命令的语言直接写出，不启动服务器的语言写成
/// `false`，其余写成数组。
pub(super) fn server_commands_json(
    commands: &BTreeMap<String, Vec<crate::LspCommand>>,
) -> Option<Json> {
    let pairs = commands.iter().map(|(id, list)| {
        let value = match list.as_slice() {
            [] => Json::Bool(false),
            [command] => command.json(),
            _ => Json::Array(list.iter().map(crate::LspCommand::json).collect()),
        };
        (id.as_str(), value)
    });
    (!commands.is_empty()).then(|| Json::object(pairs))
}
