//! Windows 上交由系统的操作，读取的系统设置，系统的深浅色外观，任务栏的跳转列表，快捷方式的 `AppUserModelID`，
//! 在文件管理器中显示文件，文件对话框的拥有者，按屏幕刷新绘制动画的显示链接，启动时的窗口遮蔽，
//! 拖过缩放比例不同的显示器时窗口的位置，读剪贴板中的图片，以及文件拖进拖出时的放下目标、鼠标位置、
//! 鼠标下的窗口和系统拖放。

mod browser;
// 测试不访问系统剪贴板（`Clipboard` 在测试中用自己保存的内容）。
#[cfg_attr(test, allow(dead_code))]
mod clipboard;
mod cloak;
mod corners;
mod display_link;
mod dpi;
// 测试中以 `TreeState::dragged_out` 代替系统的拖放。
#[cfg_attr(test, allow(dead_code))]
mod drag;
mod file_dialog;
mod file_drop;
mod jump_list;
mod pointer;
mod reveal;
mod shortcut_icon;
mod taskbar;
mod theme;
mod touch;

pub(crate) use browser::{open_in_browser, shell_open};
#[cfg_attr(test, allow(unused_imports))]
pub(crate) use clipboard::{ClipboardImage, clipboard_has_image, clipboard_image};
pub use cloak::{set_cloaked, show_cloaked};
pub use corners::{corner_radius, keep_shadow, request_round_corners};
pub use display_link::DisplayLink;
#[cfg_attr(test, allow(unused_imports))]
pub use drag::drag_files;
pub use file_dialog::{
    DialogOwner, begin_file_dialog, raise_file_dialog, restore_after_file_dialog, run_file_dialog,
};
pub use file_drop::{FileDrag, FileDrop};
pub use jump_list::sync_jump_list;
pub use pointer::{mouse_location, topmost_at_cursor};
pub use reveal::reveal_in_file_manager;
pub use shortcut_icon::sync_shortcut_icon;
pub use theme::system_theme;
pub use touch::{WindowHitTest, WindowInput};

use std::borrow::Cow;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows_sys::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
    SHFILEOPSTRUCTW, SHFileOperationW, SetCurrentProcessExplicitAppUserModelID,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FE_FONTSMOOTHINGCLEARTYPE, FE_FONTSMOOTHINGORIENTATIONBGR, FE_FONTSMOOTHINGORIENTATIONRGB,
    FE_FONTSMOOTHINGSTANDARD, GetSystemMetrics, SM_CXSMICON, SM_CYSMICON,
    SPI_GETCLIENTAREAANIMATION, SPI_GETFONTSMOOTHING, SPI_GETFONTSMOOTHINGORIENTATION,
    SPI_GETFONTSMOOTHINGTYPE, SPI_GETWHEELSCROLLCHARS, SPI_GETWHEELSCROLLLINES,
    SystemParametersInfoW,
};

/// 本应用在 Windows 任务栏与快捷方式中使用的显式应用用户模型标识（AppUserModelID）。
///
/// 显式声明后，无论从 Scoop 联接目录（`current\winc.exe`）、版本目录、文件关联还是右键菜单启动，
/// 任务栏都会把运行中的窗口归并到同一个固定图标下，而不会按进程路径拆出第二个图标。
pub const APP_USER_MODEL_ID: &str = "DEEIX.Winc";

/// 返回目录 `dir` 的散列（64 位 FNV-1a），不区分大小写：Windows 上路径不区分大小写。
///
/// 用于便携版的命名管道名与 `AppUserModelID`，同一目录在各次运行中得到相同的值。
pub(crate) fn path_tag(dir: &Path) -> u64 {
    let text = dir.to_string_lossy().to_lowercase();
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// 返回当前进程应使用的显式 `AppUserModelID`。
///
/// 安装版固定为 [`APP_USER_MODEL_ID`]；便携版按规范化后的便携数据目录派生
/// （`DEEIX.Winc.Portable.<hash>`），使不同目录中的便携副本在任务栏各自独立分组，同时在
/// Scoop 联接目录升级后仍保持不变。
pub fn app_user_model_id() -> Cow<'static, str> {
    let Some(dir) = winc_config::files::portable_dir() else {
        return Cow::Borrowed(APP_USER_MODEL_ID);
    };
    let dir = winc_config::files::canonicalize(&dir).unwrap_or(dir);
    Cow::Owned(format!(
        "{APP_USER_MODEL_ID}.Portable.{:016x}",
        path_tag(&dir)
    ))
}

