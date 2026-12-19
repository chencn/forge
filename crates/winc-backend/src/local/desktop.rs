//! Windows 桌面显示的目录：当前用户的桌面和公共桌面。
//!
//! 桌面上图标的位置按目录项记录。改名替换会删除原有的目录项，新文件的图标被放到第一个空位，
//! 因此 [`fs::save`](crate::fs::save) 保存这两个目录中的已有文件时改为原地写入。

use std::path::Path;

/// 是否为桌面显示的目录（当前用户的桌面或公共桌面）；其他平台上总是 `false`。
///
/// 每次调用时向系统查询目录的位置，桌面被移动或重定向后无需重启；查询不检查目录是否存在。
pub(crate) fn is_desktop(dir: &Path) -> bool {
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_PublicDesktop};
        [FOLDERID_Desktop, FOLDERID_PublicDesktop]
            .iter()
            .filter_map(known_folder)
            .any(|desktop| same_dir(&desktop, dir))
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
        false
    }
}

/// 返回系统已知目录 `id` 的路径；查询失败时返回 `None`。
#[cfg(windows)]
// 本函数调用 `SHGetKnownFolderPath` 并读取、释放其返回的字符串，因此只在此处放开 `unsafe_code`。
#[allow(unsafe_code)]
fn known_folder(id: &windows_sys::core::GUID) -> Option<std::path::PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};

    let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
    let flags = KF_FLAG_DONT_VERIFY.cast_unsigned();
    // SAFETY: `id` 指向有效的 GUID；令牌为空表示当前用户；`path` 是可写的输出指针。
    let result = unsafe { SHGetKnownFolderPath(id, flags, std::ptr::null_mut(), &raw mut path) };
    let folder = (result >= 0 && !path.is_null()).then(|| {
        // SAFETY: 成功时 `path` 指向以 0 结尾的 UTF-16 字符串，释放之前一直有效。
        let wide = unsafe {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            std::slice::from_raw_parts(path, len)
        };
        std::path::PathBuf::from(std::ffi::OsString::from_wide(wide))
    });
    // SAFETY: 无论查询成功与否，`path` 均需由调用方以 `CoTaskMemFree` 释放，空指针也允许。
    unsafe { CoTaskMemFree(path.cast()) };
    folder
}

/// 两个目录路径是否相同：逐段比较，不区分大小写，忽略末尾的分隔符和 `.`。
///
/// 只比较字面、不访问磁盘：经链接或短文件名指向桌面的路径不视为相同。
#[cfg(windows)]
fn same_dir(a: &Path, b: &Path) -> bool {
    use std::path::Component;
    let parts = |path: &Path| {
        (path.components())
            .filter(|c| !matches!(c, Component::CurDir))
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect::<Vec<_>>()
    };
    parts(a) == parts(b)
}
