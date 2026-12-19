//! 程序坞中的应用图标：运行期间换成设置中选的款式。

use super::dialogs::icon_image;
use super::*;

/// 把程序坞中的应用图标换成 `icon`（RGBA 像素，不预乘，边长），`None` 时恢复应用包里的图标。
///
/// 像素数与边长不符时不改动。须在主线程调用；退出后程序坞显示的仍是应用包里的图标，下次启动
/// 时再换。
pub fn set_dock_icon(icon: Option<(Vec<u8>, u32)>) {
    let image = match icon {
        Some((rgba, size)) => {
            if rgba.len() != size as usize * size as usize * 4 {
                return;
            }
            let pixels = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .map(|px| {
                    let a = u32::from(px[3]);
                    let premultiplied = |c: u8| (u32::from(c) * a + 127) / 255;
                    a << 24
                        | premultiplied(px[0]) << 16
                        | premultiplied(px[1]) << 8
                        | premultiplied(px[2])
                })
                .collect();
            let snapshot = Snapshot {
                pixels,
                width: size,
                height: size,
            };
            // 位图是 Retina 屏上的 2 倍图，逻辑尺寸取一半。
            let logical = size as f32 / 2.0;
            let icon = MenuIcon {
                image: &snapshot,
                size: (logical, logical),
            };
            let Some(image) = icon_image(&icon) else {
                return;
            };
            Some(image)
        }
        None => None,
    };
    // SAFETY: `NSApplication` 的公开 API，在主线程调用；`setApplicationIconImage:` 接受 `NSImage`
    // 或 `nil`（恢复应用包里的图标），图像由 `Retained` 持有到调用结束，系统自行保留。
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let ptr: *const AnyObject = image
            .as_deref()
            .map_or(std::ptr::null(), std::ptr::from_ref);
        let () = msg_send![app, setApplicationIconImage: ptr];
    }
}
