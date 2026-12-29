//! 剪贴板：读写系统剪贴板中的文本、文件和图片，并记录最近一次整行复制的文本。
//!
//! 测试不访问系统剪贴板：写入的内容保存在 [`Clipboard`] 的字段中，读取时从这些字段取，
//! 测试直接检查或预置这些字段。

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use winc_preview::image::Pixels;

// 位图转 RGBA 只有 Windows 的剪贴板用，其他平台上只在测试中编译。
#[cfg(any(windows, test))]
mod dib;

/// 剪贴板中的图片。大图编码为 PNG 需要时间，可以留到后台线程上再编码（[`Self::into_png`]）。
pub(crate) enum ClipImage {
    /// 已经是 PNG。
    #[cfg_attr(not(any(test, target_os = "macos", windows)), allow(dead_code))]
    Png(Vec<u8>),
    /// RGBA 像素，每像素 4 字节，逐行排列。
    #[cfg_attr(any(test, target_os = "macos"), allow(dead_code))]
    Rgba {
        width: usize,
        height: usize,
        bytes: Vec<u8>,
    },
}

impl ClipImage {
    /// 返回 PNG 编码；像素数据与尺寸不符时返回 `None`。
    pub(crate) fn into_png(self) -> Option<Vec<u8>> {
        match self {
            ClipImage::Png(png) => Some(png),
            ClipImage::Rgba {
                width,
                height,
                bytes,
            } => winc_editor::paste::encode_png(width, height, &bytes),
        }
    }
}

/// 一个窗口使用的剪贴板。
#[derive(Default)]
pub(crate) struct Clipboard {
    /// 系统剪贴板，首次使用时才初始化。
    #[cfg(not(test))]
    system: Option<arboard::Clipboard>,
    /// 测试中代替系统剪贴板的文本。
    #[cfg(test)]
    pub copied: Option<String>,
    /// 测试中代替系统剪贴板的文件列表。
    #[cfg(test)]
    pub copied_files: Vec<PathBuf>,
    /// 测试中代替系统剪贴板的 HTML。
    #[cfg(test)]
    pub copied_html: Option<String>,
    /// 测试中代替系统剪贴板的图片（PNG）。
    #[cfg(test)]
    pub copied_image: Option<Vec<u8>>,
    /// 测试中代替 PRIMARY 选区的文本。
    #[cfg(all(test, target_os = "linux"))]
    pub primary: Option<String>,
    /// 测试中让写入失败，原有内容不变，如同无法访问系统剪贴板。
    #[cfg(test)]
    pub unavailable: bool,
    /// 最近一次整行复制的文本；写入的不是整行或写入文件时为 `None`。
    whole_line: Option<String>,
    /// 最近一次由编辑区写入带高亮 HTML 副本时的纯文本，用于在 Markdown 粘贴时避免误把代码 HTML
    /// 改写为富文本结构。
    editor_html: Option<String>,
    /// 剪贴板的写入序号：写入文字、文件或发出图片的凭据时加 1，PRIMARY 选区不计。各窗口共用
    /// 一个（[`Self::share_writes`]），用于判断后台准备的图片是否已被较新的写入取代。
    writes: Arc<AtomicU64>,
}

/// 在后台线程写入一张图片的凭据，发出时占用一个新的写入序号。
///
/// 准备图片期间又有写入（复制了文字、文件或另一张图片）时序号改变，图片不再写入，以免覆盖较新
/// 的内容。
pub(crate) struct ImageTicket {
    writes: Arc<AtomicU64>,
    /// 凭据占用的写入序号。
    at: u64,
}

/// [`ImageTicket::write`] 的结果。
pub(crate) enum ImageWrite {
    /// 已写入系统剪贴板。
    #[cfg_attr(any(test, target_os = "macos"), allow(dead_code))]
    Written,
    /// 已编码为 PNG，由界面线程以 [`Clipboard::set_png`] 写入（macOS 与测试中）。
    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    Png(Vec<u8>),
    /// 剪贴板在准备期间又被写入，未写入图片。
    Stale,
    /// 无法访问系统剪贴板或无法编码。
    Failed,
}

