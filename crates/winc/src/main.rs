//! `forge` 可执行文件的入口，程序的实现在 `winc-app` 中。

// 不加时 Windows 每次启动 forge 都会另开一个控制台窗口。
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    winc_app::run();
}

#[cfg(test)]
#[path = "../build_icon.rs"]
mod build_icon;

#[cfg(test)]
mod tests {
    use super::build_icon;

    fn read_u16(bytes: &[u8], at: usize) -> u16 {
        u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap())
    }

    fn read_u32(bytes: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    }

    fn read_utf16z(bytes: &[u8], at: usize) -> (String, usize) {
        let mut units = Vec::new();
        let mut pos = at;
        while pos + 2 <= bytes.len() {
            let unit = read_u16(bytes, pos);
            pos += 2;
            if unit == 0 {
                break;
            }
            units.push(unit);
        }
        (String::from_utf16(&units).unwrap(), pos)
    }

    #[test]
    fn app_resources_embeds_valid_version_info() {
        let ico = std::fs::read("../winc-app/assets/winc.ico").expect("read winc.ico");
        let res = build_icon::app_resources(&ico, 1, "0.3.1030").expect("build .res");

        // 遍历 `.res` 记录，找到 RT_VERSION (16) / ID 1。
        let mut pos = 0;
        let mut version_data = None;
        while pos < res.len() {
            let data_len = read_u32(&res, pos) as usize;
            let header_len = read_u32(&res, pos + 4) as usize;
            let kind = read_u16(&res, pos + 10);
            let name = read_u16(&res, pos + 14);
            let lang = read_u16(&res, pos + 22);
            let data_start = pos + header_len;
            let data = &res[data_start..data_start + data_len];
            if kind == 16 && name == 1 {
                assert_eq!(lang, 0x0409);
                version_data = Some(data);
            }
            pos = (data_start + data_len).next_multiple_of(4);
        }

        let vi = version_data.expect("RT_VERSION resource should be present");
        assert_eq!(read_u16(vi, 0) as usize, vi.len());
        assert_eq!(read_u16(vi, 2), 52); // sizeof(VS_FIXEDFILEINFO)
        assert_eq!(read_u16(vi, 4), 0);
        let (root_key, after_key) = read_utf16z(vi, 6);
        assert_eq!(root_key, "VS_VERSION_INFO");

        let fixed_at = after_key.next_multiple_of(4);
        assert_eq!(read_u32(vi, fixed_at), 0xFEEF_04BD);
        assert_eq!(read_u32(vi, fixed_at + 8), 3); // 0.3
        assert_eq!(read_u32(vi, fixed_at + 12), 1030 << 16); // 1030.0

        // 验证 StringFileInfo -> 040904B0 中包含 Explorer「打开方式」读取的 FileDescription。
        let sfi_at = (fixed_at + 52).next_multiple_of(4);
        let sfi_len = read_u16(vi, sfi_at) as usize;
        let (sfi_key, after_sfi_key) = read_utf16z(vi, sfi_at + 6);
        assert_eq!(sfi_key, "StringFileInfo");

        let table_at = after_sfi_key.next_multiple_of(4);
        let table_len = read_u16(vi, table_at) as usize;
        let (table_key, after_table_key) = read_utf16z(vi, table_at + 6);
        assert_eq!(table_key, "040904B0");

        let mut strings = std::collections::HashMap::new();
        let mut cur = after_table_key.next_multiple_of(4);
        let table_end = table_at + table_len;
        while cur < table_end {
            let entry_len = read_u16(vi, cur) as usize;
            let val_units = read_u16(vi, cur + 2) as usize;
            assert_eq!(read_u16(vi, cur + 4), 1);
            let (k, after_k) = read_utf16z(vi, cur + 6);
            let val_at = after_k.next_multiple_of(4);
            let (v, after_v) = read_utf16z(vi, val_at);
            assert_eq!((after_v - val_at) / 2, val_units);
            assert_eq!(after_v - cur, entry_len);
            strings.insert(k, v);
            cur = (cur + entry_len).next_multiple_of(4);
        }
        assert_eq!(
            strings.get("FileDescription").map(String::as_str),
            Some("Forge")
        );
        assert_eq!(
            strings.get("ProductName").map(String::as_str),
            Some("Forge")
        );
        assert_eq!(
            strings.get("OriginalFilename").map(String::as_str),
            Some("forge.exe")
        );
        assert_eq!(
            strings.get("FileVersion").map(String::as_str),
            Some("0.3.1030")
        );

        // 验证 VarFileInfo -> Translation = [0x0409, 0x04B0]。
        let vfi_at = (sfi_at + sfi_len).next_multiple_of(4);
        let (vfi_key, after_vfi_key) = read_utf16z(vi, vfi_at + 6);
        assert_eq!(vfi_key, "VarFileInfo");
        let var_at = after_vfi_key.next_multiple_of(4);
        assert_eq!(read_u16(vi, var_at + 2), 4);
        let (var_key, after_var_key) = read_utf16z(vi, var_at + 6);
        assert_eq!(var_key, "Translation");
        let trans_at = after_var_key.next_multiple_of(4);
        assert_eq!(read_u16(vi, trans_at), 0x0409);
        assert_eq!(read_u16(vi, trans_at + 2), 0x04B0);
    }
}
