//! 复制图片：把图片的像素写入系统剪贴板，可以粘贴到其他程序中。
//!
//! 读取、解码和写入在后台线程进行，完成后通知界面。位图复制原图的全部像素，预览中缩小过的图
//! 重新读取原文件；SVG 按声明的大小绘制。远端主机上的文件经连接读取，与本机的文件相同。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use winc_i18n::t;
use winc_preview::image::{self, Picture, Pixels, Source};
use winc_preview::svg::{self, Drawing};

use super::system_glyphs;
use crate::app::editor::clipboard::ImageWrite;
use crate::app::{App, NoticeKind, UserEvent};

/// 后台完成的一次复制：凭据发出时剪贴板的写入次数，以及写入的结果或失败的原因。
pub(crate) type Copied = (u64, Result<ImageWrite, String>);

/// 要复制的图片。
enum Origin {
    /// 预览中正在显示的图片，以及图片所在的文件（预览缩小过时重新读取）。
    Shown(Arc<Picture>, Option<PathBuf>),
    /// 图片文件：位图或 SVG。
    File(PathBuf),
    /// 插件页面上的图片字节及 SVG 着色前景色。
    Blob(crate::app::plugins::pages::Blob, [u8; 4]),
}

/// 是否为可以复制图片的文件：位图或 SVG（按扩展名判断）。
pub(crate) fn is_picture_file(path: &Path) -> bool {
    image::is_image(path) || image::is_svg(path)
}

impl App {
    /// 右键是否点在当前标签显示图片的区域中（整个预览区域，不限于图片本身）。
    pub(in crate::app) fn picture_context_target(&self, x: f32, y: f32) -> bool {
        self.shown_picture()
            .is_some_and(|(_, area)| area.contains(x, y))
    }

    /// 复制预览中正在显示的图片（右键菜单「复制图片」）；没有显示图片时什么也不做。
    pub(in crate::app) fn copy_shown_picture(&mut self) {
        let Some((picture, _)) = self.shown_picture() else {
            return;
        };
        let picture = Arc::clone(picture);
        let path = self.editor.active().and_then(|doc| doc.path.clone());
        self.copy_image(Origin::Shown(picture, path));
    }

    /// 复制图片文件 `path`（位图或 SVG，本机或远端主机上的文件）。
    pub(in crate::app) fn copy_image_file(&mut self, path: PathBuf) {
        self.copy_image(Origin::File(path));
    }

    /// 复制插件页面 `doc` 中的图片 `source`（位图原分辨率或 SVG 绘制结果）。
    pub(in crate::app) fn copy_page_image(
        &mut self,
        doc: winc_editor::DocumentId,
        source: &crate::app::plugins::pages::MediaSource,
    ) {
        let Some(blob) = self.page_image_blob(doc, source) else {
            return;
        };
        let c = self.palette.text;
        let tint = [c.r, c.g, c.b, c.a].map(|v| (v * 255.0).round() as u8);
        self.copy_image(Origin::Blob(blob, tint));
    }

    /// 在后台线程取出 `origin` 的像素并写入剪贴板，完成后由 [`Self::poll_copied_images`] 收下。
    fn copy_image(&mut self, origin: Origin) {
        let ticket = self.clipboard.image_ticket();
        let at = ticket.at();
        let (sender, proxy) = (
            self.preview.images.copied_sender.clone(),
            self.link.proxy.clone(),
        );
        winc_editor::background::spawn(move || {
            let result = pixels_of(origin).map(|pixels| ticket.write(pixels));
            if sender.send((at, result)).is_ok()
                && let Some(proxy) = proxy
            {
                let _ = proxy.send_event(UserEvent::ImageReady);
            }
        });
    }

    /// 收下后台完成的复制。
    pub(crate) fn poll_copied_images(&mut self) {
        while let Ok(copied) = self.preview.images.copied.try_recv() {
            self.accept_copied(copied);
        }
    }

