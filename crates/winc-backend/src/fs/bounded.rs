//! 在文件所在的主机上核对访问范围和文件大小。

pub(super) mod anchor;
pub use anchor::{same_path, strip_root_relative};

use std::ffi::OsStr;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use super::{Metadata, SaveError, SaveOptions, save};
use crate::remote::Session;

/// 同一真实路径共用发布锁，锁的数量不随写入的文件数增加。
pub(super) fn publication(path: &Path) -> &'static Mutex<()> {
    static LOCKS: [Mutex<()>; 64] = [const { Mutex::new(()) }; 64];
    let mut hash = DefaultHasher::new();
    path.hash(&mut hash);
    &LOCKS[hash.finish() as usize % LOCKS.len()]
}

/// 一次文件请求的限制。远端请求须持有受理时的连接。
pub struct FileAccess<'a> {
    /// 允许的根目录，为空时不限制目录。
    pub root: Option<&'a Path>,
    /// 文件字节数上限。
    pub limit: usize,
    /// 远端连接，本机文件不需要。
    pub session: Option<&'a Session>,
    /// 传输截止时间。
    pub deadline: Instant,
    /// 请求是否已取消。
    pub cancelled: &'a dyn Fn() -> bool,
}

impl FileAccess<'_> {
    /// 读取普通文件，或将给定的内容原子保存并返回空数组。
    ///
    /// # Errors
    ///
    /// 目标越界、文件过大、读写失败、超时或取消时返回错误。
    pub fn transfer(&self, path: &Path, data: Option<&[u8]>) -> io::Result<Vec<u8>> {
        self.transfer_inner(path, data, None, &[], None)
    }

    /// 读取时记录文件版本，写入时核对并更新版本。没有版本时只能新建文件。
    ///
    /// # Errors
    ///
    /// 版本冲突返回文件已存在错误，其他错误与普通传输相同。
    pub fn transfer_checked(
        &self,
        path: &Path,
        data: Option<&[u8]>,
        version: &mut Option<Metadata>,
    ) -> io::Result<Vec<u8>> {
        self.transfer_inner(path, data, Some(version), &[], None)
    }

    /// 写入时排除其他页面保留的文件及其别名。
    ///
    /// # Errors
    ///
    /// 目标受保护或无法核对时拒绝写入，其他错误与普通传输相同。
    pub fn write_excluding(
        &self,
        path: &Path,
        data: &[u8],
        version: Option<&mut Option<Metadata>>,
        protected: &[PathBuf],
    ) -> io::Result<Vec<u8>> {
        self.transfer_inner(path, Some(data), version, protected, None)
    }

    /// 重建用户明确移除的本机目录，仅供原路径的保存请求调用。
    /// 普通文件请求不能触发重建。远端仍要求父目录存在，避免在另一会话中创建目录。
    ///
    /// # Errors
    ///
    /// 路径不在已移除目录内、目录含链接、请求失效或创建失败时返回错误。
    pub fn recreate_removed_parent(&self, path: &Path, removed: &Path) -> io::Result<()> {
        self.check()?;
        if path == removed || crate::is_remote(path) {
            return Ok(());
        }
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        anchor::check_path(parent, removed)?;
        if let Some(root) = self.root {
            anchor::check_path(removed, root)?;
        }
        let ancestor = removed.parent().ok_or(io::ErrorKind::InvalidInput)?;
        // 只创建被删条目下的目录，不跟随后来出现的链接。
        let dir = canonical(ancestor)?;
        let base_root = match self.root {
            Some(root) => canonical(root)?,
            None => dir.clone(),
        };
        if !anchor::starts_with_root(&dir, &base_root) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let tail =
            anchor::strip_root_relative(parent, ancestor).ok_or(io::ErrorKind::PermissionDenied)?;
        let target_parent = dir.join(tail);
        if self.root.is_some() && relative_touches_git(&target_parent, &base_root) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        ensure_dir_bounded(
            &target_parent,
            &dir,
            &base_root,
            self.root.is_none(),
            &|| self.check(),
        )
    }

    /// 在工作线程核对本机写入准备期间新增的保留路径，也检查尚未创建的目标。
    ///
    /// # Errors
    ///
    /// 目标越界、与保留路径重合或无法核实时返回错误。
    pub fn check_local_write(&self, path: &Path, reserved: &[PathBuf]) -> io::Result<()> {
        self.check()?;
        crate::ensure_local(path)?;
        let (resolved, anchor) = self.target(path, true)?;
        let target = anchor.as_ref().map_or(&resolved, |a| &a.path);
        let current = match std::fs::symlink_metadata(target) {
            Ok(metadata) => {
                if !metadata.is_file() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                Some(metadata)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        self.exclude(&resolved, current.as_ref(), reserved)
    }

    /// 锁定父目录后按预期版本删除本机普通文件，文件已不存在时视为成功。
    ///
    /// # Errors
    ///
    /// 路径越界、遇到符号链接、目标不是普通文件、版本不符或删除失败时返回错误。
    pub fn remove_file_checked(&self, path: &Path, expected: Option<Metadata>) -> io::Result<()> {
        self.check()?;
        crate::ensure_local(path)?;
        if let Some(root) = self.root {
            anchor::check_path(path, root)?;
        } else {
            anchor::check_local_path(path)?;
        }
        // 先检查原始路径本身，拒绝符号链接（含悬空链接），绝不误删链接目标。
        match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_symlink() => return Err(io::ErrorKind::PermissionDenied.into()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        }
        // 仅规范化父目录并拼回叶子名称，避免在检查与规范化之间跟随被替换的叶子符号链接。
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let real_parent = match canonical(parent) {
            Ok(real) => real,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        let real = real_parent.join(name);
        #[cfg_attr(not(windows), allow(unused_variables))]
        let real_root = match self.root {
            Some(root) => {
                let real_root = canonical(root)?;
                if !anchor::starts_with_root(&real, &real_root)
                    || anchor::same_path(&real, &real_root)
                    || relative_touches_git(&real, &real_root)
                {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                Some(real_root)
            }
            None => None,
        };
        #[cfg(unix)]
        let anchor = anchor::pin(&real)?;
        #[cfg(windows)]
        let anchor = {
            let base = match real_root.as_deref() {
                Some(root) => root,
                None => real_parent.as_path(),
            };
            anchor::pin(&real, base)?
        };
        let _guard = publication(&real)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        #[cfg(unix)]
        anchor.check_parent(&real)?;
        let meta = match std::fs::symlink_metadata(&anchor.path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        if meta.is_symlink() || !meta.is_file() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if expected.is_some_and(|exp| Metadata::from(&meta) != exp) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        #[cfg(unix)]
        {
            anchor.unlink()
        }
        #[cfg(windows)]
        {
            std::fs::remove_file(&anchor.path)
        }
    }

    fn exclude(
        &self,
        resolved: &Path,
        current: Option<&std::fs::Metadata>,
        protected: &[PathBuf],
    ) -> io::Result<()> {
        for other in protected {
            self.check()?;
            if aliases(resolved, current, other)? {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
        }
        Ok(())
    }

    /// 核对范围并取得真实路径与文件标识，不读取文件内容。
    ///
    /// # Errors
    ///
    /// 目标越界、无法取得文件信息或请求失效时返回错误。
    pub fn inspect(&self, path: &Path) -> io::Result<(PathBuf, Metadata)> {
        self.check()?;
        if crate::is_remote(path) {
            return self
                .session
                .ok_or(io::ErrorKind::NotConnected)?
                .inspect(path, self);
        }
        let (target, anchor) = self.target(path, false)?;
        let file = anchor.as_ref().map_or(&target, |a| &a.path);
        let metadata = std::fs::symlink_metadata(file)?;
        self.validate(&metadata)?;
        self.check()?;
        #[cfg(windows)]
        let target = crate::host_path::native(&crate::host_path::wire(&target))?;
        Ok((target, Metadata::from(&metadata)))
    }

    /// 在文件所在的主机上核对范围，返回普通文件的真实路径。
    ///
    /// # Errors
    ///
    /// 文件不可访问、越界、超限或请求失效时返回错误。
    pub fn resolve_file(&self, path: &Path) -> io::Result<PathBuf> {
        self.check()?;
        if crate::is_remote(path) {
            return self
                .session
                .ok_or(io::ErrorKind::NotConnected)?
                .resolve_file(path, self);
        }
        let (target, anchor) = self.target(path, false)?;
        let file = anchor.as_ref().map_or(&target, |a| &a.path);
        self.validate(&std::fs::symlink_metadata(file)?)?;
        self.check()?;
        if let Some(root) = self.root {
            let base = canonical(root)?;
            let relative = anchor::strip_root_relative(&target, &base)
                .ok_or(io::ErrorKind::PermissionDenied)?;
            return Ok(root.join(relative));
        }
        #[cfg(windows)]
        let target = crate::host_path::native(&crate::host_path::wire(&target))?;
        Ok(target)
    }

    fn target(&self, path: &Path, create: bool) -> io::Result<(PathBuf, Option<anchor::Anchor>)> {
        let Some(root) = self.root else {
            let target = resolve(path, create)?;
            crate::ensure_local(&target)?;
            #[cfg(unix)]
            if create {
                let anchor = anchor::pin(&target)?;
                return Ok((target, Some(anchor)));
            }
            return Ok((target, None));
        };
        anchor::check_path(path, root)?;
        let dir = canonical(root)?;
        let target = resolve(path, create)?;
        crate::ensure_local(&target)?;
        if !anchor::starts_with_root(&target, &dir) || anchor::same_path(&target, &dir) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        if create && relative_touches_git(&target, &dir) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        #[cfg(unix)]
        let anchor = anchor::pin(&target)?;
        #[cfg(windows)]
        let anchor = anchor::pin(&target, &dir)?;
        Ok((target, Some(anchor)))
    }

    /// 将已核对版本的文件分块写入调用方持有的临时文件。
    ///
    /// # Errors
    ///
    /// 读取期间版本变化、传输失败或写入失败时返回错误。
    pub fn read_into_checked(
        &self,
        path: &Path,
        out: &mut dyn io::Write,
        version: &mut Option<Metadata>,
    ) -> io::Result<()> {
        self.transfer_inner(path, None, Some(version), &[], Some(out))
            .map(drop)
    }

    /// 从已打开的文件流发布完整内容。校验长度后才允许替换目标。
    ///
    /// # Errors
    ///
    /// 内容过长、读取中断、目标发生变化或写入失败时返回错误。
    pub fn write_from_checked(
        &self,
        path: &Path,
        source: &mut dyn Read,
        length: usize,
        version: &mut Option<Metadata>,
        protected: &[PathBuf],
    ) -> io::Result<()> {
        self.check()?;
        if length > self.limit {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if crate::is_remote(path) {
            return self
                .session
                .ok_or(io::ErrorKind::NotConnected)?
                .upload(path, self, source, length, version, protected);
        }
        let copy = |out: &mut dyn io::Write| {
            let mut buf = vec![0; 64 << 10];
            let mut left = length;
            while left > 0 {
                self.check()?;
                let n = left.min(buf.len());
                source.read_exact(&mut buf[..n])?;
                out.write_all(&buf[..n])?;
                left -= n;
            }
            if source.read(&mut buf[..1])? != 0 {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(())
        };
        self.local(path, Some(copy), Some(version), protected, None)
            .map(drop)
    }

    pub(crate) fn transfer_inner(
        &self,
        path: &Path,
        data: Option<&[u8]>,
        version: Option<&mut Option<Metadata>>,
        protected: &[PathBuf],
        out: Option<&mut dyn io::Write>,
    ) -> io::Result<Vec<u8>> {
        self.check()?;
        if data.is_some_and(|bytes| bytes.len() > self.limit) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if crate::is_remote(path) {
            let session = self.session.ok_or(io::ErrorKind::NotConnected)?;
            return session.file(path, self, data, version, protected, out);
        }
        let write = data.map(|bytes| move |out: &mut dyn io::Write| out.write_all(bytes));
        self.local(path, write, version, protected, out)
    }

    fn local(
        &self,
        path: &Path,
        write: Option<impl FnOnce(&mut dyn io::Write) -> io::Result<()>>,
        version: Option<&mut Option<Metadata>>,
        protected: &[PathBuf],
        mut out: Option<&mut dyn io::Write>,
    ) -> io::Result<Vec<u8>> {
        let writing = write.is_some();
        let (resolved, anchor) = self.target(path, writing)?;
        let target = anchor.as_ref().map_or(&resolved, |a| &a.path);
        let expected = version.as_deref().copied().filter(|_| writing);
        let check = || {
            self.check()?;
            if resolve(path, writing)? != resolved
                || self.root.is_some_and(|root| {
                    !canonical(root).is_ok_and(|dir| anchor::starts_with_root(&resolved, &dir))
                })
            {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let current = match std::fs::symlink_metadata(target) {
                Ok(metadata) => {
                    if expected == Some(None) {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    self.validate(&metadata)?;
                    Some(metadata)
                }
                Err(error) if writing && error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error),
            };
            self.exclude(&resolved, current.as_ref(), protected)?;
            let current = current.as_ref().map(Metadata::from);
            if expected.is_some_and(|old| old != current) {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            self.check()?;
            Ok(current)
        };
        let initial = check()?;
        if let Some(write) = write {
            let options = SaveOptions::default();
            let written = save::save_local_bounded(target, &options, write, |tmp, dest| {
                let _guard = publication(&resolved)
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
                let current = check()?;
                if expected.is_some() && current != initial {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                #[cfg(unix)]
                if let Some(anchor) = &anchor {
                    anchor.check_parent(&resolved)?;
                }
                self.check()?;
                if current.is_none() {
                    #[cfg(unix)]
                    if let Some(anchor) = &anchor {
                        return anchor.publish_new(tmp);
                    }
                    return crate::local::publish_new_file(tmp, dest);
                }
                #[cfg(unix)]
                if let Some(anchor) = &anchor {
                    return anchor.replace(tmp);
                }
                #[cfg(windows)]
                {
                    replace_windows_checked(tmp, dest, || {
                        self.check()?;
                        let latest = check()?;
                        if expected.is_some() && latest != initial {
                            return Err(io::ErrorKind::AlreadyExists.into());
                        }
                        Ok(())
                    })
                }
                #[cfg(not(windows))]
                {
                    std::fs::rename(tmp, dest)
                }
            })
            .map_err(|error| match error {
                SaveError::ReadOnly | SaveError::IdentityWouldChange if expected == Some(None) => {
                    io::ErrorKind::AlreadyExists.into()
                }
                SaveError::Io(error) => error,
                other => io::Error::other(other),
            })?;
            if let Some(version) = version {
                *version = Some(written);
            }
            return Ok(Vec::new());
        }
        #[cfg(unix)]
        let file = if let Some(anchor) = &anchor {
            anchor.open_read()?
        } else {
            use std::os::unix::fs::OpenOptionsExt;
            let mut options = std::fs::OpenOptions::new();
            options
                .read(true)
                .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
            options.open(target)?
        };
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
            use windows_sys::Win32::Storage::FileSystem::{
                FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
            };
            let meta = std::fs::symlink_metadata(target)?;
            if meta.file_type().is_symlink() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            let cloud_placeholder = meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0;
            let mut options = std::fs::OpenOptions::new();
            options.read(true);
            if !cloud_placeholder {
                options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
            }
            let file = options.open(target)?;
            if file.metadata()?.file_type().is_symlink() {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
            file
        };
        check()?;
        let metadata = file.metadata()?;
        self.validate(&metadata)?;
        #[cfg(unix)]
        if anchor.is_some() {
            use std::os::unix::fs::MetadataExt;
            let current = std::fs::symlink_metadata(&resolved)?;
            if (metadata.dev(), metadata.ino()) != (current.dev(), current.ino()) {
                return Err(io::ErrorKind::PermissionDenied.into());
            }
        }
        let mut input = file.take((self.limit as u64).saturating_add(1));
        let mut bytes = Vec::new();
        let mut count = 0;
        let mut buffer = vec![0; 64 << 10];
        loop {
            self.check()?;
            let len = input.read(&mut buffer)?;
            if len == 0 {
                if let Some(version) = version {
                    let before = Metadata::from(&metadata);
                    if Metadata::from(&input.get_ref().metadata()?) != before {
                        return Err(io::ErrorKind::AlreadyExists.into());
                    }
                    *version = Some(before);
                }
                return Ok(bytes);
            }
            if len > self.limit - count {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            count += len;
            if let Some(dest) = &mut out {
                dest.write_all(&buffer[..len])?
            } else {
                bytes.extend_from_slice(&buffer[..len]);
            }
        }
    }

    fn validate(&self, metadata: &std::fs::Metadata) -> io::Result<()> {
        if !metadata.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        if metadata.len() > self.limit as u64 {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        Ok(())
    }

    fn check(&self) -> io::Result<()> {
        if (self.cancelled)() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if Instant::now() >= self.deadline {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(())
    }
}

/// 同时核对解析后的路径和文件身份，覆盖符号链接、硬链接及大小写别名。
fn aliases(resolved: &Path, current: Option<&std::fs::Metadata>, other: &Path) -> io::Result<bool> {
    crate::ensure_local(other)?;
    let real = match resolve(other, true) {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if anchor::same_path(resolved, &real) {
        return Ok(true);
    }
    let Some(current) = current else {
        #[cfg(any(windows, target_os = "macos"))]
        if let (Some(a_parent), Some(b_parent), Some(a_name), Some(b_name)) = (
            resolved.parent(),
            real.parent(),
            resolved.file_name(),
            real.file_name(),
        ) && anchor::same_path(a_parent, b_parent)
            && a_name.to_string_lossy().to_lowercase() == b_name.to_string_lossy().to_lowercase()
        {
            return Ok(true);
        }
        return Ok(false);
    };
    let metadata = match std::fs::metadata(&real) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((current.dev(), current.ino()) == (metadata.dev(), metadata.ino()))
    }
    #[cfg(windows)]
    {
        if let (Some(a), Some(b)) = (windows_file_id(resolved), windows_file_id(&real)) {
            return Ok(a == b);
        }
        use std::os::windows::fs::MetadataExt;
        // 无法取得文件索引时退回元数据比对。
        Ok(current.creation_time() == metadata.creation_time()
            && current.last_write_time() == metadata.last_write_time()
            && current.file_size() == metadata.file_size())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_file_id(path: &Path) -> Option<(u32, u32, u32)> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, GetFileInformationByHandle,
    };
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::uninit();
    // SAFETY: `file` 是有效句柄，`info` 指向可写的 `BY_HANDLE_FILE_INFORMATION`。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return None;
    }
    // SAFETY: 上述系统调用成功返回，已完整初始化 `info`。
    let info = unsafe { info.assume_init() };
    Some((
        info.dwVolumeSerialNumber,
        info.nFileIndexHigh,
        info.nFileIndexLow,
    ))
}

/// 工作区内的相对路径是否经过 `.git` 目录；Windows 上裁剪尾部点号与空格并忽略大小写。
fn component_is_git(name: &OsStr) -> bool {
    if cfg!(windows) {
        name.to_string_lossy()
            .trim_end_matches(['.', ' '])
            .eq_ignore_ascii_case(".git")
    } else {
        name.eq_ignore_ascii_case(OsStr::new(".git"))
    }
}

/// 纯词法规范化路径（消除 `.` 与 `..`），不访问文件系统。
pub fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// 判断 `path` 是否位于 `root` 内且不含 `..`，兼容 Windows 盘符大小写与 verbatim 前缀。
pub fn path_inside(path: &Path, root: &Path) -> bool {
    !path.components().any(|part| part == Component::ParentDir)
        && anchor::starts_with_root(path, root)
}

/// 判断相对路径 `relative` 是否经过 `.git` 目录；Windows 上裁剪尾部点号与空格并忽略大小写。
pub fn touches_git(relative: &Path) -> bool {
    relative
        .components()
        .any(|part| component_is_git(part.as_os_str()))
}

/// 判断 `target` 相对于 `root` 的子路径是否经过 `.git` 目录。
pub fn relative_touches_git(target: &Path, real_root: &Path) -> bool {
    anchor::strip_root_relative(target, real_root).is_some_and(|relative| touches_git(&relative))
}

/// 解析 `path` 中已有的部分，不存在的部分原样接在后面；悬空符号链接会被拒绝。
///
/// # Errors
///
/// 路径遇到悬空符号链接或无法规范化时返回错误。
pub fn resolve_nested(path: &Path) -> io::Result<PathBuf> {
    let mut tail: Vec<&OsStr> = Vec::new();
    let mut head = path;
    loop {
        match canonical(head) {
            Ok(mut real) => {
                real.extend(tail.iter().rev());
                return Ok(real);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if std::fs::symlink_metadata(head).is_ok() {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                tail.push(head.file_name().ok_or(error)?);
                head = head.parent().ok_or(io::ErrorKind::NotFound)?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Windows 下循环重试原子替换，并在每次重试前执行 `recheck` 校验。
#[cfg(windows)]
pub(in crate::fs) fn replace_windows_checked(
    tmp: &Path,
    dest: &Path,
    mut recheck: impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let mut tries = 0u64;
    loop {
        match std::fs::rename(tmp, dest) {
            Err(e) if crate::local::is_held_open(&e) => {
                if dest.is_dir() || tries >= 20 {
                    return Err(e);
                }
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(5 * tries));
                recheck()?;
            }
            result => return result,
        }
    }
}

/// 在 `root` 下规范化并锁定目标父目录，拒绝越界、符号链接及未获允许的 `.git` 段。
pub(in crate::fs) fn pin_bounded(
    path: &Path,
    root: &Path,
    allow_git: bool,
    existing_only: bool,
) -> io::Result<(PathBuf, PathBuf, anchor::Anchor)> {
    crate::ensure_local(path)?;
    crate::ensure_local(root)?;
    anchor::check_local_path(path)?;
    anchor::check_local_path(root)?;
    let real_root = canonical(root)?;
    let real = if existing_only {
        canonical(path)?
    } else {
        resolve_nested(path)?
    };
    if !anchor::starts_with_root(&real, &real_root) || anchor::same_path(&real, &real_root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !allow_git && relative_touches_git(&real, &real_root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    if !existing_only {
        let parent = real.parent().ok_or(io::ErrorKind::InvalidInput)?;
        ensure_dir_bounded(parent, &real_root, &real_root, allow_git, &|| Ok(()))?;
    }
    #[cfg(unix)]
    let anchor = anchor::pin(&real)?;
    #[cfg(windows)]
    let anchor = anchor::pin(&real, &real_root)?;
    Ok((real_root, real, anchor))
}

/// 逐级锁定并按需创建位于 `real_root` 下的目录（从 `start` 起），拒绝任何符号链接与 `.git` 段。
fn ensure_dir_bounded(
    parent: &Path,
    start: &Path,
    real_root: &Path,
    allow_git: bool,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<()> {
    if !anchor::starts_with_root(start, real_root) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let relative =
        anchor::strip_root_relative(parent, start).ok_or(io::ErrorKind::PermissionDenied)?;
    if anchor::same_path(parent, start) {
        return Ok(());
    }
    let mut dir = start.to_path_buf();
    for component in relative.components() {
        check()?;
        let Component::Normal(name) = component else {
            return Err(io::ErrorKind::PermissionDenied.into());
        };
        if !allow_git && component_is_git(name) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let child = dir.join(name);
        #[cfg(unix)]
        let pin = anchor::pin(&child)?;
        #[cfg(windows)]
        let pin = anchor::pin(&child, real_root)?;
        match std::fs::create_dir(&pin.path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        let info = std::fs::symlink_metadata(&pin.path)?;
        if !info.is_dir() || info.is_symlink() || !anchor::same_path(&canonical(&child)?, &child) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        dir = child;
    }
    Ok(())
}

/// 在工作区 `root` 内锁定父目录并原子保存本机文件，消除检查与发布之间的竞争窗口。
///
/// # Errors
///
/// 目标越界、遇到符号链接、未获允许经过 `.git`、版本不符或写入发布失败时返回保存错误。
pub fn save_bounded(
    path: &Path,
    root: &Path,
    allow_git: bool,
    options: &SaveOptions<'_>,
    write: impl FnOnce(&mut dyn io::Write) -> io::Result<()>,
) -> Result<Metadata, SaveError> {
    let (_real_root, real, anchor) = pin_bounded(path, root, allow_git, false)?;
    save::save_local_bounded(&anchor.path, options, write, |tmp, dest| {
        let _guard = publication(&real)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        #[cfg(unix)]
        anchor.check_parent(&real)?;
        save::check_version(dest, options.expected)?;
        if options.expected == Some(&None) {
            #[cfg(unix)]
            return anchor.publish_new(tmp);
            #[cfg(not(unix))]
            return crate::local::publish_new_file(tmp, dest);
        }
        #[cfg(unix)]
        return anchor.replace(tmp);
        #[cfg(windows)]
        return replace_windows_checked(tmp, dest, || save::check_version(dest, options.expected));
        #[cfg(not(any(unix, windows)))]
        return crate::local::replace_file(tmp, dest);
    })
}

#[allow(
    clippy::disallowed_methods,
    reason = "根目录与目标统一使用系统返回的绝对路径"
)]
pub(in crate::fs) fn canonical(path: &Path) -> io::Result<PathBuf> {
    std::fs::canonicalize(path)
}

/// 仅允许在已有目录中新建文件，悬空链接不能作为新文件。
fn resolve(path: &Path, create: bool) -> io::Result<PathBuf> {
    match canonical(path) {
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
            Ok(canonical(parent)?.join(name))
        }
        result => result,
    }
}
