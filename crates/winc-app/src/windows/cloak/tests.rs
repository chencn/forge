//! `cloak` 的原生测试：在临时窗口上核对遮蔽期间的显示与最大化。
//!
//! 运行时需要交互式桌面：`cargo test -p winc-app --lib cloak -- --ignored`。

#![allow(unsafe_code)] // 测试窗口的 Win32 与 DWM 查询、子类回调。

use std::sync::atomic::{AtomicUsize, Ordering};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows_sys::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    IsWindowVisible, IsZoomed, SWP_SHOWWINDOW, WINDOWPOS, WM_WINDOWPOSCHANGED,
};
use winit::application::ApplicationHandler;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::windows::EventLoopBuilderExtWindows;
use winit::window::WindowId;

use super::*;

/// 测试窗口在未遮蔽状态下变为显示的次数。
static UNCLOAKED_SHOWS: AtomicUsize = AtomicUsize::new(0);

fn hwnd(window: &Window) -> HWND {
    let RawWindowHandle::Win32(handle) = window.window_handle().unwrap().as_raw() else {
        unreachable!()
    };
    handle.hwnd.get() as _
}

/// 窗口 `hwnd` 是否处于遮蔽状态；查询失败时为 `None`。
fn cloaked(hwnd: HWND) -> Option<bool> {
    let mut value: u32 = 0;
    // SAFETY: `hwnd` 是本线程创建且仍存活的测试窗口；`DWMWA_CLOAKED` 向 `pvattribute` 写入
    // 一个 `u32`，`value` 在调用期间有效，大小与之相符。
    let result = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            (&raw mut value).cast(),
            size_of::<u32>() as u32,
        )
    };
    (result >= 0).then_some(value != 0)
}

/// 子类回调：窗口变为显示时未处于遮蔽状态（或无法查询）则计入 [`UNCLOAKED_SHOWS`]。
unsafe extern "system" fn observe(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if msg == WM_WINDOWPOSCHANGED {
        // SAFETY: `WM_WINDOWPOSCHANGED` 的 `lparam` 指向系统在本次调用期间有效的 `WINDOWPOS`。
        let pos = unsafe { &*(lparam as *const WINDOWPOS) };
        if pos.flags & SWP_SHOWWINDOW != 0 && cloaked(hwnd) != Some(true) {
            UNCLOAKED_SHOWS.fetch_add(1, Ordering::Relaxed);
        }
    }
    // SAFETY: 原样转交本次收到的消息，参数来自系统。
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[test]
#[ignore = "creates a temporary window; requires an interactive Windows desktop"]
fn maximized_window_is_shown_only_while_cloaked() {
    #[derive(Default)]
    struct TestApp {
        checked: bool,
    }
    impl ApplicationHandler for TestApp {
        fn resumed(&mut self, event_loop: &ActiveEventLoop) {
            let window = event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("Winc cloak test")
                        .with_visible(false),
                )
                .unwrap();
            let hwnd = hwnd(&window);
            // SAFETY: `hwnd` 是本线程创建且仍存活的测试窗口；回调不使用 `dwRefData`。
            assert_ne!(unsafe { SetWindowSubclass(hwnd, Some(observe), 1, 0) }, 0);

            assert!(show_cloaked(&window, true));
            // SAFETY: 两个查询只读取本线程上存活窗口的状态。
            let (visible, zoomed) = unsafe { (IsWindowVisible(hwnd), IsZoomed(hwnd)) };
            assert!(visible != 0 && zoomed != 0);
            assert_eq!(cloaked(hwnd), Some(true));
            assert_eq!(UNCLOAKED_SHOWS.load(Ordering::Relaxed), 0);

            assert!(set_cloaked(&window, false));
            assert_eq!(cloaked(hwnd), Some(false));
            self.checked = true;
            event_loop.exit();
        }

        fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }
    let event_loop = EventLoop::builder().with_any_thread(true).build().unwrap();
    let mut app = TestApp::default();
    event_loop.run_app(&mut app).unwrap();
    assert!(app.checked);
}
