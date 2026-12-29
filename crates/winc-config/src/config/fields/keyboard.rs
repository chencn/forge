//! 按键设置的读写规则。

use super::*;

/// `keyboard` 一节：键位方案和改过的快捷键；命令名和按键写法由应用检查。
pub(super) const KEYBOARD: &[Field] = &[
    Field {
        key: "keymap",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.keymap = match value.as_str() {
                Some(key @ ("idea" | "vscode" | "eclipse")) => Some(key.to_owned()),
                _ => {
                    problems.push(t!("config-keymap-invalid", name = name));
                    None
                }
            }
        },
        write: |config| config.keymap.clone().map(Json::String),
    },
    Field {
        key: "shortcuts",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            let Some(object) = value.as_object() else {
                problems.push(t!("config-shortcuts-invalid", name = name));
                return;
            };
            // 只略过写错的命令，其余命令的快捷键照常生效，保存时也不会丢失。
            let mut entries = BTreeMap::new();
            for (command, keys) in object {
                let problems = &mut problems.key(command);
                let Some(keys) = keys.as_array() else {
                    problems.push(t!("config-not-array", name = command.as_str()));
                    continue;
                };
                let mut valid = true;
                let mut list = Vec::new();
                for (index, key) in keys.iter().enumerate() {
                    if let Some(key) = key.as_str() {
                        list.push(key.to_owned());
                    } else {
                        problems
                            .index(index)
                            .push(t!("config-not-string", name = command.as_str()));
                        valid = false;
                    }
                }
                if valid {
                    entries.insert(command.clone(), list);
                }
            }
            config.shortcuts = entries;
        },
        write: |config| {
            (!config.shortcuts.is_empty()).then(|| {
                let keys = |keys: &Vec<String>| {
                    Json::Array(keys.iter().cloned().map(Json::String).collect())
                };
                let object = config.shortcuts.iter().map(|(k, v)| (k.clone(), keys(v)));
                Json::Object(object.collect())
            })
        },
    },
];
