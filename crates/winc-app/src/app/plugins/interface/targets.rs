//! 插件命令的触发目标及其在对话框中的副本。

use std::path::{Path, PathBuf};

use winc_editor::DocumentId;

#[derive(Clone, Copy)]
pub(in crate::app) enum PluginTarget<'a> {
    Active,
    File(&'a Path),
    Folder(&'a Path),
    Tab(DocumentId),
    Multiple(&'a [PathBuf]),
}

/// 独立保存的命令触发目标，在对话框打开期间保留右键点击的对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum OwnedPluginTarget {
    /// 当前活动文档。
    Active,
    /// 文件树中的文件。
    File(PathBuf),
    /// 文件树中的目录。
    Folder(PathBuf),
    /// 标签栏中的文档标签。
    Tab(DocumentId),
    /// 文件树中选中的多项。
    Multiple(Vec<PathBuf>),
}

impl OwnedPluginTarget {
    pub(in crate::app) fn from_target(target: PluginTarget<'_>) -> Self {
        match target {
            PluginTarget::Active => Self::Active,
            PluginTarget::File(path) => Self::File(path.to_path_buf()),
            PluginTarget::Folder(path) => Self::Folder(path.to_path_buf()),
            PluginTarget::Tab(id) => Self::Tab(id),
            PluginTarget::Multiple(paths) => Self::Multiple(paths.to_vec()),
        }
    }

    pub(in crate::app) fn as_target(&self) -> PluginTarget<'_> {
        match self {
            Self::Active => PluginTarget::Active,
            Self::File(path) => PluginTarget::File(path),
            Self::Folder(path) => PluginTarget::Folder(path),
            Self::Tab(id) => PluginTarget::Tab(*id),
            Self::Multiple(paths) => PluginTarget::Multiple(paths),
        }
    }
}
