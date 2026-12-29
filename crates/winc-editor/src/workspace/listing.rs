//! 由远端服务进程按工作区的忽略规则列出路径。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use winc_backend::remote::Exec;
use winc_search::Probe;
use winc_search::host::{self, Listing};

/// 由远端的服务进程查看根目录 `root` 下的各个路径（见 [`winc_search::probe`]），一次往返；任务
/// 被取消、无法启动或连接中断时返回 `None`。
///
/// 返回各个路径的结果和收录的层数。给出 `limit` 时只查看一个目录，文件超过 `limit` 个时由远端
/// 按层截断（见 [`Listing::limit`]），层数由远端定下。
pub(super) fn probe_remote(
    root: &Path,
    paths: &[String],
    layers: Option<usize>,
    limit: Option<usize>,
    cancel: &AtomicBool,
) -> Option<(Vec<Probe>, Option<usize>)> {
    let at = winc_backend::locate(root)?;
    let listing = Listing {
        root: at.path,
        paths: paths.to_vec(),
        layers,
        limit,
        exclude: host::Exclusion::of(root),
    };
    let exec = Exec::this_server().arg(host::FILES).stdin(listing.encode());
    let mut input = std::io::BufReader::new(winc_backend::remote::spawn(root, &exec).ok()?);
    let mut found = Vec::with_capacity(paths.len());
    while found.len() < paths.len() {
        // 放弃读取时远端的进程随之结束。
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        found.push(host::read_probe(&mut input).ok()??);
    }
    let layers = match limit {
        Some(_) => host::read_layers(&mut input).ok()?,
        None => layers,
    };
    Some((found, layers))
}
