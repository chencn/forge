//! 页面输入框和容器接收的图片与文件：粘贴的图片、放到页面上的文件。

use crate::field::{DeferredEdit, FieldValue};
use std::io::Read;
use std::path::{Path, PathBuf};

use super::super::code::user_files::{self, MAX_PASTED};
use super::super::pages::MAX_IMAGE;
use super::*;
use crate::app::editor::clipboard::ClipImage;

/// 限制位图编码时的像素缓冲区大小。
const MAX_PASTED_PIXELS: usize = 8_000_000;

/// 在后台处理的同一次粘贴。没有可用图片时才使用操作发生时的文字和选区。
#[derive(Default)]
pub(in crate::app::plugins) struct Paste {
    images: Vec<(&'static str, Vec<u8>)>,
    large: bool,
}

pub(in crate::app::plugins) enum Content {
    Paste(Paste),
    Drop(Vec<PathBuf>),
}

impl App {
    pub(in crate::app::plugins) fn begin_page_paste(
        &mut self,
        doc: DocumentId,
        id: &str,
        text: &str,
    ) -> Option<DeferredEdit> {
        if self.keyboard_page() != Some(doc) || !self.ime.field_preedit.is_empty() {
            return None;
        }
        let input = self.focused_page_field()?;
        if input.id != id || input.language.is_some() {
            return None;
        }
        input.field.begin_deferred_edit(text)
    }

    /// 任务已经从队列移除，继续提交时不再等待后来发起的粘贴。
    pub(in crate::app::plugins) fn finish_page_files(
        &mut self,
        doc: DocumentId,
        id: &str,
        content: Content,
        position: Option<DeferredEdit>,
        mut deliver: impl FnMut(&mut Self, PageEvent),
    ) -> Option<FieldValue> {
        match content {
            Content::Drop(paths) => {
                if !paths.is_empty() {
                    deliver(
                        self,
                        PageEvent::Drop {
                            id: id.to_owned(),
                            paths,
                        },
                    );
                }
            }
            Content::Paste(paste) => {
                if paste.large {
                    self.notify(NoticeKind::Warning, t!("plugin-page-image-too-large"));
                }
                if let Some(edit) = position {
                    let apply = !paste.large && paste.images.is_empty();
                    if let Some(value) = self.finish_paste(doc, id, edit, apply) {
                        return Some(value);
                    }
                }
                for (mime, data) in paste.images {
                    deliver(
                        self,
                        PageEvent::Paste {
                            id: id.to_owned(),
                            mime,
                            data: Arc::new(data),
                        },
                    );
                }
            }
        }
        None
    }

    fn finish_paste(
        &mut self,
        doc: DocumentId,
        id: &str,
        edit: DeferredEdit,
        apply: bool,
    ) -> Option<FieldValue> {
        let input = self
            .plugin_page_mut(doc)?
            .active_inputs()
            .find(|i| i.id == id)?;
        let pending = input.changed;
        let previous = input.field.snapshot();
        let initial = input.field.finish_deferred_edit(edit, apply);
        // 粘贴本身只收起选区时，随后的键入仍可能使最终文字与可见分支不同。
        if initial.is_none() && input.field.text() == previous.as_str() {
            self.request_redraw();
            return None;
        }
        self.record_field_edit(doc, Some(id));
        let input = self
            .plugin_page_mut(doc)?
            .active_inputs()
            .find(|i| i.id == id)?;
        input.changed = pending;
        self.request_redraw();
        initial
    }
}

/// 按文件头判断图片类型，只认 PNG 和 JPEG。
fn sniff(head: &[u8]) -> Option<&'static str> {
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if head.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else {
        None
    }
}

