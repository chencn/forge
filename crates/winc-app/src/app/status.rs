//! 状态栏：右侧可点击的项（缩进、行尾、编码、分支、终端开关）和左侧的路径。

use std::collections::HashMap;

use super::*;

pub(super) mod breadcrumb;
pub(crate) mod language_picker;
pub(super) mod motion;
pub(super) mod status_bar;
pub(super) mod words;

pub(crate) use status_bar::install_extension_languages;

/// 状态栏的界面状态：临时消息及其期限、可点击的区域、内容切换的过渡。
#[derive(Default)]
pub struct StatusState {
    /// 状态栏上的临时消息。
    pub(crate) message: Option<String>,
    pub(in crate::app) until: Option<Instant>,
    /// 状态栏右侧各项的过渡状态。
    pub(crate) motion: StatusMotion,
    /// Markdown 文档的字数。
    pub(crate) words: words::Words,
    /// 各目录在项目配置中指定的窗口标识色（`0xRRGGBB`）。
    pub(crate) colors: HashMap<PathBuf, u32>,
    /// 后台为目录菜单读好的目录及其菜单项。
    pub(in crate::app) folders: breadcrumb::Listed,
    /// 等目录读好后要弹出的系统目录菜单。
    #[cfg(target_os = "macos")]
    pub(in crate::app) crumb: Option<breadcrumb::PendingMenu>,
}
