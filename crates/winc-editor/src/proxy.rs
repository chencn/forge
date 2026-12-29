//! 为联网命令设置代理环境。自定义地址优先，未指定地址时可用系统设置补充继承的环境。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：读取本机的系统代理设置"
)]

use std::ffi::{OsStr, OsString};
use std::process::Command;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use winc_config::Config;

use crate::git::STATUS_TIMEOUT;
use crate::tools::shell::process;

/// 联网命令采用的代理设置。
#[derive(Clone)]
struct Settings {
    follow: bool,
    custom: Option<String>,
    git: bool,
    ai: bool,
}

static SETTINGS: Mutex<Settings> = Mutex::new(Settings {
    follow: true,
    custom: None,
    git: true,
    ai: true,
});

/// 可以单独关闭代理的联网命令。
#[derive(Clone, Copy)]
pub enum Scope {
    /// 用户自己的 `git` 命令。
    Git,
    /// AI 请求。
    Ai,
}

/// 采用新的代理设置。系统代理只在后台准备联网命令时读取。
pub fn configure(config: &Config) {
    *SETTINGS.lock().unwrap_or_else(PoisonError::into_inner) = Settings::from_config(config);
}

/// 不经过代理的本机地址。
const LOOPBACK: &str = "localhost,127.0.0.1,::1";

/// 系统的代理设置中联网的命令用得上的部分。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct SystemProxy {
    /// 访问 `http://` 地址用的代理，写作 `主机:端口`。
    pub http: Option<String>,
    /// 访问 `https://` 地址用的代理，写作 `主机:端口`。
    pub https: Option<String>,
    /// SOCKS 代理，写作 `主机:端口`。
    pub socks: Option<String>,
    /// 不经过代理的主机。
    pub bypass: Vec<String>,
}

impl SystemProxy {
    /// 返回要为命令设上的环境变量；没有可用的代理时为空。
    ///
    /// 系统里的 HTTP、HTTPS 代理都是 HTTP 代理（只是分别用于两种地址），地址写 `http://`。只有
    /// SOCKS 代理时用 `socks5h://`，域名交给代理解析。
    pub fn vars(&self) -> Vec<(&'static str, String)> {
        let mut vars = Vec::new();
        if let Some(proxy) = &self.http {
            vars.push(("http_proxy", format!("http://{proxy}")));
        }
        if let Some(proxy) = &self.https {
            vars.push(("https_proxy", format!("http://{proxy}")));
        }
        if vars.is_empty()
            && let Some(proxy) = &self.socks
        {
            vars.push(("all_proxy", format!("socks5h://{proxy}")));
        }
        let bypass = no_proxy(&self.bypass);
        if !vars.is_empty() && !bypass.is_empty() {
            vars.push(("no_proxy", bypass));
        }
        vars
    }
}

/// 把系统的例外列表换成 `no_proxy` 的写法：逗号分隔的主机名、域名后缀或网段。
///
/// `*.example.com`、`*example.com` 去掉通配符成为后缀；地址前缀 `10.*`、`192.168.*` 和不完整的
/// 网段 `169.254/16` 补成完整的网段（见 [`network`]）。写不成 `no_proxy` 的条目（`172.2*`、
/// Windows 的 `<local>`）略去，这些地址仍经过代理。
///
/// 系统的列表通常不列出本机地址，这里总是加上。Windows 的列表含有 `<-loopback>` 时表示本机地址
/// 也经过代理，此时不加。
fn no_proxy(bypass: &[String]) -> String {
    let through = bypass.iter().any(|entry| entry.trim() == "<-loopback>");
    let loopback = (!through).then(|| LOOPBACK.to_owned());
    let hosts = bypass.iter().filter_map(|entry| {
        let entry = entry.trim();
        if let Some(network) = network(entry) {
            return Some(network);
        }
        let host = entry.trim_start_matches('*');
        let plain = !host.is_empty() && !host.contains(['*', '/', '<']);
        plain.then(|| host.to_owned())
    });
    loopback
        .into_iter()
        .chain(hosts)
        .collect::<Vec<_>>()
        .join(",")
}

/// 把写成地址前缀的例外换成网段：`10.*` 是 `10.0.0.0/8`，`192.168.*` 是 `192.168.0.0/16`，
/// `169.254/16` 是 `169.254.0.0/16`。不是这两种写法时返回 `None`。
fn network(entry: &str) -> Option<String> {
    let (prefix, bits) = match entry.split_once('/') {
        Some((prefix, bits)) => (prefix, Some(bits.parse::<u8>().ok()?)),
        None => (entry.strip_suffix(".*")?, None),
    };
    let octets: Vec<u8> = (prefix.split('.').map(str::parse))
        .collect::<Result<_, _>>()
        .ok()?;
    if octets.is_empty() || octets.len() > 4 || (bits.is_none() && octets.len() == 4) {
        return None;
    }
    let bits = bits.unwrap_or(8 * octets.len() as u8);
    let mut address = [0u8; 4];
    address[..octets.len()].copy_from_slice(&octets);
    let [a, b, c, d] = address;
    Some(format!("{a}.{b}.{c}.{d}/{bits}"))
}

