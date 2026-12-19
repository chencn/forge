//! 社区插件列表对 GitHub 的请求：接口请求在有令牌时带上 `Authorization`，其余地址从不带。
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
    let token = token::current();
    if let Some(token) = &token
        && let Some(header) = authorization(url, token)
    {
        match crate::web::fetch_secret(url, headers, &header, timeout, Some(limit)) {
            Ok(body) => return Ok(body),
            Err(SecretFailure::Failed(failure)) => {
                return Err(CommunityError::from_fetch(scrub(failure, token), false));
            }
            Err(SecretFailure::NoCurl | SecretFailure::Redirected) => {}
        }
    }
    // 已有令牌而未能带上（没有 `curl` 或遇到重定向）时，添加令牌的提示没有帮助。
    let without_token = token.is_none();
    crate::web::fetch_with(url, headers, timeout, Some(limit))
        .map_err(|failure| CommunityError::from_fetch(failure, without_token))
}

/// 不带令牌请求 `url`（`raw.githubusercontent.com` 上的文件），取回不超过 `limit` 字节的内容。
///
/// # Errors
///
/// 请求失败或超过上限时返回原因。这里的频率限制与接口的限额无关，令牌不能放宽，因此不提示
/// 添加令牌。
pub(crate) fn raw_get(url: &str, timeout: u64, limit: u64) -> Result<Vec<u8>, CommunityError> {
    crate::web::fetch(url, timeout, Some(limit))
        .map_err(|failure| CommunityError::from_fetch(failure, false))
}
