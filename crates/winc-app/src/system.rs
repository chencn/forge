//! 交给系统处理的操作：用默认应用打开文件，在文件管理器中显示文件，在外部终端中打开目录，
//! 以及把文件移到回收站。
//!
//! 各函数通过子进程或平台接口完成：子进程由后台线程回收，调用线程不等待其结束。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：读取本机的系统设置和已安装的程序"
)]

use std::io;
use std::path::Path;
use std::process::Command;

#[cfg(all(unix, not(target_os = "macos")))]
mod browser;
pub(crate) mod info;
#[cfg(windows)]
mod registry;
#[cfg(windows)]
pub(crate) use registry::git_for_windows_installs;

/// 返回「显示文件所在位置」按钮上的文字（按当前界面语言）。
///
/// 文字随平台改变：macOS 上取自 `common-reveal-in-finder`，其他平台取自
/// `common-reveal-in-folder`。
pub fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        winc_i18n::t!("common-reveal-in-finder")
    } else {
        winc_i18n::t!("common-reveal-in-folder")
    }
}

/// 用系统为该类文件设置的默认应用打开 `path`。
///
/// # Errors
///
/// 无法启动系统的打开命令（`open`、`rundll32`、`xdg-open`）时返回 `io::Error`。
pub fn open_with_default_app(path: &Path) -> io::Result<()> {
    // 交给本机的程序，只接受本机路径：远端主机上的文件无法由本机的程序打开。
    winc_backend::ensure_local(path)?;
    if cfg!(target_os = "macos") {
        spawn(Command::new("open").arg(path))
    } else if cfg!(windows) {
        // 不经过 `cmd /C start`：`cmd` 会解释参数中的 `&`、`|`、`%`，网址或文件名中的这些
        // 字符可以拼出另一条命令。`url.dll` 的 `FileProtocolHandler` 按默认应用打开网址和文件，
        // 参数原样交给它，不再经过任何解释。
        spawn(
            Command::new("rundll32.exe")
                .arg("url.dll,FileProtocolHandler")
                .arg(path),
        )
    } else {
        spawn(Command::new("xdg-open").arg(path))
    }
}

/// 用默认浏览器打开本地网页 `path`。
///
/// 交给系统中负责打开 `https` 链接的应用，因为 `.html` 文件的默认应用可能是编辑器或本程序。
/// 找不到这样的应用（Linux 上还包括启动失败）时退回文件的默认应用。查询关联、等待启动工具
/// 都可能阻塞，应在后台线程调用。
///
/// # Errors
///
/// 路径不在本机、无法启动应用，或者只能退回的默认应用正是本程序时返回 `io::Error`。
pub fn open_in_browser(path: &Path) -> io::Result<()> {
    // 交给本机的程序，只接受本机路径：远端主机上的文件无法由本机的程序打开。
    winc_backend::ensure_local(path)?;
    if cfg!(test) {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(browser) = objc2::rc::autoreleasepool(|_| crate::macos::default_browser()) {
            return spawn(Command::new("open").arg("-a").arg(browser).arg(path));
        }
        open_with_default_app(path)
    }
    #[cfg(windows)]
    {
        crate::windows::open_in_browser(path)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        browser::open(path)
    }
    #[cfg(not(any(unix, windows)))]
    open_with_default_app(path)
}

/// 没有可用的浏览器、只能退回的文件默认应用又是本程序时的错误。
#[cfg(not(target_os = "macos"))]
pub(crate) fn no_browser() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        winc_i18n::t!("preview-browser-none"),
    )
}

/// 可以交给系统打开的链接协议。
///
/// 链接来自文档和终端中程序的输出，不可信，显示的文字也可以与实际地址不同。交给系统打开时，
/// `file:` 会运行 `.app`、`.command`，`smb:` 会挂载远程目录，其他协议会启动注册了该协议的
/// 应用。因此只放行网页和邮件，本地文件由调用方在编辑区中打开。
const URL_SCHEMES: &[&str] = &["http", "https", "mailto"];

/// 链接 `url` 的协议是否在 [`URL_SCHEMES`] 中（不区分大小写）。
pub fn openable_url(url: &str) -> bool {
    url.split_once(':')
        .is_some_and(|(scheme, _)| URL_SCHEMES.iter().any(|s| s.eq_ignore_ascii_case(scheme)))
}

