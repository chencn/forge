//! Linux 上窗口自身的图标：X11 的停靠栏找不到桌面项 `winc.desktop` 时显示该图标。
//!
//! 图像取自嵌入 Windows 可执行文件的 `winc.ico` 中 256 像素的一项，与安装包中的图标一致。

use std::sync::OnceLock;

/// 应用图标 `winc.ico`：各尺寸的 PNG 依次存放，前面是图像目录。
const ICO: &[u8] = include_bytes!("../../../assets/winc.ico");

/// 返回窗口图标；图标文件损坏时返回 `None`，窗口不设图标。
///
/// 首次调用时解码，之后各窗口复用解码结果。
pub(in crate::app) fn window_icon() -> Option<winit::window::Icon> {
    static ICON: OnceLock<Option<winit::window::Icon>> = OnceLock::new();
    ICON.get_or_init(|| {
        let (pixels, width, height) = decode(largest_png(ICO)?)?;
        winit::window::Icon::from_rgba(pixels, width, height).ok()
    })
    .clone()
}

/// 返回 ICO 文件 `ico` 中 256 像素一项的 PNG 数据（目录中边长字节为 0 表示 256）。
fn largest_png(ico: &[u8]) -> Option<&[u8]> {
    let count = usize::from(u16::from_le_bytes([*ico.get(4)?, *ico.get(5)?]));
    (0..count).find_map(|i| {
        let entry = ico.get(6 + 16 * i..6 + 16 * (i + 1))?;
        let long =
            |at: usize| Some(u32::from_le_bytes(entry[at..at + 4].try_into().ok()?) as usize);
        let (size, offset) = (long(8)?, long(12)?);
        (entry[0] == 0).then(|| ico.get(offset..offset.checked_add(size)?))?
    })
}

/// 把 PNG 解码为 8 位 RGBA 像素，返回（像素，宽，高）；其他颜色格式返回 `None`。
fn decode(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let rgba = (frame.color_type, frame.bit_depth) == (png::ColorType::Rgba, png::BitDepth::Eight);
    pixels.truncate(frame.buffer_size());
    rgba.then_some((pixels, frame.width, frame.height))
}
