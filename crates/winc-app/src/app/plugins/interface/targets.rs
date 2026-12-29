//! 插件命令的触发目标及其在对话框中的副本。

use std::path::{Path, PathBuf};

use winc_config::plugin::ContextVariable;
use winc_editor::DocumentId;

use super::GitMenuTarget;

#[derive(Clone, Copy)]
pub(in crate::app) enum PluginTarget<'a> {
    Active,
    File(&'a Path),
    Folder(&'a Path),
    Tab(DocumentId),
    Multiple(&'a [PathBuf]),
    /// Git 视图菜单所指的对象。
    Git(&'a GitMenuTarget),
    /// 快速打开面板的来源中的一项，其余与打开面板时的当前文档相同。
    Picked(&'a PickedItem),
}

/// 在快速打开面板的来源中选中的一项。运行列出命令时只有查询文字。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct PickedItem {
    /// 来源前缀之后的输入。
    pub(in crate::app) query: String,
    /// 命令给出的值。
    pub(in crate::app) value: String,
    /// 显示的文字。
    pub(in crate::app) label: String,
    /// 显示的说明。
    pub(in crate::app) detail: String,
    /// 打开面板时的当前文档。
    pub(in crate::app) doc: Option<DocumentId>,
}

impl PickedItem {
    /// 打开面板时的当前文档。
    pub(in crate::app) fn document(&self) -> PluginTarget<'static> {
        self.doc.map_or(PluginTarget::Active, PluginTarget::Tab)
    }

    /// 返回 `picker:` 变量 `variable` 的值，其他变量返回 `None`。
    pub(in crate::app) fn text(&self, variable: ContextVariable) -> Option<&str> {
        match variable {
            ContextVariable::PickerQuery => Some(&self.query),
            ContextVariable::PickerValue => Some(&self.value),
            ContextVariable::PickerLabel => Some(&self.label),
            ContextVariable::PickerDetail => Some(&self.detail),
            _ => None,
        }
    }
}

impl PluginTarget<'_> {
    /// 目标所指的文档标签。
    pub(in crate::app) fn tab(self) -> Option<DocumentId> {
        match self {
            Self::Tab(id) => Some(id),
            Self::Picked(item) => item.doc,
            _ => None,
        }
    }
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
    /// Git 视图菜单所指的对象。
    Git(GitMenuTarget),
    /// 快速打开面板的来源中的一项。
    Picked(PickedItem),
}

impl OwnedPluginTarget {
    pub(in crate::app) fn from_target(target: PluginTarget<'_>) -> Self {
        match target {
            PluginTarget::Active => Self::Active,
            PluginTarget::File(path) => Self::File(path.to_path_buf()),
            PluginTarget::Folder(path) => Self::Folder(path.to_path_buf()),
            PluginTarget::Tab(id) => Self::Tab(id),
            PluginTarget::Multiple(paths) => Self::Multiple(paths.to_vec()),
            PluginTarget::Git(git) => Self::Git(git.clone()),
            PluginTarget::Picked(item) => Self::Picked(item.clone()),
        }
    }

    pub(in crate::app) fn as_target(&self) -> PluginTarget<'_> {
        match self {
            Self::Active => PluginTarget::Active,
            Self::File(path) => PluginTarget::File(path),
            Self::Folder(path) => PluginTarget::Folder(path),
            Self::Tab(id) => PluginTarget::Tab(*id),
            Self::Multiple(paths) => PluginTarget::Multiple(paths),
            Self::Git(git) => PluginTarget::Git(git),
            Self::Picked(item) => PluginTarget::Picked(item),
        }
    }
}
