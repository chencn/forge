//! GNOME 的窗口按钮排布：读取桌面的设置 `org.gnome.desktop.wm.preferences` 的 `button-layout`，
//! 得到最小化、最大化、关闭三个按钮各在标题栏的哪一端、按什么顺序（`crate::app::WindowControls`）。
//!
//! 设置经 XDG 桌面门户（`org.freedesktop.portal.Settings`）读取：GNOME 的门户把它从这里转发出来，
//! 沙盒中的应用也能读到。门户后来另有标准的 `org.freedesktop.appearance` 的 `button-placement`，各
//! 桌面对它的支持还不一致，这里仍读 GNOME 自己的设置。
//!
//! 读取在后台线程中进行，并跟随设置的变化。建窗口时不等待读取，尚未读到时先用默认排布，读到后
//! 经 `WindowControlsChanged` 事件更新各窗口。门户不提供该设置（非 GNOME 桌面、没有门户）时没有
//! 结果，调用方使用默认排布，三个按钮都在右端。

use crate::app::{WindowControl, WindowControls};

/// 返回设置值 `text` 中的排布：冒号前的按钮在左端，冒号后的在右端，各自按书写的顺序从左到右。
///
/// 普通的写法如 `appmenu:minimize,maximize,close`（三个都在右端）、`close,minimize,maximize:`（三个
/// 都在左端）。只认最小化、最大化、关闭这三个按钮；`appmenu`、`spacer`、`icon` 等由主题或窗口管理
/// 器绘制，跳过。没有冒号、两端都认不出按钮时返回 `None`，由调用方使用默认排布。
fn layout_of(text: &str) -> Option<WindowControls> {
    let (left, right) = text.split_once(':')?;
    let mut layout = WindowControls {
        left: Vec::new(),
        right: Vec::new(),
    };
    // 同一个按钮只放一次：设置在两端都写了同一个按钮时不画两个。
    let mut seen: Vec<WindowControl> = Vec::new();
    for (names, side) in [(left, &mut layout.left), (right, &mut layout.right)] {
        for name in names.split(',') {
            let control = match name.trim() {
                "minimize" => WindowControl::Minimize,
                "maximize" => WindowControl::Maximize,
                "close" => WindowControl::Close,
                _ => continue,
            };
            if !seen.contains(&control) {
                seen.push(control);
                side.push(control);
            }
        }
    }
    if seen.is_empty() {
        return None;
    }
    Some(layout)
}

#[cfg(all(unix, not(target_os = "macos")))]
mod portal;

#[cfg(all(unix, not(target_os = "macos")))]
pub(crate) use portal::{current, watch};
