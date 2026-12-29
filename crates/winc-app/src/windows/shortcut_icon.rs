//! 快捷方式上的 `System.AppUserModel.ID`：把显式 `AppUserModelID` 写进指向本程序的快捷方式，
//! 并把旧版自定义图标留下的快捷方式图标恢复为可执行文件自带的图标。
//!
//! 所有用户的开始菜单和桌面需要管理员权限才能写，不处理。

// COM 接口调用，每个 `unsafe` 块都有 `// SAFETY:` 说明。
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use winc_backend::fs;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ, STGM_READWRITE,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_RoamingAppData, IShellLinkW, KF_FLAG_DEFAULT,
    SHCNE_ASSOCCHANGED, SHCNE_UPDATEITEM, SHCNF_IDLIST, SHCNF_PATHW, SHChangeNotify,
    SHGetKnownFolderPath, ShellLink,
};
use windows::core::{GUID, HSTRING, Interface};

/// 数据目录中生成的 `.ico` 的文件名。
const ICON_FILE: &str = "app-icon.ico";

/// 任务栏固定项的快捷方式所在的目录，相对于漫游的应用数据目录。
const PINNED: &str = r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar";

/// 快捷方式的应用用户模型标识属性（`PKEY_AppUserModel_ID`，`<propkey.h>`）。
const APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
    pid: 5,
};

/// 读取快捷方式路径的缓冲区长度（UTF-16 码元）：Windows 的路径上限 32767 加上结尾的 NUL。
const PATH: usize = 32_768;

/// 是否已经启动过后台同步线程：每次进程生命周期只处理一次。
static SYNCED: AtomicBool = AtomicBool::new(false);

/// 同步用户目录中指向本程序的快捷方式的 `System.AppUserModel.ID`，并恢复旧版 `app-icon.ico`
/// 留下的图标设置，在后台线程中完成。
///
/// 没有权限、目录不存在或系统接口出错时不提示。
pub fn sync_shortcut_icon(dir: &Path) {
    if SYNCED.swap(true, Ordering::AcqRel) {
        return;
    }

    let file = dir.join(ICON_FILE);
    let spawned = std::thread::Builder::new()
        .name("winc-shortcut-sync".to_owned())
        .spawn(move || {
            // SAFETY: 本线程尚未初始化 COM，成功后在线程结束前调用一次 `CoUninitialize` 配对。
            if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
                return;
            }
            apply(&file);
            // SAFETY: 与上面成功的 `CoInitializeEx` 配对，`apply` 中的 COM 对象此时均已释放。
            unsafe { CoUninitialize() };
        });
    if spawned.is_err() {
        SYNCED.store(false, Ordering::Release);
    }
}

/// 一个快捷方式的处理结果。
enum Outcome {
    /// 不指向本程序。
    Skipped,
    /// 属性与图标已经符合要求。
    Current,
    /// 已改写并保存。
    Saved,
    /// 需要改写但保存失败。
    Failed,
}

/// 改写各快捷方式（同步 `System.AppUserModel.ID` 并恢复旧版 `file` 图标），再通知外壳刷新。
///
/// 必须在已初始化 COM 的线程上调用。
fn apply(file: &Path) {
    let has_icon_file = fs::is_file(file);
    let mut refreshed = false;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };

    let mut matched = Vec::new();
    let mut failed = false;
    let mut links = Vec::new();
    for (folder, subdirs) in folders() {
        collect_links(&folder, subdirs, &mut links);
    }
    for path in links {
        // SAFETY: 调用方保证线程已初始化 COM。
        match unsafe { retarget(&path, &exe, file) } {
            Outcome::Saved => {
                refreshed = true;
                matched.push(path);
            }
            Outcome::Current => matched.push(path),
            Outcome::Failed => failed = true,
            Outcome::Skipped => {}
        }
    }
    if has_icon_file && !failed {
        let _ = fs::remove_file(file);
    }
    if refreshed {
        notify(&matched);
    }
}

/// 通知外壳 `paths` 中的快捷方式变了，并刷新图标缓存。
fn notify(paths: &[PathBuf]) {
    for path in paths {
        let path = HSTRING::from(path.as_os_str());
        // SAFETY: `path` 是以 NUL 结尾的 UTF-16 字符串，在调用期间有效，与 `SHCNF_PATHW` 对应。
        unsafe {
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                Some(path.as_ptr().cast()),
                None,
            )
        };
    }
    // SAFETY: `SHCNF_IDLIST` 时两个参数都可以为空，表示整个外壳的关联变了。
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

/// 返回 `path` 是否是快捷方式（扩展名为 `.lnk`，不区分大小写）。
fn is_link(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
}

