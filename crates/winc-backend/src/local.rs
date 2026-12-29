//! 只作用于本机文件的基础操作：原子替换用的临时文件、落盘和改名，以及关闭后删除的临时文件和
//! 按偏移写入。
//!
//! 参数是本机路径和已打开的本机文件，不接受虚拟路径；[`fs::save`](crate::fs::save) 的本机实现
//! 和只访问本机的调用方（配置、备份）使用。

#[cfg(test)]
mod tests;

#[cfg(windows)]
mod job;
#[cfg(windows)]
pub use job::ProcessJob;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
pub use pipe::PipeStop;

mod desktop;
pub(crate) use desktop::is_desktop;
mod environment;
pub use environment::environment;

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// 错误 `error` 是否表示 Windows 上文件正被其他程序打开，而对方不允许同时访问
/// （`ERROR_SHARING_VIOLATION`）。其他平台上总是为否。
pub(crate) fn is_sharing_violation(error: &std::io::Error) -> bool {
    cfg!(windows) && error.raw_os_error() == Some(32)
}

/// 改名的错误 `error` 是否可能因为文件正被其他程序打开：目标被打开时 Windows 报拒绝访问，要改名的
/// 文件被打开时见 [`is_sharing_violation`]。其他平台上总是为否。
pub(crate) fn is_held_open(error: &std::io::Error) -> bool {
    cfg!(windows) && error.kind() == std::io::ErrorKind::PermissionDenied
        || is_sharing_violation(error)
}

/// 原地写入 `file` 之前截断它。
///
/// Windows 上其他程序锁住的内容不能写入，却会被截断，因此先确认能锁住整个文件。锁随即放开，其他
/// 程序在写入期间仍可读取。文件系统不支持锁时照常截断。
///
/// # Errors
///
/// 其他程序锁住了文件的一部分，或截断失败时返回对应的 `std::io::Error`，文件内容不变。
pub fn truncate_for_overwrite(file: &std::fs::File) -> std::io::Result<()> {
    if cfg!(windows) {
        if let Err(std::fs::TryLockError::WouldBlock) = file.try_lock() {
            /// 其他程序锁住了文件的一部分（`ERROR_LOCK_VIOLATION`）。
            const LOCK_VIOLATION: i32 = 33;
            return Err(std::io::Error::from_raw_os_error(LOCK_VIOLATION));
        }
        let _ = file.unlock();
    }
    file.set_len(0)
}

/// 把写好的临时文件 `temp` 改名为 `path`，替换原有的文件。
///
/// Windows 上目标正被打开时直接改名会报拒绝访问：先每隔几毫秒重试，累计约一秒；文件一直被
/// 打开着、文件系统又不支持 POSIX 式的替换（FAT、exFAT）时，改为把目标移开再换上新文件。
///
/// # Errors
///
/// 改名失败（Windows 上重试和移开都不行）时返回对应的 `std::io::Error`。
pub fn replace_file(temp: &Path, path: &Path) -> std::io::Result<()> {
    replace_file_within(temp, path, 20)
}

/// 同 [`replace_file`]，最多重试 `limit` 次，第 n 次之前等待 5n 毫秒。
pub(crate) fn replace_file_within(temp: &Path, path: &Path, limit: u64) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(temp, path) {
            Err(e) if is_held_open(&e) => {
                if path.is_dir() {
                    return Err(e);
                }
                if tries >= limit {
                    // 被打开的是 `temp`，移开目标不能解决。
                    if is_sharing_violation(&e) {
                        return Err(e);
                    }
                    return replace_aside(temp, path).map_err(|_| e);
                }
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(5 * tries));
            }
            result => return result,
        }
    }
}

/// 先把 `path` 改名到同一目录下的临时名字，再把 `temp` 改名为 `path`，最后删掉移开的旧文件。
///
/// 打开时允许删除的文件可以改名，但不能被替换。换上新文件失败时把旧文件移回原处。旧文件被别的
/// 程序短暂打开着时删除会失败，稍等再试；仍删不掉时标为关闭后删除（[`delete_on_close`]），等
/// 其他打开该文件的进程都关掉以后由系统删除。
fn replace_aside(temp: &Path, path: &Path) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map_or(Cow::Borrowed("file"), |n| n.to_string_lossy());
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let aside = dir.join(format!(".{name}.{}-{stamp}.old", std::process::id()));
    std::fs::rename(path, &aside)?;
    if let Err(e) = std::fs::rename(temp, path) {
        let _ = std::fs::rename(&aside, path);
        return Err(e);
    }
    remove_held(&aside);
    Ok(())
}