/// 为当前进程设置显式 `AppUserModelID`，必须在创建任何窗口之前调用。
#[allow(unsafe_code)] // SetCurrentProcessExplicitAppUserModelID
pub fn set_app_user_model_id() {
    let wide: Vec<u16> = app_user_model_id()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: `wide` 是以 NUL 结尾的 UTF-16 字符串，在调用期间有效。
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(wide.as_ptr());
    }
}

/// 返回系统小图标尺寸（`SM_CXSMICON × SM_CYSMICON`），供窗口图标与任务管理器使用。
#[allow(unsafe_code)] // GetSystemMetrics
pub(crate) fn small_icon_size() -> Option<winit::dpi::PhysicalSize<u32>> {
    // SAFETY: `GetSystemMetrics` 仅读取系统指标常量，无内存安全前提。
    let (w, h) = unsafe { (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON)) };
    let w = u32::try_from(w).ok().filter(|&v| v > 0)?;
    let h = u32::try_from(h).ok().filter(|&v| v > 0)?;
    Some(winit::dpi::PhysicalSize::new(w, h))
}

/// 读取 Windows 系统的字体平滑与 `ClearType` 子像素排列设置。
#[allow(unsafe_code)] // SystemParametersInfoW
pub(crate) fn desktop_text_settings() -> cpui_render::DesktopTextSettings {
    let mut smoothing: i32 = 0;
    // SAFETY: `SPI_GETFONTSMOOTHING` 向 `pvparam` 写入一个 `BOOL`（`i32`），`smoothing` 在调用期间有效。
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETFONTSMOOTHING, 0, (&raw mut smoothing).cast(), 0) };
    if ok == 0 {
        return cpui_render::DesktopTextSettings::default();
    }
    let read_u32 = |action, default| {
        let mut value: u32 = default;
        // SAFETY: `SPI_GETFONTSMOOTHINGTYPE`/`ORIENTATION` 向 `pvparam` 写入一个 `u32`。
        let ok = unsafe { SystemParametersInfoW(action, 0, (&raw mut value).cast(), 0) };
        if ok != 0 { value } else { default }
    };
    let kind = read_u32(SPI_GETFONTSMOOTHINGTYPE, FE_FONTSMOOTHINGSTANDARD);
    let orientation = read_u32(
        SPI_GETFONTSMOOTHINGORIENTATION,
        FE_FONTSMOOTHINGORIENTATIONRGB,
    );
    crate::app::windows_desktop_text_settings(
        smoothing != 0,
        kind == FE_FONTSMOOTHINGCLEARTYPE,
        orientation == FE_FONTSMOOTHINGORIENTATIONBGR,
    )
}

/// 系统设置中鼠标滚轮一格滚动的行数（竖直）和字符数（横向）。
///
/// 行数设置为一次滚动一屏时为 `None`；读取失败时取系统默认值 3。
#[allow(unsafe_code)] // SystemParametersInfoW
pub fn wheel_scroll_amounts() -> (Option<u32>, u32) {
    /// `WHEEL_PAGESCROLL`（`<winuser.h>`）：一次滚动一屏。
    const PAGE: u32 = u32::MAX;
    let read = |action| {
        let mut value: u32 = 3;
        // SAFETY: 这两项设置向 `pvparam` 指向的位置写入一个 `u32`，`value` 在调用期间有效。
        let ok = unsafe { SystemParametersInfoW(action, 0, (&raw mut value).cast(), 0) };
        if ok != 0 { value } else { 3 }
    };
    let lines = read(SPI_GETWHEELSCROLLLINES);
    (
        (lines != PAGE).then_some(lines),
        read(SPI_GETWHEELSCROLLCHARS),
    )
}

