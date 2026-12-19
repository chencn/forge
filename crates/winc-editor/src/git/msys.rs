//! 依赖 MSYS2 运行时的 `git`：识别它，并在它的环境里关掉运行时对参数的展开。
//!
//! MSYS2 的运行时会把原生 Windows 进程传来的命令行参数按 shell 规则再展开一遍：`@{upstream}`
//! 变成 `@upstream`，`stash@{0}` 变成 `stash@0`。`MSYS` 中的 `noglob` 关掉这一步。MinGW 原生的
//! `git` 不经过这个运行时，不设置：变量会传给它拉起的 `sh.exe`，改变 `GIT_SEQUENCE_EDITOR` 的
//! 引号解析。远端和 WSL 中的 `git` 不读本机的环境，也不设置。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：读取本机 git 可执行文件的导入表"
)]

use std::ffi::OsStr;
use std::path::Path;
use std::process::Command;

/// `git` 是否依赖 MSYS2 运行时（导入表里有 `msys-2.0.dll`）。
pub(super) fn linked(program: &Path) -> bool {
    std::fs::read(program).is_ok_and(|image| imports_msys(&image))
}

/// 给命令的 `MSYS` 选项末尾加上 `noglob`，保留已有的选项。
pub(super) fn set_options(command: &mut Command) {
    let value = command.get_envs().find_map(|(name, value)| {
        name.to_str()
            .filter(|name| name.eq_ignore_ascii_case("MSYS"))
            .and(value)
    });
    command.env("MSYS", options(value));
}

/// 返回在 `existing` 末尾加上 `noglob` 的 `MSYS` 值。
///
/// MSYS2 的选项解析器里后出现的选项覆盖前面的，所以 `noglob` 必须放在最后；已有的
/// `noglob` 去掉后重新追加，避免 `noglob glob` 这样的值让后面的 `glob` 生效。
pub(super) fn options(existing: Option<&OsStr>) -> String {
    let existing = existing
        .map(|value| value.to_string_lossy())
        .unwrap_or_default();
    let mut options: Vec<&str> = existing
        .split_whitespace()
        .filter(|option| *option != "noglob")
        .collect();
    options.push("noglob");
    options.join(" ")
}

/// PE 的导入表里是否有 `msys-2.0.dll`。
fn imports_msys(image: &[u8]) -> bool {
    let Some((import_rva, import_size, sections)) = import_directory(image) else {
        return false;
    };
    let Some(start) = rva_to_offset(image, &sections, import_rva) else {
        return false;
    };
    let descriptors = (import_size as usize).max(20) / 20;
    let available = image.len().saturating_sub(start) / 20;
    for index in 0..descriptors.min(available) {
        let Some(at) = start.checked_add(index * 20) else {
            break;
        };
        let Some(name_rva) = u32_at(image, at + 12) else {
            break;
        };
        // 导入表以全零的项结尾。
        if name_rva == 0 {
            break;
        }
        let Some(name_at) = rva_to_offset(image, &sections, name_rva) else {
            continue;
        };
        let Some(name) = c_str(image, name_at) else {
            continue;
        };
        if name.eq_ignore_ascii_case("msys-2.0.dll") {
            return true;
        }
    }
    false
}

/// 读出 PE 的导入目录（RVA 和大小）与各节。
fn import_directory(image: &[u8]) -> Option<(u32, u32, Vec<Section>)> {
    if !image.starts_with(b"MZ") {
        return None;
    }
    let pe = u32_at(image, 0x3c)? as usize;
    if !image.get(pe..)?.starts_with(b"PE\0\0") {
        return None;
    }
    let coff = pe.checked_add(4)?;
    let section_count = u16_at(image, coff.checked_add(2)?)? as usize;
    let optional_size = u16_at(image, coff.checked_add(16)?)? as usize;
    let optional = coff.checked_add(20)?;
    // 数据目录前是它的项数；PE32 与 PE32+ 的可选头长度不同。
    let (count, directory) = match u16_at(image, optional)? {
        0x10b => (optional.checked_add(92)?, optional.checked_add(96)?),
        0x20b => (optional.checked_add(108)?, optional.checked_add(112)?),
        _ => return None,
    };
    // 数据目录的第 1 项是导入表（每项 8 字节：RVA 和大小），可选头里要有这一项。
    let end = optional.checked_add(optional_size)?;
    if u32_at(image, count)? < 2 || directory.checked_add(16)? > end {
        return None;
    }
    let import_rva = u32_at(image, directory.checked_add(8)?)?;
    let import_size = u32_at(image, directory.checked_add(12)?)?;
    if import_rva == 0 {
        return None;
    }
    let sections = read_sections(image, end, section_count)?;
    Some((import_rva, import_size, sections))
}

#[derive(Clone, Copy)]
struct Section {
    virtual_address: u32,
    virtual_size: u32,
    raw_pointer: u32,
    raw_size: u32,
}

fn read_sections(image: &[u8], start: usize, count: usize) -> Option<Vec<Section>> {
    let count = count.min(image.len().saturating_sub(start) / 40);
    let mut sections = Vec::with_capacity(count);
    for index in 0..count {
        let at = start.checked_add(index.checked_mul(40)?)?;
        sections.push(Section {
            virtual_address: u32_at(image, at.checked_add(12)?)?,
            virtual_size: u32_at(image, at.checked_add(8)?)?,
            raw_pointer: u32_at(image, at.checked_add(20)?)?,
            raw_size: u32_at(image, at.checked_add(16)?)?,
        });
    }
    Some(sections)
}

/// 把 RVA 换算成文件中的偏移；落在节的未初始化部分或文件外时返回 `None`。
fn rva_to_offset(image: &[u8], sections: &[Section], rva: u32) -> Option<usize> {
    let section = sections.iter().find(|section| {
        let size = section.raw_size.max(section.virtual_size);
        rva >= section.virtual_address && rva - section.virtual_address < size
    })?;
    let delta = rva - section.virtual_address;
    if delta >= section.raw_size {
        return None;
    }
    let offset = section.raw_pointer.checked_add(delta)? as usize;
    (offset < image.len()).then_some(offset)
}

fn c_str(image: &[u8], start: usize) -> Option<&str> {
    let bytes = image.get(start..)?;
    let end = bytes.iter().position(|byte| *byte == 0)?;
    std::str::from_utf8(&bytes[..end]).ok()
}

fn u16_at(image: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    Some(u16::from_le_bytes(image.get(offset..end)?.try_into().ok()?))
}

fn u32_at(image: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    Some(u32::from_le_bytes(image.get(offset..end)?.try_into().ok()?))
}

#[cfg(test)]
mod tests;
