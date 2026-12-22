//! Wayland 协议辅助：凭激活令牌把已有窗口切到前台（`xdg-activation-v1`），以及导出顶层窗口标识供
//! 桌面门户挂载模态对话框（`xdg-foreign-unstable-v2`）。
//!
//! 合成器只接受附带激活令牌的切换请求。令牌由新启动的 winc 随目标交来（见
//! `crate::instance::LaunchTokens`），或由用户正在操作的窗口申请（见
//! `App::focus_window_with`）；`winit` 只在新建窗口时使用令牌，已有窗口由本模块激活。
//! 本模块接入 `winit` 的 `wl_display`，在自己的事件队列上绑定 `xdg_activation_v1` 与
//! `zxdg_exporter_v2`。

// 范围：本模块；每个 `unsafe` 块都有 `// SAFETY:` 说明。
#![allow(unsafe_code)] // 接入 `winit` 的 Wayland 连接和窗口表面（libwayland 指针）

use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::{Mutex, OnceLock};

use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::{self, XdgActivationV1};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exported_v2::{self, ZxdgExportedV2};
use wayland_protocols::xdg::foreign::zv2::client::zxdg_exporter_v2::{self, ZxdgExporterV2};
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use winit::window::{ActivationToken, Window};

/// 首次使用时建立的对象；合成器不提供所需协议时为 `None`。
///
/// 存放在静态变量中，永不丢弃：丢弃时会释放事件队列，而进程退出时 `wl_display` 可能已关闭。
static WAYLAND: OnceLock<Option<Wayland>> = OnceLock::new();

/// 接入 `winit` 连接后绑定的 Wayland 协议对象。
struct Wayland {
    /// 与 `winit` 共用 `wl_display` 的连接，不拥有该 `wl_display`。
    connection: Connection,
    /// 合成器的 `xdg_activation_v1` 全局对象。
    activation: Option<XdgActivationV1>,
    /// 合成器的 `zxdg_exporter_v2` 全局对象。
    exporter: Option<ZxdgExporterV2>,
    /// 本模块的事件队列，每次操作时排空或等待一次往返。
    queue: Mutex<EventQueue<State>>,
}

/// 通过 `xdg-foreign` 导出的顶层窗口标识，用于桌面门户挂载模态对话框。
///
/// 持有期间该标识保持有效；释放时向合成器撤销导出，因此须在界面线程（`wl_display` 存活期间）释放。
pub struct ExportedToplevel {
    handle: String,
    exported: ZxdgExportedV2,
    connection: Connection,
}

impl ExportedToplevel {
    /// 合成器分配的窗口标识（不含 `wayland:` 前缀）。
    pub fn handle(&self) -> &str {
        &self.handle
    }
}

impl Drop for ExportedToplevel {
    fn drop(&mut self) {
        self.exported.destroy();
        let _ = self.connection.flush();
    }
}

/// 本模块事件队列的分发状态。
#[derive(Default)]
struct State {
    exported_handle: Option<String>,
}

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: xdg_activation_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgExporterV2, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZxdgExporterV2,
        _: zxdg_exporter_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZxdgExportedV2, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZxdgExportedV2,
        event: zxdg_exported_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let zxdg_exported_v2::Event::Handle { handle } = event {
            state.exported_handle = Some(handle);
        }
    }
}

/// `window` 是否是 Wayland 窗口。
pub fn is_wayland(window: &Window) -> bool {
    (window.display_handle()).is_ok_and(|h| matches!(h.as_raw(), RawDisplayHandle::Wayland(_)))
}

/// 取出 Wayland 窗口的 `wl_display` 与 `wl_surface` 指针；不是 Wayland 窗口时返回 `None`。
fn handles(window: &Window) -> Option<(NonNull<c_void>, NonNull<c_void>)> {
    let (Ok(display), Ok(handle)) = (window.display_handle(), window.window_handle()) else {
        return None;
    };
    let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(handle)) =
        (display.as_raw(), handle.as_raw())
    else {
        return None;
    };
    Some((display.display, handle.surface))
}