impl ImageTicket {
    /// 凭据占用的写入序号，交给 [`Clipboard::is_current`] 核对。
    pub(crate) fn at(&self) -> u64 {
        self.at
    }

    /// 把 `pixels` 写入系统剪贴板，应在后台线程调用：耗时与像素数成正比。
    ///
    /// macOS 上剪贴板只在界面线程访问，测试中不访问系统剪贴板：两者只编码为 PNG，返回
    /// [`ImageWrite::Png`]。Windows 上由 arboard 写入 PNG 和位图两种格式，Linux 上只写入 PNG。
    pub(crate) fn write(self, pixels: Pixels) -> ImageWrite {
        if self.writes.load(Ordering::Acquire) != self.at {
            return ImageWrite::Stale;
        }
        let (width, height) = (pixels.width as usize, pixels.height as usize);
        #[cfg(any(test, target_os = "macos"))]
        {
            winc_editor::paste::encode_png(width, height, &pixels.rgba)
                .map_or(ImageWrite::Failed, ImageWrite::Png)
        }
        #[cfg(not(any(test, target_os = "macos")))]
        {
            // 序号只在交给 arboard 之前核对：arboard 编码 PNG 期间（耗时与像素数成正比）复制的
            // 内容仍可能被图片覆盖。
            let image = arboard::ImageData {
                width,
                height,
                bytes: pixels.rgba.into(),
            };
            let written = arboard::Clipboard::new().and_then(|mut system| system.set_image(image));
            if written.is_ok() {
                ImageWrite::Written
            } else {
                ImageWrite::Failed
            }
        }
    }
}

impl Clipboard {
    /// 记下一次写入：之前发出的 [`ImageTicket`] 随之失效。
    fn wrote(&mut self) {
        self.writes.fetch_add(1, Ordering::AcqRel);
    }

    /// 改用各窗口共用的写入序号 `writes`：在一个窗口中复制的内容同样使其他窗口的凭据失效。
    pub(crate) fn share_writes(&mut self, writes: Arc<AtomicU64>) {
        self.writes = writes;
    }

    /// 发出在后台线程写入图片的凭据，占用一个新的写入序号：之前发出的凭据随之失效。
    ///
    /// Linux 上剪贴板的内容由进程内最后一个 arboard 实例提供：先创建本窗口的实例，后台线程中
    /// 的实例用完释放后内容仍然保留。
    pub(in crate::app) fn image_ticket(&mut self) -> ImageTicket {
        #[cfg(not(test))]
        self.system();
        let at = self.writes.fetch_add(1, Ordering::AcqRel) + 1;
        let writes = Arc::clone(&self.writes);
        ImageTicket { writes, at }
    }

    /// 序号为 `at` 的凭据发出之后是否没有新的写入。
    pub(in crate::app) fn is_current(&self, at: u64) -> bool {
        self.writes.load(Ordering::Acquire) == at
    }

    /// 按序号为 `at` 的凭据把 PNG 图片 `png` 写入剪贴板，替换其中的文本和文件；凭据发出之后
    /// 又有写入时不写入。返回是否写入了。
    #[cfg_attr(not(any(test, target_os = "macos")), allow(dead_code))]
    pub(in crate::app) fn set_png(&mut self, png: Vec<u8>, at: u64) -> bool {
        if !self.is_current(at) {
            return false;
        }
        #[cfg(test)]
        if self.unavailable {
            return false;
        }
        self.whole_line = None;
        self.editor_html = None;
        #[cfg(test)]
        {
            self.copied = None;
            self.copied_html = None;
            self.copied_files.clear();
            self.copied_image = Some(png);
            true
        }
        #[cfg(all(not(test), target_os = "macos"))]
        {
            crate::macos::set_pasteboard_png(&png)
        }
        #[cfg(all(not(test), not(target_os = "macos")))]
        {
            let _ = png;
            false
        }
    }

