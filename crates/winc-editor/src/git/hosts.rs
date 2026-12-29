//! 不运行 `git`，从仓库的配置文件读出远程仓库及其地址中的主机。

use std::path::Path;

use super::{Remote, find_root, git_common_dir};

/// 返回 `dir` 所在仓库的远程地址中的主机，小写，不含用户名、端口与路径，不重复。
///
/// 有 `origin` 时只取它，否则取全部远程。不在仓库中、读不到配置或没有远程时返回空列表。
/// 只读文件，远端的目录经连接读取。
pub fn remote_hosts(dir: &Path) -> Vec<String> {
    let Some(remotes) = configured_remotes(dir) else {
        return Vec::new();
    };
    let origin = remotes.iter().find(|remote| remote.name == "origin");
    let mut hosts = Vec::new();
    for remote in origin.map_or(remotes.as_slice(), std::slice::from_ref) {
        if let Some(host) = remote_host(&remote.url)
            && !hosts.contains(&host)
        {
            hosts.push(host);
        }
    }
    hosts
}

/// 读取 `dir` 所在仓库的公共 Git 目录中的 `config`，返回其中的远程仓库。
///
/// 工作树与子模块的 `.git` 文件指向的目录、附属工作树的 `commondir` 均会跟随。
fn configured_remotes(dir: &Path) -> Option<Vec<Remote>> {
    let common = git_common_dir(&find_root(dir)?)?;
    let text = winc_backend::fs::read_to_string(common.join("config")).ok()?;
    Some(parse_remotes(&text))
}

/// 解析 Git 配置文件中的 `[remote "<名称>"]` 小节，每个远程取第一个 `url`。
///
/// 支持旧写法 `[remote.<名称>]`、行尾 `\` 续行、引号、转义与井号或分号开始的注释，
/// 不展开 `include`。
fn parse_remotes(text: &str) -> Vec<Remote> {
    let mut remotes: Vec<Remote> = Vec::new();
    let mut section: Option<String> = None;
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        let mut line = line.to_owned();
        while line.ends_with('\\') && !line.ends_with("\\\\") {
            line.pop();
            match lines.next() {
                Some(next) => line.push_str(next),
                None => break,
            }
        }
        let mut rest = line.trim_start();
        if let Some(header) = rest.strip_prefix('[') {
            let Some((header, after)) = header.split_once(']') else {
                section = None;
                continue;
            };
            section = remote_section(header);
            rest = after.trim_start();
        }
        let Some(name) = &section else { continue };
        let (key, value) = rest.split_once('=').unwrap_or((rest, ""));
        if !key.trim().eq_ignore_ascii_case("url") {
            continue;
        }
        let url = config_value(value);
        if url.is_empty() || remotes.iter().any(|remote| remote.name == *name) {
            continue;
        }
        remotes.push(Remote {
            name: name.clone(),
            url,
        });
    }
    remotes
}

/// 小节标题为远程仓库时返回远程名称，标题是 `[` 与 `]` 之间的文字。
fn remote_section(header: &str) -> Option<String> {
    let header = header.trim();
    if let Some((section, name)) = header.split_once(char::is_whitespace) {
        let name = name.trim().strip_prefix('"')?.strip_suffix('"')?;
        let name = name.replace("\\\"", "\"").replace("\\\\", "\\");
        return section.eq_ignore_ascii_case("remote").then_some(name);
    }
    let (section, name) = header.split_once('.')?;
    section
        .eq_ignore_ascii_case("remote")
        .then(|| name.to_ascii_lowercase())
}

/// 取出配置项的值：去掉引号与注释，展开转义，去掉首尾空白。
fn config_value(raw: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => break,
            },
            '#' | ';' if !quoted => break,
            c => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// 代码托管平台另设的主机 `host`（经 443 端口提供 SSH，不区分大小写）换成平台的主机，其余不变。
pub(super) fn forge_host(host: &str) -> &str {
    let hosts = [
        ("ssh.github.com", "github.com"),
        ("altssh.gitlab.com", "gitlab.com"),
        ("altssh.bitbucket.org", "bitbucket.org"),
    ];
    let found = hosts.iter().find(|(ssh, _)| host.eq_ignore_ascii_case(ssh));
    found.map_or(host, |(_, forge)| forge)
}

/// 返回远程地址中的主机，小写，不含用户名、端口与路径，平台另设的 SSH 主机换成平台的主机。
///
/// 支持 `scheme://[user[:password]@]host[:port]/path` 与 `[user@]host:path`。`file://` 地址与
/// 本地路径没有主机，返回 `None`。
pub fn remote_host(url: &str) -> Option<String> {
    let url = url.trim();
    let authority = match url.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("file") => return None,
        Some((_, rest)) => rest.split(['/', '?', '#']).next()?,
        None => {
            let (authority, path) = url.split_once(':')?;
            // `:` 之前有路径分隔符时是本地路径，单个字母后接分隔符时是 Windows 的盘符。
            let drive = authority.len() == 1
                && authority.bytes().all(|b| b.is_ascii_alphabetic())
                && path.starts_with(['/', '\\']);
            if authority.contains(['/', '\\']) || drive {
                return None;
            }
            authority
        }
    };
    let host = authority.rsplit('@').next()?;
    let host = match host.strip_prefix('[') {
        Some(inner) => inner.split(']').next()?,
        None => host.split(':').next()?,
    };
    (!host.is_empty()).then(|| forge_host(host).to_ascii_lowercase())
}

/// 返回地址或单独写出的主机中的主机，规则同 [`remote_host`]。
///
/// 不含 `:` 的文字按主机读取，忽略其中的用户名与 `/` 之后的路径。
pub fn address_host(text: &str) -> Option<String> {
    let text = text.trim();
    if text.contains(':') {
        return remote_host(text);
    }
    let authority = text.split('/').next()?;
    let host = authority.rsplit('@').next()?;
    (!host.is_empty()).then(|| forge_host(host).to_ascii_lowercase())
}
