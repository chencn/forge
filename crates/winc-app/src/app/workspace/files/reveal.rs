//! 标签所代表的文件，以及它能否在系统文件管理器中显示。

use super::*;

impl App {
    /// 文件命令所指的路径。两个文件比较时取右侧，合并差异取当前文件段，文件页面取所示的文件。
    /// 历史和已删除的文件也可以有路径。
    pub(in crate::app) fn document_file_target(&self, id: DocumentId) -> Option<&Path> {
        let doc = self.editor.document(id)?;
        if let Some(view) = doc.diff.as_deref() {
            return match &view.file_pair {
                Some(pair) => Some(&pair.paths[winc_editor::diff_view::RIGHT]),
                None => view.file_path(),
            };
        }
        doc.path
            .as_deref()
            .or_else(|| self.combined_current_path(id))
            .or_else(|| self.plugin_page_file(id))
    }

    /// 标签在文件管理器中的目标：普通文档沿用其路径，差异的目标须有实际存在的本机文件。
    pub(in crate::app) fn document_reveal_path(&self, id: DocumentId) -> Option<&Path> {
        if let Some(path) = self.editor.document(id)?.path.as_deref() {
            return Some(path);
        }
        self.document_file_target(id)
            .filter(|path| self.can_reveal_file(path))
    }

    /// 差异对应的文件或链接在本机文件管理器中可选中。
    pub(in crate::app) fn can_reveal_file(&self, path: &Path) -> bool {
        self.local_entry_type(path)
            .is_some_and(|kind| kind.is_file() || kind.is_symlink())
    }

    /// 文件管理器能定位的本机条目类型。读取链接本身，远端路径只查其本地挂载。
    pub(in crate::app) fn local_entry_type(&self, path: &Path) -> Option<winc_backend::fs::Kind> {
        let mount;
        let local = if winc_backend::is_remote(path) {
            mount = self.local_folder(path)?;
            winc_backend::ensure_local(&mount).ok()?;
            mount.as_path()
        } else {
            path
        };
        winc_backend::fs::symlink_metadata(local)
            .ok()
            .map(|metadata| metadata.kind)
    }

    /// 在系统文件管理器中显示 `path`；失败时提示原因。
    ///
    /// 远端的文件在挂载到本机的目录之内时（配置项 `remote.localFolders`）显示本机上的那一份；
    /// 没有挂载时说明可以怎样设置。
    pub(in crate::app) fn reveal_in_file_manager(&mut self, path: &Path) {
        let Some(path) = self.local_copy(path, t!("workspace-remote-reveal-unmapped")) else {
            return;
        };
        if let Err(e) = system::reveal_in_file_manager(&path) {
            self.notify(
                NoticeKind::Error,
                t!(
                    "workspace-reveal-failed",
                    action = system::reveal_label(),
                    error = e.to_string()
                ),
            );
        }
    }
}