/// 删除 `path`。Windows 上它被别的程序短暂打开着时删除会失败，稍等再试，仍删不掉时标为关闭后
/// 删除（[`delete_on_close`]）。
pub(crate) fn remove_held(path: &Path) {
    for tries in 1..=10 {
        if std::fs::remove_file(path).is_ok() || !cfg!(windows) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5 * tries));
    }
    delete_on_close(path);
}

/// 原子发布尚不存在的新文件：目标已存在时保留原文件并返回 [`std::io::ErrorKind::AlreadyExists`]。
///
/// 优先使用不覆盖目标的原子改名（Windows `MoveFileExW`、macOS `renamex_np(RENAME_EXCL)`、
/// Linux `renameat2(RENAME_NOREPLACE)`），避免在 exFAT/FAT32/SMB 等不支持硬链接的卷上失败；
/// 原子独占改名不可用时回退到硬链接，仍不支持硬链接时核对目标不存在后改名。
///
/// Windows 上 `temp` 正被其他程序打开时每隔几毫秒重试，累计约 0.2 秒。
pub(crate) fn publish_new_file(temp: &Path, path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::MoveFileExW;

        fn wide(path: &Path) -> std::io::Result<Vec<u16>> {
            let mut out: Vec<u16> = path.as_os_str().encode_wide().collect();
            if out.contains(&0) {
                return Err(std::io::ErrorKind::InvalidInput.into());
            }
            out.push(0);
            Ok(out)
        }
        let from = wide(temp)?;
        let to = wide(path)?;
        let mut tries = 0;
        loop {
            #[allow(unsafe_code)]
            // SAFETY: `from` 与 `to` 均为以 NUL 结尾的有效 UTF-16 字符串，调用期间有效。
            let ok = unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) };
            if ok != 0 {
                return Ok(());
            }
            let error = std::io::Error::last_os_error();
            if !is_sharing_violation(&error) || tries >= 8 {
                return Err(error);
            }
            tries += 1;
            std::thread::sleep(std::time::Duration::from_millis(5 * tries));
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let from = CString::new(temp.as_os_str().as_bytes())
            .map_err(|_| std::io::ErrorKind::InvalidInput)?;
        let to = CString::new(path.as_os_str().as_bytes())
            .map_err(|_| std::io::ErrorKind::InvalidInput)?;
        match publish_new_at(libc::AT_FDCWD, &from, &to) {
            Ok(()) => Ok(()),
            Err(error) if is_no_exclusive_rename(&error) => match std::fs::hard_link(temp, path) {
                Ok(()) => {
                    let _ = std::fs::remove_file(temp);
                    Ok(())
                }
                Err(link_err) if is_no_hardlink(&link_err) => {
                    match std::fs::symlink_metadata(path) {
                        Ok(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
                        Err(meta_err) if meta_err.kind() == std::io::ErrorKind::NotFound => {
                            std::fs::rename(temp, path)
                        }
                        Err(meta_err) => Err(meta_err),
                    }
                }
                Err(link_err) => Err(link_err),
            },
            Err(error) => Err(error),
        }
    }
}

/// 在已打开的目录描述符 `dir_fd`（或 `AT_FDCWD`）内独占发布新文件。
#[cfg(unix)]
pub(crate) fn publish_new_at(
    dir_fd: libc::c_int,
    from: &std::ffi::CStr,
    to: &std::ffi::CStr,
) -> std::io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        #[allow(unsafe_code)]
        // SAFETY: `from`、`to` 为有效 C 字符串，`dir_fd` 为有效目录描述符或 `AT_FDCWD`。
        let rc = unsafe {
            libc::renameatx_np(
                dir_fd,
                from.as_ptr(),
                dir_fd,
                to.as_ptr(),
                libc::RENAME_EXCL,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        Err(std::io::Error::last_os_error())
    }
    #[cfg(target_os = "linux")]
    {
        const RENAME_NOREPLACE: libc::c_uint = 1;
        #[allow(unsafe_code)]
        // SAFETY: `from`、`to` 为有效 C 字符串，`dir_fd` 为有效目录描述符或 `AT_FDCWD`。
        let rc = unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                dir_fd,
                from.as_ptr(),
                dir_fd,
                to.as_ptr(),
                RENAME_NOREPLACE,
            )
        };
        if rc == 0 {
            return Ok(());
        }
        Err(std::io::Error::last_os_error())
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
    {
        let _ = (dir_fd, from, to);
        Err(std::io::Error::from_raw_os_error(libc::ENOSYS))
    }
}

