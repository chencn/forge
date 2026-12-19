//! 系统文件对话框的拥有者窗口与常驻 STA 线程。
//!
//! 对话框在常驻的后台 STA 线程上运行，拥有者是该线程的隐藏窗口：
//! - 拥有者属于其他线程时，系统会挂接两个线程的输入队列，导致界面线程的事件循环空转；
//! - 每次临时新建线程并调用 `CoUninitialize` 在 Windows 11 上遇到第三方 Shell 扩展时容易卡死在
//!   清理阶段，导致主窗口一直停留在 `WS_DISABLED` 无法拖动、滚动和点击。常驻 STA 线程在启动时
//!   初始化一次 COM 且不反复卸载，关闭对话框后可立即恢复主窗口。

// Win32 调用；句柄只在创建它们的线程上使用，主窗口的句柄只用于跨线程安全的调用。
#![allow(unsafe_code)]

use std::num::NonZeroIsize;
use std::ptr::{null, null_mut};
use std::sync::{OnceLock, mpsc};

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
};
use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, EnumThreadWindows, GetPropW, GetWindowRect,
    IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, RemovePropW, SetForegroundWindow, SetPropW,
    TranslateMessage, WS_EX_TOOLWINDOW, WS_POPUP,
};
use winit::raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, RawWindowHandle,
    Win32WindowHandle, WindowHandle,
};
use winit::window::Window;

/// 主窗口上记录对话框所在线程编号的窗口属性名。
const DIALOG_THREAD: &str = "WincFileDialogThread";
/// 界面线程已受理弹窗、后台 STA 线程尚未登记真实线程号时的占位标记（Win32 线程 ID 为 4 的倍数）。
const DIALOG_PENDING: usize = 1;

/// 以 NUL 结尾的 UTF-16 字符串。
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// 主窗口的句柄，可以交给运行对话框的后台线程。
#[derive(Debug, Clone, Copy)]
pub struct MainWindow(isize);

impl MainWindow {
    /// 返回 `window` 的句柄；不是 Win32 窗口时返回 `None`。
    pub fn of(window: &Window) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        Some(MainWindow(handle.hwnd.get()))
    }

    fn hwnd(self) -> HWND {
        self.0 as HWND
    }
}

/// 在界面线程上为 `window` 登记一次文件对话框并立即禁用主窗口，防止重复触发产生竞态。
///
/// 已有对话框打开或正在启动时，将已有对话框切到前台并返回 `None`。
pub fn begin_file_dialog(window: &Window) -> Option<MainWindow> {
    let main = MainWindow::of(window)?;
    let name = wide(DIALOG_THREAD);
    // SAFETY: `name` 以 NUL 结尾；句柄来自当前界面线程的窗口。
    let existing = unsafe { GetPropW(main.hwnd(), name.as_ptr()) } as usize;
    if existing != 0 {
        raise_file_dialog(window);
        return None;
    }
    // SAFETY: `name` 以 NUL 结尾；占位标记不是指针；在界面线程禁用自身不会触发跨线程消息阻塞。
    unsafe {
        SetPropW(main.hwnd(), name.as_ptr(), DIALOG_PENDING as _);
        EnableWindow(main.hwnd(), 0);
    }
    Some(main)
}

/// 撤销 `main` 上的对话框标记并恢复其可用状态与前台焦点。
fn restore_main(main: MainWindow) {
    let name = wide(DIALOG_THREAD);
    // SAFETY: `name` 以 NUL 结尾；`RemovePropW`/`IsWindowEnabled`/`EnableWindow`/`SetForegroundWindow` 均允许对主窗口句柄调用。
    unsafe {
        RemovePropW(main.hwnd(), name.as_ptr());
        if IsWindowEnabled(main.hwnd()) == 0 {
            EnableWindow(main.hwnd(), 1);
        }
        SetForegroundWindow(main.hwnd());
    }
}

/// 在界面线程上兜底恢复 `window` 的可用状态与前台焦点（包含用户取消关闭对话框的情形）。
pub fn restore_after_file_dialog(window: &Window) {
    if let Some(main) = MainWindow::of(window) {
        restore_main(main);
    }
}

/// 在常驻的后台 STA 线程上执行文件对话框任务。
///
/// 线程启动时初始化一次 COM 且不反复 `CoUninitialize`，避免 `rfd` 内部配对调用在关闭弹窗后触发
/// 第三方 Shell 扩展卸载卡死。
pub fn run_file_dialog(task: impl FnOnce() + Send + 'static) -> bool {
    type Job = Box<dyn FnOnce() + Send>;
    static WORKER: OnceLock<mpsc::Sender<Job>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Job>();
        let _ = std::thread::Builder::new()
            .name("winc-file-dialog".into())
            .spawn(move || {
                // SAFETY: 本线程专用 STA，持有基础引用计数 1，进程退出前不反初始化。
                let _ = unsafe {
                    CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
                };
                while let Ok(job) = rx.recv() {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job));
                    drain_thread_messages();
                }
            });
        tx
    });
    tx.send(Box::new(task)).is_ok()
}