    /// 处理一次复制的结果：写入成功时提示，失败时说明原因；剪贴板已被更新的内容替换时不提示。
    pub(super) fn accept_copied(&mut self, (at, result): Copied) {
        let written = match result {
            // 凭据发出之后又有写入：剪贴板与提示都以较新的写入为准，本次的结果不再处理。
            _ if !self.clipboard.is_current(at) => return,
            Ok(ImageWrite::Written) => {
                self.clipboard.image_written();
                true
            }
            Ok(ImageWrite::Png(png)) => self.clipboard.set_png(png, at),
            Ok(ImageWrite::Stale) => return,
            Ok(ImageWrite::Failed) => false,
            Err(error) => {
                let message = t!("editor-copy-image-failed", error = error);
                return self.notify(NoticeKind::Error, message);
            }
        };
        if !written {
            return self.notify(NoticeKind::Error, t!("editor-paste-clipboard-unavailable"));
        }
        // 剪贴板中已是图片：之前复制或剪切的文件不再粘贴到文件树。
        *self.link.shared.remote_copy.borrow_mut() = None;
        self.link.shared.cut_files.borrow_mut().clear();
        self.flash(t!("editor-copied-image"));
    }
}

/// 取出 `origin` 的全部像素；应在后台线程调用，耗时与图片大小成正比。
fn pixels_of(origin: Origin) -> Result<Pixels, String> {
    match origin {
        Origin::Shown(picture, path) => match &picture.source {
            // 预览缩小过的图重新读取原文件，取得全部像素。
            Source::Raster(pixels) => match path {
                Some(path) if (pixels.width, pixels.height) != (picture.width, picture.height) => {
                    image::load_full(&path)
                }
                _ => Ok(pixels.clone()),
            },
            Source::Vector(drawing) => Ok(render(drawing)),
        },
        Origin::File(path) if image::is_svg(&path) => {
            let drawing = read_svg(&path)?;
            Ok(render(&drawing))
        }
        Origin::File(path) => image::load_full(&path),
        Origin::Blob(blob, tint) if blob.mime == "image/svg+xml" => {
            let text = std::str::from_utf8(&blob.bytes).map_err(|e| e.to_string())?;
            let picture = svg::load_tinted(text, None, Some(system_glyphs()), tint)?;
            match &picture.source {
                Source::Vector(drawing) => Ok(render(drawing)),
                Source::Raster(pixels) => Ok(pixels.clone()),
            }
        }
        Origin::Blob(blob, _) => {
            let picture =
                image::load_bytes_within(&blob.bytes, crate::app::plugins::pages::MAX_PIXELS)?;
            match &picture.source {
                Source::Raster(pixels) => Ok(pixels.clone()),
                Source::Vector(drawing) => Ok(render(drawing)),
            }
        }
    }
}

/// 读取并解析 SVG 文件 `path`。
///
/// 超过 [`LARGE_FILE`](winc_editor::LARGE_FILE) 时不读取：解析和绘制的耗时与内存随文件增大。
fn read_svg(path: &Path) -> Result<Drawing, String> {
    let metadata = winc_backend::fs::metadata(path).map_err(|e| e.to_string())?;
    if !metadata.is_file() {
        return Err(t!("preview-image-not-regular-file").to_owned());
    }
    if metadata.len > winc_editor::LARGE_FILE {
        return Err(t!("preview-image-too-large").to_owned());
    }
    let bytes = winc_backend::fs::read(path).map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    Drawing::parse(&text, path.parent(), Some(system_glyphs()))
}

/// 按声明的大小绘制 SVG；长边超过 [`svg::MAX_EDGE`] 时按比例缩小到该长度。
fn render(drawing: &Drawing) -> Pixels {
    let (width, height) = (drawing.width.max(1.0), drawing.height.max(1.0));
    let scale = (svg::MAX_EDGE as f32 / width.max(height)).min(1.0);
    let size = |edge: f32| ((edge * scale).round() as u32).max(1);
    drawing.render(size(width), size(height))
}
