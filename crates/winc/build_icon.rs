//! 生成 Windows 资源文件（`.res`），包含应用图标与版本信息（`VS_VERSION_INFO`）：链接器直接接受
//! 这种格式，不需要资源编译器。

/// 资源类型：单个图标。
const RT_ICON: u16 = 3;
/// 资源类型：图标组，列出同一个图标的各个尺寸。
const RT_GROUP_ICON: u16 = 14;
/// 资源类型：版本信息（`VS_VERSION_INFO`），Explorer「打开方式」据此读取 `FileDescription`。
const RT_VERSION: u16 = 16;
/// 版本信息的标准资源编号（`VS_VERSION_INFO`）。
const VERSION_INFO_ID: u16 = 1;
/// 图标资源的内存标志：可移动、用时才加载、可丢弃。
const ICON_MEMORY_FLAGS: u16 = 0x1030;
/// 版本资源的内存标志：可移动、纯净（`MOVEABLE | PURE`）。
const VERSION_MEMORY_FLAGS: u16 = 0x0030;
/// 资源的语言：与语言无关。
const NEUTRAL_LANGUAGE: u16 = 0;
/// 版本资源的语言：美式英语（`MAKELANGID(LANG_ENGLISH, SUBLANG_ENGLISH_US)`）。
const EN_US_LANGUAGE: u16 = 0x0409;
/// 版本字符串表的代码页：Unicode UTF-16（1200）。
const UNICODE_CODEPAGE: u16 = 0x04B0;
/// ICO 文件头的长度。
const ICO_HEADER: usize = 6;
/// ICO 目录项的长度。
const ICO_ENTRY: usize = 16;

