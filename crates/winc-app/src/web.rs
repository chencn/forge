//! 取回网络上的文件：运行系统的 `curl`，未安装时普通请求改用 `wget`（HTTPS 专用请求仅使用
//! `curl`），本程序不链接网络库。
//!
//! 应用内更新、更新日志和 Markdown 网络图片都经过这里，跟随系统的代理设置。

use std::io::{self, Read, Write};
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
    curl_with(winc_editor::proxy::apply)
}

/// 同 [`curl`]，用于 AI 请求：「AI 使用代理」关闭时不设代理。
pub(crate) fn ai_curl() -> Command {
    curl_with(|curl| winc_editor::proxy::apply_for(curl, winc_editor::proxy::Scope::Ai))
}

fn curl_with(proxy: impl FnOnce(&mut Command)) -> Command {
    let mut curl = command("curl");
    curl.args(["--proxy-anyauth", "--globoff"]);
    #[cfg(windows)]
    if revoke_best_effort() {
        curl.arg("--ssl-revoke-best-effort");
    }
    proxy(&mut curl);
    curl
}

/// 运行 `wget` 的命令：跟随系统的代理。
pub(crate) fn wget() -> Command {
    let mut wget = command("wget");
    winc_editor::proxy::apply(&mut wget);
    wget
}

/// 只检查本机的选项支持，不读取用户配置，也不发起请求。
fn curl_supports(option: &str) -> bool {
    command("curl")
        .args(["-q", option, "--version"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(windows)]
fn revoke_best_effort() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| curl_supports("--ssl-revoke-best-effort"))
}

