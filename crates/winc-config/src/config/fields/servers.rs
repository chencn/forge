//! 各语言服务器的设置（`lsp.servers`）：按服务器的程序名给出设置、初始化选项和环境变量。

use std::collections::BTreeMap;
use std::sync::{PoisonError, RwLock};

use super::*;

/// 语言服务器的用户配置，命令按语言标识保存。
pub(super) const LSP: &[Field] = &[
    bool_field!("enabled", lsp_enabled),
    bool_field!("autoStart", lsp_auto_start),
    bool_field!("inlayHints", lsp_inlay_hints),
    bool_field!("problems", lsp_problems),
    Field {
        key: "initializeTimeout",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-lsp-initialize-timeout");
            config.lsp_initialize_timeout = read_u64(
                value,
                name,
                Config::LSP_INITIALIZE_TIMEOUT_RANGE,
                label,
                problems,
            );
        },
        write: |config| {
            config
                .lsp_initialize_timeout
                .map(|secs| Json::Number(secs as f64))
        },
    },
    Field {
        key: "commands",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_server_commands(value, name, &mut config.lsp_commands, problems)
        },
        write: |config| server_commands_json(&config.lsp_commands),
    },
    Field {
        key: "servers",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_servers(value, name, &mut config.lsp_servers, problems, false)
        },
        write: |config| servers_json(&config.lsp_servers),
    },
];

pub(super) const PROJECT_LSP: &[Field] = &[
    Field {
        key: "servers",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            read_servers(value, name, &mut config.lsp_servers, problems, true)
        },
        write: |config| servers_json(&config.lsp_servers),
    },
    Field {
        key: "select",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            let Some(entries) = value.as_object() else {
                problems.push(t!("config-not-object", name = name));
                return;
            };
            for (language, value) in entries {
                let problems = &mut problems.key(language);
                let Some(id) = language_id(language, name, true, problems) else {
                    continue;
                };
                let key = format!("{name}.{language}");
                if let Some(server) = read_string(value, &key, problems)
                    && !server.trim().is_empty()
                {
                    config.lsp_select.insert(id, server.trim().to_owned());
                }
            }
        },
        write: |config| commands_json(&config.lsp_select),
    },
];

/// 各服务器的设置节，由 [`add_settings_sections`] 记录。
static SECTIONS: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// 记录各服务器（按名称）的设置节，即服务器自身的选项在 `settings` 中所在的键。各窗口开启的插件
/// 可以不同，已记录的其他服务器保留。
///
/// 读入 `lsp.servers` 时，一项中无法识别的键按设置节提示应写入的完整位置，没有记录时只提示写在
/// `settings` 中。
pub fn add_settings_sections(sections: BTreeMap<String, String>) {
    let mut known = SECTIONS.write().unwrap_or_else(PoisonError::into_inner);
    known.extend(sections);
}

pub(in crate::config) const USER: &[&str] = &["settings", "initializationOptions", "env"];
pub(in crate::config) const PROJECT: &[&str] = &["settings", "initializationOptions"];

pub(in crate::config) fn section(server: &str) -> Option<String> {
    let sections = SECTIONS.read().unwrap_or_else(PoisonError::into_inner);
    sections.get(server).cloned()
}

