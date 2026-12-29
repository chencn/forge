//! 远端服务进程：连接时按远端主机的系统上传其中一个。
//!
//! 发布的版本在构建时记下各个系统的服务进程（[`MANIFEST`]：系统、字节数和 SHA-256），安装包中
//! 不附带它们。远端缺少当前版本、要求上传时才取出那一个程序：先找安装位置（见
//! [`server_dirs`]，离线安装包和发行版的附加包放在这里），再找本机的缓存，都没有时从更新通道
//! 下载，核对字节数和 SHA-256 后存入缓存。远端主机不需要联网。
//!
//! 没有记下清单的构建（开发时）沿用安装位置中的程序，连接时读出它们的内容。

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use sha2::{Digest, Sha256};
use winc_backend::remote::Program;
use winc_i18n::t;

/// 远端服务程序下载进度回调（百分比 `0..=99`）。
pub(super) type Progress = Arc<dyn Fn(u8) + Send + Sync>;

/// 下载远端服务程序失败时记录的上下文，供界面提供「手动导入…」等恢复操作。
#[derive(Debug, Clone)]
pub(super) struct FailedDownload {
    /// 目标系统与架构（如 `Linux-x86_64`）。
    pub system: String,
    /// 明确的失败原因（已按网络/代理/超时/校验等归类）。
    pub reason: String,
}

/// 构建时记下的各个系统的服务进程：以空白分隔的 `系统:字节数:SHA-256`，SHA-256 为小写十六进制。
/// 由发布流程在构建前给出（`release/common/servers.mjs`）。
const MANIFEST: Option<&str> = option_env!("WINC_REMOTE_SERVERS");

/// 指定服务进程所在目录的环境变量；未设置时在安装位置中查找（见 [`server_dirs`]）。
const SERVER_DIR: &str = "WINC_SERVER_DIR";

/// 服务进程的文件名前缀，其后是它所运行的系统（写法见 [`Program::system`]）。
const SERVER_PREFIX: &str = "winc-server-";

/// 下载一个服务进程最多等待的时间（秒）：程序有 1 到 3 MB。
const DOWNLOAD_TIMEOUT: u64 = 300;

/// 预先下载的系统：远端主机最常见的是它，第一次连接这类主机不必等待下载。
const PREFETCH: &str = "Linux-x86_64";

/// 清单中的一个服务进程。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listed {
    /// 系统和架构，如 `Linux-x86_64`。
    system: String,
    /// 字节数。
    size: u64,
    /// 内容的 SHA-256，小写十六进制。
    sha256: String,
}

impl Listed {
    /// 远端上传目录中的目录名：SHA-256 的前 16 位，不同版本的程序互不覆盖。
    fn digest(&self) -> &str {
        &self.sha256[..16]
    }

    /// `content` 是否就是这个程序。
    fn matches(&self, content: &[u8]) -> bool {
        content.len() as u64 == self.size && sha256(content) == self.sha256
    }

    /// 读出本机文件 `path`，大小或内容不是这个程序时返回 `None`，大小不同的文件不读内容。
    fn load(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        winc_backend::ensure_local(path)?;
        let mut file = winc_backend::fs::open(path, 0)?;
        if file.metadata.len != self.size {
            return Ok(None);
        }
        let mut content = Vec::with_capacity(self.size as usize);
        file.reader()?
            .take(self.size.saturating_add(1))
            .read_to_end(&mut content)?;
        Ok(self.matches(&content).then_some(content))
    }
}

/// 解析清单 `text`（写法见 [`MANIFEST`]）；有一项写错时整个清单无效，返回空。
fn parse_manifest(text: &str) -> Vec<Listed> {
    let entry = |word: &str| {
        let mut parts = word.split(':');
        let (system, size, sha256) = (parts.next()?, parts.next()?, parts.next()?);
        let hex = sha256.len() == 64
            && sha256
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let size = size.parse().ok()?;
        (is_system(system) && hex && parts.next().is_none()).then(|| Listed {
            system: system.to_owned(),
            size,
            sha256: sha256.to_owned(),
        })
    };
    text.split_whitespace()
        .map(entry)
        .collect::<Option<_>>()
        .unwrap_or_default()
}

