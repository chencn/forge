//! 插件写入过的文件的基线：首次写入前的文字，或文件原本不存在。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use winc_editor::{Document, DocumentId};

/// 上一次成功写入的版本。只保留摘要，避免每个文件再持有一份全文。
#[derive(Debug, Clone, Copy)]
pub(super) struct Saved {
    doc: DocumentId,
    revision: u64,
    pub(super) encoding: winc_editor::Encoding,
    text_digest: [u8; 32],
    pub(super) digest: [u8; 32],
}

fn digest_text(rope: &ropey::Rope) -> [u8; 32] {
    let mut hash = Sha256::new();
    for chunk in rope.chunks() {
        hash.update(chunk.as_bytes());
    }
    hash.finalize().into()
}

impl Saved {
    pub(super) fn new(doc: &Document, text_digest: [u8; 32], digest: [u8; 32]) -> Self {
        Self {
            doc: doc.id,
            revision: doc.revision,
            encoding: doc.encoding,
            text_digest,
            digest,
        }
    }

    pub(super) fn matches(self, version: (DocumentId, u64), text: &ropey::Rope) -> bool {
        (self.doc, self.revision) == version || digest_text(text) == self.text_digest
    }
}

/// 同时记录的文件数的上限。
pub(super) const MAX_FILES: usize = 1024;
/// 各基线的文字与转义原貌合计的字节数上限（128 MiB）。
pub(super) const MAX_BYTES: usize = 128 << 20;

/// 一个文件的基线。
#[derive(Debug)]
pub(super) struct Baseline {
    /// 文档路径。
    pub(super) path: PathBuf,
    /// 首次写入前的文字，文件原本不存在时为 `None`。
    pub(super) text: Option<Arc<String>>,
    /// 首次写入前的编码、换行风格和 Unicode 转义原貌。
    pub(super) format: Option<winc_editor::SaveFormat>,
    pub(super) saved: Saved,
}

/// 一个插件在本窗口中写入过、尚未保留或撤销的文件，按首次写入的先后排列。
#[derive(Debug, Default)]
pub(in crate::app::plugins::code) struct Changes {
    files: Vec<Baseline>,
    bytes: usize,
}

impl Changes {
    /// 文件 `path` 的基线。
    pub(super) fn get(&self, path: &Path) -> Option<&Baseline> {
        self.files.iter().find(|baseline| baseline.path == path)
    }

    /// 全部基线。
    pub(super) fn all(&self) -> &[Baseline] {
        &self.files
    }

    fn cost(text: Option<&String>, format: Option<&winc_editor::SaveFormat>) -> usize {
        text.map_or(0, String::capacity) + format.map_or(0, winc_editor::SaveFormat::retained_bytes)
    }

    /// 首次写入前也要检查单个文件的恢复成本。
    pub(super) fn fits(
        &self,
        text: Option<&String>,
        format: Option<&winc_editor::SaveFormat>,
    ) -> bool {
        self.files.len() < MAX_FILES && self.bytes + Self::cost(text, format) <= MAX_BYTES
    }

    /// 记录文件 `path` 的基线，已有时保留原来的。
    pub(super) fn record(
        &mut self,
        path: &Path,
        text: Option<String>,
        format: Option<winc_editor::SaveFormat>,
        saved: Saved,
    ) {
        if let Some(baseline) = self.files.iter_mut().find(|b| b.path == path) {
            baseline.saved = saved;
            return;
        }
        self.bytes += Self::cost(text.as_ref(), format.as_ref());
        self.files.push(Baseline {
            path: path.to_owned(),
            text: text.map(Arc::new),
            format,
            saved,
        });
    }

    /// 去掉 `paths` 中各文件的基线，`paths` 为 `None` 时去掉全部。
    pub(super) fn forget(&mut self, paths: Option<&[PathBuf]>) {
        self.files
            .retain(|baseline| paths.is_some_and(|paths| !paths.contains(&baseline.path)));
        self.bytes = (self.files.iter())
            .map(|b| Self::cost(b.text.as_deref(), b.format.as_ref()))
            .sum();
    }
}