/// 用系统的默认应用打开链接 `url`，只打开 [`URL_SCHEMES`] 中的协议。
///
/// # Errors
///
/// - 协议不在 [`URL_SCHEMES`] 中时返回 `io::ErrorKind::PermissionDenied`。
/// - 无法启动系统的打开命令时返回 `io::Error`。
pub fn open_url(url: &str) -> io::Result<()> {
    if !openable_url(url) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            winc_i18n::t!("common-link-scheme-not-allowed"),
        ));
    }
    open_with_default_app(Path::new(url))
}

/// 已注册的 WSL 发行版名称，默认发行版在最前，其余按注册表中的顺序；未安装 WSL 时为空。
///
/// 读取注册表不启动 `wsl.exe`，也不会启动发行版。进程内只读取一次，因此可以在菜单中调用。
pub fn wsl_distributions() -> &'static [String] {
    static DISTROS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
    DISTROS.get_or_init(read_wsl_distributions)
}

/// 从注册表读取当前用户的 WSL 发行版（排列同 [`wsl_distributions`]），略过 Docker Desktop 的
/// 内部发行版：其中没有用户的项目。
///
/// 不启动 `wsl.exe`：未安装 WSL 的系统上，启动它会弹出安装提示。
#[cfg(windows)]
#[allow(unsafe_code)] // 读取注册表只能调用系统接口
pub(crate) fn read_wsl_distributions() -> Vec<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW,
        RegOpenKeyExW,
    };

    /// 注册表项名称的缓冲区长度（UTF-16 码元，含结尾的 NUL），由注册表的限制决定：名称最长 255 个
    /// 字符。
    const KEY_NAME: usize = 256;
    /// 字符串值的缓冲区长度（UTF-16 码元，含结尾的 NUL），与 `KEY_NAME` 相同；更长的值读取失败后
    /// 略过。
    const VALUE_NAME: usize = 256;

    let wide = |text: &str| -> Vec<u16> {
        std::ffi::OsStr::new(text)
            .encode_wide()
            .chain([0])
            .collect()
    };
    let lxss = wide(r"Software\Microsoft\Windows\CurrentVersion\Lxss");
    let value = wide("DistributionName");
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: 路径是以 NUL 结尾的 UTF-16，`key` 是有效的输出位置。
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, lxss.as_ptr(), 0, KEY_READ, &mut key) }
        != ERROR_SUCCESS
    {
        return Vec::new();
    }
    // 读取 `subkey`（空指针为 `key` 本身）下名为 `value` 的字符串值。
    let string = |subkey: *const u16, value: &[u16]| -> Option<String> {
        let mut text = [0u16; VALUE_NAME];
        let mut bytes = (VALUE_NAME * 2) as u32;
        // SAFETY: `key` 已打开；`subkey` 为空或以 NUL 结尾，`value` 以 NUL 结尾；`text` 和
        // `bytes` 描述同一个缓冲区。
        let status = unsafe {
            RegGetValueW(
                key,
                subkey,
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        // `bytes` 含结尾的 NUL。
        let len = (bytes as usize / 2).saturating_sub(1);
        (status == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&text[..len]))
    };
    // 默认发行版记录的是它的子键名。
    let default = string(std::ptr::null(), &wide("DefaultDistribution"));
    let mut distros = Vec::new();
    for index in 0.. {
        let mut name = [0u16; KEY_NAME];
        let mut name_len = KEY_NAME as u32;
        // SAFETY: `key` 已打开；`name` 和 `name_len` 描述同一个缓冲区；其余可选参数为空。
        let status = unsafe {
            RegEnumKeyExW(
                key,
                index,
                name.as_mut_ptr(),
                &mut name_len,
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if status != ERROR_SUCCESS {
            break;
        }
        // `name` 由上面的调用写成以 NUL 结尾。
        let Some(distro) = string(name.as_ptr(), &value) else {
            continue;
        };
        if distro.starts_with("docker-desktop") {
            continue;
        }
        let id = String::from_utf16_lossy(&name[..name_len as usize]);
        if default.as_deref() == Some(id.as_str()) {
            distros.insert(0, distro);
        } else {
            distros.push(distro);
        }
    }
    // SAFETY: `key` 已打开，之后不再使用。
    unsafe { RegCloseKey(key) };
    distros
}

/// 其他平台没有 WSL。
#[cfg(not(windows))]
pub(crate) fn read_wsl_distributions() -> Vec<String> {
    Vec::new()
}

/// 把文件或目录移到废纸篓（回收站）。
///
/// macOS 和 Windows 上交给系统；其他 Unix 平台按 freedesktop.org 的 Trash 规范写入回收站，与
/// 文件管理器共用同一个回收站。
///
/// # Errors
///
/// 系统拒绝移动、用户取消、`path` 无法转换时返回 `io::Error`；平台没有回收站时返回
/// `io::ErrorKind::Unsupported`。
pub fn move_to_trash(path: &Path) -> io::Result<()> {
    // 回收站在本机，只接受本机路径。
    winc_backend::ensure_local(path)?;
    #[cfg(target_os = "macos")]
    {
        crate::macos::move_to_trash(path)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        crate::trash::move_to_trash(path).map(|_| ())
    }

    #[cfg(windows)]
    {
        // WSL 发行版中的路径是网络路径，没有回收站：直接删除，不交给系统再询问一次。
        if has_no_trash(path, true) {
            return winc_backend::fs::remove_all(path);
        }
        crate::windows::move_to_recycle_bin(path)
    }

    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            winc_i18n::t!("common-trash-unsupported"),
        ))
    }
}