/// 清空当前 STA 线程残留的窗口消息，避免上一次对话框遗留的消息堆积。
fn drain_thread_messages() {
    // SAFETY: `MSG` 全零有效，仅清空当前线程的消息队列。
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// 对话框的拥有者：当前线程上与主窗口重合的隐藏窗口。存在期间主窗口被禁用。
///
/// 释放时恢复并激活主窗口，再销毁隐藏窗口；必须在创建它的线程上释放。
#[derive(Debug)]
pub struct DialogOwner {
    main: MainWindow,
    owner: NonZeroIsize,
}

impl DialogOwner {
    /// 在当前线程上为主窗口 `main` 创建拥有者并确保主窗口处于禁用状态；创建失败时返回 `None`。
    pub fn new(main: MainWindow) -> Option<Self> {
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        let class = wide("STATIC");
        // SAFETY: `rect` 是可写的栈变量，`class` 以 NUL 结尾且在调用期间有效；主窗口已销毁时
        // `GetWindowRect` 失败，隐藏窗口放在原点。
        let owner = unsafe {
            GetWindowRect(main.hwnd(), &mut rect);
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                class.as_ptr(),
                null(),
                WS_POPUP,
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        let owner = NonZeroIsize::new(owner as isize)?;
        let name = wide(DIALOG_THREAD);
        // SAFETY: `name` 以 NUL 结尾且在调用期间有效；属性值是线程编号，不是指针。
        unsafe {
            SetPropW(
                main.hwnd(),
                name.as_ptr(),
                GetCurrentThreadId() as usize as _,
            );
            if IsWindowEnabled(main.hwnd()) != 0 {
                EnableWindow(main.hwnd(), 0);
            }
        }
        Some(DialogOwner { main, owner })
    }
}

impl Drop for DialogOwner {
    fn drop(&mut self) {
        restore_main(self.main);
        // SAFETY: `owner` 由本线程创建且只销毁一次。
        unsafe {
            DestroyWindow(self.owner.get() as HWND);
        }
    }
}

impl HasWindowHandle for DialogOwner {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let raw = RawWindowHandle::Win32(Win32WindowHandle::new(self.owner));
        // SAFETY: 隐藏窗口在 `self` 释放之前一直存在。
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for DialogOwner {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Ok(DisplayHandle::windows())
    }
}

/// 窗口 `window` 有打开的文件对话框时，把对话框切到前台。
pub fn raise_file_dialog(window: &Window) {
    let Some(main) = MainWindow::of(window) else {
        return;
    };
    let name = wide(DIALOG_THREAD);
    // SAFETY: `name` 以 NUL 结尾且在调用期间有效；属性值是线程编号或占位标记。
    let thread = unsafe { GetPropW(main.hwnd(), name.as_ptr()) } as usize;
    if thread <= DIALOG_PENDING {
        return;
    }
    // SAFETY: 回调只读取窗口句柄，不保存。
    unsafe { EnumThreadWindows(thread as u32, Some(raise_visible), 0) };
}

/// 把第一个可见的窗口（对话框）切到前台并停止枚举。
unsafe extern "system" fn raise_visible(hwnd: HWND, _: LPARAM) -> BOOL {
    // SAFETY: `hwnd` 由系统在枚举时传入，枚举期间有效。
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return 1;
        }
        SetForegroundWindow(hwnd);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;

    #[test]
    fn the_owner_disables_the_main_window_until_it_is_dropped() {
        let class = wide("STATIC");
        // SAFETY: `class` 以 NUL 结尾且在调用期间有效；窗口在测试结束前销毁。
        let main = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                100,
                100,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        assert!(!main.is_null());
        let main_window = MainWindow(main as isize);
        let name = wide(DIALOG_THREAD);

        let owner = DialogOwner::new(main_window).unwrap();
        let hidden = owner.owner.get() as HWND;
        let RawWindowHandle::Win32(handle) = owner.window_handle().unwrap().as_raw() else {
            panic!("不是 Win32 窗口");
        };
        assert_eq!(handle.hwnd, owner.owner);
        // SAFETY: 两个窗口都由本线程创建且尚未销毁；`name` 以 NUL 结尾。
        unsafe {
            assert_eq!(IsWindowEnabled(main), 0);
            assert!(!GetPropW(main, name.as_ptr()).is_null());
        }

        drop(owner);
        // SAFETY: `main` 尚未销毁；`IsWindow` 接受已销毁的句柄并返回 0。
        unsafe {
            assert_ne!(IsWindowEnabled(main), 0);
            assert!(GetPropW(main, name.as_ptr()).is_null());
            assert_eq!(IsWindow(hidden), 0);
            DestroyWindow(main);
        }
    }
}
