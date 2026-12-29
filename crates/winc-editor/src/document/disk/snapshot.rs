//! 从已经核对的文件快照构建文档，不按路径重新读取文本。

use super::*;

/// 按文件类型选择预览或文本，预览只取修改时间。
pub(super) fn content(
    path: &Path,
    as_text: bool,
    mtime: impl FnOnce() -> Option<Stamp>,
    load: impl FnOnce() -> Result<Loaded, OpenError>,
) -> OpenedContent {
    if !as_text && winc_preview::image::is_image(path) {
        OpenedContent::Image(mtime())
    } else if !as_text && winc_preview::table::is_workbook(path) {
        OpenedContent::Workbook(mtime())
    } else if !as_text && winc_preview::table::is_sqlite(path) {
        OpenedContent::Sqlite(mtime())
    } else if !as_text && winc_preview::docx::is_docx(path) {
        OpenedContent::Docx(mtime())
    } else if !as_text && winc_preview::pptx::is_pptx(path) {
        OpenedContent::Pptx(mtime())
    } else if !as_text && winc_preview::epub::is_epub(path) {
        OpenedContent::Epub(mtime())
    } else if !as_text && winc_preview::pdf::is_pdf(path) {
        OpenedContent::Pdf(mtime())
    } else {
        OpenedContent::Text(load())
    }
}

impl Document {
    /// 返回上次读写时的修改时间和字节数，用于识别磁盘版本变化。
    pub fn disk_stamp(&self) -> (Option<Stamp>, u64) {
        (self.disk_mtime, self.disk_len)
    }
}

impl Opened {
    /// 在工作线程上解码完整的文件快照，保留读取时的磁盘版本。
    pub fn from_snapshot(
        path: &Path,
        bytes: &[u8],
        metadata: Metadata,
        access: &winc_backend::fs::FileAccess<'_>,
    ) -> Self {
        let mtime = metadata.modified;
        let len = metadata.len;
        let content = match content(
            path,
            false,
            || mtime,
            || {
                if looks_binary(&bytes[..bytes.len().min(BINARY_SNIFF)]) {
                    return Err(OpenError::Binary(len));
                }
                let decoded = charset::decode(bytes);
                let rope = Rope::from_str(&decoded.text);
                let loaded = Loaded {
                    source: Some(loaded::Source::new(
                        winc_backend::is_remote(path).then(|| Arc::from(path)),
                        &metadata,
                    )),
                    line_ending: LineEnding::detect(&rope),
                    text: Content::Rope(rope),
                    encoding: decoded.encoding,
                    utf16_bom: charset::utf16_bom(bytes),
                    mtime,
                    len,
                    origin: None,
                };
                Ok(unicode_escapes(loaded, path, Encoding::Utf8))
            },
        ) {
            OpenedContent::Text(Err(OpenError::Binary(size))) => {
                OpenedContent::Binary { size, mtime }
            }
            content => content,
        };
        Self {
            content,
            config: editorconfig::scoped(path, access),
        }
    }
}