fn supports_compression() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| curl_supports("--compressed"))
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
    /// 请求的资源不存在（HTTP 404）。
    NotFound,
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
    fn http_error(status: u16) -> Self {
        match status {
            404 => Self::NotFound,
            403 | 429 => Self::RateLimited,
            407 => Self::ProxyAuth,
            _ => Self::Server,
        }
    }

    /// 按 `curl` 的退出码 `code` 和错误输出 `stderr` 归类；`proxied` 是请求是否经过代理。
    pub(crate) fn from_curl(code: Option<i32>, stderr: &str, proxied: bool) -> Failure {
        // macOS 的 curl 8.7.1 在 HTTP/2 下可能用 56 报告 HTTP 错误，导致缺少翻译时误判为离线。
        if matches!(code, Some(22 | 56))
            && let Some((_, detail)) = stderr.rsplit_once("The requested URL returned error: ")
            && let Some(status) = detail
                .split_whitespace()
                .next()
                .and_then(|s| s.parse().ok())
        {
            return Self::http_error(status);
        }
        let proxy = stderr.to_ascii_lowercase().contains("proxy");
        match code {
            _ if stderr.contains("407") => Failure::ProxyAuth,
            Some(5 | 97) => Failure::Proxy,
            Some(7) if proxied => Failure::Proxy,
            Some(56) if proxied && proxy => Failure::Proxy,
            Some(6 | 7 | 52 | 55 | 56) => Failure::Network,
            Some(22) => Failure::Server,
            Some(28) => Failure::Timeout,
            Some(35 | 51 | 58 | 60 | 77 | 83 | 90 | 91) => Failure::Certificate,
            _ => Failure::other(stderr, code),
        }
    }

    /// 按 `wget` 的退出码 `code` 归类。
    fn from_wget(code: Option<i32>, stderr: &str) -> Failure {
        // -S 会列出重定向链，只有最后一个响应决定能否回退到下一种语言。
        let status = stderr.lines().rev().find_map(|line| {
            let mut fields = line.split_whitespace();
            fields.next()?.strip_prefix("HTTP/")?;
            fields.next()?.parse::<u16>().ok()
        });
        if let Some(status @ 400..=599) = status {
            return Self::http_error(status);
        }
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
            Failure::NotFound | Failure::Server => t!("net-server").to_owned(),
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

/// 同 [`fetch`]，并在下载过程中按已读取字节数占 `expected` 的百分比回调 `on_progress`（`0..=99`）。
///
/// # Errors
///
/// 请求失败或内容超出 `expected` 时返回失败的原因。
pub(crate) fn fetch_with_progress(
    url: &str,
    timeout: u64,
    expected: u64,
    mut on_progress: impl FnMut(u8),
) -> Result<Vec<u8>, Failure> {
    request(
        url,
        &[],
        timeout,
        Some(expected),
        false,
        Some(&mut on_progress),
    )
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
    request(url, headers, timeout, limit, false, None)
}

/// 仅允许 HTTPS 且限制跳转，防止插件二进制下载被重定向降级到 HTTP 或其他协议。
///
/// 该请求必须使用 `curl`（以支持 `--proto =https --proto-redir =https`），不会回退到 `wget`。
pub(crate) fn fetch_https(url: &str, timeout: u64, limit: Option<u64>) -> Result<Vec<u8>, Failure> {
    if !url.starts_with("https://") {
        return Err(Failure::Invalid);
    }
    request_inner(url, &[], timeout, limit, false, true, None)
}

/// 同 [`fetch`]，让 `curl` 协商压缩并自动解压。不支持压缩或使用 `wget` 时读取原文。
///
/// # Errors
///
/// 请求失败或解压后的内容超过 `limit` 字节时返回原因。
pub(crate) fn fetch_compressed(url: &str, timeout: u64, limit: u64) -> Result<Vec<u8>, Failure> {
    request(url, &[], timeout, Some(limit), true, None)
}

fn curl_request(headers: &[&str], timeout: u64, limit: Option<u64>) -> Command {
    let mut curl = curl();
    curl.args([
        "--fail",
        "--silent",
        "--show-error",
        "--location",
        "--max-time",
    ])
    .arg(timeout.to_string());
    if let Some(limit) = limit {
        curl.arg("--max-filesize").arg(limit.to_string());
    }
    curl.args(headers.iter().flat_map(|header| ["--header", header]));
    curl
}

fn request(
    url: &str,
    headers: &[&str],
    timeout: u64,
    limit: Option<u64>,
    compressed: bool,
    on_progress: Option<&mut dyn FnMut(u8)>,
) -> Result<Vec<u8>, Failure> {
    request_inner(url, headers, timeout, limit, compressed, false, on_progress)
}

fn request_inner(
    url: &str,
    headers: &[&str],
    timeout: u64,
    limit: Option<u64>,
    compressed: bool,
    https_only: bool,
    mut on_progress: Option<&mut dyn FnMut(u8)>,
) -> Result<Vec<u8>, Failure> {
    let mut curl = curl_request(headers, timeout, limit);
    if https_only {
        curl.args([
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
        ]);
    }
    let proxied = winc_editor::proxy::configured(&curl);
    curl.arg(url).stdin(Stdio::null());
    if compressed && supports_compression() {
        curl.arg("--compressed");
    }
    let streaming = compressed || on_progress.is_some();
    let (output, wget) = match run_command(&mut curl, limit, &mut on_progress) {
        Err(e) if e.kind() == io::ErrorKind::NotFound && !https_only => {
            let mut wget = wget();
            wget.args(["-q", "-T", &timeout.to_string(), "-O", "-"]);
            if streaming || limit.is_some() {
                // 静默模式下也输出 HTTP 状态行，以区分文件缺失与服务错误。
                wget.arg("-S");
            }
            wget.args(headers.iter().map(|header| format!("--header={header}")))
                .arg(url)
                .stdin(Stdio::null());
            (run_command(&mut wget, limit, &mut on_progress), true)
        }
        output => (output, false),
    };
    let output = output.map_err(|e| Failure::Other(e.to_string()))?;
    if limit.is_some_and(|limit| output.stdout.len() as u64 > limit)
        || (limit.is_some() && !wget && output.status.code() == Some(63))
    {
        return Err(Failure::Invalid);
    }
    if !output.status.success() {
        return Err(failure(&output, wget, proxied));
    }
    Ok(output.stdout)
}

fn run_command(
    cmd: &mut Command,
    limit: Option<u64>,
    on_progress: &mut Option<&mut dyn FnMut(u8)>,
) -> io::Result<Output> {
    match limit {
        Some(limit) => bounded_output_with(cmd, limit, on_progress),
        _ => cmd.output(),
    }
}

/// 同时排空两条管道。旧版 `curl` 只限制传输量，解压后多读一个字节判断是否超限。
#[cfg(all(test, unix))]
fn bounded_output(cmd: &mut Command, limit: u64) -> io::Result<Output> {
    bounded_output_with(cmd, limit, &mut None)
}

/// 校验网络请求端点：允许任意合法 `https://` 地址，以及仅限回环（`127.0.0.1`、`localhost`、
/// `[::1]`）的 `http://` 地址；拒绝控制字符、空白、引号、反斜杠及 `@` 用户信息。
pub(crate) fn resolve_endpoint(url: &str) -> Option<(String, &'static str)> {
    let url = url.trim();
    if url.is_empty()
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
    {
        return None;
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        return (!authority.is_empty() && !authority.starts_with(':') && !authority.contains('@'))
            .then(|| (url.to_owned(), "=https"));
    }
    let rest = url.strip_prefix("http://")?;
    let authority = rest
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    let (host, port) = if let Some(after) = authority.strip_prefix("[::1]") {
        match after {
            "" => ("[::1]", None),
            _ => ("[::1]", Some(after.strip_prefix(':')?)),
        }
    } else if let Some((h, p)) = authority.split_once(':') {
        (h, Some(p))
    } else {
        (authority.as_str(), None)
    };
    let loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
    let valid_port = port.is_none_or(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    (loopback && valid_port).then(|| (url.to_owned(), "=http"))
}

/// 运行外部请求命令并限制 stdout 读取上限（字节）；提供 `stdin_body` 时在独立线程中写入并
/// 立即关闭 stdin，防止与排空 stdout/stderr 发生管道死锁。
pub(crate) fn run_bounded(
    cmd: &mut Command,
    limit: u64,
    stdin_body: Option<&[u8]>,
) -> io::Result<Output> {
    if stdin_body.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    bounded_output_inner(cmd, limit, stdin_body, &mut None)
}

/// 同时排空两条管道；超过 `limit` 时终止子进程，提供 `on_progress` 时汇报百分比进度（`0..=99`）。
fn bounded_output_with(
    cmd: &mut Command,
    limit: u64,
    on_progress: &mut Option<&mut dyn FnMut(u8)>,
) -> io::Result<Output> {
    bounded_output_inner(cmd, limit, None, on_progress)
}

fn bounded_output_inner(
    cmd: &mut Command,
    limit: u64,
    stdin_body: Option<&[u8]>,
    on_progress: &mut Option<&mut dyn FnMut(u8)>,
) -> io::Result<Output> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let stdin = child.stdin.take();
    let mut stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let mut body = Vec::new();
    let mut last_percent = u8::MAX;
    let (read, diagnostics) = std::thread::scope(|scope| {
        let _writer = stdin_body.zip(stdin).map(|(data, mut pipe)| {
            scope.spawn(move || {
                let _ = pipe.write_all(data);
            })
        });
        let errors = scope.spawn(|| read_diagnostics(stderr));
        let mut buf = [0u8; 32 * 1024];
        let mut read = Ok(());
        loop {
            let remaining = limit.saturating_add(1).saturating_sub(body.len() as u64);
            let want = (remaining as usize).min(buf.len());
            match stdout.read(&mut buf[..want]) {
                Ok(0) => break,
                Ok(n) => {
                    body.extend_from_slice(&buf[..n]);
                    if body.len() as u64 > limit {
                        let _ = child.kill();
                        break;
                    }
                    if let Some(report) = on_progress.as_deref_mut() {
                        let percent =
                            ((body.len() as u64).saturating_mul(100) / limit.max(1)).min(99) as u8;
                        if percent != last_percent {
                            last_percent = percent;
                            report(percent);
                        }
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    let _ = child.kill();
                    read = Err(error);
                    break;
                }
            }
        }
        (read, errors.join().expect("stderr reader"))
    });
    let status = child.wait()?;
    read?;
    Ok(Output {
        status,
        stdout: body,
        stderr: diagnostics?,
    })
}

/// 诊断输出可能包含完整的传输跟踪，只保留末尾的错误信息。
fn read_diagnostics(mut pipe: impl Read) -> io::Result<Vec<u8>> {
    let mut tail = Vec::new();
    const LIMIT: usize = 16 * 1024;
    let mut buf = [0; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => return Ok(tail),
            Ok(n) => {
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > LIMIT {
                    tail.drain(..tail.len() - LIMIT);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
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
    let mut curl = curl_request(headers, timeout, limit);
    let proxied = winc_editor::proxy::configured(&curl);
    let spawned = curl
        .args(["--max-redirs", "0", "--config", "-"])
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