#[cfg(unix)]
#[allow(
    unreachable_patterns,
    reason = "Linux 上 ENOTSUP 与 EOPNOTSUPP 数值相同"
)]
pub(crate) fn is_no_exclusive_rename(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EINVAL | libc::ENOSYS | libc::EXDEV)
    )
}

#[cfg(unix)]
#[allow(
    unreachable_patterns,
    reason = "Linux 上 ENOTSUP 与 EOPNOTSUPP 数值相同"
)]
pub(crate) fn is_no_hardlink(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error(),
        Some(libc::ENOTSUP | libc::EOPNOTSUPP | libc::EPERM | libc::EXDEV | libc::ENOSYS)
    )
}

/// 把 `path` 标为关闭后删除：打开一次（带 `FILE_FLAG_DELETE_ON_CLOSE`）随即关掉，其他打开该
/// 文件的句柄都关闭以后由系统删除。
///
/// 只在 Windows 上有这种标记，其他平台上什么也不做。
pub(crate) fn delete_on_close(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// `FILE_FLAG_DELETE_ON_CLOSE`。
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        /// `DELETE` 访问权限。
        const DELETE: u32 = 0x0001_0000;
        /// 允许别人读、写、删除（`FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`）。
        const SHARE_ALL: u32 = 0x7;
        let _ = std::fs::OpenOptions::new()
            .access_mode(DELETE)
            .share_mode(SHARE_ALL)
            .custom_flags(DELETE_ON_CLOSE)
            .open(path);
    }
    #[cfg(not(windows))]
    let _ = path;
}

