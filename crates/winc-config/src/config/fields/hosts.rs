//! 各台远端主机的设置（`remote.hosts`）：按主机给出语言服务器和格式化命令、终端的 shell、环境
//! 变量、服务程序的安装目录、目录监视和连上后转发的端口。

use super::*;

pub(in crate::config) const FIELDS: &[&str] = &[
    "lspCommands",
    "formatCommands",
    "shell",
    "env",
    "serverDir",
    "watch",
    "forwardPorts",
];
pub(in crate::config) const PORT_FIELDS: &[&str] = &["local", "remote"];

/// 把「主机 → 设置」的对象读入 `out`，无法理解的地方记入 `problems`，文案中用 `name` 指代
/// 这一项。
///
/// 键去掉首尾空白后须是有效的连接目标（见 `winc_backend::Target`），去掉空白后相同的两个键只取
/// 第一个。每一项可以写 `lspCommands`、`formatCommands`（读法同 `lsp.commands`、
/// `format.commands`）、`shell`、`env`、`serverDir`、`watch` 和 `forwardPorts`。
/// 写错的部分略过，其余仍然生效。
pub(super) fn read_hosts(
    value: &Json,
    name: &str,
    out: &mut BTreeMap<String, RemoteHost>,
    problems: &mut Problems,
) {
    let Some(hosts) = value.as_object() else {
        problems.push(t!("config-not-object", name = name));
        return;
    };
    for (host, value) in hosts {
        let problems = &mut problems.key(host);
        let entry = format!("{name}.{host}");
        let key = host.trim();
        if winc_backend::Target::new(key).is_none() {
            problems.on_key(t!("config-remote-host-invalid", name = entry));
            continue;
        }
        let Some(fields) = value.as_object() else {
            problems.push(t!("config-not-object", name = entry));
            continue;
        };
        if out.contains_key(key) {
            problems.on_key(t!("config-remote-host-duplicate", name = entry));
            continue;
        }
        let mut read = RemoteHost::default();
        for (field, value) in fields {
            let problems = &mut problems.key(field);
            let item = format!("{entry}.{field}");
            match field.as_str() {
                "lspCommands" => {
                    read_server_commands(value, &item, &mut read.lsp_commands, problems);
                }
                "formatCommands" => {
                    read_commands(value, &item, &mut read.format_commands, problems);
                }
                "shell" => read.shell = read_trimmed(value, &item, problems),
                "env" => read.env = read_env(value, &item, problems),
                "serverDir" => read.server_dir = read_trimmed(value, &item, problems),
                "watch" => read.watch = read_bool(value, &item, problems),
                "forwardPorts" => read.forward_ports = read_forward_ports(value, &item, problems),
                _ => problems.unknown(
                    field,
                    FIELDS.iter().copied(),
                    t!("config-unknown-key", key = item),
                ),
            }
        }
        out.insert(key.to_owned(), read);
    }
}

/// 读取字符串设置并去掉首尾空白，规则见 [`read_string`]。
pub(super) fn read_trimmed(value: &Json, name: &str, problems: &mut Problems) -> Option<String> {
    read_string(value, name, problems).map(|text| text.trim().to_owned())
}

/// 读取环境变量的对象：值须是字符串，变量名不能为空，也不能含 `=` 或空字符。不符合的变量略过，
/// 记入 `problems`。整个值不是这样的对象时返回空的映射。
pub(super) fn read_env(
    value: &Json,
    name: &str,
    problems: &mut Problems,
) -> BTreeMap<String, String> {
    let Some(env) = string_map(value, name, problems) else {
        return BTreeMap::new();
    };
    (env.into_iter())
        .filter(|(key, _)| {
            let ok = RemoteHost::env_name_valid(key);
            if !ok {
                problems.key(key).on_key(t!(
                    "config-env-name-invalid",
                    name = format!("{name}.{key}")
                ));
            }
            ok
        })
        .collect()
}

