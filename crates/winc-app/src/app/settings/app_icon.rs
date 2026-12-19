//! 应用图标的款式：设置页里的选择，以及窗口、程序坞和任务栏上图标的更换。

use winc_config::AppIcon;

use super::*;

/// 款式 `icon` 的 SVG 源码。
pub(crate) fn svg(icon: AppIcon) -> &'static str {
    match icon {
        AppIcon::Blue => crate::app::setup::ICON,
        AppIcon::Black => include_str!("../../../assets/app-icons/black.svg"),
        AppIcon::WhiteBlack => include_str!("../../../assets/app-icons/white-black.svg"),
        AppIcon::WhiteBlue => include_str!("../../../assets/app-icons/white-blue.svg"),
    }
}

/// 把 SVG 源码渲染成边长 `size`（物理像素）的 RGBA 像素（不预乘）；渲染失败时为空。
pub(in crate::app) fn render_svg(source: &str, size: u32) -> Vec<u8> {
    winc_preview::svg::load(source, None, None)
        .map(|picture| picture.render(size, size).rgba)
        .unwrap_or_default()
}

/// 返回款式 `icon` 渲染成边长 `size`（物理像素）的 RGBA 像素（不预乘）；渲染失败时为空。
pub(crate) fn render(icon: AppIcon, size: u32) -> Vec<u8> {
    render_svg(svg(icon), size)
}

/// `.ico` 文件中图像的边长（物理像素）。
#[cfg(windows)]
const ICO_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