/// 解析 macOS `scutil --proxy` 的输出。
fn parse_scutil(text: &str) -> SystemProxy {
    let mut proxy = SystemProxy::default();
    let mut values = std::collections::HashMap::new();
    for line in text.lines() {
        let Some((key, value)) = line.trim().split_once(" : ") else {
            continue;
        };
        // 例外列表的各项以序号为键。
        if key.parse::<u32>().is_ok() {
            proxy.bypass.push(value.to_owned());
        } else {
            values.insert(key, value);
        }
    }
    let read = |name: &str| {
        let on = values.get(format!("{name}Enable").as_str()) == Some(&"1");
        let host = values.get(format!("{name}Proxy").as_str()).filter(|_| on)?;
        let port = values.get(format!("{name}Port").as_str())?;
        Some(format!("{}:{port}", split_scheme(host).1))
    };
    proxy.http = read("HTTP");
    proxy.https = read("HTTPS");
    proxy.socks = read("SOCKS");
    proxy
}

/// 把系统设置中的代理地址拆成协议名和地址，地址末尾的 `/` 一并去掉。
///
/// 系统设置中的地址也可能带着协议头（`http://127.0.0.1:7897`）；[`SystemProxy`] 的地址一律写
/// `主机:端口`，[`SystemProxy::vars`] 拼接协议时才不会重复。
fn split_scheme(address: &str) -> (Option<&str>, &str) {
    let (scheme, host) = match address.split_once("://") {
        Some((scheme, host)) => (Some(scheme), host),
        None => (None, address),
    };
    (scheme, host.trim_end_matches('/'))
}

/// 协议名是否表示 SOCKS 代理（`socks`、`socks5`、`socks5h` 等），不区分大小写。
fn is_socks(scheme: &str) -> bool {
    scheme
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case("socks"))
}

/// 解析 Windows 注册表「Internet Settings」一项的 `reg query` 输出。
///
/// `ProxyServer` 写作 `主机:端口`（各种地址都用它），也可以带协议头写成 `http://主机:端口`，
/// 或者 `http=主机:端口;https=…;socks=…`。
fn parse_registry(text: &str) -> SystemProxy {
    let value = |name: &str| {
        text.lines().find_map(|line| {
            let mut parts = line.split_whitespace();
            (parts.next()? == name).then(|| parts.nth(1).unwrap_or_default().to_owned())
        })
    };
    let mut proxy = SystemProxy::default();
    let enabled = value("ProxyEnable").is_some_and(|v| v == "0x1");
    let Some(server) = value("ProxyServer").filter(|s| enabled && !s.is_empty()) else {
        return proxy;
    };
    if server.contains('=') {
        for part in server.split(';') {
            match part.split_once('=') {
                Some(("http", host)) => proxy.http = Some(split_scheme(host).1.to_owned()),
                Some(("https", host)) => proxy.https = Some(split_scheme(host).1.to_owned()),
                Some(("socks", host)) => proxy.socks = Some(split_scheme(host).1.to_owned()),
                _ => {}
            }
        }
    } else {
        // 单项写法带着 SOCKS 的协议头时是 SOCKS 代理，只用于 `all_proxy`。
        match split_scheme(&server) {
            (Some(scheme), host) if is_socks(scheme) => proxy.socks = Some(host.to_owned()),
            (_, host) => {
                proxy.http = Some(host.to_owned());
                proxy.https = Some(host.to_owned());
            }
        }
    }
    let bypass = value("ProxyOverride").unwrap_or_default();
    proxy.bypass = bypass.split(';').map(str::to_owned).collect();
    proxy
}

/// 读出系统现在的代理设置；读不到时为 `None`。Linux 上没有统一的系统代理，约定用环境变量，
/// 不另外读取。
///
/// 经由 [`process::run`] 运行：Windows 上不弹出控制台窗口，无响应时与读取状态同样按时限结束，
/// 此时不设代理，命令仍然运行。
fn system_proxy() -> Option<SystemProxy> {
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("scutil");
        command.arg("--proxy");
        command
    } else if cfg!(windows) {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings";
        let mut command = Command::new("reg");
        command.args(["query", key]);
        command
    } else {
        return None;
    };
    let cancel = process::Cancel::default();
    let output = process::run(&mut command, Vec::new(), STATUS_TIMEOUT, &cancel).ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    Some(if cfg!(windows) {
        parse_registry(&text)
    } else {
        parse_scutil(&text)
    })
}

