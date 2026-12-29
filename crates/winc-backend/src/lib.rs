//! 文件系统的访问入口：区分本机路径与远端主机上的路径。
//!
//! 远端主机上的文件用虚拟路径表示（见 [`virtual_path`]），与本机路径共用 `Path` 类型，上层
//! 代码不区分两者。虚拟路径只在本 crate 的边界换算为连接目标和远端路径（见 [`locate`]），
//! 不对应本机上的任何文件；只能访问本机文件的操作用 [`ensure_local`] 拒绝虚拟路径。
//!
//! 文件操作在 [`fs`] 中，上层代码经它访问文件，不直接调用 `std::fs`。

mod escape;
pub mod fs;
pub mod host_path;
pub mod local;
mod path;
#[cfg(unix)]
pub mod process;
pub mod remote;
mod target;
#[cfg(any(test, feature = "test-support"))]
pub mod testing;

pub use path::{
    Location, carry_name, display, ensure_local, host_text, is_remote, join, locate, names_host,
    native_lossy, relative_lossy, resolve, virtual_path,
};
pub use target::Target;
