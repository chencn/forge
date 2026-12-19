//! 剪贴板中的位图（从 `BITMAPINFOHEADER` 或 `BITMAPV5HEADER` 起的 DIB）转成 RGBA 像素。
//!
//! Windows 的剪贴板给出位图头和紧随其后的像素。截图工具写出的 `CF_DIBV5` 常是 32 位 `BI_RGB`
//! 并在头里声明 alpha 掩码，交给只认「`BI_BITFIELDS` 之后跟着 12 字节掩码」的解码器会少读一段
//! 而失败，因此在这里按头里的字段自己解码。位图头的布局见微软文档 `BITMAPINFOHEADER`、
//! `BITMAPV5HEADER`。

/// `BITMAPINFOHEADER` 的长度，也是位图头的最小长度。
const INFO_HEADER: usize = 40;
/// V4、V5 头里颜色掩码（红、绿、蓝、alpha 各 4 字节）相对头开始的位置。
const MASKS_AT: usize = 40;
/// 压缩方式：不压缩、带颜色掩码。
const BI_RGB: u32 = 0;
const BI_BITFIELDS: u32 = 3;

/// 各通道在像素中的位掩码；`alpha` 为 0 表示没有 alpha 通道。
struct Masks {
    red: u32,
    green: u32,
    blue: u32,
    alpha: u32,
}

/// `BI_RGB` 的通道顺序：32 位是 BGRX，24 位是 BGR。
const BGR: Masks = Masks {
    red: 0x00FF_0000,
    green: 0x0000_FF00,
    blue: 0x0000_00FF,
    alpha: 0,
};

/// 一张位图的最大像素数：避免异常的头要求分配过大的内存；取自调参，远大于常见的屏幕截图。
const MAX_PIXELS: usize = 1 << 28;

/// 把 `dib` 中的位图转成宽、高和自上而下逐行的 RGBA 字节；格式不认识或数据不全时返回 `None`。
///
/// 支持 24 位和 32 位的 `BI_RGB`、`BI_BITFIELDS`，包括自上而下（高度为负）的位图。`BI_RGB` 的
/// 32 位位图只在头里声明了 alpha 掩码（V4、V5 头）时使用 alpha，否则不透明：该字节按文档是
/// 未使用的，很多程序把它留成 0，照 alpha 解释会得到整张透明的图。
pub(crate) fn to_rgba(dib: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let header = word(dib, 0)? as usize;
    let width = word(dib, 4)? as i32;
    let height = word(dib, 8)? as i32;
    let bits = half(dib, 14)?;
    let compression = word(dib, 16)?;
    if header < INFO_HEADER || header > dib.len() || width <= 0 || height == 0 {
        return None;
    }
    if !matches!(compression, BI_RGB | BI_BITFIELDS) || !matches!(bits, 24 | 32) {
        return None;
    }
    let (width, rows) = (width as usize, height.unsigned_abs() as usize);
    let top_down = height < 0;
    if width.checked_mul(rows)? > MAX_PIXELS {
        return None;
    }

    // V4、V5 头里自带掩码；40 字节的头只有 `BI_BITFIELDS` 时才有，紧接在头后面。
    let (masks, start) = match (compression, header >= MASKS_AT + 16) {
        (BI_BITFIELDS, true) => (masks_at(dib, MASKS_AT, true)?, header),
        (BI_BITFIELDS, false) => (masks_at(dib, header, false)?, header + 12),
        (_, true) => {
            let declared = masks_at(dib, MASKS_AT, true)?;
            // `BI_RGB` 不按掩码取色，只认头里声明的 alpha。
            (
                Masks {
                    alpha: declared.alpha,
                    ..BGR
                },
                header,
            )
        }
        _ => (BGR, header),
    };
    let masks = match masks.red | masks.green | masks.blue {
        0 => Masks {
            alpha: masks.alpha,
            ..BGR
        },
        _ => masks,
    };

    let pixel = usize::from(bits / 8);
    // 每行补齐到 4 字节。
    let stride = (width.checked_mul(usize::from(bits))?.checked_add(31)? / 32) * 4;
    let pixels = dib.get(start..)?;
    if pixels.len() < stride.checked_mul(rows)? {
        return None;
    }

    let mut rgba = Vec::with_capacity(width * rows * 4);
    for row in 0..rows {
        let source = if top_down { row } else { rows - 1 - row };
        let line = &pixels[source * stride..][..width * pixel];
        for chunk in line.chunks_exact(pixel) {
            let value = chunk
                .iter()
                .rev()
                .fold(0u32, |value, &byte| value << 8 | u32::from(byte));
            let alpha = match masks.alpha {
                0 => 0xFF,
                mask => channel(value, mask),
            };
            rgba.extend([
                channel(value, masks.red),
                channel(value, masks.green),
                channel(value, masks.blue),
                alpha,
            ]);
        }
    }
    Some((width, rows, rgba))
}

/// 读出 `at` 处的颜色掩码：`alpha` 为真时是 V4、V5 头里的四个，否则是头后面的三个。
fn masks_at(dib: &[u8], at: usize, alpha: bool) -> Option<Masks> {
    Some(Masks {
        red: word(dib, at)?,
        green: word(dib, at + 4)?,
        blue: word(dib, at + 8)?,
        alpha: if alpha { word(dib, at + 12)? } else { 0 },
    })
}

/// 取出像素 `value` 中 `mask` 选出的通道，换算成 0 到 255。
fn channel(value: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    let part = (value & mask) >> shift;
    (u64::from(part) * 255 / u64::from(max)) as u8
}

/// 读出 `at` 处的小端 32 位整数。
fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

/// 读出 `at` 处的小端 16 位整数。
fn half(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

#[cfg(test)]
mod tests;