/// 返回内容 `bytes` 的 SHA-256，小写十六进制。
fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `name` 是否为「系统-架构」的写法（如 `Linux-x86_64`）：目录中名字相近的其他文件不算
/// 服务进程。
pub(super) fn is_system(name: &str) -> bool {
    let word = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    name.split_once('-')
        .is_some_and(|(system, machine)| word(system) && word(machine))
}

/// 返回可能放有服务进程的目录，按查找的顺序。
///
/// 环境变量 [`SERVER_DIR`] 指定时只看它。否则是本程序所在的目录（Windows 的安装目录和便携版、
/// 开发时的构建目录），以及各系统安装包中放置数据文件的位置：macOS 应用包的 `Resources`，
/// Linux 上与 `bin` 并列的 `lib/winc`。
fn server_dirs() -> Vec<PathBuf> {
    if let Some(dir) = std::env::var_os(SERVER_DIR) {
        return vec![PathBuf::from(dir)];
    }
    let program = std::env::current_exe().ok();
    let Some(beside) = program.as_deref().and_then(Path::parent) else {
        return Vec::new();
    };
    let mut dirs = vec![beside.to_path_buf()];
    if let Some(prefix) = beside.parent() {
        if cfg!(target_os = "macos") {
            dirs.push(prefix.join("Resources"));
        } else if cfg!(unix) {
            dirs.push(prefix.join("lib/winc"));
        }
    }
    dirs
}

/// 本机缓存服务进程的目录：缓存目录下的 `servers`，每个版本一个以摘要为名的子目录。
fn cache_root() -> Option<PathBuf> {
    winc_config::files::cache_dir().map(|dir| dir.join("servers"))
}

/// 返回连接时可以上传的各个系统的服务进程，并在需要下载时向 `on_progress` 汇报百分比进度、
/// 失败时将详情写入 `on_failure`。
///
/// 有清单时只用清单中的字节数和摘要，内容在远端要求上传时才取出（见 [`fetch`]）；没有清单时
/// 读出安装位置中的各个程序。
pub(super) fn programs(
    on_progress: Progress,
    on_failure: Arc<Mutex<Option<FailedDownload>>>,
) -> Vec<Program> {
    let listed = parse_manifest(MANIFEST.unwrap_or_default());
    if listed.is_empty() {
        return installed_programs();
    }
    (listed.into_iter())
        .map(|listed| {
            let on_progress = Arc::clone(&on_progress);
            let on_failure = Arc::clone(&on_failure);
            Program {
                system: listed.system.clone(),
                digest: listed.digest().to_owned(),
                size: listed.size,
                fetch: Arc::new(move || fetch(&listed, Some(&on_progress), Some(&on_failure))),
            }
        })
        .collect()
}

/// 读取安装位置中各个系统的服务进程；同一个系统的程序出现在多个目录中时取先找到的。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：服务进程在本程序的安装位置中"
)]
fn installed_programs() -> Vec<Program> {
    let entries = server_dirs()
        .into_iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten();
    let mut programs: Vec<Program> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let system = name.to_str().and_then(|n| n.strip_prefix(SERVER_PREFIX));
        let Some(system) = system.filter(|system| is_system(system)) else {
            continue;
        };
        if programs.iter().any(|known| known.system == system) {
            continue;
        }
        let Ok(content) = std::fs::read(entry.path()) else {
            continue;
        };
        let digest = sha256(&content)[..16].to_owned();
        programs.push(Program::with_content(system.to_owned(), digest, content));
    }
    programs
}

