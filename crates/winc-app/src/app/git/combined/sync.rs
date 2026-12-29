//! 合并差异各段跟随编辑器和远端文件的修改。

use super::*;
use crate::app::git::diffs::may_share_name;
use winc_editor::diff_view::ImageSide;

/// 比较结果 `view` 的两侧是否都已读到。连接中断时读取可能失败，图片的一侧单独记下失败的原因。
pub(super) fn read_fully(view: &Result<DiffView, String>) -> bool {
    view.as_ref().is_ok_and(|view| {
        let sides = view.image.as_ref().map(|image| &image.sides);
        !sides.is_some_and(|sides| sides.iter().any(|s| matches!(s, ImageSide::Unavailable(_))))
    })
}

impl App {
    /// 右侧跟着的编辑器文档有了新版本、需要重新比较的段（见 `App::sync_diff_source`）：每帧
    /// 只换进这些段，不逐段换进换出。
    pub(super) fn combined_out_of_sync(&self) -> Vec<usize> {
        let Some(tab) = self.combined_tab() else {
            return Vec::new();
        };
        // 每帧对每一段查找：开销不随打开的文档数增加。
        let mut revisions = HashMap::new();
        for doc in &self.editor.documents {
            if let Some(path) = &doc.path {
                revisions.entry(path.as_os_str()).or_insert(doc.revision);
            }
        }
        if revisions.is_empty() {
            return Vec::new();
        }
        (tab.sections.iter().enumerate())
            .filter_map(|(i, section)| {
                let Body::Ready(view) = &section.body else {
                    return None;
                };
                let now = *revisions.get(view.new.path.as_ref()?.as_os_str())?;
                (view.source != Some(now)).then_some(i)
            })
            .collect()
    }

    /// 文档 `doc`（路径为 `path`）关闭后，右侧跟随它的各段不再对应编辑器中的版本。返回是否有段
    /// 需要重新比较：显示的不是磁盘上的内容，或者正在进行的比较可能用了编辑器中的内容。
    pub(in crate::app) fn leave_closed_sections(
        &mut self,
        doc: &winc_editor::Document,
        path: &Path,
    ) -> bool {
        let tab = self.git.combined.as_mut();
        let Some(tab) = tab.filter(|tab| tab.source == Source::Changes) else {
            return false;
        };
        let mut found = false;
        for section in &mut tab.sections {
            let stale = match &mut section.body {
                Body::Ready(view) if view.new.path.as_deref() == Some(path) => {
                    crate::app::diff::leave_closed(view, doc)
                }
                _ => false,
            };
            if stale || section.running && may_share_name(&section.path, path) {
                section.stale = true;
                found = true;
            }
        }
        found
    }

    /// 在后台一次取回 `sections`（段的编号和远端文件的路径）中各文件的大小和修改时间，由
    /// [`Self::remote_sections_checked`] 与上次比较时的核对。
    pub(super) fn check_remote_sections(&mut self, sections: Vec<(u32, PathBuf)>) {
        let Some(tab) = self.combined_tab().filter(|_| !sections.is_empty()) else {
            return;
        };
        let sender = tab.results.0.clone();
        self.spawn_then(UserEvent::GitCombined, move || {
            let (ids, paths): (Vec<_>, Vec<_>) = sections.into_iter().unzip();
            let found = winc_backend::fs::symlink_metadata_many(&paths).into_iter();
            let stamps = found.map(|meta| meta.ok().map(stamp_of));
            let _ = sender.send(Arrival::Checked(ids.into_iter().zip(stamps).collect()));
        });
    }

    /// 重新比较大小或修改时间与上次比较时不同的段。此时比较的是编辑器中内容的段不受影响。
    pub(super) fn remote_sections_checked(&mut self, stamps: Vec<(u32, Option<FileStamp>)>) {
        if stamps.is_empty() {
            return;
        }
        let Some(tab) = self.git.combined.as_mut() else {
            return;
        };
        let checked: std::collections::HashMap<u32, Option<FileStamp>> =
            stamps.into_iter().collect();
        for section in &mut tab.sections {
            if section.revision.is_none()
                && let Some(&stamp) = checked.get(&section.id)
            {
                section.stale |= stamp.is_none() || section.stamp != stamp;
            }
        }
        self.pump_combined();
    }
}