/// 读取要转发的端口的数组。每一项是端口号、[`ForwardPort::parse`] 认得的字符串，或写着
/// `remote`（前两种写法之一）和可选的 `local`（本机的端口）的对象。写错的项略过，记入
/// `problems`，同一个远端端口只取第一项。整个值不是数组时返回空的列表。
fn read_forward_ports(value: &Json, name: &str, problems: &mut Problems) -> Vec<ForwardPort> {
    let Some(items) = value.as_array() else {
        problems.push(t!("config-not-array", name = name));
        return Vec::new();
    };
    let mut ports: Vec<ForwardPort> = Vec::new();
    for (i, item) in items.iter().enumerate() {
        let Some(port) = forward_port(item, name, i, &mut problems.index(i)) else {
            continue;
        };
        if !(ports.iter()).any(|p| p.host == port.host && p.port == port.port) {
            ports.push(port);
        }
    }
    ports
}

/// 读取要转发的端口中的一项，写法见 [`read_forward_ports`]，写错时返回 `None`。
fn forward_port(
    value: &Json,
    name: &str,
    i: usize,
    problems: &mut Problems,
) -> Option<ForwardPort> {
    let remote = |value: &Json| match value {
        Json::String(text) => ForwardPort::parse(text),
        Json::Number(_) => ForwardPort::parse(&port_number(value)?.to_string()),
        _ => None,
    };
    let Some(fields) = value.as_object() else {
        return remote(value).or_else(|| {
            problems.push(t!(
                "config-forward-port-invalid",
                name = format!("{name}[{}]", i + 1)
            ));
            None
        });
    };
    let mut valid = true;
    for key in fields.keys().filter(|k| !PORT_FIELDS.contains(&k.as_str())) {
        problems.key(key).unknown(
            key,
            PORT_FIELDS.iter().copied(),
            t!("config-unknown-key", key = key.as_str()),
        );
        valid = false;
    }
    let local = fields.get("local").and_then(|value| {
        port_number(value).or_else(|| {
            problems.key("local").push(t!("config-local-port").into());
            valid = false;
            None
        })
    });
    let Some(value) = fields.get("remote") else {
        problems
            .key("remote")
            .on_key(t!("config-missing-field", key = "remote"));
        return None;
    };
    let Some(port) = remote(value) else {
        problems.key("remote").push(t!("config-remote-port").into());
        return None;
    };
    valid.then_some(ForwardPort { local, ..port })
}

/// 读取端口号：1 到 65535 之间的整数，其他值返回 `None`。
fn port_number(value: &Json) -> Option<u16> {
    let number = value.as_number()?;
    let valid = number.fract() == 0.0 && (1.0..=65535.0).contains(&number);
    valid.then_some(number as u16)
}

/// 返回要转发的端口写出的值：没有指定本机的端口时只写远端一侧，主机是 `localhost` 时写端口号。
fn forward_ports_json(ports: &[ForwardPort]) -> Json {
    let remote = |port: &ForwardPort| match port.host.as_str() {
        "localhost" => Json::Number(f64::from(port.port)),
        _ => Json::String(port.remote()),
    };
    let item = |port: &ForwardPort| match port.local {
        Some(local) => Json::object([
            ("remote", remote(port)),
            ("local", Json::Number(f64::from(local))),
        ]),
        None => remote(port),
    };
    Json::Array(ports.iter().map(item).collect())
}

/// 返回 `remote.hosts` 要写出的值，没有任何一台主机时不写出。
pub(super) fn hosts_json(hosts: &BTreeMap<String, RemoteHost>) -> Option<Json> {
    let entry = |host: &RemoteHost| {
        let env = (!host.env.is_empty()).then(|| {
            let pairs = (host.env.iter()).map(|(k, v)| (k.as_str(), Json::String(v.clone())));
            Json::object(pairs)
        });
        let fields = [
            server_commands_json(&host.lsp_commands).map(|value| ("lspCommands", value)),
            commands_json(&host.format_commands).map(|value| ("formatCommands", value)),
            (host.shell.clone()).map(|shell| ("shell", Json::String(shell))),
            env.map(|value| ("env", value)),
            (host.server_dir.clone()).map(|dir| ("serverDir", Json::String(dir))),
            host.watch.map(|watch| ("watch", Json::Bool(watch))),
            (!host.forward_ports.is_empty())
                .then(|| ("forwardPorts", forward_ports_json(&host.forward_ports))),
        ];
        Json::object(fields.into_iter().flatten())
    };
    let pairs = hosts
        .iter()
        .map(|(name, host)| (name.as_str(), entry(host)));
    (!hosts.is_empty()).then(|| Json::object(pairs))
}
