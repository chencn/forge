//! 打开的目录与文件的测试：快速打开、全局搜索、侧栏与文件树、拖放、标签栏、现场的保存与
//! 恢复、目录监视。

use super::*;

mod chosen;
pub(super) mod folders;
#[cfg(unix)]
mod links;
pub(super) mod loading;
mod new_files;
mod panes;
pub(super) mod picker;
mod places;
mod project;
pub(super) mod search;
mod search_dialog;
pub(super) mod selection;
pub(super) mod session;
pub(super) mod tabs;
pub(super) mod tree;
mod tree_drag;
pub(super) mod watch;
