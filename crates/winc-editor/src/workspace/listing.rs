//! 由远端服务进程按工作区的忽略规则列出路径。

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use winc_backend::remote::Exec;
use winc_search::Probe;
use winc_search::host::{self, Listing};

/// 由远端的服务进程查看根目录 `root` 下的各个路径（见 [`winc_search::probe`]），一次往返；任务
/// 被取消、无法启动或连接中断时返回 `None`。
pub(super) fn probe_remote(
    root: &Path,
    paths: &[String],
    layers: Option<usize>,
    cancel: &AtomicBool,
) -> Option<Vec<Probe>> {
    let at = winc_backend::locate(root)?;
    let listing = Listing {
        root: at.path,
        paths: paths.to_vec(),
        layers,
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
    Some(found)
}
