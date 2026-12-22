//! macOS 平台：更新检查与 Windows/Linux 共用 Forge 的 `latest.json` 逻辑，但应用包不由
//! 应用自己替换——找到新版本只提醒，用户从 GitHub Releases 下载安装。

use std::path::{Path, PathBuf};

use ed25519_dalek::VerifyingKey;

use super::Item;

/// 不由应用自己更新：恒返回 `None`，分发方式因此是只提醒（`Delivery::Download`）。
pub fn locate() -> Option<PathBuf> {
    None
}

/// macOS 不走应用内下载安装；`locate` 为 `None` 时不会调用到这里。
///
/// # Errors
///
/// 恒返回错误说明。
pub fn prepare(
    _item: &Item,
    _target: &Path,
    _key: &VerifyingKey,
    _progress: &dyn Fn(u8),
) -> Result<PathBuf, String> {
    Err("macOS 更新请从 GitHub Releases 下载".to_owned())
}

/// macOS 不由应用自己安装，没有退出后异步安装的错误日志。
pub fn take_last_error() -> Option<String> {
    None
}

/// 进程退出前不做任何事：新版本由用户手动安装。
pub fn after_exit(_program: &Path, _relaunch: bool) -> bool {
    false
}