/// 取出清单中的程序 `listed`：依次找安装位置、本机缓存，都没有时下载并存入缓存。
///
/// # Errors
///
/// 下载失败或下载的内容不对时返回给用户看的原因。
fn fetch(
    listed: &Listed,
    on_progress: Option<&Progress>,
    on_failure: Option<&Arc<Mutex<Option<FailedDownload>>>>,
) -> Result<Vec<u8>, String> {
    let name = format!("{SERVER_PREFIX}{}", listed.system);
    let cached = cache_root().map(|root| root.join(listed.digest()).join(&name));
    let places = server_dirs().into_iter().map(|dir| dir.join(&name));
    if let Some(content) = places
        .chain(cached.clone())
        .find_map(|path| read(&path, listed))
    {
        return Ok(content);
    }
    let content = match download(listed, on_progress) {
        Ok(content) => content,
        Err(reason) => {
            let channels = option_env!("WINC_UPDATE_CHANNELS").unwrap_or_default();
            let url = server_url(channels, &listed.system);
            if let Some(slot) = on_failure {
                *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(FailedDownload {
                    system: listed.system.clone(),
                    reason: reason.clone(),
                });
            }
            return Err(offline_hint(listed, &name, &reason, url.as_deref()));
        }
    };
    if let Some(path) = &cached {
        let _ = store(path, &content);
    }
    Ok(content)
}

/// 手动导入用户已下载的远端服务程序 `source`：核对 `system` 对应的字节数与 SHA-256 后写入本机缓存。
///
/// 用户无需自行改名或寻找缓存目录，直接选择从浏览器下载的文件即可。
///
/// # Errors
///
/// 无法读取文件、校验不匹配或写入缓存失败时返回给用户看的说明。
pub(super) fn import_server(system: &str, source: &Path) -> Result<PathBuf, String> {
    let listed = parse_manifest(MANIFEST.unwrap_or_default());
    let Some(entry) = listed.iter().find(|entry| entry.system == system) else {
        return Err(t!("workspace-remote-no-server").to_owned());
    };
    import_listed(entry, source, cache_root().as_deref())
}

/// [`import_server`] 的可测试核心：校验 `source` 是否匹配 `entry` 并写入 `root` 下的缓存路径。
fn import_listed(entry: &Listed, source: &Path, root: Option<&Path>) -> Result<PathBuf, String> {
    let Some(content) = entry.load(source).map_err(|error| {
        t!(
            "workspace-remote-import-read-failed",
            error = error.to_string()
        )
    })?
    else {
        return Err(t!(
            "workspace-remote-import-mismatch",
            system = entry.system.as_str()
        ));
    };
    let name = format!("{SERVER_PREFIX}{}", entry.system);
    let Some(dest) = root.map(|root| root.join(entry.digest()).join(&name)) else {
        return Err(t!(
            "workspace-remote-import-write-failed",
            error = "no cache dir"
        ));
    };
    store(&dest, &content).map_err(|error| {
        t!(
            "workspace-remote-import-write-failed",
            error = error.to_string()
        )
    })?;
    Ok(dest)
}

/// 下载 `listed` 失败（`reason`）时给用户看的说明：给出明确的错误原因、下载地址与可写入的缓存目录。
fn offline_hint(listed: &Listed, name: &str, reason: &str, url: Option<&str>) -> String {
    let Some(url) = url else {
        return reason.to_owned();
    };
    let dir = cache_root()
        .map(|root| root.join(listed.digest()))
        .or_else(|| server_dirs().into_iter().next())
        .unwrap_or_default();
    t!(
        "workspace-remote-server-offline",
        reason = reason,
        url = url,
        name = name,
        dir = dir.display().to_string()
    )
    .to_string()
}

