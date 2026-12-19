//! `to_rgba` 的测试：截图工具写出的 32 位 `BI_RGB` 的 `CF_DIBV5`、补齐的 24 位行、
//! 带掩码的 40 字节头。

use super::*;

/// 位图头：`size` 为头长度，其余字段按 `BITMAPINFOHEADER` 的布局，剩下的补零。
fn header(size: u32, width: i32, height: i32, bits: u16, compression: u32) -> Vec<u8> {
    let mut dib = vec![0; size as usize];
    dib[0..4].copy_from_slice(&size.to_le_bytes());
    dib[4..8].copy_from_slice(&width.to_le_bytes());
    dib[8..12].copy_from_slice(&height.to_le_bytes());
    dib[12..14].copy_from_slice(&1u16.to_le_bytes());
    dib[14..16].copy_from_slice(&bits.to_le_bytes());
    dib[16..20].copy_from_slice(&compression.to_le_bytes());
    dib
}

/// 40 字节的头配 `BI_BITFIELDS` 时三个掩码紧接在头后面；数据不全时不转换。
#[test]
fn masks_follow_a_short_header_and_truncated_data_is_refused() {
    // 通道顺序是 RGB（红在低字节）。
    let mut dib = header(40, 1, 1, 32, BI_BITFIELDS);
    for mask in [0x0000_00FFu32, 0x0000_FF00, 0x00FF_0000] {
        dib.extend(mask.to_le_bytes());
    }
    dib.extend([1, 2, 3, 0]);
    assert_eq!(to_rgba(&dib).unwrap().2, [1, 2, 3, 255]);
    dib.pop();
    assert_eq!(to_rgba(&dib), None);
}
