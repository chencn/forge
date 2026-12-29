//! `winc/rejectChanges`：把写入过的文件恢复为基线。

use super::write::{Resolved, changed};
use super::*;

/// 请求失败时的错误码和说明。
type Failure = (i32, String);

impl App {
    /// 只在恢复成功后清除基线，失败由调用方汇总，继续处理余下文件。
    pub(super) fn reject_buffer(
        &mut self,
        plugin: &str,
        key: &PathBuf,
        resolved: Resolved,
    ) -> Result<(), Failure> {
        let Some((saved, text, format)) = self
            .plugins
            .as_ref()
            .and_then(|p| p.code.changes.get(plugin))
            .and_then(|changes| changes.get(key))
            .map(|baseline| {
                (
                    baseline.saved,
                    baseline.text.clone(),
                    baseline.format.clone(),
                )
            })
        else {
            return Ok(());
        };
        if self.has_open_file_page(key)
            || (resolved.path != *key && self.has_open_file_page(&resolved.path))
        {
            return Err(changed());
        }
        if let Some(text) = text {
            self.write_buffer(plugin, resolved, text, None, format.as_ref())?;
        } else {
            let open = self
                .editor
                .documents
                .iter()
                .find(|doc| doc.path.as_ref() == Some(key));
            self.check_target(open)?;
            // 新建的文件换成符号链接后，路径指向另一个文件，不能删除。
            if resolved.version.is_some() && self.editor.document_path(&resolved.path) != *key {
                return Err(changed());
            }
            resolved.check(key, Some(saved), open)?;
            self.remove_created(key, open.map(|doc| doc.id), &resolved)?;
        }
        self.code_changes(plugin)
            .forget(Some(std::slice::from_ref(key)));
        Ok(())
    }

    /// 将文件移到废纸篓后再关闭标签，不能移动时直接删除。文件已不存在时不算失败。
    fn remove_created(
        &mut self,
        key: &Path,
        open: Option<DocumentId>,
        resolved: &Resolved,
    ) -> Result<(), Failure> {
        if self.link.shared.opened_elsewhere(key, self.link.key) {
            let target = shown(key);
            let text = t!("plugin-log-code-open-elsewhere", target = target);
            return Err((super::super::editor::DOCUMENT_CHANGED, text));
        }
        resolved.check_version(key)?;
        let removed = match (self.trash)(&resolved.path) {
            Err(error) if !winc_backend::fs::is_absent(&error) => {
                resolved.check_version(key)?;
                let root = self.editor.root().ok_or_else(host::lost)?;
                let access = winc_backend::fs::FileAccess {
                    root: Some(root),
                    limit: usize::MAX,
                    session: None,
                    deadline: Instant::now() + host::FILE_TIMEOUT,
                    cancelled: &|| false,
                };
                access.remove_file_checked(&resolved.path, resolved.version)
            }
            result => result,
        };
        match removed {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(changed()),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                Err(host::denied())
            }
            Err(error) if !winc_backend::fs::is_absent(&error) => {
                Err(host::io_failure(key, &error))
            }
            _ => {
                if let Some(p) = self.plugins.as_ref() {
                    p.code.writes.changed(key);
                }
                self.clear_session_breakpoints(key);
                if let Some(id) = open {
                    self.close_documents(&[id]);
                }
                Ok(())
            }
        }
    }
}
