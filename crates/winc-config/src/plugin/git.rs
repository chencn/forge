//! 校验从 Git 安装插件时使用的仓库地址。

/// 插件 Git 地址校验失败的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginGitUrlError {
    /// 地址不是带主机名的 `https://` 地址。
    HttpsRequired,
    /// 地址的主机部分包含用户名或凭据。
    UserInfoForbidden,
}

/// 校验插件 Git 仓库地址：仅接受带主机名、且不含用户名和凭据的 `https://` 地址。
///
/// # Errors
///
/// 地址包含空白或控制字符、协议不是 `https://`、缺少有效主机名时返回
/// [`PluginGitUrlError::HttpsRequired`]，主机部分包含 `@` 时返回
/// [`PluginGitUrlError::UserInfoForbidden`]。
pub fn validate_git_url(url: &str) -> Result<(), PluginGitUrlError> {
    if url.is_empty() || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(PluginGitUrlError::HttpsRequired);
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or(PluginGitUrlError::HttpsRequired)?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('\\') {
        return Err(PluginGitUrlError::HttpsRequired);
    }
    if authority.contains('@') {
        return Err(PluginGitUrlError::UserInfoForbidden);
    }
    if valid_authority(authority) {
        Ok(())
    } else {
        Err(PluginGitUrlError::HttpsRequired)
    }
}

/// 判断插件 Git 仓库地址是否合法。
pub fn valid_git_url(url: &str) -> bool {
    validate_git_url(url).is_ok()
}

/// 校验预编译程序下载地址：在 [`valid_git_url`] 基础上拒绝回环、内网、链路本地与未指定地址。
pub(super) fn valid_binary_url(url: &str) -> bool {
    if !valid_git_url(url) {
        return false;
    }
    let rest = &url["https://".len()..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, _)) = rest.split_once(']') else {
            return false;
        };
        ipv6
    } else {
        authority.split_once(':').map_or(authority, |(h, _)| h)
    };
    let stripped = host.trim_end_matches('.');
    let lower = stripped.to_ascii_lowercase();
    if lower == "localhost" || lower.ends_with(".localhost") {
        return false;
    }
    if let Ok(ip) = stripped.parse::<std::net::IpAddr>() {
        return !is_private_or_local(ip);
    }
    // 拒绝非标准点分十进制 IPv4（如整数、十六进制、八进制或短写形式），避免 curl/wget 解析为内网地址。
    if !stripped.contains(':') {
        let last = stripped.rsplit('.').next().unwrap_or(stripped);
        let numeric = !last.is_empty() && last.bytes().all(|b| b.is_ascii_digit());
        let hex = last
            .strip_prefix("0x")
            .or_else(|| last.strip_prefix("0X"))
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit()));
        if numeric || hex {
            return false;
        }
    }
    true
}

fn is_private_or_local(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || a == 0
                || a >= 240
                || (a == 100 && (64..=127).contains(&b))
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_private_or_local(std::net::IpAddr::V4(v4));
            }
            let s = v6.segments();
            // 废弃的 IPv4 兼容地址 `::a.b.c.d`。
            if s[..6] == [0; 6] && !v6.is_unspecified() && !v6.is_loopback() {
                let v4 = std::net::Ipv4Addr::from((u32::from(s[6]) << 16) | u32::from(s[7]));
                return is_private_or_local(std::net::IpAddr::V4(v4));
            }
            // NAT64 知名与本地前缀。
            if s[0] == 0x0064 && s[1] == 0xff9b && (s[2..6] == [0; 4] || s[2] == 0x0001) {
                return true;
            }
            let seg0 = s[0];
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00
                || (seg0 & 0xffc0) == 0xfe80
                || (seg0 & 0xffc0) == 0xfec0
        }
    }
}

fn valid_authority(authority: &str) -> bool {
    if let Some(rest) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = rest.split_once(']') else {
            return false;
        };
        if ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        return tail.is_empty() || tail.strip_prefix(':').is_some_and(valid_port);
    }
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (authority, None),
    };
    if let Some(port) = port
        && !valid_port(port)
    {
        return false;
    }
    valid_host(host)
}

fn valid_port(port: &str) -> bool {
    !port.is_empty()
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|n| n > 0)
}

fn valid_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    let host = host.strip_suffix('.').unwrap_or(host);
    if host.is_empty() {
        return false;
    }
    let mut has_alnum = false;
    for label in host.split('.') {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        let bytes = label.as_bytes();
        if !bytes[0].is_ascii_alphanumeric() || !bytes[bytes.len() - 1].is_ascii_alphanumeric() {
            return false;
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return false;
        }
        has_alnum = true;
    }
    has_alnum
}
