//! 启动时遮蔽窗口（`DWMWA_CLOAK`）：窗口已显示并接受绘制，桌面窗口管理器不合成其画面，
//! 首帧提交后解除遮蔽。

use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

#[cfg(test)]
mod tests;

/// 遮蔽或解除遮蔽窗口 `window`；成功时返回 `true`。
///
/// 遮蔽的窗口仍处于显示状态，绘制照常写入窗口画面，桌面窗口管理器不合成该窗口。
#[allow(unsafe_code)] // DwmSetWindowAttribute
pub fn set_cloaked(window: &Window, cloaked: bool) -> bool {
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return false;
    };
    let value = i32::from(cloaked);
    // SAFETY: 句柄属于仍然存活的 `window`；`DWMWA_CLOAK` 读取 `pvattribute` 指向的一个
    // `BOOL`（`i32`），`value` 在调用期间有效，大小与之相符。
    let result = unsafe {
        DwmSetWindowAttribute(
            handle.hwnd.get() as _,
            DWMWA_CLOAK as u32,
            (&raw const value).cast(),
            size_of::<i32>() as u32,
        )
    };
    result >= 0
}

/// 以遮蔽状态显示刚创建、尚未显示的窗口 `window`，`maximized` 为真时最大化；返回是否已遮蔽。
///
/// 隐藏窗口上的绘制被系统裁去，最大化会显示隐藏的窗口，两种情况均使未绘制的白色窗口出现在
/// 屏幕上。遮蔽后再显示，首帧可以在用户看到窗口之前画好，首帧提交后用 [`set_cloaked`] 解除
/// 遮蔽。无法遮蔽时窗口保持隐藏，仅按 `maximized` 最大化。
pub fn show_cloaked(window: &Window, maximized: bool) -> bool {
    let cloaked = set_cloaked(window, true);
    if cloaked {
        window.set_visible(true);
    }
    if maximized {
        window.set_maximized(true);
    }
    cloaked
}
