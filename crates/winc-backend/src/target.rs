//! 连接目标：传给 `ssh` 的主机写法，正在运行的 Docker 容器（本机或经 `ssh` 连接的远端主机），或本机
//! 的 WSL 发行版。

use std::borrow::Cow;

#[cfg(test)]
mod tests;

/// 连接目标的最大长度（字节）：虚拟路径的第一段是固定前缀加连接目标，文件名一段最长 255 字节，
/// 取 200 为前缀留出余量；域名最长 253 字节，超过 200 字节的目标需要在 `~/.ssh/config` 中起别名。
const MAX_LEN: usize = 200;

/// Docker 容器目标的前缀。
const DOCKER_PREFIX: &str = "docker=";

/// WSL 发行版目标的前缀。
const WSL_PREFIX: &str = "wsl=";

/// 连接目标：`ssh` 的主机、运行中的 Docker 容器，或 WSL 发行版。
///
/// - `ssh` 主机：可以是 `~/.ssh/config` 中的别名、主机名或 `用户@主机`，其后可以有 `:端口`。
///   IPv6 地址写在方括号中，可以带 `%接口名`：`用户@[fe80::1%eth0]:端口`。主机部分只接受字母、
///   数字和 `.`、`_`、`-`、`@`，且不以 `-` 开头；端口是 1 到 65535 的十进制数，不带前导的 0。
/// - Docker 容器：`docker=<容器名或ID>`（本机）或 `docker=<容器名或ID>@<ssh目标>`（远端主机上的
///   容器）。容器名首字符为 ASCII 字母或数字，其余为字母、数字、`.`、`_`、`-`。
/// - WSL 发行版：`wsl=<发行版名>`，名字的要求与容器名相同。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Target(String);

impl Target {
    /// 校验并创建连接目标；`text` 不符合要求时返回 `None`。
    pub fn new(text: &str) -> Option<Self> {
        if text.len() > MAX_LEN {
            return None;
        }
        if let Some(rest) = text.strip_prefix(DOCKER_PREFIX) {
            let (container, host) = match rest.split_once('@') {
                Some((container, host)) => (container, Some(host)),
                None => (rest, None),
            };
            let valid = is_container_name(container) && host.is_none_or(is_ssh_target);
            return valid.then(|| Self(text.to_owned()));
        }
        if let Some(distro) = text.strip_prefix(WSL_PREFIX) {
            return is_container_name(distro).then(|| Self(text.to_owned()));
        }
        is_ssh_target(text).then(|| Self(text.to_owned()))
    }

    /// 创建 Docker 容器连接目标：`host` 为 `None` 表示本机容器，为 `Some` 表示远端 `ssh` 主机上的
    /// 容器（`host` 须是 `ssh` 主机）。
    pub fn docker(container: &str, host: Option<&Self>) -> Option<Self> {
        let text = match host {
            Some(host) if host.is_ssh() => {
                format!("{DOCKER_PREFIX}{container}@{}", host.as_str())
            }
            Some(_) => return None,
            None => format!("{DOCKER_PREFIX}{container}"),
        };
        Self::new(&text)
    }

    /// 若为 Docker 容器目标，返回 `(容器名或ID, 所属 ssh 主机)`；否则返回 `None`。
    pub fn container(&self) -> Option<(&str, Option<Self>)> {
        let rest = self.0.strip_prefix(DOCKER_PREFIX)?;
        match rest.split_once('@') {
            Some((container, host)) => Some((container, Some(Self(host.to_owned())))),
            None => Some((rest, None)),
        }
    }

    /// 是否为 Docker 容器目标。
    pub fn is_container(&self) -> bool {
        self.0.starts_with(DOCKER_PREFIX)
    }

    /// 创建 WSL 发行版 `distro` 的连接目标，名字不符合要求时返回 `None`。
    pub fn wsl(distro: &str) -> Option<Self> {
        Self::new(&format!("{WSL_PREFIX}{distro}"))
    }

    /// 若为 WSL 发行版目标，返回发行版名，否则返回 `None`。
    pub fn distro(&self) -> Option<&str> {
        self.0.strip_prefix(WSL_PREFIX)
    }

    /// 是否为 `ssh` 主机目标。
    pub fn is_ssh(&self) -> bool {
        !self.is_container() && self.distro().is_none()
    }