/// 批量把路径移到系统废纸篓（远端路径直接删除）：Windows 上使用默认废纸篓且有多个本机路径时，
/// 走单次 `SHFileOperationW` 批量调用，避免大批量回滚或删除时按文件逐个弹窗确认。
pub fn trash_many(
    paths: Vec<std::path::PathBuf>,
    trash: fn(&Path) -> io::Result<()>,
) -> Vec<(std::path::PathBuf, io::Result<()>)> {
    #[cfg(windows)]
    if paths.len() > 1
        && !paths.iter().any(|p| winc_backend::is_remote(p))
        && std::ptr::fn_addr_eq(trash, move_to_trash as fn(&Path) -> io::Result<()>)
    {
        let mut results = Vec::new();
        let mut batch = Vec::new();
        for path in paths {
            if let Err(e) = winc_backend::ensure_local(&path) {
                results.push((path, Err(e)));
            } else if has_no_trash(&path, true) {
                let res = winc_backend::fs::remove_all(&path);
                results.push((path, res));
            } else {
                batch.push(path);
            }
        }
        if !batch.is_empty() {
            match crate::windows::move_all_to_recycle_bin(&batch) {
                Ok(()) => results.extend(batch.into_iter().map(|p| (p, Ok(())))),
                Err(e) => {
                    if let Some(first) = batch.into_iter().next() {
                        results.push((first, Err(e)));
                    }
                }
            }
        }
        return results;
    }
    paths
        .into_iter()
        .map(|path| {
            let result = match winc_backend::is_remote(&path) {
                true => winc_backend::fs::remove_all(&path),
                false => trash(&path),
            };
            (path, result)
        })
        .collect()
}

/// 在文件管理器中显示并选中 `path`。
///
/// Windows 上经 shell 的 `SHOpenFolderAndSelectItems`，macOS 以外的 Unix 平台上经 D-Bus 的
/// `org.freedesktop.FileManager1` 接口；失败时只打开所在的目录。`path` 不存在时打开其父目录。
///
/// # Errors
///
/// 无法启动系统的文件管理器命令或创建后台线程时返回 `io::Error`；后台的 D-Bus 调用与 shell
/// 调用不报告错误。
pub fn reveal_in_file_manager(path: &Path) -> io::Result<()> {
    // 交给本机的程序，只接受本机路径：远端主机上的文件无法由本机的程序打开。
    winc_backend::ensure_local(path)?;
    if path.symlink_metadata().is_err() {
        let folder = path.parent().unwrap_or(path);
        return open_with_default_app(folder);
    }

    if cfg!(target_os = "macos") {
        spawn(Command::new("open").arg("-R").arg(path))
    } else if cfg!(windows) {
        #[cfg(windows)]
        {
            crate::windows::reveal_in_file_manager(path)
        }
        #[cfg(not(windows))]
        Ok(())
    } else {
        #[cfg(all(unix, not(target_os = "macos")))]
        if !cfg!(test) {
            let path = std::path::absolute(path)?;
            std::thread::spawn(move || {
                if show_items(&path).is_err() {
                    let folder = path.parent().unwrap_or(&path);
                    if let Err(e) = spawn(Command::new("xdg-open").arg(folder)) {
                        eprintln!("winc: 无法打开文件管理器：{e}");
                    }
                }
            });
            return Ok(());
        }
        let folder = path.parent().unwrap_or(path);
        spawn(Command::new("xdg-open").arg(folder))
    }
}