/// 系统设置中的「动画效果」是否开启，读取失败时视为开启。
#[allow(unsafe_code)] // SystemParametersInfoW
pub fn client_area_animation() -> bool {
    let mut value: i32 = 1;
    // SAFETY: 该设置向 `pvparam` 指向的位置写入一个 `BOOL`，`value` 在调用期间有效。
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut value).cast(), 0) };
    ok == 0 || value != 0
}

/// 把多个文件或目录一次性移到回收站（`SHFileOperationW` 单次批量调用），避免批量回滚或
/// 删除时按文件逐个触发系统确认弹窗。
///
/// 放不进回收站的项（太大、在网络位置上）由系统统一询问一次是否彻底删除，不会直接删除；
/// 用户取消也算失败。
///
/// # Errors
///
/// 系统没能移动（文件正被占用、没有权限等）或用户取消时返回 `io::Error`。
#[allow(unsafe_code)] // CoInitializeEx、SHFileOperationW
pub fn move_all_to_recycle_bin(paths: &[std::path::PathBuf]) -> io::Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    // 可以一次给多个路径：各以 NUL 结尾，最后再多一个 NUL。
    let mut from: Vec<u16> = Vec::new();
    for path in paths {
        let abs = std::path::absolute(path)?;
        from.extend(abs.as_os_str().encode_wide());
        from.push(0);
    }
    from.push(0);
    let mut operation = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: from.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO
            | FOF_NOCONFIRMATION
            | FOF_NOERRORUI
            | FOF_SILENT
            | FOF_WANTNUKEWARNING) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    // 外壳的文件操作经 COM 调用外壳扩展，调用线程先初始化单线程套间。
    // SAFETY: 保留参数为空，成功后在下面调用一次 `CoUninitialize` 配对。
    let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
    // SAFETY: `operation` 中的指针指向本函数中有效的缓冲区（`from` 以两个 NUL 结尾），其余为空；
    // 调用同步完成，返回后不再使用这些指针。
    let code = unsafe { SHFileOperationW(&mut operation) };
    if com {
        // SAFETY: 与上面成功的 `CoInitializeEx` 配对。
        unsafe { CoUninitialize() };
    }
    /// 用户取消时返回的错误码（`DE_OPCANCELLED` 和 `ERROR_CANCELLED`）。
    const CANCELLED: [i32; 2] = [0x75, 1223];
    // 不显示错误提示时系统自行中止也会设置 `fAnyOperationsAborted`，有错误码时以错误码为准。
    if CANCELLED.contains(&code) || code == 0 && operation.fAnyOperationsAborted != 0 {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            winc_i18n::t!("common-trash-cancelled"),
        ));
    }
    if code != 0 {
        // 返回的是外壳自己的错误码（`DE_*`），与系统错误码部分重合，只用于说明。
        return Err(io::Error::other(winc_i18n::t!(
            "common-trash-failed-code",
            code = format!("0x{code:X}")
        )));
    }
    Ok(())
}

/// 把 `path` 移到系统回收站。
///
/// # Errors
///
/// 系统没能移动（文件正被占用、没有权限等）或用户取消时返回 `io::Error`。
pub fn move_to_recycle_bin(path: &Path) -> io::Result<()> {
    move_all_to_recycle_bin(&[path.to_path_buf()])
}

/// 系统有没有终端要用的伪终端接口（ConPTY，Windows 10 1809 起才有）。
#[allow(unsafe_code)] // GetModuleHandleW、GetProcAddress
pub fn has_conpty() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let name: Vec<u16> = "kernel32.dll\0".encode_utf16().collect();
    // SAFETY: `kernel32.dll` 在每个进程中都已加载；两个名字都以 NUL 结尾，只查函数在不在。
    unsafe {
        let module = GetModuleHandleW(name.as_ptr());
        !module.is_null()
            && GetProcAddress(module, c"CreatePseudoConsole".as_ptr().cast()).is_some()
    }
}

