//! 读取导入表与拼接 `MSYS` 选项。

use super::*;

/// 一个最小的 PE32：一个 `.idata` 节，导入表的第一项指向 `name`。
fn image_with_import(name: &str) -> Vec<u8> {
    let mut image = vec![0u8; 0x400];
    image[0..2].copy_from_slice(b"MZ");
    image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    image[0x80..0x84].copy_from_slice(b"PE\0\0");
    image[0x86..0x88].copy_from_slice(&1u16.to_le_bytes());
    image[0x94..0x96].copy_from_slice(&0xe0u16.to_le_bytes());
    image[0x98..0x9a].copy_from_slice(&0x10bu16.to_le_bytes());
    image[0xf4..0xf8].copy_from_slice(&16u32.to_le_bytes());
    image[0x100..0x104].copy_from_slice(&0x1000u32.to_le_bytes());
    image[0x104..0x108].copy_from_slice(&40u32.to_le_bytes());
    image[0x178..0x17e].copy_from_slice(b".idata");
    image[0x180..0x184].copy_from_slice(&0x100u32.to_le_bytes());
    image[0x184..0x188].copy_from_slice(&0x1000u32.to_le_bytes());
    image[0x188..0x18c].copy_from_slice(&0x200u32.to_le_bytes());
    image[0x18c..0x190].copy_from_slice(&0x200u32.to_le_bytes());
    image[0x20c..0x210].copy_from_slice(&0x1040u32.to_le_bytes());
    image[0x240..0x240 + name.len()].copy_from_slice(name.as_bytes());
    image
}

#[test]
fn reads_the_import_table() {
    assert!(imports_msys(&image_with_import("msys-2.0.dll")));
    assert!(imports_msys(&image_with_import("MSYS-2.0.DLL")));
    assert!(!imports_msys(&image_with_import("KERNEL32.dll")));
    assert!(!imports_msys(b"not a PE"));
    // 数据目录只有一项，没有导入表那一项。
    let mut short = image_with_import("msys-2.0.dll");
    short[0xf4..0xf8].copy_from_slice(&1u32.to_le_bytes());
    assert!(!imports_msys(&short));
    assert!(!imports_msys(&[]));
}