/// 凭激活令牌 `token` 请合成器把 `window` 切到前台，返回请求是否已发出。
///
/// `window` 不是 Wayland 窗口、合成器不支持 xdg-activation 或连接出错时返回 `false`。合成器
/// 可以拒绝请求（例如令牌已过期）。
pub fn activate(window: &Window, token: ActivationToken) -> bool {
    let Some((display, surface)) = handles(window) else {
        return false;
    };
    let wayland = WAYLAND.get_or_init(|| Wayland::bind(display));
    wayland
        .as_ref()
        .is_some_and(|wayland| wayland.activate(surface, token))
}

/// 导出 `window` 的顶层表面标识，供桌面门户把文件对话框挂载到该窗口上。
///
/// `window` 不是 Wayland 窗口、合成器不支持 `zxdg_exporter_v2` 或连接出错时返回 `None`。
pub fn export_toplevel(window: &Window) -> Option<ExportedToplevel> {
    let (display, surface) = handles(window)?;
    let wayland = WAYLAND.get_or_init(|| Wayland::bind(display));
    wayland.as_ref()?.export_toplevel(surface)
}

impl Wayland {
    /// 接入 `display` 并绑定所需协议；合成器都不提供或连接出错时返回 `None`。
    fn bind(display: NonNull<c_void>) -> Option<Wayland> {
        // SAFETY: `display` 取自存活的窗口，在事件循环存续期间有效；该连接不拥有
        // `wl_display`，只在有存活窗口时使用，且永不丢弃。
        let backend = unsafe { Backend::from_foreign_display(display.as_ptr().cast()) };
        let connection = Connection::from_backend(backend);
        let (globals, queue) = registry_queue_init::<State>(&connection).ok()?;
        let qh = queue.handle();
        let activation = globals.bind(&qh, 1..=1, ()).ok();
        let exporter = globals.bind(&qh, 1..=1, ()).ok();
        if activation.is_none() && exporter.is_none() {
            return None;
        }
        Some(Wayland {
            connection,
            activation,
            exporter,
            queue: Mutex::new(queue),
        })
    }

    /// 把原始 `wl_surface` 指针包装为当前连接上的 [`WlSurface`]。
    fn surface(&self, surface: NonNull<c_void>) -> Option<WlSurface> {
        // SAFETY: `surface` 是存活窗口的 `wl_surface`，属于同一个 `wl_display`，在本函数内有效；
        // 接口不符时返回错误。
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), surface.as_ptr().cast()) };
        id.ok()
            .and_then(|id| WlSurface::from_id(&self.connection, id).ok())
    }

    /// 以令牌 `token` 激活表面 `surface`，返回请求是否已发出。
    fn activate(&self, surface: NonNull<c_void>, token: ActivationToken) -> bool {
        let Some(activation) = &self.activation else {
            return false;
        };
        let Some(surface) = self.surface(surface) else {
            return false;
        };
        activation.activate(token.into_raw(), &surface);
        if let Ok(mut queue) = self.queue.lock() {
            let _ = queue.dispatch_pending(&mut State::default());
        }
        self.connection.flush().is_ok()
    }

    /// 导出表面 `surface` 并等待合成器发回标识。
    fn export_toplevel(&self, surface: NonNull<c_void>) -> Option<ExportedToplevel> {
        let exporter = self.exporter.as_ref()?;
        let surface = self.surface(surface)?;
        let mut queue = self.queue.lock().ok()?;
        let mut exported = ExportedToplevel {
            handle: String::new(),
            exported: exporter.export_toplevel(&surface, &queue.handle(), ()),
            connection: self.connection.clone(),
        };
        let mut state = State::default();
        queue.roundtrip(&mut state).ok()?;
        exported.handle = state.exported_handle?;
        Some(exported)
    }
}