/// 读到的系统代理保留多久：几个仓库依次推送、获取时只读一次；改了系统设置以后很快就用上。
const PROXY_FRESH: Duration = Duration::from_secs(10);

/// 最近一次读到的系统代理和读取的时刻。
static CACHED: Mutex<Option<(Instant, SystemProxy)>> = Mutex::new(None);

/// 系统的代理设置，[`PROXY_FRESH`] 之内复用上次读到的。
fn cached_proxy() -> SystemProxy {
    let mut cached = CACHED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((at, proxy)) = cached.as_ref()
        && at.elapsed() < PROXY_FRESH
    {
        return proxy.clone();
    }
    let proxy = system_proxy().unwrap_or_default();
    *cached = Some((Instant::now(), proxy.clone()));
    proxy
}

/// 代理的环境变量；这些命令大小写两种写法都认。
const PROXY_VARS: [&str; 6] = [
    "http_proxy",
    "https_proxy",
    "all_proxy",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "ALL_PROXY",
];

/// 为 `command` 设置代理。自定义地址优先，系统设置只在没有代理变量时使用。
pub fn apply(command: &mut Command) {
    let settings = SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    settings.apply(command, |var| std::env::var_os(var));
}

/// 为 `command` 设置代理。`scope` 的开关关闭时不设代理，并去掉命令上的代理变量。
pub fn apply_for(command: &mut Command, scope: Scope) {
    let settings = SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let on = match scope {
        Scope::Git => settings.git,
        Scope::Ai => settings.ai,
    };
    if on {
        settings.apply(command, |var| std::env::var_os(var));
    } else {
        for name in PROXY_VARS {
            command.env_remove(name);
        }
    }
}

impl Settings {
    fn from_config(config: &Config) -> Self {
        let custom = config
            .network_proxy
            .as_deref()
            .and_then(Config::proxy_address);
        Self {
            follow: config.system_proxy != Some(false),
            custom: custom.map(std::borrow::Cow::into_owned),
            git: config.network_proxy_git != Some(false),
            ai: config.network_proxy_ai != Some(false),
        }
    }

    fn apply(&self, command: &mut Command, inherited: impl Fn(&str) -> Option<OsString>) {
        if let Some(address) = &self.custom {
            apply_custom(command, address, inherited);
        } else if self.follow {
            apply_system(command, inherited);
        }
    }
}

/// `command` 运行时是否带着代理变量，命令上设过的优先于本进程的。
pub fn configured(command: &Command) -> bool {
    configured_with(command, |var| std::env::var_os(var))
}

/// 返回命令所用的变量，保留显式移除的设置。
fn variable(
    command: &Command,
    name: &str,
    inherited: &impl Fn(&str) -> Option<OsString>,
) -> Option<OsString> {
    let matches = |key: &OsStr| {
        key == name || cfg!(windows) && key.as_encoded_bytes().eq_ignore_ascii_case(name.as_bytes())
    };
    match command.get_envs().find(|(key, _)| matches(key)) {
        Some((_, value)) => value.map(OsStr::to_owned),
        None => inherited(name),
    }
}

/// 同 [`configured`]，本进程的环境变量由 `inherited` 给出。
fn configured_with(command: &Command, inherited: impl Fn(&str) -> Option<OsString>) -> bool {
    PROXY_VARS
        .iter()
        .any(|name| variable(command, name, &inherited).is_some_and(|value| !value.is_empty()))
}

/// 系统代理只补充没有代理变量的命令，已有的例外列表接在系统的例外之后。
fn apply_system(command: &mut Command, inherited: impl Fn(&str) -> Option<OsString>) {
    if configured_with(command, &inherited) {
        return;
    }
    let own = variable(command, "no_proxy", &inherited)
        .or_else(|| variable(command, "NO_PROXY", &inherited))
        .filter(|own| !own.is_empty());
    for (name, value) in cached_proxy().vars() {
        let mut value = OsString::from(value);
        if let Some(own) = own.as_ref().filter(|_| name == "no_proxy") {
            // 单独的 `*` 表示全部地址，和其他条目写在一起时不起作用。
            if own == "*" {
                value.clear();
            } else {
                value.push(",");
            }
            value.push(own);
        }
        command.env(name, value);
    }
}

/// 覆盖大小写两种写法。Windows 中两种写法指向同一个变量。
fn apply_custom(
    command: &mut Command,
    address: &str,
    inherited: impl Fn(&str) -> Option<OsString>,
) {
    for &name in &PROXY_VARS {
        if !cfg!(windows) || name.as_bytes()[0].is_ascii_lowercase() {
            command.env(name, address);
        }
    }
    if variable(command, "no_proxy", &inherited).is_none() {
        let bypass = variable(command, "NO_PROXY", &inherited).unwrap_or_else(|| LOOPBACK.into());
        command.env("no_proxy", bypass);
    }
}

#[cfg(test)]
mod tests;
