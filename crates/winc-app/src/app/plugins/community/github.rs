//! 读取 GitHub 仓库说明：接口请求在有令牌时带上 `Authorization`，其余地址从不带。
//!
//! 带令牌的请求只用 `curl`，令牌经标准输入传入，不出现在进程列表中，也不跟随重定向。本机没有
//! `curl` 或接口要求重定向时，不带令牌重新请求，此时可以使用 `wget` 并跟随重定向。失败原因中
//! 出现令牌时换成圆点。

use super::token::{self, Token};
use super::*;
use crate::app::plugins::secrets::DOTS;
use crate::web::SecretFailure;

/// GitHub 接口的地址前缀。只有以它开头的地址才带令牌。
const API_PREFIX: &str = "https://api.github.com/";

/// 请求地址 `url` 时带令牌 `token` 所用的 `Authorization` 请求头。`url` 不是 GitHub 接口的地址
/// 时返回 `None`。
pub(crate) fn authorization(url: &str, token: &Token) -> Option<String> {
    url.starts_with(API_PREFIX)
        .then(|| format!("Authorization: Bearer {}", token.secret()))
}

/// 把失败原因 `failure` 中出现的令牌 `token` 换成圆点。
pub(crate) fn scrub(failure: Failure, token: &Token) -> Failure {
    match failure {
        Failure::Other(text) if text.contains(token.secret()) => {
            Failure::Other(text.replace(token.secret(), DOTS))
        }
        other => other,
    }
}

/// 请求说明和索引时的 `Accept` 请求头：接口直接返回文件原文，而不是包装后的 JSON。
pub(crate) const RAW_MEDIA_TYPE: &str = "Accept: application/vnd.github.raw+json";

/// 请求失败的原因，以及这次接口请求是否没有带令牌。
pub(crate) struct FetchError {
    pub(crate) failure: Failure,
    pub(crate) without_token: bool,
}

impl From<FetchError> for CommunityError {
    fn from(error: FetchError) -> Self {
        Self::from_fetch(error.failure, error.without_token)
    }
}

/// 请求 GitHub 接口地址 `url`，附带 `headers`，取回不超过 `limit` 字节的内容。
///
/// 令牌在本次运行中首次请求时查找（见 [`token::current`]），可能运行 `gh` 并访问系统的凭据
/// 存储：只在后台线程调用。
///
/// # Errors
///
/// 请求失败或超过上限时返回原因。请求频率受限时记下这次请求是否没有带令牌。
pub(crate) fn api_get(
    url: &str,
    headers: &[&str],
    timeout: u64,
    limit: u64,
) -> Result<Vec<u8>, CommunityError> {
    api_fetch(url, headers, timeout, limit).map_err(CommunityError::from)
}

/// 同 [`api_get`]，保留 [`Failure`] 以便调用方区分文件不存在与主机无法访问。
pub(crate) fn api_fetch(
    url: &str,
    headers: &[&str],
    timeout: u64,
    limit: u64,
) -> Result<Vec<u8>, FetchError> {
    let token = token::current();
    if let Some(token) = &token
        && let Some(header) = authorization(url, token)
    {
        match crate::web::fetch_secret(url, headers, &header, timeout, Some(limit)) {
            Ok(body) => return Ok(body),
            Err(SecretFailure::Failed(failure)) => {
                return Err(FetchError {
                    failure: scrub(failure, token),
                    without_token: false,
                });
            }
            Err(SecretFailure::NoCurl | SecretFailure::Redirected) => {}
        }
    }
    // 已有令牌而未能带上（没有 `curl` 或遇到重定向）时，添加令牌的提示没有帮助。
    let without_token = token.is_none();
    crate::web::fetch_with(url, headers, timeout, Some(limit)).map_err(|failure| FetchError {
        failure,
        without_token,
    })
}

/// 失败是否表示 raw.githubusercontent.com 无法访问或无法验证，此时可以改用接口。
fn host_unreachable(failure: &Failure) -> bool {
    matches!(
        failure,
        Failure::Certificate
            | Failure::Network
            | Failure::Timeout
            | Failure::Server
            | Failure::Other(_)
    )
}

/// 读取 raw.githubusercontent.com 的 `raw_url`，该主机无法访问或无法验证时改读接口地址
/// `api_url` 上的同一个文件。
///
/// `via_api` 为真时直接读接口，首次改用接口后置为真，使同一批请求不再等待不可用的主机。接口
/// 也失败时返回第一次请求的原因，接口报告文件不存在除外。
///
/// # Errors
///
/// 请求失败或超过 `limit` 字节时返回原因。
pub(crate) fn raw_get(
    raw_url: &str,
    api_url: &str,
    timeout: u64,
    limit: u64,
    via_api: &mut bool,
) -> Result<Vec<u8>, FetchError> {
    let mut first = None;
    if !*via_api {
        match crate::web::fetch_compressed(raw_url, timeout, limit) {
            Ok(body) => return Ok(body),
            Err(failure) if host_unreachable(&failure) => first = Some(failure),
            Err(failure) => {
                return Err(FetchError {
                    failure,
                    without_token: false,
                });
            }
        }
        *via_api = true;
    }
    api_fetch(api_url, &[RAW_MEDIA_TYPE], timeout, limit).map_err(|error| match first {
        Some(failure) if error.failure != Failure::NotFound => FetchError {
            failure,
            without_token: false,
        },
        _ => error,
    })
}
