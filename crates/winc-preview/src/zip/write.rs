//! 写 zip 压缩包：每个文件用 deflate 压缩，压缩后不更小时原样存放，不使用 zip64 和加密。
//!
//! 修改时间固定为 1980-01-01 00:00（DOS 时间能表示的最早时刻），相同的输入总是得到相同的字节。

use super::{END_SIGNATURE, ENTRY_SIGNATURE, LOCAL_SIGNATURE};

/// 解压所需的格式版本：2.0 支持 deflate 和目录结构。
const VERSION: u16 = 20;
/// 写出方的系统与版本：高字节 3 表示 Unix，外部属性的高 16 位据此记录权限位。
const MADE_BY: u16 = (3 << 8) | VERSION;
/// 通用标志位中表示文件名为 UTF-8 的位（第 11 位）。
const UTF8_NAME: u16 = 1 << 11;
/// 固定的修改日期 1980-01-01：年份从 1980 起算，按 `年 << 9 | 月 << 5 | 日` 排列。
const DOS_DATE: u16 = (1 << 5) | 1;
/// deflate 的压缩级别，`miniz_oxide` 的取值范围是 0 到 10。
const LEVEL: u8 = 9;
/// 条目数的上限：读取时 `0xffff` 表示 zip64。
const MAX_ENTRIES: usize = 0xfffe;

/// 按给定顺序把 `files`（包中路径、内容、是否可执行）写成 zip。
///
/// 条目数、文件名长度、文件大小或包的总大小超出不使用 zip64 时的上限时返回 `None`。
pub fn write(files: &[(&str, &[u8], bool)]) -> Option<Vec<u8>> {
    if files.len() > MAX_ENTRIES {
        return None;
    }
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, content, executable) in files {
        let deflated = miniz_oxide::deflate::compress_to_vec(content, LEVEL);
        let (method, data): (u16, &[u8]) = if deflated.len() < content.len() {
            (8, &deflated)
        } else {
            (0, content)
        };
        let flags = if name.is_ascii() { 0 } else { UTF8_NAME };
        let name_len = u16::try_from(name.len()).ok()?;
        let offset = small(out.len())?;
        // 本地文件头与中央目录记录共有的字段：方法、时间、日期、校验值、两个大小、文件名长度。
        let mut shared = Vec::with_capacity(22);
        shared.extend(method.to_le_bytes());
        shared.extend(0u16.to_le_bytes());
        shared.extend(DOS_DATE.to_le_bytes());
        shared.extend(crc32(content).to_le_bytes());
        shared.extend(small(data.len())?.to_le_bytes());
        shared.extend(small(content.len())?.to_le_bytes());
        shared.extend(name_len.to_le_bytes());

        out.extend(LOCAL_SIGNATURE.to_le_bytes());
        out.extend(VERSION.to_le_bytes());
        out.extend(flags.to_le_bytes());
        out.extend(&shared);
        out.extend(0u16.to_le_bytes());
        out.extend(name.as_bytes());
        out.extend(data);

        central.extend(ENTRY_SIGNATURE.to_le_bytes());
        central.extend(MADE_BY.to_le_bytes());
        central.extend(VERSION.to_le_bytes());
        central.extend(flags.to_le_bytes());
        central.extend(&shared);
        // 附加字段、注释的长度，起始磁盘号，内部属性。
        central.extend([0; 8]);
        let mode: u32 = if executable { 0o100_755 } else { 0o100_644 };
        central.extend((mode << 16).to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }
    let start = small(out.len())?;
    let count = files.len() as u16;
    out.extend(&central);
    small(out.len())?;
    out.extend(END_SIGNATURE.to_le_bytes());
    out.extend([0; 4]);
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(small(central.len())?.to_le_bytes());
    out.extend(start.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    Some(out)
}

/// 不使用 zip64 时能写入四字节字段的值：小于 `u32::MAX`，该值本身表示 zip64。
fn small(value: usize) -> Option<u32> {
    u32::try_from(value).ok().filter(|&value| value != u32::MAX)
}

/// CRC-32 查找表（多项式 `0xEDB88320`，反射形式）。
const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut crc = index as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
            bit += 1;
        }
        table[index] = crc;
        index += 1;
    }
    table
};

/// 返回 `data` 的 CRC-32，即 zip 记录中的校验值。
fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, &byte| {
        CRC_TABLE[usize::from((crc as u8) ^ byte)] ^ (crc >> 8)
    })
}

#[cfg(test)]
mod tests {
    use super::super::Archive;
    use super::*;

    #[test]
    fn written_archives_read_back_with_standard_checksums() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let repeated = "night ".repeat(200);
        let files: [(&str, &[u8], bool); 3] = [
            ("plugin.json", b"{}", false),
            ("themes/night.json", repeated.as_bytes(), false),
            ("run.sh", "# 夜间".as_bytes(), true),
        ];
        let bytes = write(&files).unwrap();
        let zip = Archive::open(&bytes).unwrap();
        let names: Vec<&str> = zip.names().collect();
        assert_eq!(names, ["plugin.json", "themes/night.json", "run.sh"]);
        for (index, &(name, content, executable)) in files.iter().enumerate() {
            assert_eq!(zip.read_at(index).unwrap().unwrap(), content);
            assert_eq!(zip.is_executable(index), executable, "{name}");
        }
        // 重复内容按 deflate 存放，过短的内容原样存放。
        assert!(bytes.len() < repeated.len());
        assert_eq!(u16::from_le_bytes([bytes[8], bytes[9]]), 0);
    }
}
