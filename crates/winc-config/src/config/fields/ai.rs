//! 调用模型的配置项的读写规则。

use super::*;

/// `ai` 一节。
pub(super) const AI: &[Field] = &[
    string_field!("baseUrl", ai_base_url),
    string_field!("apiKey", ai_api_key),
    bool_field!("verifyCertificate", ai_verify_certificate),
    Field {
        key: "protocol",
        hint: Hint::String,
        read: |config, value, name, problems| {
            config.ai_protocol = (value.as_str())
                .and_then(|key| AiProtocol::ALL.into_iter().find(|p| p.key() == key));
            if config.ai_protocol.is_none() {
                problems.push(t!("config-ai-protocol-invalid", name = name));
            }
        },
        write: |config| Some(Json::String(config.ai_protocol?.key().into())),
    },
    string_field!("model", ai_model),
    string_field!("reasoningEffort", ai_reasoning_effort),
    Field {
        key: "timeout",
        hint: Hint::Number,
        read: |config, value, name, problems| {
            let label = t!("config-label-ai-timeout");
            config.ai_timeout = read_u64(value, name, Config::AI_TIMEOUT_RANGE, label, problems);
        },
        write: |config| config.ai_timeout.map(|secs| Json::Number(secs as f64)),
    },
    Field {
        key: "headers",
        hint: Hint::Object,
        read: |config, value, name, problems| {
            let Some(headers) = value.as_object() else {
                problems.push(t!("config-not-object", name = name));
                return;
            };
            for (header, value) in headers {
                let problems = &mut problems.key(header);
                match value.as_str().map(str::trim) {
                    Some(value) if Config::ai_header_valid(header, value) => {
                        config.ai_headers.insert(header.clone(), value.to_owned());
                    }
                    _ => {
                        let name = format!("{name}.{header}");
                        problems.push(t!("config-ai-header-invalid", name = name));
                    }
                }
            }
        },
        write: |config| {
            let headers = &config.ai_headers;
            let pairs =
                (headers.iter()).map(|(name, value)| (name.as_str(), Json::String(value.clone())));
            (!headers.is_empty()).then(|| Json::object(pairs))
        },
    },
];

impl Config {
    /// 请求头 `name: value` 能否发送：名称只含 HTTP 规定的记号字符（RFC 9110 §5.6.2），值不为
    /// 空且不含控制字符。
    pub fn ai_header_valid(name: &str, value: &str) -> bool {
        let token = |b: u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b);
        !name.is_empty()
            && name.bytes().all(token)
            && !value.trim().is_empty()
            && !value.chars().any(char::is_control)
    }
}
