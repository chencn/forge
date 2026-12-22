//! 快捷方式上的应用图标与 `System.AppUserModel.ID`：把设置中选的款式和显式 `AppUserModelID` 写进
//! 指向本程序的快捷方式。
//!
//! 窗口自绘标题栏，窗口上设置的图标看不到。固定在任务栏上的图标，以及从开始菜单、桌面启动时
//! 显示的图标取自快捷方式，因此选了非默认的款式后，把该款式生成多尺寸的 `.ico` 放进数据目录，
//! 再把用户目录中指向本程序的快捷方式的图标指向它。换回默认款式时，快捷方式的图标恢复为
//! 可执行文件自带的图标，并删除生成的 `.ico`。
//!
//! 所有用户的开始菜单和桌面需要管理员权限才能写，不处理。

// COM 接口调用，每个 `unsafe` 块都有 `// SAFETY:` 说明。
#![allow(unsafe_code)]

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use winc_backend::fs;
use winc_config::AppIcon;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READ,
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

/// 最近一次交给后台线程处理的款式：与要设置的相同时不再处理，每次变化只处理一次。
static APPLIED: Mutex<Option<AppIcon>> = Mutex::new(None);

/// 同一时刻只有一个后台线程改写快捷方式和 `.ico`。
static WORK: Mutex<()> = Mutex::new(());

/// 把款式 `icon` 设为用户目录中指向本程序的快捷方式的图标，在后台线程中完成。
///
/// `.ico` 生成在数据目录 `dir` 中，内容由 `ico` 给出，默认的款式不调用它。与上一次处理的款式
/// 相同时不做任何事。没有权限、目录不存在或系统接口出错时不提示。
pub fn sync_shortcut_icon(
    icon: AppIcon,
    dir: &Path,
    ico: impl FnOnce() -> Option<Vec<u8>> + Send + 'static,
) {
    let Ok(mut applied) = APPLIED.lock() else {
        return;
    };
    if *applied == Some(icon) {
        return;
    }
    *applied = Some(icon);
    drop(applied);

    let file = dir.join(ICON_FILE);
    let spawned = std::thread::Builder::new()
        .name("winc-shortcut-icon".to_owned())
        .spawn(move || {
            let Ok(_work) = WORK.lock() else {
                return;
            };
            // 排队期间款式又变了：交给后面的线程。
            if APPLIED.lock().is_ok_and(|applied| *applied != Some(icon)) {
                return;
            }
            // SAFETY: 本线程尚未初始化 COM，成功后在线程结束前调用一次 `CoUninitialize` 配对。
            if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
                return;
            }
            apply(icon, &file, ico);
            // SAFETY: 与上面成功的 `CoInitializeEx` 配对，`apply` 中的 COM 对象此时均已释放。
            unsafe { CoUninitialize() };
        });
    // 线程没有建成时清除记录，下一次变化时重试。
    if spawned.is_err()
        && let Ok(mut applied) = APPLIED.lock()
    {
        *applied = None;
    }
}

/// 一个快捷方式的处理结果。
enum Outcome {
    /// 不指向本程序，或图标不是由本模块设置的（换回默认款式时）。
    Skipped,
    /// 图标已经是要设置的。
    Current,
    /// 图标已改写并保存。
    Saved,
    /// 需要改写但保存失败。
    Failed,
}

/// 写入或删除 `file` 并改写各快捷方式（同步图标款式与 `System.AppUserModel.ID`），再通知外壳刷新。
///
/// 必须在已初始化 COM 的线程上调用。
fn apply(icon: AppIcon, file: &Path, ico: impl FnOnce() -> Option<Vec<u8>>) {
    let default = icon == AppIcon::default();
    let has_icon_file = fs::is_file(file);
    let mut refreshed = false;
    if !default {
        let Some(bytes) = ico() else {
            return;
        };
        if fs::read(file).ok().as_deref() != Some(bytes.as_slice()) {
            let options = fs::SaveOptions {
                in_memory: true,
                ..Default::default()
            };
            if fs::save(file, &options, |out| out.write_all(&bytes)).is_err() {
                return;
            }
            refreshed = true;
        }
    }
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
        match unsafe { retarget(&path, &exe, file, default) } {
            Outcome::Saved => {
                refreshed = true;
                matched.push(path);
            }
            Outcome::Current => matched.push(path),
            Outcome::Failed => failed = true,
            Outcome::Skipped => {}
        }
    }
    if default && has_icon_file && !failed {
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

/// 在快捷方式 `link` 指向 `exe` 时同步它的图标与 `System.AppUserModel.ID` 并保存。
///
/// 款式不是默认时图标指向 `file`（序号 0）。默认时只处理图标指向 `file` 的快捷方式，改回 `exe`
/// （序号 0），不动安装包或用户自己设的其他图标。同时确保 `System.AppUserModel.ID` 与进程显式声明的
/// [`super::APP_USER_MODEL_ID`] 一致，使任务栏在 Scoop 联接目录或文件关联启动时正确归并图标。
/// 读不出的快捷方式不处理。
///
/// # Safety
///
/// 必须在已初始化 COM 的线程上调用。
unsafe fn retarget(link: &Path, exe: &Path, file: &Path, default: bool) -> Outcome {
    // SAFETY: 调用方保证线程已初始化 COM。缓冲区在调用期间有效，长度与传入的切片一致。
    // 快捷方式只用 `STGM_READ` 读入，保存时按路径写出。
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
        if persist.Load(&name, STGM_READ).is_err()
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
        let on_file = same(&path_of(&buffer), file);
        let update_icon = if default {
            on_file
        } else {
            !on_file || index != 0
        };
        if update_icon {
            let to = if default { exe } else { file };
            if shell
                .SetIconLocation(&HSTRING::from(to.as_os_str()), 0)
                .is_err()
            {
                return Outcome::Failed;
            }
            changed = true;
        }

        let wanted = PROPVARIANT::from(super::APP_USER_MODEL_ID);
        if let Ok(store) = shell.cast::<IPropertyStore>()
            && store.GetValue(&APP_USER_MODEL_ID).ok().as_ref() != Some(&wanted)
            && store.SetValue(&APP_USER_MODEL_ID, &wanted).is_ok()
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