/// 收集目录 `folder` 中的 `.lnk` 文件；`subdirs` 为真时再向下扫一层子目录（如开始菜单里的
/// `Scoop Apps`、应用子目录）。
fn collect_links(folder: &Path, subdirs: bool, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.kind.is_file() && is_link(&path) {
            out.push(path);
        } else if subdirs && entry.kind.is_dir() {
            collect_links(&path, false, out);
        }
    }
}

/// 规范化路径以便比较：优先解析符号链接、目录联接（如 Scoop 的 `current`）与短路径并去掉
/// `\\?\` 前缀，失败时回退原路径，再统一分隔符并转为小写。
fn normalize(path: &Path) -> String {
    let resolved = winc_config::files::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolved.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// 返回是否指向同一个路径（解析联接与短路径后不区分大小写）。
fn same(a: &Path, b: &Path) -> bool {
    normalize(a) == normalize(b)
}

/// 要处理的快捷方式所在的目录及是否向下扫一层子目录：用户的开始菜单程序目录、桌面和任务栏
/// 固定项的目录。
fn folders() -> Vec<(PathBuf, bool)> {
    let known = |id: &GUID| {
        // SAFETY: `id` 指向有效的 GUID。成功时返回的字符串由系统分配，复制后用 `CoTaskMemFree`
        // 释放一次。
        unsafe {
            let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let path = raw.to_string().ok();
            CoTaskMemFree(Some(raw.as_ptr().cast()));
            path.map(PathBuf::from)
        }
    };
    [
        known(&FOLDERID_Programs).map(|dir| (dir, true)),
        known(&FOLDERID_Desktop).map(|dir| (dir, false)),
        known(&FOLDERID_RoamingAppData).map(|dir| (dir.join(PINNED), false)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// 把 UTF-16 缓冲区中第一个 NUL 之前的部分转成路径。
fn path_of(buffer: &[u16]) -> PathBuf {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    PathBuf::from(OsString::from_wide(&buffer[..end]))
}

/// 在快捷方式 `link` 指向 `exe` 时同步它的 `System.AppUserModel.ID` 并保存；若图标仍指向旧版
/// `file`，一并改回 `exe`（序号 0）。
///
/// 确保 `System.AppUserModel.ID` 与进程显式声明的 [`super::app_user_model_id`] 一致，使任务栏在
/// Scoop 联接目录或文件关联启动时正确归并图标。读不出的快捷方式不处理。
///
/// # Safety
///
/// 必须在已初始化 COM 的线程上调用。
unsafe fn retarget(link: &Path, exe: &Path, file: &Path) -> Outcome {
    // SAFETY: 调用方保证线程已初始化 COM。缓冲区在调用期间有效，长度与传入的切片一致。
    // 只读读入时属性存储拒绝写入 `System.AppUserModel.ID`（`STG_E_ACCESSDENIED`），因此优先按
    // 读写方式读入。失败时退回只读，以便继续检查和处理快捷方式的图标。保存时按路径写出。
    unsafe {
        let Ok(shell) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return Outcome::Skipped;
        };
        let Ok(persist) = shell.cast::<IPersistFile>() else {
            return Outcome::Skipped;
        };
        let name = HSTRING::from(link.as_os_str());
        let mut buffer = vec![0u16; PATH];
        let mut find = WIN32_FIND_DATAW::default();
        let loaded =
            persist.Load(&name, STGM_READWRITE).is_ok() || persist.Load(&name, STGM_READ).is_ok();
        if !loaded
            || shell.GetPath(&mut buffer, &mut find, 0).is_err()
            || !same(&path_of(&buffer), exe)
        {
            return Outcome::Skipped;
        }

        let mut changed = false;
        let mut index = 0;
        if shell.GetIconLocation(&mut buffer, &mut index).is_err() {
            return Outcome::Failed;
        }
        if same(&path_of(&buffer), file) {
            if shell
                .SetIconLocation(&HSTRING::from(exe.as_os_str()), 0)
                .is_err()
            {
                return Outcome::Failed;
            }
            changed = true;
        }

        // 按文本比较：已有的值可能是 `VT_LPWSTR`，与写入用的 `VT_BSTR` 类型不同。
        let aumid = super::app_user_model_id();
        if let Ok(store) = shell.cast::<IPropertyStore>()
            && (store.GetValue(&APP_USER_MODEL_ID).ok())
                .is_none_or(|value| value.to_string() != *aumid)
            && store
                .SetValue(&APP_USER_MODEL_ID, &PROPVARIANT::from(aumid.as_ref()))
                .is_ok()
            && store.Commit().is_ok()
        {
            changed = true;
        }

        if !changed {
            return Outcome::Current;
        }
        if persist.Save(&name, true).is_ok() {
            Outcome::Saved
        } else {
            Outcome::Failed
        }
    }
}