/// 把联网下载失败归类为面向远端服务程序的明确错误原因。
fn describe_failure(failure: &crate::web::Failure) -> String {
    use crate::web::Failure;
    match failure {
        Failure::Proxy => t!("workspace-remote-error-proxy").to_owned(),
        Failure::ProxyAuth => t!("workspace-remote-error-proxy-auth").to_owned(),
        Failure::Timeout => t!("workspace-remote-error-timeout").to_owned(),
        Failure::Network => t!("workspace-remote-error-network").to_owned(),
        Failure::Certificate => t!("workspace-remote-error-certificate").to_owned(),
        Failure::NotFound => t!("workspace-remote-error-not-found").to_owned(),
        Failure::RateLimited => t!("workspace-remote-error-rate-limited").to_owned(),
        Failure::Invalid => t!("workspace-remote-error-checksum").to_owned(),
        Failure::Server | Failure::Other(_) => failure.message(),
    }
}

/// 在后台整理本机缓存的服务进程：删除其他版本的（见 [`prune`]）；`prefetch` 时（SSH 远程模块
/// 打开着）预先取得 [`PREFETCH`] 的程序。没有清单的构建什么也不做。
pub(crate) fn maintain(prefetch: bool) {
    let listed = parse_manifest(MANIFEST.unwrap_or_default());
    let Some(root) = cache_root().filter(|_| !listed.is_empty()) else {
        return;
    };
    std::thread::spawn(move || {
        prune(&root, &listed);
        if let Some(common) = listed.iter().find(|l| prefetch && l.system == PREFETCH) {
            // 下载失败不提示：连接时还会再取。
            let _ = fetch(common, None, None);
        }
    });
}

/// 读出 `path` 处的程序；不存在或不是 `listed` 时返回 `None`。
fn read(path: &Path, listed: &Listed) -> Option<Vec<u8>> {
    listed.load(path).ok().flatten()
}

/// 从更新通道下载 `listed`，核对字节数和 SHA-256；提供 `on_progress` 时实时汇报下载百分比。
///
/// # Errors
///
/// 这个构建没有更新通道、下载失败或内容不对时返回给用户看的原因。
fn download(listed: &Listed, on_progress: Option<&Progress>) -> Result<Vec<u8>, String> {
    let channels = option_env!("WINC_UPDATE_CHANNELS").unwrap_or_default();
    let url =
        server_url(channels, &listed.system).ok_or_else(|| t!("workspace-remote-no-server"))?;
    let result = match on_progress {
        Some(on_progress) => {
            on_progress(0);
            crate::web::fetch_with_progress(&url, DOWNLOAD_TIMEOUT, listed.size, |pct| {
                on_progress(pct);
            })
        }
        None => crate::web::fetch(&url, DOWNLOAD_TIMEOUT, Some(listed.size)),
    };
    let content = result.map_err(|failure| describe_failure(&failure))?;
    if !listed.matches(&content) {
        return Err(describe_failure(&crate::web::Failure::Invalid));
    }
    Ok(content)
}

/// 返回系统 `system` 的服务进程在更新通道中的地址：通道（`channels` 中的第一个，写法见
/// `updates::feeds`）下的 `winc-server-<版本>-<系统>`。没有通道时返回 `None`。
fn server_url(channels: &str, system: &str) -> Option<String> {
    let (_, base) = channels.split_whitespace().next()?.split_once('=')?;
    let base = base.trim_end_matches('/');
    let version = winc_version::VERSION;
    (!base.is_empty()).then(|| format!("{base}/{SERVER_PREFIX}{version}-{system}"))
}

/// 把下载或导入的程序存入缓存 `path`：先写入临时文件再改名，中途失败不留下残缺的程序。
#[allow(clippy::disallowed_methods, reason = "只访问本机：写入本机的缓存")]
fn store(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let Some(dir) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    std::io::Write::write_all(&mut file, content)?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// 删除缓存目录 `root` 中不属于清单 `listed` 的版本目录：更新以后，旧版本的程序不再用到。名字
/// 不是摘要的内容不动。
#[allow(clippy::disallowed_methods, reason = "只访问本机：清理本机的缓存")]
fn prune(root: &Path, listed: &[Listed]) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let digest =
            !name.is_empty() && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        if digest && listed.iter().all(|l| l.digest() != name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests;
