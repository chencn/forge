//! PDF 的逐页渲染：用系统的 PDF 渲染器（macOS 的 CoreGraphics、Windows 的
//! `Windows.Data.Pdf`）把一页画成指定大小的位图，只做预览，不解析文字和链接。其他平台（Linux、
//! BSD）调用 poppler-utils 的命令行工具 `pdfinfo`、`pdftoppm`，没有安装时打开文档返回提示安装的
//! 原因。目录（书签）由 [`outline`] 直接读文件得到。
//!
//! 按路径打开时只读取页数和各页大小。远端主机上的文件整份读进内存（[`read`]）后打开。Windows
//! 按路径打开时，文档存续期间系统映射着整个文件，其他程序无法改写它。系统的 PDF 对象只能在打开
//! 文档的线程上使用（[`Document`]），调用方通常为每个 PDF 启动一个渲染线程。

use std::path::Path;

use crate::image::Pixels;

mod objects;
mod outline;
pub use outline::{OutlineItem, outline, read_outline};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as platform;
#[cfg(windows)]
mod win;
#[cfg(windows)]
use win as platform;
#[cfg(not(any(target_os = "macos", windows)))]
mod poppler;
#[cfg(not(any(target_os = "macos", windows)))]
use poppler as platform;

/// 一页的大小（点，1/72 英寸）：已按页面的旋转换算，宽高是显示时的方向。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSize {
    /// 宽度（点）。
    pub width: f64,
    /// 高度（点）。
    pub height: f64,
}

/// 渲染出的位图每条边的上限（像素）：超过时不渲染。
///
/// 用来限制单页位图的内存：按每像素 4 字节，16384 × 16384 的位图约占 1 GiB。按显示大小渲染时
/// 远达不到该上限。
pub const MAX_SIDE: u32 = 16384;

/// 读进内存的 PDF 的大小上限（256 MiB），同 `table::MAX_FILE`。
const MAX_FILE: u64 = crate::table::MAX_FILE;

/// `path` 是否是 PDF 文件（按扩展名判断）。
pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// 本进程是否在 Windows 上调用过 `Windows.Data.Pdf`；其他平台始终返回 `false`。
///
/// Windows 10 上部分显卡驱动在 `Windows.Data.Pdf` 加载后，进程正常退出卸载 DLL
/// （`ExitProcess` → `DllMain(DLL_PROCESS_DETACH)`）时会触发访问冲突。调用方在完成全部清理后
/// 可据此以 `TerminateProcess` 结束进程，跳过有缺陷的驱动卸载路径。
pub fn windows_pdf_used() -> bool {
    #[cfg(windows)]
    {
        win::used()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// 删除打开的文档写出的临时文件，在进程退出前调用，之后不再打开 PDF。
///
/// 只有调用 poppler-utils 的平台写临时文件，其他平台上不做任何事。
pub fn remove_temporary_files() {
    #[cfg(not(any(target_os = "macos", windows)))]
    poppler::remove_temporary();
}

/// 读入整个 PDF 文件 `path`，供 [`Document::from_bytes`] 打开。应在后台线程调用。
///
/// # Errors
///
/// 文件无法读取、不是普通文件或超过 256 MiB 时返回给用户看的原因。
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    let metadata = winc_backend::fs::metadata(path).map_err(|e| e.to_string())?;
    // 读取管道、设备文件没有终点，会一直阻塞。
    if !metadata.is_file() {
        return Err(winc_i18n::t!("preview-pdf-not-regular-file").to_owned());
    }
    if metadata.len > MAX_FILE {
        return Err(winc_i18n::t!("preview-pdf-too-large").to_owned());
    }
    winc_backend::fs::read(path).map_err(|e| e.to_string())
}

/// 打开的 PDF 文档；只能在打开它的线程上使用。
pub struct Document {
    inner: platform::Document,
    /// 各页的大小，按页序排列。
    pages: Vec<PageSize>,
}

impl Document {
    /// 打开本机的 PDF 文件 `path`，读出页数和各页大小。
    ///
    /// 系统的渲染器打不开远端主机上的文件：用 [`read`] 读入后由 [`Document::from_bytes`] 打开。
    /// Windows 上文档存续期间系统映射着整个文件，其他程序无法截断或改写它
    /// （`ERROR_USER_MAPPED_FILE`）；需要文件保持可写时同样读入后打开。
    ///
    /// # Errors
    ///
    /// 文件无法读取、不是有效的 PDF、加密或没有页，或需要的 poppler-utils 没有安装时返回给用户看
    /// 的原因。
    pub fn open(path: &Path) -> Result<Document, String> {
        Self::with_pages(platform::Document::open(path)?)
    }

    /// 打开内存中的 PDF 内容 `bytes`，读出页数和各页大小。
    ///
    /// # Errors
    ///
    /// 同 [`Document::open`]。
    pub fn from_bytes(bytes: &[u8]) -> Result<Document, String> {
        Self::with_pages(platform::Document::from_bytes(bytes)?)
    }

    /// 由系统打开的结果创建；没有页时返回原因。
    fn with_pages((inner, pages): (platform::Document, Vec<PageSize>)) -> Result<Document, String> {
        if pages.is_empty() {
            return Err(winc_i18n::t!("preview-pdf-empty").to_owned());
        }
        Ok(Document { inner, pages })
    }

    /// 各页的大小，按页序排列；至少有一页。
    pub fn pages(&self) -> &[PageSize] {
        &self.pages
    }

    /// 把第 `index` 页（从 0 起）画成 `width × height` 像素的位图，白色底。
    ///
    /// 页面按自身比例缩放到位图里，宽高比与 [`PageSize`] 一致时恰好铺满。返回的位图大小与请求的
    /// 大小完全相同。
    ///
    /// # Errors
    ///
    /// 页号超出范围、尺寸为 0 或超过 [`MAX_SIDE`]、系统渲染失败，或渲染结果的大小与请求不符时
    /// 返回原因。
    pub fn render(&self, index: usize, width: u32, height: u32) -> Result<Pixels, String> {
        if index >= self.pages.len() {
            return Err(winc_i18n::t!("preview-pdf-render-failed").to_owned());
        }
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(winc_i18n::t!("preview-pdf-render-failed").to_owned());
        }
        let pixels = self.inner.render(index, width, height)?;
        let size = (width as usize) * (height as usize) * 4;
        if (pixels.width, pixels.height) != (width, height) || pixels.rgba.len() != size {
            return Err(winc_i18n::t!("preview-pdf-render-failed").to_owned());
        }
        Ok(pixels)
    }
}

#[cfg(all(test, not(windows)))]
mod tests;
