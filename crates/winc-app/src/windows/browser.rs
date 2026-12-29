//! 通过 Windows 外壳打开文件和网址，以及用登记的浏览器打开本地网页。

// 查询外壳关联与启动应用只能调用系统接口；每个 `unsafe` 块都有 `// SAFETY:` 说明。
#![allow(unsafe_code)]

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::Foundation::{S_FALSE, S_OK};
use windows_sys::Win32::UI::Shell::{
    ASSOCF, ASSOCF_INIT_IGNOREUNKNOWN, ASSOCF_IS_PROTOCOL, ASSOCF_NOTRUNCATE, ASSOCSTR,
    ASSOCSTR_EXECUTABLE, ASSOCSTR_PROGID, AssocQueryStringW, SEE_MASK_CLASSNAME,
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// 用 `https` 链接关联的浏览器打开本地网页 `path`；没有关联时退回 `.html` 文件的默认应用。
///
/// 查询关联和外壳启动应用都可能阻塞，应在后台线程调用。
///
/// # Errors
///
/// 无法启动浏览器，或者只能退回的默认应用正是本程序时返回 `io::Error`。
pub(crate) fn open_in_browser(path: &Path) -> io::Result<()> {
    if let Some(browser) = associated_string("https", ASSOCF_IS_PROTOCOL, ASSOCSTR_PROGID) {
        let path = std::path::absolute(path)?;
        return shell_open(&path, Some(&browser));
    }

    if let Some(extension) = path.extension().and_then(|extension| extension.to_str())
        && let Some(exe) = associated_string(&format!(".{extension}"), 0, ASSOCSTR_EXECUTABLE)
        && Path::new(&exe)
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                name.eq_ignore_ascii_case("forge.exe") || name.eq_ignore_ascii_case("winc.exe")
            })
    {
        return Err(crate::system::no_browser());
    }
    crate::system::open_with_default_app(path)
}

fn associated_string(association: &str, flags: ASSOCF, kind: ASSOCSTR) -> Option<String> {
    let association: Vec<u16> = association.encode_utf16().chain([0]).collect();
    let flags = flags | ASSOCF_INIT_IGNOREUNKNOWN | ASSOCF_NOTRUNCATE;
    let mut len = 0;
    // SAFETY: `association` 以 NUL 结尾，输出缓冲区为空，只查询所需长度。
    if unsafe {
        AssocQueryStringW(
            flags,
            kind,
            association.as_ptr(),
            null(),
            null_mut(),
            &mut len,
        )
    } != S_FALSE
        || len < 2
    {
        return None;
    }
    let mut text = vec![0; len as usize];
    // SAFETY: `association` 以 NUL 结尾，`text` 和 `len` 描述同一个可写缓冲区。
    if unsafe {
        AssocQueryStringW(
            flags,
            kind,
            association.as_ptr(),
            null(),
            text.as_mut_ptr(),
            &mut len,
        )
    } != S_OK
    {
        return None;
    }
    String::from_utf16(text.split(|&unit| unit == 0).next()?)
        .ok()
        .filter(|text| !text.is_empty())
}

/// 用 `class` 登记的应用打开文件。`class` 为 `None` 时用默认应用打开文件或网址 `target`，失败时由
/// 系统提示用户。
///
/// 可能阻塞，应在尚未初始化 COM 的后台线程调用。
///
/// # Errors
///
/// 无法初始化 COM 或启动应用时返回 `io::Error`。
pub(crate) fn shell_open(target: &Path, class: Option<&str>) -> io::Result<()> {
    let file: Vec<u16> = target.as_os_str().encode_wide().chain([0]).collect();
    let class: Option<Vec<u16>> = class.map(|class| class.encode_utf16().chain([0]).collect());
    // SAFETY: 结构体只含整数、原始指针及由它们组成的联合体，均可置零。
    let mut execute: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
    execute.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
    execute.fMask = SEE_MASK_NOASYNC;
    execute.lpFile = file.as_ptr();
    if let Some(class) = &class {
        execute.fMask |= SEE_MASK_CLASSNAME | SEE_MASK_FLAG_NO_UI;
        execute.lpVerb = windows_sys::w!("open");
        execute.lpClass = class.as_ptr();
    }
    execute.nShow = SW_SHOWNORMAL;

    // SAFETY: 保留参数为空，成功初始化后由本函数调用一次 `CoUninitialize`。
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
        .ok()
        .map_err(io::Error::other)?;
    // 由外壳使用指定的关联展开命令或激活打包应用，本地路径直接传入（避免百分号编码的
    // `file://` URI 被外壳按路径校验时对非 ASCII 路径返回 `ERROR_FILE_NOT_FOUND`）。
    // SAFETY: 结构体和其中以 NUL 结尾的字符串在同步调用期间有效。
    let result = if unsafe { ShellExecuteExW(&mut execute) } != 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    };
    // SAFETY: 与本线程中成功的 `CoInitializeEx` 配对。
    unsafe { CoUninitialize() };
    result
}