/// 请桌面的文件管理器打开 `path` 所在的目录并选中 `path`（接口方法 `ShowItems`）。
#[cfg(all(unix, not(target_os = "macos")))]
fn show_items(path: &Path) -> zbus::Result<()> {
    let connection = zbus::blocking::Connection::session()?;
    let uri = format!("file://{}", crate::trash::encode_path(path));
    connection.call_method(
        Some("org.freedesktop.FileManager1"),
        "/org/freedesktop/FileManager1",
        Some("org.freedesktop.FileManager1"),
        "ShowItems",
        &(vec![uri.as_str()], ""),
    )?;
    Ok(())
}

/// 未指定终端程序时依次尝试的终端程序名。
///
/// 顺序即优先级：先是发行版设置的默认终端（Debian 系的替代项），再是各桌面环境自带的，
/// 最后是 X 自带的。取第一个在环境变量 `PATH` 的目录中存在可执行文件的项；数量由这些候选项
/// 决定。
const TERMINALS: [&str; 6] = [
    "x-terminal-emulator",
    "gnome-terminal",
    "konsole",
    "xfce4-terminal",
    "mate-terminal",
    "xterm",
];

/// `path` 所在的位置是否没有废纸篓，删除后无法恢复：远端主机上的路径，以及 Windows
/// （`windows`）上 WSL 发行版中的路径。
pub fn has_no_trash(path: &Path, windows: bool) -> bool {
    winc_backend::is_remote(path) || windows && winc_editor::wsl::locate(path).is_some()
}

/// 在外部终端中打开 `dir`。
///
/// `app` 是配置中指定的终端程序。未指定时 macOS 用系统自带的终端应用，Windows 用 `cmd.exe`，
/// 其他平台用环境变量 `$TERMINAL`，未设置时用 [`TERMINALS`] 中第一个已安装的。
///
/// # Errors
///
/// 无法启动终端程序时返回 `io::Error`。
pub fn open_terminal(dir: &Path, app: Option<&str>) -> io::Result<()> {
    // 交给本机的程序，只接受本机路径：远端主机上的文件无法由本机的程序打开。
    winc_backend::ensure_local(dir)?;
    if cfg!(target_os = "macos") {
        // `open -a` 按应用名或应用路径（例如 `/Applications/…`）查找应用，并把 `dir` 作为待打开的
        // 文档交给它；终端类应用据此在该目录下新建窗口。
        let app = app.unwrap_or("Terminal");
        spawn(Command::new("open").args(["-a", app]).arg(dir))
    } else if cfg!(windows) {
        let (args, cwd) = windows_terminal(dir, app);
        let mut command = Command::new("cmd");
        command.args(["/C", "start", ""]).args(args);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
        // 只借用 `cmd` 的 `start` 启动终端：`cmd` 自身不需要窗口，打开的终端有自己的窗口。
        // `0x0800_0000` 是 `CREATE_NO_WINDOW`，即不为 `cmd` 创建控制台窗口。
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
        spawn(&mut command)
    } else {
        let app = app
            .map(str::to_owned)
            .or_else(|| std::env::var("TERMINAL").ok())
            .or_else(|| {
                let path = std::env::var_os("PATH")?;
                TERMINALS
                    .into_iter()
                    .find(|name| std::env::split_paths(&path).any(|d| d.join(name).is_file()))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| TERMINALS[0].to_owned());
        spawn(Command::new(app).current_dir(dir))
    }
}

/// 返回 Windows 上打开终端时交给 `start` 的程序和参数，以及启动时的工作目录。
///
/// `dir` 位于 WSL 发行版中且没有指定终端程序时，启动 `wsl.exe` 进入那个发行版和目录：`cmd.exe`
/// 不能以发行版的网络路径作为当前目录，会退回到 Windows 的目录。其余情况在 `dir` 下启动 `app`。
fn windows_terminal<'a>(dir: &'a Path, app: Option<&str>) -> (Vec<String>, Option<&'a Path>) {
    match winc_editor::wsl::locate(dir).filter(|_| app.is_none()) {
        Some(place) => {
            let args = ["wsl.exe", "-d", &place.distro, "--cd", &place.path];
            (args.map(str::to_owned).into(), None)
        }
        None => (vec![app.unwrap_or("cmd.exe").to_owned()], Some(dir)),
    }
}

