//! 其他程序（如资源管理器、桌面）把文件拖进窗口：窗口自己的放下目标，只接受文件，经窗口的
//! 代理通知应用。
//!
//! 创建窗口时关闭了 winit 的放下目标（见 `App::resumed`），它的 `QueryInterface` 未实现。

// COM 接口和 Win32 调用，每个 `unsafe` 块都有 `// SAFETY:` 说明。
#![allow(unsafe_code)]

use std::cell::Cell;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::Win32::Foundation::{HWND, POINTL};
use windows::Win32::System::Com::{
    CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget,
    IDropTarget_Impl, OleInitialize, OleUninitialize, RegisterDragDrop, ReleaseStgMedium,
    RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    DragQueryFileW, HDROP, IShellItemArray, SHCreateShellItemArrayFromDataObject, SIGDN_FILESYSPATH,
};
use windows::core::{Ref, implement};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::app::UserEvent;
use crate::winc::WindowProxy;

/// 拖进窗口的文件的进展。
#[derive(Debug)]
pub enum FileDrag {
    /// 文件拖入了窗口。
    Hovered,
    /// 文件拖出了窗口。
    Cancelled,
    /// 放下的文件和松手时的客户区坐标（逻辑像素）。
    Dropped(Vec<PathBuf>, (f32, f32)),
}

/// 窗口线程的 OLE 初始化由拖入和拖出共用。拖入登记失败时仍可拖出。
pub struct FileDrop {
    registered: Option<HWND>,
}

impl FileDrop {
    /// 为窗口线程初始化 OLE，尝试登记放下目标，拖动的进展经 `proxy` 通知应用。
    ///
    /// 必须在窗口所在的线程调用，且创建窗口时已关闭 winit 的放下目标。
    pub fn attach(window: &Window, proxy: WindowProxy) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let hwnd = HWND(handle.hwnd.get() as _);
        // SAFETY: 在窗口所在的线程上初始化 OLE，先于放下目标创建，晚于撤销登记释放。
        unsafe { OleInitialize(None) }.ok()?;
        let mut guard = Self { registered: None };
        let target: IDropTarget = Target {
            hwnd,
            proxy,
            files: Cell::new(false),
        }
        .into();
        // SAFETY: `hwnd` 属于仍然存活的 `window`，目标在登记期间由系统持有引用。
        if unsafe { RegisterDragDrop(hwnd, &target) }.is_ok() {
            guard.registered = Some(hwnd);
        }
        Some(guard)
    }
}

impl Drop for FileDrop {
    fn drop(&mut self) {
        if let Some(hwnd) = self.registered {
            // SAFETY: 只撤销本窗口成功登记的放下目标。
            let _ = unsafe { RevokeDragDrop(hwnd) };
        }
        // SAFETY: 在窗口线程上与成功的 OleInitialize 配对，包括返回 S_FALSE 的情形。
        unsafe { OleUninitialize() };
    }
}

/// 放下目标：只接受文件，并且只按复制处理，不让来源删除它的文件。
#[implement(IDropTarget)]
struct Target {
    hwnd: HWND,
    proxy: WindowProxy,
    /// 这次拖动携带的是否为文件。
    files: Cell<bool>,
}

impl Target_Impl {
    fn send(&self, drag: FileDrag) {
        let _ = self.proxy.send_event(UserEvent::FileDrag(drag));
    }