    /// 记下后台线程已按凭据写入了图片：剪贴板中不再是整行复制的文本。
    pub(in crate::app) fn image_written(&mut self) {
        self.whole_line = None;
        self.editor_html = None;
    }

    /// 返回剪贴板中的文本；没有文本或无法访问系统剪贴板时返回 `None`。
    pub(in crate::app) fn text(&mut self) -> Option<String> {
        #[cfg(test)]
        {
            self.copied.clone()
        }
        #[cfg(not(test))]
        {
            self.system()?.get_text().ok()
        }
    }

    /// 返回剪贴板中的 HTML；没有时返回 `None`。
    pub(in crate::app) fn html(&mut self) -> Option<String> {
        #[cfg(test)]
        {
            self.copied_html.clone()
        }
        #[cfg(not(test))]
        {
            self.system()?.get().html().ok()
        }
    }

    /// 把 `text` 写入剪贴板，替换其中的文件和图片；返回是否写入了。
    ///
    /// `whole_line` 为 `true` 表示 `text` 是整行，见 [`Self::holds_line`]。
    pub(in crate::app) fn set_text(&mut self, text: String, whole_line: bool) -> bool {
        self.write_text(text, None, whole_line)
    }

    /// 同时把带高亮格式的 `html` 和纯文本回退 `text` 写入剪贴板；返回是否写入了。
    ///
    /// 系统不支持 HTML 写入时自动回退为纯文本写入。
    pub(in crate::app) fn set_html(
        &mut self,
        html: String,
        text: String,
        whole_line: bool,
    ) -> bool {
        self.write_text(text, Some(html), whole_line)
    }

    fn write_text(&mut self, text: String, html: Option<String>, whole_line: bool) -> bool {
        #[cfg(test)]
        if self.unavailable {
            return false;
        }
        self.wrote();
        self.whole_line = whole_line.then(|| text.clone());
        #[cfg(test)]
        {
            self.editor_html = html.as_ref().map(|_| text.clone());
            self.copied = Some(text);
            self.copied_html = html;
            self.copied_files.clear();
            self.copied_image = None;
            true
        }
        #[cfg(not(test))]
        {
            self.editor_html = None;
            let Some(system) = self.system() else {
                return false;
            };
            if let Some(html) = html
                && system.set_html(html, Some(text.clone())).is_ok()
            {
                self.editor_html = Some(text);
                return true;
            }
            system.set_text(text).is_ok()
        }
    }

    /// 最近一次写入的 HTML 是否来自编辑区代码复制且纯文本仍与 `text` 相同。
    pub(in crate::app) fn holds_editor_html(&self, text: &str) -> bool {
        self.editor_html.as_deref() == Some(text)
    }

    /// 最近一次写入的是否是整行，并且内容与 `text` 相同。
    ///
    /// 剪贴板的内容被其他程序替换后，`text`（当前读到的内容）与记录的文本不同，返回 `false`。
    pub(in crate::app) fn holds_line(&self, text: &str) -> bool {
        self.whole_line.as_deref() == Some(text)
    }

    /// 返回剪贴板中的文件（从系统文件管理器或文件树中复制的）；没有时为空。
    pub(in crate::app) fn files(&mut self) -> Vec<PathBuf> {
        #[cfg(test)]
        {
            self.copied_files.clone()
        }
        #[cfg(not(test))]
        {
            let files = self
                .system()
                .and_then(|system| system.get().file_list().ok())
                .unwrap_or_default();
            #[cfg(target_os = "macos")]
            let files = if files.is_empty() {
                crate::macos::pasteboard_vscode_files()
            } else {
                files
            };
            files
        }
    }

