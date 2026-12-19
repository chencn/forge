//! 拖动窗口跨过缩放比例不同的显示器时，按系统建议的位置把窗口放到新的显示器上。
//!
//! winit 处理 `WM_DPICHANGED` 时，系统建议的矩形不在 `MonitorFromWindow` 所指的显示器上，就把
//! 窗口逐像素移向该显示器。系统的移动和缩放循环中，窗口仍主要位于将要离开的显示器，因而被移回
//! 原处，再次触发缩放比例变化，窗口大小按两台显示器的缩放比例之比反复换算：窗口无法移到新的
//! 显示器上，且不断变大。
//!
//! 窗口子类回调在该循环中收到 `WM_DPICHANGED` 时记下系统建议的矩形，winit 随后移动窗口
//! （`WM_WINDOWPOSCHANGING`）时改用其左上角；窗口大小仍由 winit 和应用决定。

// 读写系统随消息传来的结构体，每个 `unsafe` 块都有 `// SAFETY:` 说明。
#![allow(unsafe_code)]

use std::cell::Cell;

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, WINDOWPOS};

thread_local! {
    /// 处在系统的移动和缩放循环中（`WM_ENTERSIZEMOVE` 与 `WM_EXITSIZEMOVE` 之间）的窗口，
    /// 没有时为空句柄。该循环是模态的，同一线程上同时只有一个窗口处在其中。
    static MOVING: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    /// 正在处理 `WM_DPICHANGED` 的窗口，以及系统建议的外框左上角（物理像素，屏幕坐标）。
    static SUGGESTED: Cell<Option<(HWND, i32, i32)>> = const { Cell::new(None) };
}

/// 窗口 `hwnd` 进入（`entering` 为真）或离开系统的移动和缩放循环时调用，窗口销毁时也按离开
/// 调用。
pub(super) fn set_moving(hwnd: HWND, entering: bool) {
    if entering {
        MOVING.set(hwnd);
    } else if MOVING.get() == hwnd {
        MOVING.set(std::ptr::null_mut());
    }
}

/// 窗口 `hwnd` 收到 `WM_DPICHANGED` 时调用，`lparam` 为该消息的参数，`handle` 把消息交给
/// winit 处理并返回其结果。
///
/// 窗口处在移动和缩放循环中时，`handle` 执行期间记下系统建议的外框左上角，供
/// [`keep_suggested_position`] 使用。
pub(super) fn dpi_changed(hwnd: HWND, lparam: LPARAM, handle: impl FnOnce() -> LRESULT) -> LRESULT {
    if MOVING.get() != hwnd {
        return handle();
    }
    // SAFETY: `WM_DPICHANGED` 的 `lparam` 指向系统提供的 `RECT`，在本条消息处理期间有效，
    // 此处只读取。
    let rect = unsafe { *(lparam as *const RECT) };
    // 处理期间可能嵌套另一次缩放比例变化，结束时恢复外层记下的位置。
    let outer = SUGGESTED.replace(Some((hwnd, rect.left, rect.top)));
    let result = handle();
    SUGGESTED.set(outer);
    result
}

/// 窗口 `hwnd` 收到 `WM_WINDOWPOSCHANGING` 时调用，`lparam` 为该消息的参数：正在按
/// [`dpi_changed`] 记下的位置处理缩放比例变化时，把窗口移动的目标改为系统建议的外框左上角。
pub(super) fn keep_suggested_position(hwnd: HWND, lparam: LPARAM) {
    let Some((owner, x, y)) = SUGGESTED.get() else {
        return;
    };
    if owner != hwnd {
        return;
    }
    // SAFETY: `WM_WINDOWPOSCHANGING` 的 `lparam` 指向系统提供的可写 `WINDOWPOS`，在本条消息
    // 处理期间有效，系统按修改后的内容移动窗口。
    let pos = unsafe { &mut *(lparam as *mut WINDOWPOS) };
    if pos.flags & SWP_NOMOVE == 0 {
        pos.x = x;
        pos.y = y;
    }
}
