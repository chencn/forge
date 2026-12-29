//! 服务器在远端主机上运行时的文件监视：由调用方在那台主机上监视目录、查询文件是否存在。
//!
//! 这里的路径按连接协议的写法，与客户端所在的系统无关：以 `/` 开头、以 `/` 分隔，Windows 主机上
//! 盘符作为第一段（`/C:/work`）。文件 URI 中的路径也是这种写法。

use std::fmt::Debug;
use std::io;
use std::path::{Path, PathBuf};

/// 远端主机上的监视报告的一项内容。
#[derive(Debug)]
pub enum RemoteChange {
    /// 开始监视，此后的变化都会报告。
    Started,
    /// 路径发生变化。
    Path {
        /// 发生变化的路径，对应的文件可能已被删除。
        path: PathBuf,
        /// 是否新建或改名到这里。
        arrived: bool,
    },
    /// 部分变化没有报告：通知丢失、监视出错或意外结束。
    Lost,
}

/// 接收监视报告的回调，监视结束后释放。
pub type RemoteReport = Box<dyn FnMut(RemoteChange) + Send>;

/// 服务器所在远端主机上的文件。各方法都在后台线程上调用，可以等待应答。
pub trait RemoteFiles: Debug + Send + Sync {
    /// 是否为 Windows 主机：路径不区分大小写，模式中可以用 `\` 分隔。
    fn windows(&self) -> bool;

    /// 开始监视目录 `dir`，`recursive` 为真时连同子目录。变化在后台线程上交给 `report`。
    ///
    /// 返回时不一定已经开始监视，以 [`RemoteChange::Started`] 为准。释放返回值时停止监视。
    ///
    /// # Errors
    ///
    /// 无法在那台主机上启动监视时返回错误。
    fn watch(
        &self,
        dir: &Path,
        recursive: bool,
        report: RemoteReport,
    ) -> io::Result<Box<dyn RemoteWatch>>;

    /// 逐个返回 `paths` 是否存在，不跟随符号链接，无法确定时为真。
    fn exist(&self, paths: &[&Path]) -> Vec<bool>;
}

/// 远端主机上的一项监视，释放时停止。
pub trait RemoteWatch: Send {
    /// 是否正在监视。
    fn live(&self) -> bool;
}

/// 服务器所在的主机是否为 Windows，`remote` 为 `None` 时是本机。
pub(super) fn windows(remote: Option<&dyn RemoteFiles>) -> bool {
    remote.map_or(cfg!(windows), RemoteFiles::windows)
}

/// 返回服务器给出的文件 URI 对应的路径，无法换算时返回 `None`。
pub(super) fn path(remote: Option<&dyn RemoteFiles>, uri: &str) -> Option<PathBuf> {
    if remote.is_none() {
        return crate::file_path(uri);
    }
    let bytes = crate::uri_path(uri)?;
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

/// 返回路径 `path` 的文件 URI，与 [`path`] 互逆。
pub(super) fn uri(remote: Option<&dyn RemoteFiles>, path: &Path) -> Option<String> {
    match remote {
        None => crate::file_uri(path),
        Some(_) => crate::path_uri(path.as_os_str().as_encoded_bytes()),
    }
}
