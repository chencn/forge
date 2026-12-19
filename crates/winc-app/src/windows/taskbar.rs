//! 无边框最大化窗口对自动隐藏任务栏的边缘避让。
//!
//! 启用应用自绘标题栏（`with_decorations(false)`）并最大化时，客户区铺满整个显示器区域会
//! 让系统判定窗口处于全屏遮挡态，导致自动隐藏任务栏无法通过鼠标贴边唤出。在 `WM_NCCALCSIZE`
//! 中检测当前显示器上存在自动隐藏任务栏的边，仅将该边内缩 [`AUTOHIDE_INSET_PX`]（2 物理
//! 像素），与 Chromium（`kAutoHideTaskbarThicknessPx = 2`）及 VS Code 行为一致。

// Win32 AppBar 与窗口矩形查询，只在窗口线程的 `WM_NCCALCSIZE` 回调中调用。
#![allow(unsafe_code)]

use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HWND, LPARAM, RECT};
use windows_sys::Win32::Graphics::Gdi::{HMONITOR, MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows_sys::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE,
    ABM_GETTASKBARPOS, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowRect, IsZoomed, NCCALCSIZE_PARAMS,
};
use windows_sys::w;

/// 自动隐藏任务栏边缘避让厚度（物理像素），对齐 Chromium `kAutoHideTaskbarThicknessPx`。
const AUTOHIDE_INSET_PX: i32 = 2;

/// 当前显示器上存在自动隐藏任务栏的边集合。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct AutoHideEdges {
    left: bool,
    top: bool,
    right: bool,
    bottom: bool,
}

impl AutoHideEdges {
    fn any(self) -> bool {
        self.left || self.top || self.right || self.bottom
    }

    fn set_edge(&mut self, edge: u32) {
        match edge {
            ABE_LEFT => self.left = true,
            ABE_TOP => self.top = true,
            ABE_RIGHT => self.right = true,
            ABE_BOTTOM => self.bottom = true,
            _ => {}
        }
    }
}

/// 在 `WM_NCCALCSIZE`（`wparam != 0`）已由 `winit` 计算完毕后调用：若自绘标题栏窗口处于
/// 最大化状态且当前显示器存在自动隐藏任务栏，将对应边缘内缩 [`AUTOHIDE_INSET_PX`] 物理像素。
pub(super) fn inset_maximized_for_autohide_taskbar(hwnd: HWND, lparam: LPARAM) {
    if lparam == 0 {
        return;
    }
    // SAFETY: `hwnd` 是当前回调所属的有效窗口，`IsZoomed` 无指针参数。
    if unsafe { IsZoomed(hwnd) } == 0 {
        return;
    }
    // SAFETY: `hwnd` 是当前回调所属的有效窗口，`MonitorFromWindow` 无指针参数。
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    let Some(info) = super::monitor_info(monitor) else {
        return;
    };
    let edges = autohide_edges(monitor, info.rcMonitor);
    if !edges.any() {
        return;
    }
    // SAFETY: 系统在 `WM_NCCALCSIZE` 且 `wparam != 0` 时保证 `lparam` 指向可写的
    // `NCCALCSIZE_PARAMS`，且当前回调独占修改 `rgrc[0]`。
    let params = unsafe { &mut *(lparam as *mut NCCALCSIZE_PARAMS) };
    apply_autohide_inset(&mut params.rgrc[0], info.rcMonitor, edges);
}

/// 查询 `monitor`（屏幕范围 `monitor_rect`）上存在自动隐藏任务栏的边。
///
/// 先用 `ABM_GETAUTOHIDEBAREX` 逐边查询；若四边均为空（多屏副显示器上的
/// `Shell_SecondaryTrayWnd` 在部分 Windows 版本中不经该接口返回），再检查系统任务栏是否开启
/// 自动隐藏并匹配该显示器上的 `Shell_SecondaryTrayWnd`。
fn autohide_edges(monitor: HMONITOR, monitor_rect: RECT) -> AutoHideEdges {
    let mut edges = AutoHideEdges::default();
    for edge in [ABE_LEFT, ABE_TOP, ABE_RIGHT, ABE_BOTTOM] {
        if has_autohide_bar(edge, monitor_rect) {
            edges.set_edge(edge);
        }
    }
    if edges.any() {
        return edges;
    }
    if !system_taskbar_autohides() {
        return edges;
    }
    if let Some(tray) = secondary_tray_on(monitor) {
        let mut tray_rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        // SAFETY: `tray` 是刚枚举到的有效顶层窗口句柄，`tray_rect` 指向可写栈变量。
        let edge = if unsafe { GetWindowRect(tray, &mut tray_rect) } != 0 {
            edge_from_tray_rect(tray_rect, monitor_rect)
        } else {
            None
        }
        .or_else(primary_taskbar_edge);
        if let Some(edge) = edge {
            edges.set_edge(edge);
        }
    }
    edges
}

/// 构造已填写 `cbSize` 的空 `APPBARDATA`。
fn appbar_data() -> APPBARDATA {
    // SAFETY: `APPBARDATA` 是纯 POD 结构体，全零是有效初始值。
    let mut data: APPBARDATA = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<APPBARDATA>() as u32;
    data
}