/// 生成包含应用图标和 `VS_VERSION_INFO` 版本信息的 `.res` 文件内容；图标组的编号是 `group`。
///
/// 各尺寸的编号从 1 起。文件头不合法或目录项超出文件范围时返回 `None`。
pub fn app_resources(ico: &[u8], group: u16, version: &str) -> Option<Vec<u8>> {
    let word = |at: usize| Some(u16::from_le_bytes(ico.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(ico.get(at..at + 4)?.try_into().ok()?));
    if word(0)? != 0 || word(2)? != 1 {
        return None;
    }
    let count = word(4)?;

    // `.res` 文件以一条类型和名称都是 0 的空记录开头，用来和 16 位格式区分。
    let mut res = Vec::new();
    push_resource(&mut res, 0, 0, 0, 0, &[]);

    let mut directory = vec![0, 0, 1, 0];
    directory.extend(count.to_le_bytes());
    for id in 1..=count {
        let entry = ICO_HEADER + ICO_ENTRY * usize::from(id - 1);
        let size = long(entry + 8)?;
        let offset = long(entry + 12)? as usize;
        let image = ico.get(offset..offset.checked_add(size as usize)?)?;
        push_resource(
            &mut res,
            RT_ICON,
            id,
            ICON_MEMORY_FLAGS,
            NEUTRAL_LANGUAGE,
            image,
        );
        // 前 12 字节（尺寸、颜色数、位面、位深、数据长度）两种目录相同，最后的文件偏移换成编号。
        directory.extend(ico.get(entry..entry + 12)?);
        directory.extend(id.to_le_bytes());
    }
    push_resource(
        &mut res,
        RT_GROUP_ICON,
        group,
        ICON_MEMORY_FLAGS,
        NEUTRAL_LANGUAGE,
        &directory,
    );

    let version_info = build_version_info(version);
    push_resource(
        &mut res,
        RT_VERSION,
        VERSION_INFO_ID,
        VERSION_MEMORY_FLAGS,
        EN_US_LANGUAGE,
        &version_info,
    );
    Some(res)
}

/// 构造 `VS_VERSIONINFO` 二进制结构（`VS_FIXEDFILEINFO` + `StringFileInfo` + `VarFileInfo`）。
///
/// Windows Explorer 在「打开方式」等菜单中优先读取 `FileDescription` 作为应用显示名称
/// （未通过安装包写入注册表 `FriendlyAppName` 的 Scoop/便携版同样生效），避免回退显示 `winc.exe`。
fn build_version_info(version: &str) -> Vec<u8> {
    let version = version.trim();
    let (major, minor, patch, build) = parse_version_quad(version);
    let ver_ms = (u32::from(major) << 16) | u32::from(minor);
    let ver_ls = (u32::from(patch) << 16) | u32::from(build);

    // VS_FIXEDFILEINFO（固定 52 字节）。
    let mut fixed = Vec::with_capacity(52);
    for word in [
        0xFEEF_04BDu32, // dwSignature
        0x0001_0000,    // dwStrucVersion (1.0)
        ver_ms,         // dwFileVersionMS
        ver_ls,         // dwFileVersionLS
        ver_ms,         // dwProductVersionMS
        ver_ls,         // dwProductVersionLS
        0x0000_003F,    // dwFileFlagsMask (VS_FFI_FILEFLAGSMASK)
        0,              // dwFileFlags
        0x0004_0004,    // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001,    // dwFileType (VFT_APP)
        0,              // dwFileSubtype
        0,              // dwFileDateMS
        0,              // dwFileDateLS
    ] {
        fixed.extend(word.to_le_bytes());
    }

    let strings = [
        ("CompanyName", "chencn"),
        ("FileDescription", "Forge"),
        ("FileVersion", version),
        ("InternalName", "winc"),
        ("LegalCopyright", "chencn"),
        ("OriginalFilename", "forge.exe"),
        ("ProductName", "Forge"),
        ("ProductVersion", version),
    ];

    let mut out = Vec::new();
    write_version_block(
        &mut out,
        "VS_VERSION_INFO",
        0,
        Some(&fixed),
        fixed.len() as u16,
        |out| {
            write_version_block(out, "StringFileInfo", 1, None, 0, |out| {
                write_version_block(out, "040904B0", 1, None, 0, |out| {
                    for (idx, (key, val)) in strings.iter().enumerate() {
                        if idx > 0 {
                            align4(out);
                        }
                        let mut encoded = Vec::with_capacity((val.len() + 1) * 2);
                        let units = encode_utf16z(&mut encoded, val);
                        write_version_block(out, key, 1, Some(&encoded), units, |_| {});
                    }
                });
            });
            align4(out);
            write_version_block(out, "VarFileInfo", 1, None, 0, |out| {
                let mut trans = [0u8; 4];
                trans[..2].copy_from_slice(&EN_US_LANGUAGE.to_le_bytes());
                trans[2..].copy_from_slice(&UNICODE_CODEPAGE.to_le_bytes());
                write_version_block(
                    out,
                    "Translation",
                    0,
                    Some(&trans),
                    trans.len() as u16,
                    |_| {},
                );
            });
        },
    );
    out
}

/// 写入一个版本资源节点（`wLength`、`wValueLength`、`wType`、`szKey`、对齐填充、值与子节点）。
///
/// 节点的 `wLength` 为从起始位置到最后一个子节点末尾的精确字节数（不含自身后面的对齐填充）。
fn write_version_block(
    out: &mut Vec<u8>,
    key: &str,
    kind: u16,
    value: Option<&[u8]>,
    value_len: u16,
    children: impl FnOnce(&mut Vec<u8>),
) {
    let start = out.len();
    out.extend(0u16.to_le_bytes()); // wLength 占位，写完子节点后回填。
    out.extend(value_len.to_le_bytes());
    out.extend(kind.to_le_bytes());
    encode_utf16z(out, key);
    if let Some(value) = value {
        align4(out);
        out.extend(value);
    }
    let before_children = out.len();
    let aligned = before_children.next_multiple_of(4);
    out.resize(aligned, 0);
    children(out);
    // 没有子节点时去掉前面多填的对齐字节，使 `wLength` 紧贴值末尾。
    if out.len() == aligned {
        out.truncate(before_children);
    }
    let len = u16::try_from(out.len() - start).expect("版本资源节点长度超出 u16");
    out[start..start + 2].copy_from_slice(&len.to_le_bytes());
}

/// 将 `s` 编码为以 NUL 结尾的 UTF-16LE 并追加到 `out`，返回写入的 `u16` 码元个数（含结尾 NUL）。
fn encode_utf16z(out: &mut Vec<u8>, s: &str) -> u16 {
    let mut units = 0u16;
    for unit in s.encode_utf16() {
        out.extend(unit.to_le_bytes());
        units = units.checked_add(1).expect("UTF-16 字符串长度超出 u16");
    }
    out.extend(0u16.to_le_bytes());
    units.checked_add(1).expect("UTF-16 字符串长度超出 u16")
}

/// 将缓冲区按 4 字节边界补零对齐。
fn align4(buf: &mut Vec<u8>) {
    buf.resize(buf.len().next_multiple_of(4), 0);
}

/// 解析版本号字符串（如 `0.3.1030` 或 `0.3.1030-rc.1`）为四段 `u16`。
fn parse_version_quad(version: &str) -> (u16, u16, u16, u16) {
    let core = version.split(['-', '+']).next().unwrap_or("");
    let mut parts = core.split('.').map(|p| p.parse::<u16>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// 向 `res` 追加一条资源记录；类型和名称都是编号，记录按 4 字节对齐。
fn push_resource(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, language: u16, data: &[u8]) {
    res.extend((data.len() as u32).to_le_bytes());
    res.extend(32u32.to_le_bytes());
    res.extend([0xff, 0xff]);
    res.extend(kind.to_le_bytes());
    res.extend([0xff, 0xff]);
    res.extend(name.to_le_bytes());
    // 数据版本。
    res.extend(0u32.to_le_bytes());
    res.extend(flags.to_le_bytes());
    res.extend(language.to_le_bytes());
    // 版本和特征。
    res.extend([0; 8]);
    res.extend(data);
    res.resize(res.len().next_multiple_of(4), 0);
}
