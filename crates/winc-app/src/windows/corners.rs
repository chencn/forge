//! 桌面窗口管理器绘制的窗口阴影与圆角。

use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{BOOL, HWND};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Controls::MARGINS;
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

/// 顶层窗口的圆角半径（有效像素，即系统逻辑像素，随缩放比例缩放）。
///
/// 依据 Microsoft 文档「Geometry in Windows 11」：应用窗口等顶层容器使用 8px 圆角。
const WINDOW_RADIUS: f32 = 8.0;

/// `IsWindowArranged` 的签名，见 [`is_arranged`]。
type IsWindowArranged = unsafe extern "system" fn(HWND) -> BOOL;

/// 返回窗口 `window` 的句柄。
fn hwnd(window: &Window) -> Option<HWND> {
    let handle = window.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

/// 使去除系统边框、由应用绘制标题栏（`custom`）的窗口 `window` 保留阴影，与其他窗口重叠时
/// 可以区分边界。
///
/// winit 的阴影选项在客户区上方留出一像素：系统支持圆角（`rounded`，Windows 11 起）时被系统
/// 绘制的窗口边线盖住；Windows 10 上显示为黑线，改为把窗口框架向客户区延伸一像素，由背景盖住。
#[allow(unsafe_code)] // DwmExtendFrameIntoClientArea
pub fn keep_shadow(window: &Window, rounded: bool, custom: bool) {
    use winit::platform::windows::WindowExtWindows;

    if rounded {
        window.set_undecorated_shadow(true);
        return;
    }
    let Some(hwnd) = hwnd(window) else {
        return;
    };
    let margins = MARGINS {
        cxLeftWidth: 0,
        cxRightWidth: 0,
        cyTopHeight: i32::from(custom),
        cyBottomHeight: 0,
    };
    // SAFETY: `hwnd` 属于仍然存活的 `window`，`margins` 在调用期间可读。
    unsafe { DwmExtendFrameIntoClientArea(hwnd, &margins) };
}

/// 请求系统为窗口 `window` 绘制圆角；系统支持窗口圆角（Windows 11 起）时返回 `true`。
///
/// 标题栏由应用绘制的窗口不一定符合系统默认绘制圆角的条件；明确请求后，是否绘制只取决于窗口的
/// 状态，见 [`corner_radius`]。Windows 10 没有该属性，调用失败。
#[allow(unsafe_code)] // DwmSetWindowAttribute
pub fn request_round_corners(window: &Window) -> bool {
    let Some(hwnd) = hwnd(window) else {
        return false;
    };
    let preference = DWMWCP_ROUND;
    // SAFETY: `hwnd` 属于仍然存活的 `window`；`DWMWA_WINDOW_CORNER_PREFERENCE` 读取 `pvattribute`
    // 指向的一个 4 字节的 `DWM_WINDOW_CORNER_PREFERENCE`，`preference` 在调用期间有效。
    let result = unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            (&raw const preference).cast(),
            size_of_val(&preference) as u32,
        )
    };
    result >= 0
}

/// 返回窗口 `window` 当前的圆角半径（系统逻辑像素）；`rounded` 为 [`request_round_corners`] 的
/// 结果。
///
/// 最大化和贴靠的窗口没有圆角，返回 0。系统在虚拟机和远程虚拟桌面中同样不绘制圆角，但没有接口
/// 可以查询，此时仍返回 [`WINDOW_RADIUS`]。
pub fn corner_radius(window: &Window, rounded: bool) -> f32 {
    if !rounded || window.is_maximized() {
        return 0.0;
    }
    match hwnd(window) {
        Some(hwnd) if !is_arranged(hwnd) => WINDOW_RADIUS,
        _ => 0.0,
    }
}

/// 窗口 `hwnd` 是否处于贴靠（snap）状态。
///
/// `IsWindowArranged` 自 Windows 10 1903 起由 `user32.dll` 导出，没有导入库，因此在运行时查找；
/// 找不到时按未贴靠处理。
#[allow(unsafe_code)] // GetModuleHandleW、GetProcAddress、IsWindowArranged
fn is_arranged(hwnd: HWND) -> bool {
    static FUNCTION: OnceLock<Option<IsWindowArranged>> = OnceLock::new();
    let function = FUNCTION.get_or_init(|| {
        let name: Vec<u16> = "user32.dll\0".encode_utf16().collect();
        // SAFETY: `user32.dll` 已由窗口系统加载，两个名字都以 NUL 结尾。`IsWindowArranged` 的
        // 文档签名为 `BOOL IsWindowArranged(HWND)`，与 [`IsWindowArranged`] 相同。
        unsafe {
            let module = GetModuleHandleW(name.as_ptr());
            if module.is_null() {
                return None;
            }
            let address = GetProcAddress(module, c"IsWindowArranged".as_ptr().cast())?;
            Some(std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                IsWindowArranged,
            >(address))
        }
    });
    // SAFETY: `function` 是 `user32.dll` 中的 `IsWindowArranged`；`hwnd` 属于存活的窗口。
    function.is_some_and(|function| unsafe { function(hwnd) } != 0)
}