/// 读取图片文件 `path`，不是 PNG 或 JPEG 时为 `None`，超过上限时为 `Err`。
fn read_image(path: &Path) -> Option<Result<(&'static str, Vec<u8>), ()>> {
    let mut file = winc_backend::fs::open(path, 8).ok()?;
    let mime = sniff(&file.head)?;
    if file.metadata.len > MAX_IMAGE as u64 {
        return Some(Err(()));
    }
    let mut bytes = Vec::with_capacity(file.metadata.len as usize + 1);
    file.reader()
        .ok()?
        .take(MAX_IMAGE as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(if bytes.len() > MAX_IMAGE {
        Err(())
    } else {
        Ok((mime, bytes))
    })
}

impl Paste {
    fn collect(&mut self, files: &[PathBuf], image: Option<ClipImage>) {
        for path in user_files::usable(files) {
            match read_image(&path) {
                Some(Ok(image)) => self.images.push(image),
                Some(Err(())) => self.large = true,
                None => continue,
            }
            if self.images.len() == MAX_PASTED {
                return;
            }
        }
        if !self.images.is_empty() || self.large {
            return;
        }
        let Some(image) = image else { return };
        if let ClipImage::Rgba { width, height, .. } = &image
            && width.saturating_mul(*height) > MAX_PASTED_PIXELS
        {
            self.large = true;
        } else if let Some(png) = image.into_png() {
            if png.len() > MAX_IMAGE {
                self.large = true;
            } else {
                self.images.push(("image/png", png));
            }
        }
    }
}

impl App {
    /// 在窗口线程取得剪贴板快照，读文件、识别图片和编码位图交给后台。
    pub(in crate::app) fn paste_page_images(&mut self) -> bool {
        let Some(doc) = self.keyboard_page() else {
            return false;
        };
        let Some(page) = self.plugin_page(doc) else {
            return false;
        };
        let Some(id) = page
            .focus
            .as_ref()
            .filter(|id| page.accepts_files(id, true))
        else {
            return false;
        };
        let (plugin, id) = (page.plugin.clone(), id.clone());
        let mut files = self.clipboard.files();
        files.truncate(user_files::MAX_CANDIDATES);
        #[cfg(any(target_os = "macos", windows))]
        let has_image = self.clipboard.has_image();
        #[cfg(any(target_os = "macos", windows))]
        if files.is_empty() && !has_image {
            return false;
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        if files.is_empty() && self.page_files_full(&plugin) && self.clipboard_text().is_some() {
            return false;
        }
        if self.page_files_busy(&plugin) {
            return true;
        }
        #[cfg(any(target_os = "macos", windows))]
        let image = has_image.then(|| self.clipboard.image()).flatten();
        #[cfg(not(any(target_os = "macos", windows)))]
        let image = self.clipboard.image();
        if files.is_empty() && image.is_none() {
            return false;
        }
        let fallback = if matches!(image, Some(ClipImage::Png(_))) {
            None
        } else {
            self.clipboard_text()
        };
        self.prepare_page_files(plugin, doc, id, true, fallback.as_deref(), move || {
            let mut paste = Paste::default();
            paste.collect(&files, image);
            Content::Paste(paste)
        });
        true
    }

    /// 窗口坐标 (`x`, `y`) 处接收放下的文件的输入框或容器，返回页面和节点标识。
    pub(in crate::app) fn page_drop_at(&self, x: f32, y: f32) -> Option<(DocumentId, Arc<str>)> {
        (self.hits.page_drops.iter())
            .find(|drop| drop.rect.contains(x, y) && drop.stamp == self.page_hit_stamp(drop.doc))
            .map(|drop| (drop.doc, Arc::clone(&drop.id)))
    }

    /// 页面 `doc` 的节点 `id` 本帧的可见范围。
    pub(crate) fn page_drop_rect(&self, doc: DocumentId, id: &str) -> Option<Rect> {
        (self.hits.page_drops.iter())
            .find(|drop| drop.doc == doc && *drop.id == *id)
            .map(|drop| drop.rect)
    }

    /// 记下放到页面 `doc` 的节点 `id` 上的文件 `path`，同一次放下的各文件在
    /// [`Self::flush_page_drop`] 时一起发出。
    pub(in crate::app) fn queue_page_drop(&mut self, doc: DocumentId, id: Arc<str>, path: &Path) {
        let Some(plugins) = self.plugins.as_mut() else {
            return;
        };
        match &mut plugins.pages.drops {
            Some((queued, to, paths)) if *queued == doc && *to == id => {
                if paths.len() < user_files::MAX_CANDIDATES {
                    paths.push(path.to_owned());
                }
            }
            slot => {
                let old = slot.replace((doc, id, vec![path.to_owned()]));
                if let Some((doc, id, paths)) = old {
                    self.send_page_drop(doc, &id, paths);
                }
            }
        }
    }

    /// 发出尚未发出的放下的文件。
    pub(in crate::app) fn flush_page_drop(&mut self) {
        let drops = self.plugins.as_mut().and_then(|p| p.pages.drops.take());
        if let Some((doc, id, paths)) = drops {
            self.send_page_drop(doc, &id, paths);
        }
    }

    /// 把放到页面 `doc` 的节点 `id` 上的 `paths` 发给插件，其中不是本机普通文件的项略去。
    pub(in crate::app) fn send_page_drop(
        &mut self,
        doc: DocumentId,
        id: &str,
        mut paths: Vec<PathBuf>,
    ) {
        if paths.is_empty() || !self.page_visible(doc) {
            return;
        }
        let Some(page) = self.plugin_page(doc).filter(|p| p.accepts_files(id, false)) else {
            return;
        };
        let (plugin, id) = (page.plugin.clone(), id.to_owned());
        if self.page_files_busy(&plugin) {
            return;
        }
        paths.truncate(user_files::MAX_CANDIDATES);
        self.prepare_page_files(plugin, doc, id, false, None, move || {
            Content::Drop(user_files::usable(&paths))
        });
    }
}
