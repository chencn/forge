//! 与文本一起载入的文件标识不随冲突检测更新。

use super::*;

/// 从磁盘读出的内容。
pub(super) struct Loaded {
    pub(super) text: Content,
    pub(super) encoding: Encoding,
    pub(super) utf16_bom: bool,
    pub(super) line_ending: LineEnding,
    pub(super) mtime: Option<Stamp>,
    pub(super) len: u64,
    pub(super) origin: Option<Arc<charset::EscapeOrigin>>,
    pub(super) source: Option<Source>,
}

/// 本机沿用文档规范路径，远端另存打开时解析出的路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Source {
    remote: Option<Arc<Path>>,
    inode: Option<(u64, u64)>,
}

impl Source {
    /// 按实际移动的路径更新远端来源，符号链接改名不改变其指向的文件。
    pub(super) fn moved(&mut self, from: &Path, to: &Path) {
        if let Some(path) = self
            .remote
            .as_deref()
            .and_then(|p| crate::rebase(p, from, to))
        {
            self.remote = Some(Arc::from(path));
        }
    }

    pub(super) fn opened(opened: &winc_backend::fs::Opened) -> Self {
        Self::new(opened.remote_source().map(Arc::from), &opened.metadata)
    }

    pub(super) fn new(remote: Option<Arc<Path>>, metadata: &winc_backend::fs::Metadata) -> Self {
        Self {
            remote,
            inode: metadata.unix.map(|u| (u.dev, u.ino)),
        }
    }
}

impl Document {
    /// 移入的文档占用原路径时，将仍打开的旧文本保留为未命名文档，避免共用保存和备份路径。
    pub(crate) fn detach_replaced(documents: &mut [Self], from: &Path, to: &Path) {
        let incoming: std::collections::HashSet<_> = documents
            .iter()
            .filter_map(|doc| doc.path.as_deref()?.strip_prefix(from).ok())
            .collect();
        if incoming.is_empty() || from == to {
            return;
        }
        let replaced: Vec<_> = documents
            .iter()
            .enumerate()
            .filter_map(|(index, doc)| {
                let rest = doc.path.as_deref()?.strip_prefix(to).ok()?;
                (incoming.contains(rest) && doc.text_editable()).then_some(index)
            })
            .collect();
        for index in replaced {
            let doc = &mut documents[index];
            doc.untitled_name = Some(doc.name().into_owned());
            doc.path = None;
            doc.opened_path = None;
            doc.source = None;
            doc.disk_mtime = None;
            doc.disk_len = 0;
            doc.deleted_on_disk = false;
            doc.conflict = false;
            doc.editorconfig = FileConfig::default();
            doc.empty_origin = false;
            if doc.was_dirty() {
                doc.history.mark_unsaved();
            }
            doc.clear_plugin_diagnostics();
            doc.move_subscriptions(None);
            doc.plugin_changed();
        }
    }

    /// 文档路径和远端解析出的来源路径分别跟随所在目录的移动。
    pub(crate) fn moved_under(
        &mut self,
        from: &Path,
        to: &Path,
        resolved: Option<&(PathBuf, winc_backend::fs::Metadata)>,
        source_dir: Option<&Path>,
    ) {
        if let Some(source) = &mut self.source {
            if let Some((real, metadata)) = resolved
                && let Some(old) = self.path.as_deref()
                && let Ok(rest) = old.strip_prefix(from)
            {
                if metadata.is_dir() {
                    // 目录内指向外部的符号链接不随所在目录改变真实位置。
                    if let Some(base) = source_dir {
                        source.moved(base, real);
                    }
                } else if rest.as_os_str().is_empty()
                    && source.inode == metadata.unix.map(|u| (u.dev, u.ino))
                {
                    source.remote = Some(Arc::from(real.as_path()));
                }
            } else {
                source.moved(from, to);
            }
        }
        if let Some(path) = self
            .path
            .as_deref()
            .and_then(|p| crate::rebase(p, from, to))
        {
            self.set_path(path);
        }
    }

    /// 返回文本载入或成功写入时对应的路径及可用的设备号和文件号。
    pub fn file_source(&self) -> Option<(&Path, Option<(u64, u64)>)> {
        let source = self.source.as_ref()?;
        Some((
            source.remote.as_deref().or(self.path.as_deref())?,
            source.inode,
        ))
    }
}