/// 离开当前接上的控制台；没有接上控制台时没有效果。
#[allow(unsafe_code)] // FreeConsole
pub fn detach_console() {
    use windows_sys::Win32::System::Console::FreeConsole;
    // SAFETY: 没有参数；未接上控制台时调用失败，没有其他影响。
    unsafe { FreeConsole() };
}

/// 允许进程 `pid` 把自己的窗口切到前台；本进程没有这项权限时没有效果。
#[allow(unsafe_code)] // AllowSetForegroundWindow
pub fn allow_foreground(pid: u32) {
    use windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow;
    // SAFETY: 只传入进程编号；调用失败时没有其他影响。
    unsafe { AllowSetForegroundWindow(pid) };
}

/// 请系统把窗口 `window` 切到前台；本进程没有前台权限时系统拒绝，改为闪烁任务栏按钮。
///
/// 不模拟按键：系统把模拟的按键当作用户输入，输入不是发给本进程时，其他进程转让来的前台权限
/// （见 [`allow_foreground`]）随之失效。
#[allow(unsafe_code)] // SetForegroundWindow
pub fn focus_window(window: &winit::window::Window) {
    use windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    // SAFETY: 句柄属于仍然存活的 `window`；系统拒绝时返回 0，没有其他影响。
    unsafe { SetForegroundWindow(handle.hwnd.get() as _) };
}

/// 将组字窗的起点设在光标左上角，保留候选窗的避让区域。
///
/// 部分输入法根据组字起点放置首次出现的候选窗。以光标左下角为起点会使候选窗下移一行。
#[allow(unsafe_code)] // ImmGetContext、ImmSetCompositionWindow、ImmReleaseContext
pub(crate) fn set_ime_composition_position(
    window: &winit::window::Window,
    position: winit::dpi::LogicalPosition<f64>,
) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::UI::Input::Ime::{
        CFS_POINT, COMPOSITIONFORM, ImmGetContext, ImmReleaseContext, ImmSetCompositionWindow,
    };
    use winit::dpi::Position;
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as _;
    let (x, y) = Position::from(position)
        .to_physical::<i32>(window.scale_factor())
        .into();
    let form = COMPOSITIONFORM {
        dwStyle: CFS_POINT,
        ptCurrentPos: POINT { x, y },
        rcArea: RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        },
    };
    // SAFETY: 句柄属于仍然存活的 `window`。`form` 在调用期间有效，非空上下文用同一窗口句柄释放。
    unsafe {
        let context = ImmGetContext(hwnd);
        if !context.is_null() {
            ImmSetCompositionWindow(context, &form);
            ImmReleaseContext(hwnd, context);
        }
    }
}

/// 重新激活已持有键盘焦点窗口的输入法上下文。
///
/// winit 在 Windows 上通过 `ImmAssociateContextEx` 开关输入法；窗口已有焦点时重新绑定默认
/// 上下文不会触发系统的 `WM_IME_SETCONTEXT`，部分 Windows 11 TSF 输入法（如豆包输入法）会因此
/// 停留在英文直通状态且不响应中英文切换键。
#[allow(unsafe_code)] // GetFocus、SendMessageW
pub(crate) fn reactivate_ime_context(window: &winit::window::Window) {
    use windows_sys::Win32::UI::Input::Ime::{ISC_SHOWUIALL, ISC_SHOWUICOMPOSITIONWINDOW};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_IME_SETCONTEXT};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let hwnd = handle.hwnd.get() as _;
    let show = (ISC_SHOWUIALL & !ISC_SHOWUICOMPOSITIONWINDOW) as isize;
    // SAFETY: 句柄属于仍然存活的 `window`；仅在窗口持有焦点时通知其输入法上下文重新激活。
    unsafe {
        if GetFocus() == hwnd {
            SendMessageW(hwnd, WM_IME_SETCONTEXT, 1, show);
        }
    }
}

