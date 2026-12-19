//! 系统剪贴板中的图片：注册格式 `"PNG"` 的内容，以及位图（`CF_DIBV5`、`CF_DIB`）。
//!
//! 图片不经过 arboard：arboard 把位图交给 image 库的无文件头 BMP 解码器，像素紧跟位图头存放的
//! `CF_DIBV5`（截图工具常这样写）会因多读一段颜色掩码而解码失败。这里直接向系统要数据：
//! `"PNG"` 原样交出，位图由 `Clipboard::image` 转成 RGBA。macOS 上同样不经 arboard，见
//! `crate::macos`。

use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW,
};
use windows_sys::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_DIB, CF_DIBV5};

/// 剪贴板被别的程序占用时打开的尝试次数和每次之间的等待；取自调参，最长等约 40 毫秒。
const OPEN_TRIES: u32 = 5;
const OPEN_WAIT: std::time::Duration = std::time::Duration::from_millis(10);

/// 系统剪贴板中的图片。
pub(crate) enum ClipboardImage {
    /// 注册格式 `"PNG"` 的内容，已经是 PNG，不用解码。
    Png(Vec<u8>),
    /// 位图（从位图头起的 DIB）：`CF_DIBV5` 优先，没有时 `CF_DIB`。
    Dib(Vec<u8>),
}

/// 返回系统剪贴板中的图片；没有图片，或剪贴板被别的程序占用时返回 `None`。
#[allow(unsafe_code)] // OpenClipboard、CloseClipboard
pub(crate) fn clipboard_image() -> Option<ClipboardImage> {
    // SAFETY: 打开剪贴板后只读取数据并复制出来，最后关闭；打开失败时什么也不读。
    unsafe {
        // 刚复制完时写入的程序可能还没松手，稍等几次再放弃。
        let opened = (0..OPEN_TRIES).any(|attempt| {
            let ok = OpenClipboard(std::ptr::null_mut()) != 0;
            if !ok && attempt + 1 < OPEN_TRIES {
                std::thread::sleep(OPEN_WAIT);
            }
            ok
        });
        if !opened {
            return None;
        }
        let png = format_id("PNG").and_then(|format| read(format));
        let image = match png {
            Some(png) => Some(ClipboardImage::Png(png)),
            None => [CF_DIBV5, CF_DIB]
                .into_iter()
                .find_map(|format| read(u32::from(format)))
                .map(ClipboardImage::Dib),
        };
        CloseClipboard();
        image
    }
}

/// 剪贴板中是否有图片；只问系统有哪些格式，不读数据。
#[allow(unsafe_code)] // IsClipboardFormatAvailable
pub(crate) fn clipboard_has_image() -> bool {
    // SAFETY: 只询问格式是否存在，不需要打开剪贴板，也不读取任何数据。
    unsafe {
        format_id("PNG").is_some_and(|format| IsClipboardFormatAvailable(format) != 0)
            || IsClipboardFormatAvailable(u32::from(CF_DIBV5)) != 0
            || IsClipboardFormatAvailable(u32::from(CF_DIB)) != 0
    }
}

/// 返回注册格式 `name` 的编号；系统分配不到编号时返回 `None`。
#[allow(unsafe_code)] // RegisterClipboardFormatW
fn format_id(name: &str) -> Option<u32> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: `name` 以 NUL 结尾，调用期间一直有效；注册只登记格式名，不读写剪贴板。
    match unsafe { RegisterClipboardFormatW(name.as_ptr()) } {
        0 => None,
        format => Some(format),
    }
}

/// 复制剪贴板中格式 `format` 的数据；格式不存在或读不出时返回 `None`。
///
/// # Safety
///
/// 调用时必须已经打开剪贴板，返回前不得关闭。
#[allow(unsafe_code)] // IsClipboardFormatAvailable、GetClipboardData、GlobalSize、GlobalLock
unsafe fn read(format: u32) -> Option<Vec<u8>> {
    // SAFETY: 剪贴板已经打开；取到的是系统放进剪贴板的内存块，本进程只借用，不释放。
    let handle = unsafe {
        if IsClipboardFormatAvailable(format) == 0 {
            return None;
        }
        GetClipboardData(format)
    };
    if handle.is_null() {
        return None;
    }
    // SAFETY: `handle` 非空，指向剪贴板给出的内存块。
    let size = unsafe { GlobalSize(handle) };
    if size == 0 {
        return None;
    }
    // SAFETY: 加锁后返回的指针在对应的 `GlobalUnlock` 之前有效，指向 `size` 个可读字节；复制在
    // 解锁前完成，之后不再使用该指针。
    unsafe {
        let ptr = GlobalLock(handle).cast::<u8>();
        if ptr.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
        GlobalUnlock(handle);
        Some(bytes)
    }
}