/// 把各边长和对应的 RGBA 像素（不预乘）编码成 `.ico` 文件的内容：每个图像以 PNG 压缩，边长 256
/// 在目录项中记为 0。像素长度与边长不符或编码失败时为 `None`。
#[cfg(windows)]
fn encode_ico(images: &[(u32, &[u8])]) -> Option<Vec<u8>> {
    let mut pngs = Vec::with_capacity(images.len());
    for &(size, rgba) in images {
        pngs.push(winc_editor::paste::encode_png(
            size as usize,
            size as usize,
            rgba,
        )?);
    }
    let header = 6 + 16 * images.len();
    let mut out = Vec::with_capacity(header + pngs.iter().map(Vec::len).sum::<usize>());
    out.extend([0, 0, 1, 0]);
    out.extend(u16::try_from(images.len()).ok()?.to_le_bytes());
    let mut offset = u32::try_from(header).ok()?;
    for (&(size, _), png) in images.iter().zip(&pngs) {
        let edge = u8::try_from(size).unwrap_or(0);
        out.extend([edge, edge, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        let len = u32::try_from(png.len()).ok()?;
        out.extend(len.to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset = offset.checked_add(len)?;
    }
    for png in pngs {
        out.extend(png);
    }
    Some(out)
}

/// 返回款式 `icon` 的 `.ico` 文件内容，渲染或编码失败时为 `None`。
#[cfg(windows)]
fn ico_file(icon: AppIcon) -> Option<Vec<u8>> {
    let rendered: Vec<_> = ICO_SIZES.map(|size| (size, render(icon, size))).into();
    let images: Vec<_> = rendered
        .iter()
        .map(|(size, rgba)| (*size, rgba.as_slice()))
        .collect();
    encode_ico(&images)
}

/// macOS 的应用图标底板占画布的比例（824 / 960）：Forge 分区 F 的底板是 256 单位画布中的 240，
/// 换算到 1024 画布即 960，与安装包中的 `.icns` 一致。
#[cfg(target_os = "macos")]
const MACOS_TILE: f32 = 824.0 / 960.0;

/// 返回款式 `icon` 在 macOS 程序坞中的图标：边长 `size` 的 RGBA 像素，图案缩小后居中，四周留出
/// 系统图标的边距；渲染失败时为空。
#[cfg(target_os = "macos")]
fn dock_pixels(icon: AppIcon, size: u32) -> Vec<u8> {
    let inner = (size as f32 * MACOS_TILE).round() as u32;
    let art = render(icon, inner);
    if art.len() != inner as usize * inner as usize * 4 {
        return Vec::new();
    }
    let mut canvas = vec![0; size as usize * size as usize * 4];
    let edge = ((size - inner) / 2) as usize;
    for (y, row) in art.chunks_exact(inner as usize * 4).enumerate() {
        let at = ((y + edge) * size as usize + edge) * 4;
        canvas[at..at + row.len()].copy_from_slice(row);
    }
    canvas
}

impl App {
    /// 当前的应用图标款式：配置中没写时为 [`AppIcon::Blue`]。
    pub(crate) fn app_icon(&self) -> AppIcon {
        self.config.app_icon.unwrap_or_default()
    }

    /// 选用应用图标款式 `icon` 并记住：窗口、程序坞和「关于」页随即换上。
    ///
    /// 默认的款式不写进配置。
    pub(in crate::app) fn set_app_icon(&mut self, icon: AppIcon) {
        if icon == self.app_icon() {
            return;
        }
        self.config.app_icon = (icon != AppIcon::default()).then_some(icon);
        self.app_icon_changed();
        self.save_config();
        self.request_redraw();
    }

    /// 返回「应用图标」一组中第 `index` 个款式（见 [`AppIcon::ALL`]）边长 `size`（物理像素）的缩略图
    /// 像素，首次用到或缩放改变时渲染全部款式并留存；下标越界时为空。
    pub(crate) fn icon_thumb(&mut self, index: usize, size: u32) -> &[u8] {
        if self.settings.icons.as_ref().is_none_or(|&(s, _)| s != size) {
            let all = AppIcon::ALL.map(|icon| render(icon, size)).into();
            self.settings.icons = Some((size, all));
        }
        let all = self.settings.icons.as_ref().map(|(_, all)| all);
        all.and_then(|all| all.get(index))
            .map_or(&[], Vec::as_slice)
    }

    /// 款式变了之后更新窗口上的图标和「关于」页留存的图标。
    pub(in crate::app) fn app_icon_changed(&mut self) {
        self.settings.logo = None;
        self.apply_window_icon();
    }

    /// 把当前款式设为快捷方式的图标，由后台线程完成（见 `crate::windows::sync_shortcut_icon`）。
    ///
    /// 窗口自绘标题栏，窗口上的图标看不到。固定在任务栏上的图标和开始菜单、桌面的图标取自
    /// 快捷方式，需要改写快捷方式。
    #[cfg(windows)]
    pub(in crate::app) fn sync_shortcut_icons(&self) {
        let Some(dir) = self.store.state_path.as_deref().and_then(Path::parent) else {
            return;
        };
        let icon = self.app_icon();
        crate::windows::sync_shortcut_icon(icon, dir, move || ico_file(icon));
    }

    /// 把当前款式设为窗口、程序坞和任务栏上的图标。
    ///
    /// 默认的款式用安装包自带的图标：macOS 上恢复应用包里的图标，Windows 上用嵌入可执行文件的
    /// 图标，Linux 上用 `winc.ico`。Wayland 的任务栏图标只由桌面项按 `app_id` 提供，窗口上设置的
    /// 图标不生效，仍显示桌面项的图标。
    pub(in crate::app) fn apply_window_icon(&self) {
        let icon = self.app_icon();
        let default = icon == AppIcon::default();
        #[cfg(target_os = "macos")]
        crate::macos::set_dock_icon((!default).then(|| (dock_pixels(icon, 512), 512)));
        #[cfg(windows)]
        if let Some(window) = &self.window.handle {
            use winit::platform::windows::{IconExtWindows, WindowExtWindows};
            use winit::window::Icon;
            let from = |size| Icon::from_rgba(render(icon, size), size, size).ok();
            let (small, taskbar) = if default {
                let embedded = Icon::from_resource(1, None)
                    .ok()
                    .or_else(crate::app::lifecycle::window_icon::window_icon);
                (embedded.clone(), embedded)
            } else {
                (from(32), from(256))
            };
            window.set_window_icon(small);
            window.set_taskbar_icon(taskbar);
        }
        #[cfg(windows)]
        self.sync_shortcut_icons();
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(window) = &self.window.handle {
            let icon = if default {
                crate::app::lifecycle::window_icon::window_icon()
            } else {
                winit::window::Icon::from_rgba(render(icon, 256), 256, 256).ok()
            };
            window.set_window_icon(icon);
        }
        #[cfg(not(any(target_os = "macos", windows, unix)))]
        let _ = default;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::setup::logo_frame;

    #[test]
    fn every_style_renders_and_builds_up_layer_by_layer() {
        for icon in AppIcon::ALL {
            let full = render(icon, 64);
            assert_eq!(full.len(), 64 * 64 * 4, "{icon:?}");
            assert_ne!(logo_frame(icon, 64, 0.5), full, "{icon:?}");
        }
    }
}