    /// 携带文件时优先把效果设为复制（来源仅提供链接时退回链接），不返回移动以免来源删除原文件。
    fn set_effect(&self, effect: *mut DROPEFFECT) {
        let accepted = self.files.get();
        // SAFETY: 系统传入的 `effect` 指向可写的 `DROPEFFECT`。
        unsafe {
            let offered = (*effect).0;
            *effect = if !accepted {
                DROPEFFECT_NONE
            } else if offered & DROPEFFECT_COPY.0 != 0 {
                DROPEFFECT_COPY
            } else if offered & DROPEFFECT_LINK.0 != 0 {
                DROPEFFECT_LINK
            } else {
                DROPEFFECT_NONE
            };
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.files.set(data.as_ref().is_some_and(has_files));
        self.set_effect(effect);
        if self.files.get() {
            self.send(FileDrag::Hovered);
        }
        Ok(())
    }

    fn DragOver(
        &self,
        _keys: MODIFIERKEYS_FLAGS,
        _point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        self.set_effect(effect);
        Ok(())
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if self.files.take() {
            self.send(FileDrag::Cancelled);
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<'_, IDataObject>,
        _keys: MODIFIERKEYS_FLAGS,
        point: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> windows::core::Result<()> {
        let Some(at) = super::pointer::client_location(self.hwnd.0, point.x, point.y) else {
            self.files.set(false);
            self.set_effect(effect);
            self.send(FileDrag::Cancelled);
            return Ok(());
        };
        self.set_effect(effect);
        // SAFETY: 系统传入的 `effect` 指向可读的 `DROPEFFECT`。
        let accepted = unsafe { *effect } != DROPEFFECT_NONE;
        self.files.set(false);
        let files = data.as_ref().filter(|_| accepted).map(files_of);
        match files {
            Some(files) if !files.is_empty() => self.send(FileDrag::Dropped(files, at)),
            _ => self.send(FileDrag::Cancelled),
        }
        Ok(())
    }
}

fn format() -> FORMATETC {
    FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// 数据对象是否携带文件。
fn has_files(data: &IDataObject) -> bool {
    // SAFETY: `data` 是有效的数据对象，`format` 返回的结构只在调用期间使用。
    unsafe { data.QueryGetData(&format()) }.is_ok()
}

/// `IDataObject::GetData` 返回的存储介质，离开作用域时由 `ReleaseStgMedium` 释放。
struct Medium(STGMEDIUM);

impl Drop for Medium {
    fn drop(&mut self) {
        // SAFETY: `self.0` 来自成功的 `IDataObject::GetData`，只在此处释放一次。
        unsafe { ReleaseStgMedium(&raw mut self.0) };
    }
}

/// 数据对象携带的文件的路径：优先直接读取 `CF_HDROP`，没有时再回退到外壳项目数组。
///
/// 部分第三方文件管理器（如 Arke）拖出映射网盘或远端虚拟网盘文件时，数据对象不含有效的
/// `Shell IDList Array`，或同时带有 `FileGroupDescriptorW` 并仅在目标读取 `CF_HDROP` 时才准备
/// 本地缓存路径；此时 `SHCreateShellItemArrayFromDataObject` 会失败或得到无本地路径的虚拟项。
fn files_of(data: &IDataObject) -> Vec<PathBuf> {
    let files = hdrop_files(data);
    if !files.is_empty() {
        return files;
    }
    shell_item_files(data)
}

fn hdrop_files(data: &IDataObject) -> Vec<PathBuf> {
    // SAFETY: `data` 是有效的数据对象，`format` 返回的结构只在调用期间使用。
    let Ok(medium) = (unsafe { data.GetData(&format()) }) else {
        return Vec::new();
    };
    let medium = Medium(medium);
    if medium.0.tymed != TYMED_HGLOBAL.0 as u32 {
        return Vec::new();
    }
    // SAFETY: `tymed` 已确认为 `TYMED_HGLOBAL`，联合体中的 `hGlobal` 字段有效。
    let hglobal = unsafe { medium.0.u.hGlobal };
    if hglobal.0.is_null() {
        return Vec::new();
    }
    let hdrop = HDROP(hglobal.0);
    // SAFETY: `hdrop` 指向 `GetData(CF_HDROP)` 返回的有效全局内存，传 `u32::MAX` 查询文件数量。
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    (0..count)
        .filter_map(|i| {
            // SAFETY: `i < count`，传 `None` 查询第 `i` 个路径所需的宽字符长度（不含末尾 NUL）。
            let len = unsafe { DragQueryFileW(hdrop, i, None) } as usize;
            if len == 0 {
                return None;
            }
            let mut buf = vec![0u16; len + 1];
            // SAFETY: `buf` 长度为 `len + 1`，可容纳完整路径及结尾的 NUL。
            let written = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) } as usize;
            (written > 0)
                .then(|| PathBuf::from(std::ffi::OsString::from_wide(&buf[..written.min(len)])))
        })
        .collect()
}

fn shell_item_files(data: &IDataObject) -> Vec<PathBuf> {
    // SAFETY: `data` 是有效的数据对象。
    let Ok(items): windows::core::Result<IShellItemArray> =
        (unsafe { SHCreateShellItemArrayFromDataObject(data) })
    else {
        return Vec::new();
    };
    // SAFETY: `items` 是有效的接口。
    let count = unsafe { items.GetCount() }.unwrap_or(0);
    (0..count)
        .filter_map(|i| {
            // SAFETY: `i` 小于项数，返回的字符串由 `CoTaskMemFree` 释放且只释放一次。
            unsafe {
                let name = items
                    .GetItemAt(i)
                    .ok()?
                    .GetDisplayName(SIGDN_FILESYSPATH)
                    .ok()?;
                let path = PathBuf::from(std::ffi::OsString::from_wide(name.as_wide()));
                CoTaskMemFree(Some(name.0.cast()));
                Some(path)
            }
        })
        .collect()
}