/// 把「服务器 → 设置」的对象读入 `out`，无法理解的地方记入 `problems`，文案中用 `name` 指代
/// 这一项。
///
/// 每一项可以写 `settings`（对象）、`initializationOptions`（任意值）和 `env`（值为字符串的
/// 对象）；写错的部分略过，其余部分照常生效。空对象也保留，表示用户为这个服务器留了位置。
pub(super) fn read_servers(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, LspServer>,
    problems: &mut Problems,
    project: bool,
) {
    let Some(servers) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (server, value) in servers {
        let problems = &mut problems.key(server);
        let entry = format!("{name}.{server}");
        let Some(fields) = value.as_object().filter(|_| !server.trim().is_empty()) else {
            problems.push(t!("config-not-object", name = entry));
            continue;
        };
        let mut read = LspServer::default();
        for (key, value) in fields {
            let problems = &mut problems.key(key);
            let item = format!("{entry}.{key}");
            match key.as_str() {
                "settings" if value.as_object().is_some() => read.settings = Some(value.clone()),
                "settings" => problems.push(t!("config-not-object", name = item)),
                "initializationOptions" => read.initialization_options = Some(value.clone()),
                _ if project && user_only(key) => {
                    problems.on_key(t!("config-project-user-only", key = item))
                }
                "command" | "args" => {
                    problems.on_key(t!("config-lsp-command-location", key = item))
                }
                "env" => read.env = string_map(value, &item, problems).unwrap_or_default(),
                _ => {
                    let allowed = if project { PROJECT } else { USER };
                    let mut message = unknown_key(server, &entry, &item);
                    if let Some(suggestion) =
                        crate::plugin::issue::suggestion(key, allowed.iter().copied())
                    {
                        message = t!(
                            "config-lsp-server-suggest",
                            message = message,
                            suggestion = suggestion
                        );
                    }
                    let settings = fields.get("settings");
                    let target = match &section(server) {
                        Some(section) => settings.and_then(|s| s.get(section)),
                        None => settings,
                    };
                    if settings.is_none_or(|s| s.as_object().is_some())
                        && target.is_none_or(|t| t.as_object().is_some() && t.get(key).is_none())
                    {
                        problems.misplaced(message, server);
                    } else {
                        problems.on_key(message);
                    }
                }
            }
        }
        out.insert(server.clone(), read);
    }
}

/// 返回服务器 `server`（在配置中写作 `entry`）的一项中无法识别的键 `item` 的提示：服务器自身的
/// 选项应写在 `settings` 中，知道设置节时给出完整的位置。
fn unknown_key(server: &str, entry: &str, item: &str) -> String {
    let section = section(server);
    match section {
        Some(section) => t!(
            "config-lsp-server-unknown-key-section",
            key = item,
            path = format!("{entry}.settings.{section}")
        ),
        None => t!(
            "config-lsp-server-unknown-key",
            key = item,
            settings = format!("{entry}.settings")
        ),
    }
}

/// 把值为字符串的对象转成映射。值不是字符串的项略过，记入 `problems`。不是对象时返回 `None`。
pub(super) fn string_map(
    value: &Json,
    name: &str,
    problems: &mut Problems,
) -> Option<BTreeMap<String, String>> {
    let Some(object) = value.as_object() else {
        problems.push(t!("config-not-string-map", name = name));
        return None;
    };
    let mut map = BTreeMap::new();
    for (key, value) in object {
        if let Some(text) = value.as_str() {
            map.insert(key.clone(), text.to_owned());
        } else {
            problems
                .key(key)
                .push(t!("config-not-string", name = format!("{name}.{key}")));
        }
    }
    Some(map)
}

/// 返回 `lsp.servers` 要写出的值；没有任何一项时不写出。
pub(super) fn servers_json(servers: &BTreeMap<String, LspServer>) -> Option<Json> {
    let pairs = servers
        .iter()
        .map(|(name, server)| (name.as_str(), server_json(server)));
    (!servers.is_empty()).then(|| Json::object(pairs))
}

pub(in crate::config) fn server_json(server: &LspServer) -> Json {
    let env = (!server.env.is_empty()).then(|| {
        let pairs = server
            .env
            .iter()
            .map(|(k, v)| (k.as_str(), Json::String(v.clone())));
        ("env", Json::object(pairs))
    });
    let fields = [
        server.settings.clone().map(|value| ("settings", value)),
        server
            .initialization_options
            .clone()
            .map(|value| ("initializationOptions", value)),
        env,
    ];
    Json::object(fields.into_iter().flatten())
}