/// 启动子进程，并在后台线程中等待其结束，避免留下僵尸进程。
///
/// 测试中不实际启动：测试会模拟按键和菜单操作，真实启动会弹出文件管理器、浏览器或终端的窗口。
fn spawn(command: &mut Command) -> io::Result<()> {
    if cfg!(test) {
        return Ok(());
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// 公历日期是 1970-01-01 之后第几天（Howard Hinnant 的算法）。
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 返回当前本地时间：年、月、日、时、分、秒。
pub fn local_time() -> (i32, i32, i32, i32, i32, i32) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    local_time_at(
        now.map_or(0, |d| d.as_secs())
            .try_into()
            .unwrap_or(i64::MAX),
    )
}

/// 返回 Unix 秒 `secs` 在本机时区的时间：年、月、日、时、分、秒。夏令时按那一刻的规则算。
#[cfg(unix)]
#[allow(unsafe_code)] // localtime_r
pub fn local_time_at(secs: i64) -> (i32, i32, i32, i32, i32, i32) {
    let time = secs as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::zeroed();
    // SAFETY: `localtime_r` 只读 `time`、只写传入的结构体，失败时返回空指针。
    if unsafe { libc::localtime_r(&time, tm.as_mut_ptr()).is_null() } {
        return (1970, 1, 1, 0, 0, 0);
    }
    // SAFETY: 调用成功时结构体已初始化。
    let tm = unsafe { tm.assume_init() };
    let (y, mo) = (tm.tm_year + 1900, tm.tm_mon + 1);
    (y, mo, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec)
}

/// 返回 Unix 秒 `secs` 在本机时区的时间：年、月、日、时、分、秒。夏令时按那一刻的规则算。
#[cfg(windows)]
#[allow(unsafe_code)] // FileTimeToSystemTime、SystemTimeToTzSpecificLocalTime
pub fn local_time_at(secs: i64) -> (i32, i32, i32, i32, i32, i32) {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // FILETIME 从 1601 年起，以 100 纳秒为单位。
    let Some(ticks) = (secs.checked_add(11_644_473_600))
        .and_then(|s| u64::try_from(s).ok())
        .and_then(|s| s.checked_mul(10_000_000))
    else {
        return (1970, 1, 1, 0, 0, 0);
    };
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (
        std::mem::MaybeUninit::<SYSTEMTIME>::zeroed(),
        std::mem::MaybeUninit::<SYSTEMTIME>::zeroed(),
    );
    // SAFETY: 两个函数只读、写传入的结构体，失败时返回 0；第一个参数为空指针时按当前时区换算。
    let ok = unsafe {
        FileTimeToSystemTime(&file, utc.as_mut_ptr()) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), utc.as_ptr(), local.as_mut_ptr())
                != 0
    };
    if !ok {
        return (1970, 1, 1, 0, 0, 0);
    }
    // SAFETY: 调用成功时结构体已初始化。
    let t = unsafe { local.assume_init() };
    let field = i32::from;
    let (y, mo, d) = (field(t.wYear), field(t.wMonth), field(t.wDay));
    (y, mo, d, field(t.wHour), field(t.wMinute), field(t.wSecond))
}

#[cfg(test)]
mod tests;
