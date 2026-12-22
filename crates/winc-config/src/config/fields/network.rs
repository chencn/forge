//! 联网配置项的读写规则。

use super::*;

/// `network` 一节。
pub(super) const NETWORK: &[Field] = &[
    bool_field!("systemProxy", system_proxy),
    Field {
        key: "proxy",
        hint: Hint::String,
        read: |config, value, name, problems| {
            if let Some(address) = value.as_str() {
                if !address.is_empty() && Config::proxy_address(address).is_none() {
                    problems.push(t!("config-proxy-invalid", name = name));
                }
                config.network_proxy = Some(address.to_owned());
            } else {
                problems.push(t!("config-not-string", name = name));
            }
        },
        write: |config| config.network_proxy.clone().map(Json::String),
    },
    bool_field!("proxyGit", network_proxy_git),
    bool_field!("proxyAi", network_proxy_ai),
];