    /// 返回连接底层使用的 `ssh` 目标：普通 `ssh` 目标返回自身，远端容器返回所属宿主机，本机容器和
    /// WSL 发行版返回 `None`。
    pub fn ssh_target(&self) -> Option<Self> {
        match self.container() {
            Some((_, host)) => host,
            None => self.is_ssh().then(|| self.clone()),
        }
    }

    /// 由主机 `host`（IPv6 地址可以不带方括号）和端口 `port` 创建连接目标；`port` 为 `None` 时
    /// 用 `ssh` 的默认端口。
    pub fn with_port(host: &str, port: Option<u16>) -> Option<Self> {
        let (user, address) = host.rsplit_once('@').map_or(("", host), |(user, address)| {
            (&host[..=user.len()], address)
        });
        let host = if is_ipv6(address) {
            Cow::Owned(format!("{user}[{address}]"))
        } else {
            Cow::Borrowed(host)
        };
        match port {
            Some(port) => Self::new(&format!("{host}:{port}")),
            None => Self::new(&host).filter(|target| target.port().is_none()),
        }
    }

    /// 返回连接目标的文本：主机，以及有端口时其后的 `:端口`。用于配置键和虚拟路径。
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 返回用于界面提示与标签页的名称：SSH 目标为自身，WSL 目标为 `WSL: <发行版>`，Docker 目标为
    /// `Docker: <容器>` 或 `Docker: <容器>@<主机>`。
    pub fn display_name(&self) -> Cow<'_, str> {
        if let Some(distro) = self.distro() {
            Cow::Owned(format!("WSL: {distro}"))
        } else if let Some((container, host)) = self.container() {
            Cow::Owned(match host {
                Some(host) => format!("Docker: {container}@{}", host.as_str()),
                None => format!("Docker: {container}"),
            })
        } else {
            Cow::Borrowed(&self.0)
        }
    }

    /// 返回用于标题栏和状态栏方括号内的位置标记，如 `SSH: host`、`WSL: Ubuntu`、`Docker: web`。
    pub fn badge(&self) -> String {
        if self.is_ssh() {
            format!("SSH: {}", self.0)
        } else {
            self.display_name().into_owned()
        }
    }

    /// 返回主机部分，可直接作为 `ssh` 的主机参数；IPv6 地址不带方括号。
    pub fn host(&self) -> Cow<'_, str> {
        let host = split(&self.0).0;
        if host.contains('[') {
            Cow::Owned(host.replace(['[', ']'], ""))
        } else {
            Cow::Borrowed(host)
        }
    }

    /// 返回端口；没有指定时为 `None`，由 `ssh` 按用户的配置决定。
    pub fn port(&self) -> Option<u16> {
        split(&self.0).1?.parse().ok()
    }
}

/// `text` 是否是有效的 `ssh` 主机目标（不含容器前缀）。
fn is_ssh_target(text: &str) -> bool {
    let (host, port) = split(text);
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@');
    let named =
        |host: &str| !host.is_empty() && !host.starts_with('-') && host.chars().all(allowed);
    let host_valid = match host.split_once('[') {
        Some((user, address)) => {
            (user.is_empty() || user.ends_with('@') && named(user))
                && address.strip_suffix(']').is_some_and(is_ipv6)
        }
        None => named(host),
    };
    host_valid
        && port.is_none_or(|port| {
            // 只有一种写法：不带符号和前导的 0，同一个端口不会成为两个目标。
            port.parse::<u16>()
                .is_ok_and(|n| n != 0 && n.to_string() == port)
        })
}

/// `text` 是否是有效的 Docker 容器名或 ID。
fn is_container_name(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// 把连接目标的文本 `text` 拆成主机和端口。
fn split(text: &str) -> (&str, Option<&str>) {
    let bracket = text.rfind(']').map_or(0, |at| at + 1);
    match text[bracket..].split_once(':') {
        Some((rest, port)) => (&text[..bracket + rest.len()], Some(port)),
        None => (text, None),
    }
}

/// `text` 是否是 IPv6 地址，可以带 `%接口名`。
fn is_ipv6(text: &str) -> bool {
    let (address, zone) = match text.split_once('%') {
        Some((address, zone)) => (address, Some(zone)),
        None => (text, None),
    };
    let named = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    address.parse::<std::net::Ipv6Addr>().is_ok()
        && zone.is_none_or(|zone| !zone.is_empty() && zone.chars().all(named))
}