/// 查询 `monitor_rect` 的 `edge` 边是否注册了自动隐藏 `AppBar`。
fn has_autohide_bar(edge: u32, monitor_rect: RECT) -> bool {
    let mut data = appbar_data();
    data.uEdge = edge;
    data.rc = monitor_rect;
    // SAFETY: `data` 指向有效栈内存且 `cbSize` 正确。
    unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut data) != 0 }
}

/// 系统任务栏是否处于自动隐藏状态。
fn system_taskbar_autohides() -> bool {
    let mut data = appbar_data();
    // SAFETY: `data` 指向有效栈内存且 `cbSize` 正确。
    let state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut data) } as u32;
    state & ABS_AUTOHIDE != 0
}

/// 返回主任务栏停靠的边（`ABE_*`），查询失败时返回 `None`。
fn primary_taskbar_edge() -> Option<u32> {
    let mut data = appbar_data();
    // SAFETY: `data` 指向有效栈内存且 `cbSize` 正确。
    (unsafe { SHAppBarMessage(ABM_GETTASKBARPOS, &mut data) } != 0).then_some(data.uEdge)
}

/// 查找位于 `monitor` 上的副屏任务栏窗口（`Shell_SecondaryTrayWnd`）。
fn secondary_tray_on(monitor: HMONITOR) -> Option<HWND> {
    let class = w!("Shell_SecondaryTrayWnd");
    let mut prev: HWND = null_mut();
    loop {
        // SAFETY: `class` 以 NUL 结尾，其余指针参数要么为空要么是上一轮返回的有效句柄。
        let hwnd = unsafe { FindWindowExW(null_mut(), prev, class, null()) };
        if hwnd.is_null() {
            return None;
        }
        // SAFETY: `hwnd` 刚由 `FindWindowExW` 返回，`MonitorFromWindow` 无指针参数。
        if unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) } == monitor {
            return Some(hwnd);
        }
        prev = hwnd;
    }
}

/// 根据副屏任务栏矩形 `tray` 相对显示器 `monitor` 的位置判断其停靠的边。
fn edge_from_tray_rect(tray: RECT, monitor: RECT) -> Option<u32> {
    let w = (tray.right - tray.left).abs();
    let h = (tray.bottom - tray.top).abs();
    if w == 0 && h == 0 {
        return None;
    }
    if h >= w {
        let dist_left = (tray.left - monitor.left)
            .abs()
            .min((tray.right - monitor.left).abs());
        let dist_right = (tray.right - monitor.right)
            .abs()
            .min((tray.left - monitor.right).abs());
        Some(if dist_left <= dist_right {
            ABE_LEFT
        } else {
            ABE_RIGHT
        })
    } else {
        let dist_top = (tray.top - monitor.top)
            .abs()
            .min((tray.bottom - monitor.top).abs());
        let dist_bottom = (tray.bottom - monitor.bottom)
            .abs()
            .min((tray.top - monitor.bottom).abs());
        Some(if dist_top <= dist_bottom {
            ABE_TOP
        } else {
            ABE_BOTTOM
        })
    }
}

/// 将贴近 `monitor` 边缘的客户区 `rect` 按 `edges` 各内缩 [`AUTOHIDE_INSET_PX`] 物理像素，不重复内缩。
fn apply_autohide_inset(rect: &mut RECT, monitor: RECT, edges: AutoHideEdges) {
    let mut next = *rect;
    if edges.left && next.left <= monitor.left {
        next.left = monitor.left + AUTOHIDE_INSET_PX;
    }
    if edges.right && next.right >= monitor.right {
        next.right = monitor.right - AUTOHIDE_INSET_PX;
    }
    if edges.top && next.top <= monitor.top {
        next.top = monitor.top + AUTOHIDE_INSET_PX;
    }
    if edges.bottom && next.bottom >= monitor.bottom {
        next.bottom = monitor.bottom - AUTOHIDE_INSET_PX;
    }
    if next.left < next.right && next.top < next.bottom {
        *rect = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn rect_eq(a: RECT, b: RECT) -> bool {
        a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
    }

    #[test]
    fn apply_autohide_inset_shrinks_only_detected_edges_without_double_insetting() {
        let monitor = r(-1920, 0, 0, 1080);
        // 模拟顶边已有固定栏占位（top = 32），仅左边贴边且为自动隐藏任务栏。
        let mut client = r(-1920, 32, 0, 1080);
        apply_autohide_inset(
            &mut client,
            monitor,
            AutoHideEdges {
                left: true,
                top: true,
                ..Default::default()
            },
        );
        assert!(rect_eq(client, r(-1918, 32, 0, 1080)));

        // 再次调用不会重复内缩。
        apply_autohide_inset(
            &mut client,
            monitor,
            AutoHideEdges {
                left: true,
                ..Default::default()
            },
        );
        assert!(rect_eq(client, r(-1918, 32, 0, 1080)));
    }

    #[test]
    fn edge_from_tray_rect_detects_all_four_edges() {
        let m = r(0, 0, 1920, 1080);
        assert_eq!(edge_from_tray_rect(r(0, 0, 2, 1080), m), Some(ABE_LEFT));
        assert_eq!(
            edge_from_tray_rect(r(1918, 0, 1920, 1080), m),
            Some(ABE_RIGHT)
        );
        assert_eq!(edge_from_tray_rect(r(0, 0, 1920, 2), m), Some(ABE_TOP));
        assert_eq!(
            edge_from_tray_rect(r(0, 1078, 1920, 1080), m),
            Some(ABE_BOTTOM)
        );
    }
}
