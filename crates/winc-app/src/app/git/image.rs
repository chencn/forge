//! 读取、解码和构造 Git 图片差异。在后台线程调用。

use std::io::{ErrorKind, Read};
use std::path::Path;

use winc_editor::diff_view::{DiffSide, DiffView, ImageDiff, ImageSide};
use winc_editor::git::VersionContent;
use winc_i18n::t;

/// 单个图片版本的读取上限，低于 Git 进程的输出上限。
pub(super) const IMAGE_LIMIT: u64 = 32 << 20;

pub(super) fn from_bytes(bytes: Option<Vec<u8>>) -> VersionContent {
    match bytes {
        Some(bytes) if bytes.len() as u64 > IMAGE_LIMIT => {
            VersionContent::TooLarge(bytes.len() as u64)
        }
        Some(bytes) => VersionContent::Bytes(bytes),
        None => VersionContent::Absent,
    }
}

/// 读取工作区的普通文件。读取过程中长大的文件也受大小限制。
pub(super) fn worktree(path: &Path) -> Result<VersionContent, String> {
    let read = || {
        let metadata = winc_backend::fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(std::io::Error::other(t!("preview-image-not-regular-file")));
        }
        if metadata.len > IMAGE_LIMIT {
            return Ok(VersionContent::TooLarge(metadata.len));
        }
        let mut file = winc_backend::fs::open(path, 0)?;
        let mut bytes = Vec::new();
        file.reader()?
            .take(IMAGE_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        Ok(from_bytes(Some(bytes)))
    };
    match read() {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(VersionContent::Absent),
        result => result.map_err(|e| e.to_string()),
    }
}

/// 两侧分别解码，保留单侧的缺失和错误提示。
pub(super) fn diff(
    path: &Path,
    versions: [Result<VersionContent, String>; 2],
    titles: impl FnOnce([bool; 2]) -> [String; 2],
) -> DiffView {
    let name = winc_editor::display_name(path);
    let language = winc_syntax::detect(&name);
    let present = versions
        .each_ref()
        .map(|side| !matches!(side, Ok(VersionContent::Absent)));
    let [old, new] = titles(present);
    let side = |title: String, present: bool| {
        DiffSide::new(title, "", None, language).with_missing(!present)
    };
    let mut view = DiffView::new(side(old, present[0]), side(new, present[1]));
    let same = match &versions {
        [
            Ok(VersionContent::Bytes(old)),
            Ok(VersionContent::Bytes(new)),
        ] => old == new,
        [Ok(VersionContent::Absent), Ok(VersionContent::Absent)] => true,
        _ => false,
    };
    let sides = versions.map(|version| match version {
        Ok(VersionContent::Absent) => ImageSide::Missing,
        Ok(VersionContent::TooLarge(_)) => {
            ImageSide::Unavailable(t!("git-diff-too-large", name = &*name))
        }
        Ok(VersionContent::Bytes(bytes)) => match winc_preview::image::load_bytes(&bytes) {
            Ok(picture) => ImageSide::Picture(picture),
            Err(error) => ImageSide::Unavailable(error),
        },
        Err(error) => ImageSide::Unavailable(t!("git-image-diff-read-failed", error = error)),
    });
    view.image = Some(Box::new(ImageDiff {
        sides,
        same,
        fit: true,
    }));
    view
}
