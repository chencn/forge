//! 内嵌的 `winc.ico` 解码出来的窗口图标：Linux 上 X11 的停靠栏找不到桌面项时显示该图标；
//! Windows 上可执行文件资源里取不到图标时（例如链接器没有嵌入资源）也退回到这里。

use std::sync::OnceLock;

/// 应用图标 `winc.ico`：前面是图像目录，后面每一项是 PNG 或 32 位位图。
const ICO: &[u8] = include_bytes!("../../../assets/winc.ico");

/// 返回窗口图标；图标文件损坏时返回 `None`，窗口不设图标。
///
/// 首次调用时解码，之后各窗口复用解码结果。
pub(in crate::app) fn window_icon() -> Option<winit::window::Icon> {
    static ICON: OnceLock<Option<winit::window::Icon>> = OnceLock::new();
    ICON.get_or_init(|| {
        let (pixels, width, height) = icon_rgba(ICO)?;
        winit::window::Icon::from_rgba(pixels, width, height).ok()
    })
    .clone()
}

/// 解码 ICO 文件中边长最大的一项，返回（RGBA 像素，宽，高）。
fn icon_rgba(ico: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let count = usize::from(u16::from_le_bytes([*ico.get(4)?, *ico.get(5)?]));
    let mut best: Option<(u32, &[u8])> = None;
    for i in 0..count {
        let entry = ico.get(6 + 16 * i..6 + 16 * (i + 1))?;
        let long = |at: usize| -> Option<usize> {
            Some(u32::from_le_bytes(entry[at..at + 4].try_into().ok()?) as usize)
        };
        let (size, offset) = (long(8)?, long(12)?);
        let Some(data) = ico.get(offset..offset.checked_add(size)?) else {
            continue;
        };
        // 目录中边长字节为 0 表示 256 像素。
        let edge = match entry[0] {
            0 => 256,
            w => u32::from(w),
        };
        if best.is_none_or(|(widest, _)| edge > widest) {
            best = Some((edge, data));
        }
    }
    let (edge, data) = best?;
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        decode_png(data)
    } else {
        decode_dib(data, edge)
    }
}

/// 把 PNG 解码为 8 位 RGBA 像素，返回（像素，宽，高）；其他颜色格式返回 `None`。
fn decode_png(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let mut reader = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .ok()?;
    let mut pixels = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut pixels).ok()?;
    let rgba = (frame.color_type, frame.bit_depth) == (png::ColorType::Rgba, png::BitDepth::Eight);
    pixels.truncate(frame.buffer_size());
    rgba.then_some((pixels, frame.width, frame.height))
}

/// 把 ICO 中 32 位位图格式（BITMAPINFOHEADER + 自下而上的 BGRA 像素和掩码）的一项转成 RGBA；
/// 全透明（颜色表里的 alpha 全是 0）的老式位图按完全不透明处理。
fn decode_dib(data: &[u8], edge: u32) -> Option<(Vec<u8>, u32, u32)> {
    let u32_at = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
    };
    let header = u32_at(0)? as usize;
    if header < 40 {
        return None;
    }
    let width = i32::from_le_bytes(data.get(4..8)?.try_into().ok()?);
    let height = i32::from_le_bytes(data.get(8..12)?.try_into().ok()?);
    let bits = u16::from_le_bytes(data.get(14..16)?.try_into().ok()?);
    if width <= 0 || height == 0 || bits != 32 {
        return None;
    }
    let (w, h) = (width as u32, height.unsigned_abs() / 2);
    let top_down = height < 0;
    let stride = w as usize * 4;
    let mut pixels = vec![0u8; stride * h as usize];
    let opaque = {
        let mut any_alpha = false;
        for y in 0..h as usize {
            let row = if top_down { y } else { h as usize - 1 - y };
            let src = data.get(header + row * stride..header + row * stride + stride)?;
            let dst = &mut pixels[y * stride..(y + 1) * stride];
            for (px, out) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                out[0] = px[2];
                out[1] = px[1];
                out[2] = px[0];
                out[3] = px[3];
                any_alpha |= px[3] != 0;
            }
        }
        !any_alpha
    };
    if opaque {
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
    }
    // 目录里的边长和位图头不一致时以位图头为准；调用方只用来定大小。
    let _ = edge;
    Some((pixels, w, h))
}