    /// 把本机的文件或目录 `paths` 写入剪贴板，替换其中的文本和图片；返回是否写入了。
    ///
    /// 系统剪贴板的文件列表只能放本机上存在的文件：arboard 写入前逐项打开或规范化，打不开的项
    /// 被丢掉，全都打不开时什么也不写（macOS 上会先清空剪贴板）。远端的文件不经过这里，见
    /// `App::copy_entries`。
    pub(in crate::app) fn set_files(&mut self, paths: &[PathBuf]) -> bool {
        #[cfg(test)]
        if self.unavailable {
            return false;
        }
        self.wrote();
        self.whole_line = None;
        self.editor_html = None;
        #[cfg(test)]
        {
            // 与系统剪贴板一样放不下远端的文件（见上）：写入失败，原有内容不变。
            if paths.iter().any(|path| winc_backend::is_remote(path)) {
                return false;
            }
            self.copied = None;
            self.copied_html = None;
            self.copied_image = None;
            self.copied_files = paths.to_vec();
            true
        }
        #[cfg(not(test))]
        {
            self.system()
                .is_some_and(|system| system.set().file_list(paths).is_ok())
        }
    }

    /// 把 `text` 写入 PRIMARY 选区（X11 与 Wayland 上选中即可中键粘贴的那份），不改变剪贴板；
    /// 返回是否写入。合成器不支持该选区时不写入。
    #[cfg(target_os = "linux")]
    pub(in crate::app) fn set_primary(&mut self, text: String) -> bool {
        #[cfg(test)]
        {
            self.primary = Some(text);
            true
        }
        #[cfg(not(test))]
        {
            use arboard::{LinuxClipboardKind, SetExtLinux};
            let primary = |system: &mut arboard::Clipboard| {
                system
                    .set()
                    .clipboard(LinuxClipboardKind::Primary)
                    .text(text)
                    .is_ok()
            };
            self.system().is_some_and(primary)
        }
    }

    /// 返回剪贴板中的图片，编码为 PNG；没有时返回 `None`。
    pub(in crate::app) fn png(&mut self) -> Option<Vec<u8>> {
        self.image()?.into_png()
    }

    /// 返回剪贴板中的图片，还没有编码时不编码（见 [`ClipImage`]）；没有时返回 `None`。
    ///
    /// macOS 上直接取出剪贴板中的 PNG（只有 TIFF 时由系统转换）；Windows 上优先取注册格式
    /// `"PNG"`，没有时把位图转成 RGBA；其他平台上 arboard 给出 RGBA 像素。
    pub(in crate::app) fn image(&mut self) -> Option<ClipImage> {
        #[cfg(test)]
        {
            self.copied_image.clone().map(ClipImage::Png)
        }
        #[cfg(all(not(test), target_os = "macos"))]
        {
            crate::macos::pasteboard_png().map(ClipImage::Png)
        }
        #[cfg(all(not(test), windows))]
        {
            match crate::windows::clipboard_image()? {
                crate::windows::ClipboardImage::Png(png) => Some(ClipImage::Png(png)),
                crate::windows::ClipboardImage::Dib(dib) => {
                    let (width, height, bytes) = dib::to_rgba(&dib)?;
                    Some(ClipImage::Rgba {
                        width,
                        height,
                        bytes,
                    })
                }
            }
        }
        #[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
        {
            let image = self.system()?.get_image().ok()?;
            Some(ClipImage::Rgba {
                width: image.width,
                height: image.height,
                bytes: image.bytes.into_owned(),
            })
        }
    }

    /// 剪贴板中是否有图片。
    ///
    /// macOS 和 Windows 上只问系统有没有图片的格式，不取出数据；其他平台上需要解码一次。
    pub(in crate::app) fn has_image(&mut self) -> bool {
        #[cfg(test)]
        {
            self.copied_image.is_some()
        }
        #[cfg(all(not(test), target_os = "macos"))]
        {
            crate::macos::pasteboard_has_image()
        }
        #[cfg(all(not(test), windows))]
        {
            crate::windows::clipboard_has_image()
        }
        #[cfg(all(not(test), not(target_os = "macos"), not(windows)))]
        {
            self.system()
                .is_some_and(|system| system.get_image().is_ok())
        }
    }

    /// 返回系统剪贴板，首次调用时创建；创建失败时返回 `None`。
    #[cfg(not(test))]
    fn system(&mut self) -> Option<&mut arboard::Clipboard> {
        if self.system.is_none() {
            self.system = arboard::Clipboard::new().ok();
        }
        self.system.as_mut()
    }
}