/// 从命令行启动时接上该命令行的控制台，之后的 `println!`、`eprintln!` 输出到该控制台；从图形
/// 界面启动（没有父控制台）时什么也不做。
///
/// winc 是图形界面程序（`windows_subsystem = "windows"`），系统不会为它准备控制台。
#[allow(unsafe_code)] // AttachConsole
pub fn attach_console() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: 只接上父进程的控制台，失败（没有父控制台）时没有效果。
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// 返回显示器 `monitor`（`HMONITOR`）可用区域的宽度和高度（物理像素）；读取失败时返回 `None`。
///
/// 可用区域是显示器减去任务栏等系统保留区域后的部分，最大化的窗口占满可用区域。
pub fn work_size(monitor: isize) -> Option<(f64, f64)> {
    let work = monitor_info(monitor as _)?.rcWork;
    Some((
        f64::from(work.right - work.left),
        f64::from(work.bottom - work.top),
    ))
}

/// 返回窗口 `window` 还原后外框左上角的位置（物理像素）：系统记录的还原位置；读取失败时返回
/// `None`。
///
/// 记录的位置使用工作区坐标，与屏幕坐标相差窗口所在显示器上可用区域相对显示器的偏移（任务栏
/// 在左侧或顶部时不为零），在此换成屏幕坐标。
#[allow(unsafe_code)] // GetWindowPlacement、MonitorFromWindow
pub fn normal_position(window: &winit::window::Window) -> Option<(f64, f64)> {
    use windows_sys::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetWindowPlacement, WINDOWPLACEMENT};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    let hwnd = handle.hwnd.get() as _;
    // SAFETY: `WINDOWPLACEMENT` 只含整数字段，全零是有效值。
    let mut placement: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
    placement.length = size_of::<WINDOWPLACEMENT>() as u32;
    // SAFETY: 句柄属于仍然存活的 `window`；`placement` 是可写的栈变量，`length` 已按结构体
    // 大小填写，失败时返回 0。
    if unsafe { GetWindowPlacement(hwnd, &mut placement) } == 0 {
        return None;
    }
    // SAFETY: 句柄属于仍然存活的 `window`；`MONITOR_DEFAULTTONEAREST` 总是返回一台显示器。
    let info = monitor_info(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    let (normal, work, screen) = (placement.rcNormalPosition, info.rcWork, info.rcMonitor);
    Some((
        f64::from(normal.left + work.left - screen.left),
        f64::from(normal.top + work.top - screen.top),
    ))
}

/// 读取显示器 `monitor` 的范围和可用区域；读取失败时返回 `None`。
#[allow(unsafe_code)] // GetMonitorInfoW
pub(super) fn monitor_info(
    monitor: windows_sys::Win32::Graphics::Gdi::HMONITOR,
) -> Option<windows_sys::Win32::Graphics::Gdi::MONITORINFO> {
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITORINFO};
    // SAFETY: `MONITORINFO` 只含整数字段，全零是有效值。
    let mut info: MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<MONITORINFO>() as u32;
    // SAFETY: `info` 是可写的栈变量，`cbSize` 已按结构体大小填写；句柄无效时调用失败并返回 0。
    (unsafe { GetMonitorInfoW(monitor, &mut info) } != 0).then_some(info)
}

/// 以退出码 `code` 立即结束当前进程，不运行各 DLL 的 `DLL_PROCESS_DETACH` 回调。
///
/// 调用前必须已完成本进程全部清理（写回状态、释放窗口与后台线程、刷出标准输出与错误输出）。
/// 用于绕过 Windows 10 上部分显卡驱动在 `Windows.Data.Pdf` 使用后于 `ExitProcess` 卸载 DLL
/// 时触发的访问冲突。
#[allow(unsafe_code)] // GetCurrentProcess、TerminateProcess
pub fn terminate_process(code: u32) -> ! {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
    // SAFETY: `GetCurrentProcess` 返回当前进程的伪句柄，无需关闭；`TerminateProcess` 立即以
    // `code` 结束当前进程，调用方保证已完成所有需要落盘和刷出的清理。
    unsafe {
        let _ = TerminateProcess(GetCurrentProcess(), code);
    }
    // `TerminateProcess` 结束当前进程后不会返回；兜底满足发散返回类型。
    std::process::exit(i32::try_from(code).unwrap_or(1))
}
