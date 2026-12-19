//! 取回网络上的文件：运行系统的 `curl`，未安装时运行 `wget`，本程序不链接网络库。
//!
//! 应用内更新、更新日志和 Markdown 网络图片都经过这里，跟随系统的代理设置。

use std::io::{self, Write};
use std::process::{Command, Output, Stdio};

use winc_i18n::t;

/// 构造运行 `program` 的命令。
#[cfg(unix)]
pub(crate) fn command(program: &str) -> Command {
    Command::new(program)
}

/// 构造运行 `program` 的命令，不为它创建控制台窗口。
#[cfg(windows)]
pub(crate) fn command(program: &str) -> Command {
    use std::os::windows::process::CommandExt;
    /// `CREATE_NO_WINDOW`：不为控制台程序创建窗口。
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// 运行 `curl` 的命令：跟随系统的代理，按代理的要求选认证方式；Windows 上查不到证书的吊销状态
/// 时不算失败，证书链、主机名和有效期仍然验证。
///
/// 地址按字面请求（`--globoff`）：`curl` 默认把地址中的 `[1-100]`、`{a,b}` 展开成多个请求，
/// 来自文档的地址可借此让一次下载发出任意数量的请求。
pub(crate) fn curl() -> Command {
    let mut curl = command("curl");
    curl.args(["--proxy-anyauth", "--globoff"]);
    #[cfg(windows)]
    if revoke_best_effort() {
        curl.arg("--ssl-revoke-best-effort");
    }
    winc_editor::proxy::apply(&mut curl);
    curl
}

/// 运行 `wget` 的命令：跟随系统的代理。
pub(crate) fn wget() -> Command {
    let mut wget = command("wget");
    winc_editor::proxy::apply(&mut wget);
    wget
}

/// 本机的 `curl` 是否认得 `--ssl-revoke-best-effort`（7.70 起才有），只试一次。
#[cfg(windows)]
fn revoke_best_effort() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| {
        command("curl")
            .args(["--ssl-revoke-best-effort", "--version"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// 联网请求失败的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// 连不上代理服务器。
    Proxy,
    /// 代理服务器要求认证，或认证没有通过。
    ProxyAuth,
    /// 服务器的证书无法验证。
    Certificate,
    /// 超过了等待时间。
    Timeout,
    /// 连不上服务器。
    Network,
    /// 服务器返回了错误。
    Server,
    /// 请求频率受限（HTTP 403 或 429）。
    RateLimited,
    /// 取回的内容不对。
    Invalid,
    /// 其他原因：命令的错误输出，去掉了其中的用户名和密码。
    Other(String),
}

impl Failure {
    /// 按 `curl` 的退出码 `code` 和错误输出 `stderr` 归类；`proxied` 是请求是否经过代理。
    pub(crate) fn from_curl(code: Option<i32>, stderr: &str, proxied: bool) -> Failure {
        let proxy = stderr.to_ascii_lowercase().contains("proxy");
        match code {
            _ if stderr.contains("407") => Failure::ProxyAuth,
            Some(5 | 97) => Failure::Proxy,
            Some(7) if proxied => Failure::Proxy,
            Some(56) if proxied && proxy => Failure::Proxy,
            Some(6 | 7 | 52 | 55 | 56) => Failure::Network,
            Some(22) if stderr.contains("403") || stderr.contains("429") => Failure::RateLimited,
            Some(22) => Failure::Server,
            Some(28) => Failure::Timeout,
            Some(35 | 51 | 58 | 60 | 77 | 83 | 90 | 91) => Failure::Certificate,
            _ => Failure::other(stderr, code),
        }
    }

    /// 按 `wget` 的退出码 `code` 归类。
    fn from_wget(code: Option<i32>, stderr: &str) -> Failure {
        match code {
            _ if stderr.contains("407") => Failure::ProxyAuth,
            Some(4) => Failure::Network,
            Some(5) => Failure::Certificate,
            Some(8) if stderr.contains("403") || stderr.contains("429") => Failure::RateLimited,
            Some(8) => Failure::Server,
            _ => Failure::other(stderr, code),
        }
    }

    /// 没有归类的失败：错误输出的第一行，没有输出时为退出码。
    fn other(stderr: &str, code: Option<i32>) -> Failure {
        let line = stderr.lines().map(str::trim).find(|line| !line.is_empty());
        let code = code.map_or_else(|| "?".to_owned(), |code| code.to_string());
        Failure::Other(line.map_or_else(|| format!("exit {code}"), redact))
    }

    /// 给用户看的原因。
    pub fn message(&self) -> String {
        match self {
            Failure::Proxy => t!("net-proxy").to_owned(),
            Failure::ProxyAuth => t!("net-proxy-auth").to_owned(),
            Failure::Certificate => t!("net-certificate").to_owned(),
            Failure::Timeout => t!("net-timeout").to_owned(),
            Failure::Network => t!("net-network").to_owned(),
            Failure::Server => t!("net-server").to_owned(),
            Failure::RateLimited => t!("net-rate-limited").to_owned(),
            Failure::Invalid => t!("net-invalid").to_owned(),
            Failure::Other(message) => message.clone(),
        }
    }
}

/// 去掉 `text` 中网址里的用户名和密码（`scheme://用户:密码@主机` 中的 `用户:密码@`）。
pub(crate) fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("://") {
        let (head, tail) = rest.split_at(at + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || c == '/')
            .unwrap_or(tail.len());
        rest = match tail[..end].rfind('@') {
            Some(user) => &tail[user + 1..],
            None => tail,
        };
    }
    out.push_str(rest);
    out
}

/// 取回 `url` 的内容，最长等待 `timeout` 秒：优先使用 `curl`，未安装时使用 `wget`。
///
/// `limit` 是内容长度的上限（字节）：服务器声明的长度超过它时 `curl` 不下载，取回的内容超过它
/// 时丢弃。
///
/// # Errors
///
/// 请求失败或超过上限时返回失败的原因。
pub(crate) fn fetch(url: &str, timeout: u64, limit: Option<u64>) -> Result<Vec<u8>, Failure> {
    fetch_with(url, &[], timeout, limit)
}

/// 同 [`fetch`]，请求时附带 `headers` 中的各个请求头（`名称: 值`）。
///
/// # Errors
///
/// 请求失败或超过上限时返回失败的原因。
pub(crate) fn fetch_with(
    url: &str,
    headers: &[&str],
    timeout: u64,
    limit: Option<u64>,
) -> Result<Vec<u8>, Failure> {
    let timeout = timeout.to_string();
    let within = limit.map(|limit| limit.to_string());
    let bound = within
        .iter()
        .flat_map(|limit| ["--max-filesize", limit.as_str()]);
    let mut curl = curl();
    let proxied = winc_editor::proxy::configured(&curl);
    let output = curl
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--max-time", &timeout])
        .args(bound)
        .args(headers.iter().flat_map(|header| ["--header", header]))
        .arg(url)
        .stdin(Stdio::null())
        .output();
    let (output, wget) = match output {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let output = wget()
                .args(["--quiet", "--timeout", &timeout, "--output-document", "-"])
                .args(headers.iter().map(|header| format!("--header={header}")))
                .arg(url)
                .stdin(Stdio::null())
                .output();
            (output, true)
        }
        output => (output, false),
    };
    let output = output.map_err(|e| Failure::Other(e.to_string()))?;
    if !output.status.success() {
        return Err(failure(&output, wget, proxied));
    }
    let fits = limit.is_none_or(|limit| output.stdout.len() as u64 <= limit);
    fits.then_some(output.stdout).ok_or(Failure::Invalid)
}

/// 带机密请求头的请求没有取回内容的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SecretFailure {
    /// 本机没有 `curl`：`wget` 只能在命令行上传递请求头，机密请求头会出现在进程列表中，不使用。
    NoCurl,
    /// 服务器要求重定向。机密请求头不随重定向发往任何地址，由调用方决定是否不带它重新请求。
    Redirected,
    /// 其他失败的原因。
    Failed(Failure),
}

