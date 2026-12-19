//! 验证联网命令使用的代理地址。

use std::borrow::Cow;
use std::net::Ipv6Addr;

use super::Config;

impl Config {
    /// 验证代理地址并补全省略的 HTTP 协议。地址为空或无效时返回 `None`。
    ///
    /// 地址由协议、可选的用户名和密码、主机和端口组成，末尾可以带 `/`；协议省略时视为 HTTP，
    /// 此时必须写端口。
    pub fn proxy_address(address: &str) -> Option<Cow<'_, str>> {
        if address.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }

        let (authority, bare) = match address.split_once("://") {
            Some(("http" | "https" | "socks4" | "socks4a" | "socks5" | "socks5h", authority)) => {
                (authority, false)
            }
            Some(_) => return None,
            None => (address, true),
        };
        // 复制来的地址常以 `/` 结尾，联网命令同样接受。
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        let host = if let Some((credentials, host)) = authority.split_once('@') {
            let user = credentials.split(':').next()?;
            if user.is_empty() || !valid_credentials(credentials) {
                return None;
            }
            host
        } else {
            authority
        };
        let port = if let Some(host) = host.strip_prefix('[') {
            let (ip, tail) = host.split_once(']')?;
            ip.parse::<Ipv6Addr>().ok()?;
            if tail.is_empty() {
                None
            } else {
                Some(tail.strip_prefix(':')?)
            }
        } else {
            let (name, port) = host
                .split_once(':')
                .map_or((host, None), |(name, port)| (name, Some(port)));
            let name = name.strip_suffix('.').unwrap_or(name);
            if !name.split('.').all(|label| {
                !label.is_empty()
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            }) {
                return None;
            }
            port
        };
        if let Some(port) = port {
            if !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().ok()? == 0 {
                return None;
            }
        } else if bare {
            return None;
        }

        Some(if bare {
            Cow::Owned(format!("http://{address}"))
        } else {
            Cow::Borrowed(address)
        })
    }
}

fn valid_credentials(credentials: &str) -> bool {
    let mut bytes = credentials.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if !(0..2).all(|_| bytes.next().is_some_and(|b| b.is_ascii_hexdigit())) {
                return false;
            }
        } else if !(byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:".contains(&byte)) {
            return false;
        }
    }
    true
}