/// 在 `dir` 中新建一个只有本进程使用的临时文件，以读写方式打开并返回。
///
/// 文件在最后一个句柄关闭时由系统删除，进程异常退出也不会留下：Unix 上新建后立即删除目录项，
/// 已打开的句柄仍可读写；Windows 上带 `FILE_FLAG_DELETE_ON_CLOSE` 打开。`dir` 不存在时先建立。
///
/// # Errors
///
/// 无法建立目录、新建文件或删除目录项时返回对应的错误。
pub fn scratch_file(dir: &Path) -> std::io::Result<std::fs::File> {
    use std::sync::atomic::{AtomicU64, Ordering};
    /// 本进程内新建的序号，同一纳秒内新建多个时名字也不同。
    static NEXT: AtomicU64 = AtomicU64::new(0);

    std::fs::create_dir_all(dir)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let serial = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(".winc-{}-{stamp}-{serial}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        /// `GENERIC_READ | GENERIC_WRITE | DELETE`：关闭后删除要求有删除权限。
        const ACCESS: u32 = 0x8000_0000 | 0x4000_0000 | 0x0001_0000;
        /// `FILE_FLAG_DELETE_ON_CLOSE`。
        const DELETE_ON_CLOSE: u32 = 0x0400_0000;
        /// 允许别人读、写、删除（`FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`）。
        const SHARE_ALL: u32 = 0x7;
        options
            .access_mode(ACCESS)
            .share_mode(SHARE_ALL)
            .custom_flags(DELETE_ON_CLOSE);
    }
    let file = options.open(&path)?;
    #[cfg(unix)]
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// 把 `buf` 整个写到 `file` 中字节偏移 `offset` 处，不依赖文件当前的读写位置：同一文件的其他
/// 句柄同时按偏移读取时，写入的位置不受影响。Windows 上写入后读写位置随之移动。
///
/// # Errors
///
/// 与系统的按偏移写入（Unix 的 `pwrite`，Windows 的 `seek_write`）相同。
pub fn write_at(file: &std::fs::File, mut offset: u64, mut buf: &[u8]) -> std::io::Result<()> {
    while !buf.is_empty() {
        #[cfg(unix)]
        let written = std::os::unix::fs::FileExt::write_at(file, buf, offset);
        #[cfg(windows)]
        let written = std::os::windows::fs::FileExt::seek_write(file, buf, offset);
        match written {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                buf = &buf[n..];
                offset += n as u64;
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// 在 `dir` 里为名为 `name` 的文件新建原子写入用的临时文件，返回路径和打开的文件。
///
/// 临时文件名带随机后缀，以 `create_new` 只新建、不跟随符号链接：目录别人也能写时，对方预先放
/// 一个同名的符号链接就能让写入落到链接指向的文件。`private` 为 `true` 时只给写者读写（0600）。
///
/// # Errors
///
/// 创建失败、或重试几次名字都已被占用时返回对应的 `std::io::Error`。
pub fn create_temporary(
    dir: &Path,
    name: &str,
    private: bool,
) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::hash::{BuildHasher, RandomState};
    use std::io::ErrorKind;

    /// 临时文件名里 `name` 最多占的字节数：255 减去前后加上的 27 字节。
    const NAME_BYTES: usize = 255 - 27;

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;

    let mut end = name.len().min(NAME_BYTES);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    let name = &name[..end];
    // `RandomState` 每次创建都取一个随机的种子，不需要另外引入随机数的库。
    let random = RandomState::new();
    let mut last = None;
    for attempt in 0..8u32 {
        let suffix = random.hash_one((std::process::id(), attempt));
        let temp = dir.join(format!(".{name}.winc-{suffix:016x}.tmp"));
        match options.open(&temp) {
            Ok(file) => return Ok((temp, file)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::from(ErrorKind::AlreadyExists)))
}

/// 把原文件的权限 `permissions` 设到替换它的 `file` 上，文件系统不支持修改权限时保持不变。
///
/// # Errors
///
/// 其他原因的失败返回对应的 `io::Error`。
pub fn restore_permissions(
    file: &std::fs::File,
    permissions: std::fs::Permissions,
) -> std::io::Result<()> {
    match file.set_permissions(permissions) {
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => Ok(()),
        result => result,
    }
}

/// 把文件内容写入磁盘，保证其后的 `rename` 不会先于文件内容持久化。
///
/// macOS 上标准库的 `sync_all` 使用 `F_FULLFSYNC`，要等磁盘控制器清空写缓存，外置磁盘和网络卷上
/// 明显更慢，因此改用只保证写入顺序的 `F_BARRIERFSYNC`：断电后磁盘上是完整的旧文件或新文件。
/// SMB、`WebDAV` 等网络卷不支持这两个命令时改用 `fsync`。
///
/// # Errors
///
/// 同步失败（不支持完整同步的卷除外）时返回对应的 `io::Error`。
#[cfg(target_vendor = "apple")]
// 本函数只有对 `libc::fcntl` 和 `libc::fsync` 的调用需要 `unsafe`，因此只在此处放开 `unsafe_code`。
#[allow(unsafe_code)]
pub fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let fd = file.as_raw_fd();
    // SAFETY: 参数是 `file` 持有的有效文件描述符和整数命令，不涉及指针；`file` 在调用期间被借用，
    // 描述符不会被关闭。调用失败时只返回 -1。
    if unsafe { libc::fcntl(fd, libc::F_BARRIERFSYNC) } == 0 {
        return Ok(());
    }
    sync_fallback(file.sync_all(), || {
        // SAFETY: 同上，`fsync` 只接收有效的文件描述符，失败时返回 -1 并设置 `errno`。
        match unsafe { libc::fsync(fd) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    })
}

/// `full` 是 `sync_all`（`F_FULLFSYNC`）的结果：文件系统不支持该 `fcntl`（如 SMB 返回 `ENOTSUP`、
/// `WebDAV` 返回 `ENOTTY`、部分虚拟文件系统返回 `EINVAL`）时改用 `fsync`；其他错误（如 `EIO`）
/// 照常返回。
#[cfg(target_vendor = "apple")]
fn sync_fallback(
    full: std::io::Result<()>,
    fsync: impl FnOnce() -> std::io::Result<()>,
) -> std::io::Result<()> {
    match full {
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::ENOTSUP | libc::ENOTTY | libc::EINVAL)
            ) =>
        {
            fsync()
        }
        other => other,
    }
}

/// 把文件内容写入磁盘，保证其后的 `rename` 不会先于文件内容持久化。
///
/// # Errors
///
/// `sync_all` 失败时返回对应的 `io::Error`。
#[cfg(not(target_vendor = "apple"))]
pub fn sync_file(file: &std::fs::File) -> std::io::Result<()> {
    file.sync_all()
}

/// 把目录 `dir` 本身同步到磁盘：改名（`rename`）只改了目录项，文件内容 `sync_all` 过了，目录项
/// 却可能还在缓存里，这时断电，重启后看到的仍是改名前的旧文件。
///
/// 尽力而为：部分平台和文件系统不支持同步目录，出错时忽略，写入本身已经成功。macOS 上不执行：
/// 目录的 `sync_all` 同样使用 `F_FULLFSYNC`，而文件内容已由 [`sync_file`] 保证先于改名持久化。
pub fn sync_dir(dir: &Path) {
    #[cfg(all(unix, not(target_vendor = "apple")))]
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    #[cfg(any(not(unix), target_vendor = "apple"))]
    let _ = dir;
}

/// 解码本机工具输出给用户看的文本（如报错或版本号）：优先按 UTF-8 解析；Windows 上在未开启
/// UTF-8 代码页时，`.cmd` 等控制台程序可能按 OEM/ANSI 代码页（如中文系统上的 CP936）输出，
/// 按行依次尝试 `CP_OEMCP` 与 `CP_ACP`，仍失败时回退到 `String::from_utf8_lossy`。
pub fn decode_console_output(bytes: &[u8]) -> std::borrow::Cow<'_, str> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return std::borrow::Cow::Borrowed(text);
    }
    #[cfg(windows)]
    {
        std::borrow::Cow::Owned(decode_windows_lines(bytes))
    }
    #[cfg(not(windows))]
    {
        String::from_utf8_lossy(bytes)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn decode_windows_lines(bytes: &[u8]) -> String {
    use windows_sys::Win32::Globalization::{CP_ACP, CP_OEMCP, CP_UTF8, GetACP, GetOEMCP};

    // SAFETY: `GetOEMCP` 和 `GetACP` 不接受指针参数，仅读取系统当前代码页编号。
    let oem = unsafe { GetOEMCP() };
    // SAFETY: 同上，`GetACP` 仅返回系统 ANSI 代码页编号。
    let acp = unsafe { GetACP() };
    let mut out = String::with_capacity(bytes.len());
    for chunk in bytes.split_inclusive(|&b| b == b'\n') {
        if let Ok(text) = std::str::from_utf8(chunk) {
            out.push_str(text);
            continue;
        }
        let decoded = (oem != CP_UTF8)
            .then(|| decode_windows_codepage(chunk, CP_OEMCP))
            .flatten()
            .or_else(|| {
                (acp != CP_UTF8 && acp != oem)
                    .then(|| decode_windows_codepage(chunk, CP_ACP))
                    .flatten()
            });
        match decoded {
            Some(text) => out.push_str(&text),
            None => out.push_str(&String::from_utf8_lossy(chunk)),
        }
    }
    out
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn decode_windows_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
    use windows_sys::Win32::Globalization::{MB_ERR_INVALID_CHARS, MultiByteToWideChar};

    if bytes.is_empty() {
        return Some(String::new());
    }
    let len = i32::try_from(bytes.len()).ok()?;
    // SAFETY: `bytes.as_ptr()` 指向长度为 `len` 的有效字节切片，输出指针为 null 且长度为 0 时仅查询所需宽字符数。
    let needed = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    // SAFETY: `bytes` 在 `len` 字节内有效，`wide` 已分配 `needed` 个 `u16` 元素可写入。
    let written = unsafe {
        MultiByteToWideChar(
            codepage,
            MB_ERR_INVALID_CHARS,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    String::from_utf16(&wide).ok()
}