/// 同 [`fetch_with`]，另外附带机密请求头 `secret`（`名称: 值`），只使用 `curl`。
///
/// `secret` 经标准输入以 `curl` 配置（`--config -`）传入，不出现在命令行和进程列表中。它不能含
/// 双引号、反斜杠和控制字符，由调用方保证。请求不跟随重定向：较早版本的 `curl` 跟随重定向时会把
/// 自定义的请求头发往其他主机，这里遇到重定向即停止并返回 [`SecretFailure::Redirected`]。
///
/// # Errors
///
/// 本机没有 `curl`、服务器要求重定向、请求失败或超过上限时返回原因。
pub(crate) fn fetch_secret(
    url: &str,
    headers: &[&str],
    secret: &str,
    timeout: u64,
    limit: Option<u64>,
) -> Result<Vec<u8>, SecretFailure> {
    let timeout = timeout.to_string();
    let within = limit.map(|limit| limit.to_string());
    let bound = within
        .iter()
        .flat_map(|limit| ["--max-filesize", limit.as_str()]);
    let mut curl = curl();
    let proxied = winc_editor::proxy::configured(&curl);
    let spawned = curl
        .args(["--fail", "--silent", "--show-error"])
        .args(["--location", "--max-redirs", "0"])
        .args(["--max-time", &timeout])
        .args(bound)
        .args(headers.iter().flat_map(|header| ["--header", header]))
        .args(["--config", "-"])
        .arg(url)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(SecretFailure::NoCurl),
        Err(e) => return Err(SecretFailure::Failed(Failure::Other(e.to_string()))),
    };
    // 配置只有一行，远小于管道的容量，写完即关闭标准输入，`curl` 读到结尾后才开始请求。
    if let Some(mut stdin) = child.stdin.take() {
        let _ = writeln!(stdin, "header = \"{secret}\"");
    }
    let output = child
        .wait_with_output()
        .map_err(|e| SecretFailure::Failed(Failure::Other(e.to_string())))?;
    if output.status.code() == Some(TOO_MANY_REDIRECTS) {
        return Err(SecretFailure::Redirected);
    }
    if !output.status.success() {
        return Err(SecretFailure::Failed(failure(&output, false, proxied)));
    }
    let fits = limit.is_none_or(|limit| output.stdout.len() as u64 <= limit);
    let invalid = SecretFailure::Failed(Failure::Invalid);
    fits.then_some(output.stdout).ok_or(invalid)
}

/// `curl` 遇到重定向而 `--max-redirs` 不允许跟随时的退出码。
const TOO_MANY_REDIRECTS: i32 = 47;

/// 下载命令（`wget` 为真时是 `wget`，否则是 `curl`）失败的原因；`proxied` 见
/// [`Failure::from_curl`]。
pub(crate) fn failure(output: &Output, wget: bool, proxied: bool) -> Failure {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let code = output.status.code();
    if wget {
        Failure::from_wget(code, &stderr)
    } else {
        Failure::from_curl(code, &stderr, proxied)
    }
}

#[cfg(test)]
mod tests;
