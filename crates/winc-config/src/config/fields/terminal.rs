//! 终端设置中按名称列出 shell 的一项。

use super::*;

/// 「名称 → 启动命令」的对象（`terminal.shells`）。名称或命令为空的项略过，记入 `problems`。
pub(super) const SHELLS: Field = Field {
    key: "shells",
    hint: Hint::Object,
    read: |config, value, name, problems| {
        let shells = string_map(value, name, problems).unwrap_or_default();
        config.terminal_shells = (shells.into_iter())
            .filter_map(|(raw, command)| {
                let shell = raw.trim();
                let command = command.trim();
                if shell.is_empty() {
                    problems.key(&raw).push(t!("config-empty", name = name));
                    return None;
                }
                if command.is_empty() {
                    let entry = format!("{name}.{shell}");
                    problems.key(&raw).push(t!("config-empty", name = entry));
                    return None;
                }
                Some((shell.to_owned(), command.to_owned()))
            })
            .collect();
    },
    write: |config| {
        let shells = &config.terminal_shells;
        let pairs =
            (shells.iter()).map(|(shell, command)| (shell.as_str(), Json::String(command.clone())));
        (!shells.is_empty()).then(|| Json::object(pairs))
    },
};
