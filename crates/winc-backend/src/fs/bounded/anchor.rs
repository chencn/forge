//! 按已解析的目录逐级打开，读写和替换使用同一个父目录。

use std::fs::File;
#[cfg(windows)]
use std::fs::OpenOptions;
use std::io;
use std::path::{Component, Path, PathBuf};

/// 在文件操作结束前保留目录句柄。
#[derive(Debug)]
pub(in crate::fs) struct Anchor {
    pub(in crate::fs) path: PathBuf,
    #[cfg(unix)]
    parent: File,
    #[cfg(unix)]
    name: std::ffi::CString,
    #[cfg(windows)]
    _parents: Vec<File>,
}

#[cfg(unix)]
impl Anchor {
    /// 核对当前父目录与写入临时文件时保留的目录句柄。
    ///
    /// # Errors
    ///
    /// 父目录已被替换或无法取得目录信息时拒绝发布。
    pub(in crate::fs) fn check_parent(&self, target: &Path) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        let parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let current = std::fs::symlink_metadata(parent)?;
        let pinned = self.parent.metadata()?;
        if (current.dev(), current.ino()) != (pinned.dev(), pinned.ino()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    /// 直接相对于已固定的父目录描述符以 `O_NOFOLLOW | O_NONBLOCK` 打开读取。
    #[allow(unsafe_code)]
    pub(super) fn open_read(&self) -> io::Result<File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        // SAFETY: `self.parent` 是已打开的目录描述符，`self.name` 是以 NUL 结尾的有效 C 字符串。
        let fd = unsafe {
            libc::openat(
                self.parent.as_raw_fd(),
                self.name.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `openat` 刚返回了一个新的有效文件描述符，所有权移交给 `File`。
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    /// 在已固定的父目录描述符内独占发布同目录下的临时文件 `tmp`。
    #[allow(unsafe_code)]
    pub(super) fn publish_new(&self, tmp: &Path) -> io::Result<()> {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let from_name = tmp.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let from = CString::new(from_name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let dir_fd = self.parent.as_raw_fd();
        match crate::local::publish_new_at(dir_fd, &from, &self.name) {
            Ok(()) => Ok(()),
            Err(error) if crate::local::is_no_exclusive_rename(&error) => {
                // SAFETY: `dir_fd` 是有效的目录描述符，`from` 和 `self.name` 是有效 C 字符串。
                let linked =
                    unsafe { libc::linkat(dir_fd, from.as_ptr(), dir_fd, self.name.as_ptr(), 0) };
                if linked == 0 {
                    // SAFETY: 同上，删除刚链接完成的临时目录项。
                    let _ = unsafe { libc::unlinkat(dir_fd, from.as_ptr(), 0) };
                    return Ok(());
                }
                let link_err = io::Error::last_os_error();
                if crate::local::is_no_hardlink(&link_err) {
                    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
                    // SAFETY: `stat` 在调用期间有效，`dir_fd` 和 `self.name` 有效。
                    let exists = unsafe {
                        libc::fstatat(
                            dir_fd,
                            self.name.as_ptr(),
                            stat.as_mut_ptr(),
                            libc::AT_SYMLINK_NOFOLLOW,
                        )
                    };
                    if exists == 0 {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    if io::Error::last_os_error().kind() != io::ErrorKind::NotFound {
                        return Err(io::Error::last_os_error());
                    }
                    return self.replace(tmp);
                }
                Err(link_err)
            }
            Err(error) => Err(error),
        }
    }

    /// 在已固定的父目录描述符内原子替换目标文件。
    #[allow(unsafe_code)]
    pub(in crate::fs) fn replace(&self, tmp: &Path) -> io::Result<()> {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let from_name = tmp.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let from = CString::new(from_name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let dir_fd = self.parent.as_raw_fd();
        // SAFETY: `dir_fd` 是有效的目录描述符，`from` 和 `self.name` 是有效 C 字符串。
        let rc = unsafe { libc::renameat(dir_fd, from.as_ptr(), dir_fd, self.name.as_ptr()) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// 在已固定的父目录描述符内删除目标文件。
    #[allow(unsafe_code)]
    pub(super) fn unlink(&self) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let dir_fd = self.parent.as_raw_fd();
        // SAFETY: `dir_fd` 是有效的目录描述符，`self.name` 是以 NUL 结尾的有效 C 字符串。
        let rc = unsafe { libc::unlinkat(dir_fd, self.name.as_ptr(), 0) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// 在已固定的父目录描述符内清理临时文件。
    #[allow(unsafe_code)]
    pub(in crate::fs) fn unlink_temp(&self, tmp: &Path) -> io::Result<()> {
        use std::ffi::CString;
        use std::os::fd::AsRawFd;
        use std::os::unix::ffi::OsStrExt;
        let name = tmp.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let cname = CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
        let dir_fd = self.parent.as_raw_fd();
        // SAFETY: `dir_fd` 是有效的目录描述符，`cname` 是以 NUL 结尾的有效 C 字符串。
        let rc = unsafe { libc::unlinkat(dir_fd, cname.as_ptr(), 0) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// 比较路径前缀；Windows 上统一普通盘符/UNC 与 verbatim 前缀并忽略普通段大小写（WSL 保持大小写敏感）。
#[cfg(windows)]
fn normalized_components(path: &Path) -> Vec<String> {
    use std::path::Prefix;
    let mut out = Vec::new();
    let mut case_sensitive = false;
    let mut components = path.components().peekable();
    while let Some(component) = components.next() {
        match component {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                    out.push(format!("{}:", letter.to_ascii_uppercase() as char));
                }
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    case_sensitive = server.eq_ignore_ascii_case("wsl.localhost")
                        || server.eq_ignore_ascii_case("wsl$");
                    out.push(format!(
                        "\\\\{}\\{}",
                        server.to_string_lossy().to_lowercase(),
                        share.to_string_lossy().to_lowercase()
                    ));
                    // Rust std::path 对 `\\?\UNC\server\share` 共享根目录省略 `RootDir`，补齐以便与子路径对齐。
                    if !matches!(components.peek(), Some(Component::RootDir)) {
                        out.push("\\".to_owned());
                    }
                }
                _ => out.push(prefix.as_os_str().to_string_lossy().to_lowercase()),
            },
            Component::RootDir => out.push("\\".to_owned()),
            Component::CurDir => {}
            Component::ParentDir => out.push("..".to_owned()),
            Component::Normal(part) => out.push(if case_sensitive {
                part.to_string_lossy().into_owned()
            } else {
                part.to_string_lossy().to_lowercase()
            }),
        }
    }
    out
}

pub(in crate::fs) fn starts_with_root(path: &Path, root: &Path) -> bool {
    #[cfg(windows)]
    if !crate::is_remote(path) && !crate::is_remote(root) {
        let p = normalized_components(path);
        let r = normalized_components(root);
        return p.len() >= r.len() && p[..r.len()] == r[..];
    }
    path.starts_with(root)
}

/// 判断两个路径是否指向同一位置，兼容 Windows 盘符大小写与 verbatim 前缀。
pub fn same_path(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    if !crate::is_remote(a) && !crate::is_remote(b) {
        return normalized_components(a) == normalized_components(b);
    }
    a == b
}

/// 返回 `target` 相对于 `root` 的子路径，兼容 Windows 盘符大小写与 verbatim 前缀。
pub fn strip_root_relative(target: &Path, root: &Path) -> Option<PathBuf> {
    if !starts_with_root(target, root) {
        return None;
    }
    #[cfg(windows)]
    if !crate::is_remote(target) && !crate::is_remote(root) {
        let skip = normalized_components(root).len();
        let mut seen = 0usize;
        let mut rel = PathBuf::new();
        let mut components = target.components().peekable();
        while let Some(component) = components.next() {
            if component == Component::CurDir {
                continue;
            }
            seen += 1;
            if let Component::Prefix(prefix) = component
                && matches!(
                    prefix.kind(),
                    std::path::Prefix::UNC(..) | std::path::Prefix::VerbatimUNC(..)
                )
                && !matches!(components.peek(), Some(Component::RootDir))
            {
                seen += 1;
            }
            if seen > skip {
                rel.push(component.as_os_str());
            }
        }
        return Some(rel);
    }
    target.strip_prefix(root).ok().map(Path::to_path_buf)
}

/// 校验本机绝对路径不含 `..` 且（Windows 上）不含非 Disk/UNC 前缀与 NTFS 数据流 `:`。
pub(in crate::fs) fn check_local_path(path: &Path) -> io::Result<()> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        let mut components = path.components();
        let Some(Component::Prefix(prefix)) = components.next() else {
            return Err(io::ErrorKind::PermissionDenied.into());
        };
        let valid_root = match prefix.kind() {
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {
                matches!(components.next(), Some(Component::RootDir))
            }
            Prefix::UNC(..) => matches!(components.next(), Some(Component::RootDir)),
            Prefix::VerbatimUNC(..) => matches!(components.next(), Some(Component::RootDir) | None),
            _ => false,
        };
        if !valid_root
            || path
                .components()
                .any(|part| matches!(part, Component::Normal(name) if name.as_encoded_bytes().contains(&b':')))
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(())
}

/// 在访问文件系统前排除其他主机、盘符和父目录跳转。
///
/// # Errors
///
/// 路径不是授权目录下的绝对路径时拒绝访问。
pub(super) fn check_path(path: &Path, root: &Path) -> io::Result<()> {
    check_local_path(path)?;
    if !starts_with_root(path, root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// 目录遍历描述符打开标志：只需搜索（`x`）权限，不要求列出（`r`）上级目录。
#[cfg(any(target_os = "linux", target_os = "android"))]
const DIR_OPEN_FLAGS: libc::c_int =
    libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
#[cfg(target_vendor = "apple")]
const DIR_OPEN_FLAGS: libc::c_int =
    libc::O_SEARCH | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
#[cfg(all(
    unix,
    not(any(target_os = "linux", target_os = "android", target_vendor = "apple"))
))]
const DIR_OPEN_FLAGS: libc::c_int =
    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;

/// 在已打开的目录 `dir` 下以 `O_NOFOLLOW` 打开子目录 `name`。
#[cfg(unix)]
#[allow(unsafe_code)]
fn open_dir_at(dir: &File, name: &std::ffi::OsStr) -> io::Result<File> {
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;

    let cname = CString::new(name.as_bytes()).map_err(|_| io::ErrorKind::InvalidInput)?;
    // SAFETY: `dir` 是已打开的目录描述符，`cname` 是以 NUL 结尾的有效 C 字符串。
    let fd = unsafe { libc::openat(dir.as_raw_fd(), cname.as_ptr(), DIR_OPEN_FLAGS) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `openat` 刚返回了一个新的有效文件描述符，所有权移交给 `File`。
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// 从已打开的目录句柄读取内核维护的绝对路径。
#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
fn macos_dir_path(file: &File) -> io::Result<PathBuf> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStringExt;

    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: `file` 是有效的文件描述符，`buf` 至少有 `PATH_MAX` 字节可写空间。
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf.truncate(len);
    Ok(PathBuf::from(std::ffi::OsString::from_vec(buf)))
}

/// 从目录句柄取得可用于相对访问的路径。
///
/// # Errors
///
/// 目录无法打开或已被替换为链接时返回错误。
#[cfg(unix)]
fn directory(file: &File) -> io::Result<PathBuf> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::unix::fs::MetadataExt;

        let meta = file.metadata()?;
        // macOS `libc::dev_t` 为有符号 `i32`，避免 `MetadataExt::dev()` 符号扩展导致 `/.vol/` 误失败。
        let dev = meta.dev() as libc::dev_t;
        let vol = PathBuf::from(format!("/.vol/{dev}/{}", meta.ino()));
        if let Ok(found) = std::fs::metadata(&vol) {
            if (found.dev(), found.ino()) != (meta.dev(), meta.ino()) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            return Ok(vol);
        }
        // exFAT、FAT32、SMB 等不支持 `/.vol/` 的卷回退到内核维护的目录路径，并核对同一设备与 inode。
        let path = macos_dir_path(file)?;
        let found = std::fs::symlink_metadata(&path)?;
        if !found.is_dir() || (found.dev(), found.ino()) != (meta.dev(), meta.ino()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(path)
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        use std::os::fd::AsRawFd;
        Ok(PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd())))
    }
}

/// 逐级打开目录，保留目标的父目录句柄。
///
/// # Errors
///
/// 目录无法打开或已被替换为链接时返回错误。
#[cfg(unix)]
#[allow(unsafe_code)]
pub(in crate::fs) fn pin(target: &Path) -> io::Result<Anchor> {
    use std::os::fd::FromRawFd;
    let name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
    let parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: `c"/"` 是有效的静态以 NUL 结尾字符串。
    let root_fd = unsafe { libc::open(c"/".as_ptr(), DIR_OPEN_FLAGS) };
    if root_fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `open` 刚返回了一个新的有效文件描述符，所有权移交给 `File`。
    let mut handle = unsafe { File::from_raw_fd(root_fd) };
    for component in parent.components() {
        match component {
            Component::RootDir => continue,
            Component::Normal(part) => handle = open_dir_at(&handle, part)?,
            _ => return Err(io::ErrorKind::PermissionDenied.into()),
        }
    }
    Ok(Anchor {
        path: directory(&handle)?.join(name),
        parent: handle,
        name: std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(name))
            .map_err(|_| io::ErrorKind::InvalidInput)?,
    })
}

/// 原路径下重建同名目录后，不能向已经移走的父目录发布文件。
#[cfg(all(test, unix))]
#[test]
fn replaced_directory_rejects_publication() {
    let base = std::env::temp_dir().join(format!("winc-replaced-{}", std::process::id()));
    let dir = base.join("work");
    let moved = base.join("moved");
    std::fs::create_dir_all(&dir).unwrap();
    let target = dir.join("file");
    let swapped = std::cell::Cell::new(false);
    let access = super::FileAccess {
        root: Some(&base),
        limit: 64,
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(10),
        session: None,
        cancelled: &|| {
            if !swapped.get() && std::fs::read_dir(&dir).unwrap().next().is_some() {
                std::fs::rename(&dir, &moved).unwrap();
                std::fs::create_dir(&dir).unwrap();
                swapped.set(true);
            }
            false
        },
    };
    let result = access.transfer_checked(&target, Some(b"new"), &mut None);
    assert!(swapped.get());
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    assert!(!target.exists() && !moved.join("file").exists());
    std::fs::remove_dir_all(base).unwrap();
}

/// 父目录被替换为外部链接后，读取和原子替换仍指向原目录。
#[cfg(all(test, unix))]
#[test]
fn pinned_parent_survives_an_ancestor_swap() {
    let base = std::env::temp_dir().join(format!("winc-pinned-{}", std::process::id()));
    let dir = base.join("work");
    let moved = base.join("moved");
    let other = base.join("outside");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(dir.join("file"), b"old").unwrap();
    std::fs::write(other.join("file"), b"external").unwrap();
    let anchor = pin(&super::canonical(&dir.join("file")).unwrap()).unwrap();
    std::fs::rename(&dir, &moved).unwrap();
    std::os::unix::fs::symlink(&other, &dir).unwrap();
    assert_eq!(std::fs::read(&anchor.path).unwrap(), b"old");
    super::save::save_local(&anchor.path, &super::SaveOptions::default(), |out| {
        out.write_all(b"new")
    })
    .unwrap();
    assert_eq!(std::fs::read(moved.join("file")).unwrap(), b"new");
    assert_eq!(std::fs::read(other.join("file")).unwrap(), b"external");
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn publish_new_file_preserves_existing_and_rejects_dangling_write() {
    let base = std::env::temp_dir().join(format!("winc-pub-new-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();
    let tmp = base.join("tmp");
    let dest = base.join("dest");
    std::fs::write(&tmp, b"first").unwrap();
    crate::local::publish_new_file(&tmp, &dest).unwrap();
    assert_eq!(std::fs::read(&dest).unwrap(), b"first");
    std::fs::write(&tmp, b"second").unwrap();
    assert_eq!(
        crate::local::publish_new_file(&tmp, &dest)
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read(&dest).unwrap(), b"first");
    let dangling = base.join("dangling");
    std::os::unix::fs::symlink(base.join("missing"), &dangling).unwrap();
    let access = super::FileAccess {
        root: Some(&base),
        limit: 64,
        deadline: std::time::Instant::now() + std::time::Duration::from_secs(10),
        session: None,
        cancelled: &|| false,
    };
    assert!(access.check_local_write(&dangling, &[]).is_err());
    let git_cfg = base.join(".git").join("config");
    std::fs::create_dir_all(git_cfg.parent().unwrap()).unwrap();
    assert_eq!(
        access.check_local_write(&git_cfg, &[]).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    let nested = base.join("a").join("b").join("new.txt");
    let created = super::save_bounded(
        &nested,
        &base,
        false,
        &super::SaveOptions {
            in_memory: true,
            expected: Some(&None),
            ..Default::default()
        },
        |out| out.write_all(b"bounded"),
    )
    .unwrap();
    assert_eq!(std::fs::read(&nested).unwrap(), b"bounded");
    let outside = base.with_file_name(format!("winc-pub-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&outside);
    std::fs::create_dir_all(&outside).unwrap();
    let esc_link = base.join("esc");
    std::os::unix::fs::symlink(&outside, &esc_link).unwrap();
    assert!(matches!(
        super::save_bounded(
            &esc_link.join("x"),
            &base,
            false,
            &super::SaveOptions::default(),
            |out| out.write_all(b"x"),
        ),
        Err(super::SaveError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied
    ));
    assert!(matches!(
        super::save_bounded(
            &git_cfg,
            &base,
            false,
            &super::SaveOptions::default(),
            |out| out.write_all(b"x"),
        ),
        Err(super::SaveError::Io(e)) if e.kind() == io::ErrorKind::PermissionDenied
    ));
    let stale = super::Metadata {
        len: created.len + 1,
        ..created
    };
    assert_eq!(
        access
            .remove_file_checked(&nested, Some(stale))
            .unwrap_err()
            .kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(nested.exists());
    access.remove_file_checked(&nested, Some(created)).unwrap();
    assert!(!nested.exists());
    // remove_file_checked 拒绝工作区内符号链接与悬空链接，不得误删链接目标。
    let real_target = base.join("target.txt");
    std::fs::write(&real_target, b"keep").unwrap();
    let inner_link = base.join("inner_link");
    std::os::unix::fs::symlink(&real_target, &inner_link).unwrap();
    assert_eq!(
        access
            .remove_file_checked(&inner_link, None)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(
        access
            .remove_file_checked(&dangling, None)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(real_target.exists());
    std::fs::remove_dir_all(&outside).unwrap();
    std::fs::remove_dir_all(base).unwrap();
}

#[cfg(all(test, unix))]
#[test]
fn pin_traverses_search_only_ancestor() {
    use std::os::unix::fs::PermissionsExt;
    let base = std::env::temp_dir().join(format!("winc-search-only-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let hidden = base.join("hidden");
    let leaf = hidden.join("leaf.txt");
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(&leaf, b"ok").unwrap();
    // macOS 上 `/var` 为指向 `/private/var` 的符号链接，`pin` 要求输入不含符号链接祖先。
    let real_leaf = super::canonical(&hidden).unwrap().join("leaf.txt");
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o111)).unwrap();
    let result = pin(&real_leaf);
    std::fs::set_permissions(&hidden, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&base).unwrap();
    assert!(result.is_ok(), "pin failed on 0o111 ancestor: {result:?}");
}

/// 从已规范化的根目录起逐级锁定目标的父目录。
///
/// # Errors
///
/// 无法锁定目录或遇到符号链接/挂载点时拒绝访问。
#[cfg(windows)]
pub(in crate::fs) fn pin(target: &Path, root: &Path) -> io::Result<Anchor> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let target_parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let relative =
        strip_root_relative(target_parent, root).ok_or(io::ErrorKind::PermissionDenied)?;
    let mut parents = Vec::new();
    let mut path = root.to_path_buf();
    let open_dir = |dir: &Path| -> io::Result<File> {
        // 请求 `FILE_LIST_DIRECTORY` 使 NT 内核实际执行共享模式检查；共享读写、仅禁删除。
        let handle = OpenOptions::new()
            .access_mode(FILE_LIST_DIRECTORY)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(dir)?;
        let meta = handle.metadata()?;
        // 仅拒绝真正的符号链接/挂载点，放行 OneDrive 等云过滤目录重解析点。
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(handle)
    };
    parents.push(open_dir(&path)?);
    for component in relative.components() {
        if component == Component::CurDir {
            continue;
        }
        if let Component::Normal(part) = component {
            path.push(part);
            parents.push(open_dir(&path)?);
        } else {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    Ok(Anchor {
        path: target.to_owned(),
        _parents: parents,
    })
}
