//! 保存：把内容原子地写入文件，全部步骤在文件所在的机器上执行。
//!
//! 先写同目录下的临时文件，落盘后恢复原文件的权限和属组，再改名替换目标文件；断电或进程中止后
//! 磁盘上是完整的旧文件或新文件。改名替换会移动桌面图标时退回原地写入，见 [`save`]。
//!
//! 系统拒绝改名、目录中不能新建文件，或改名会丢失硬链接、属主或 Windows 上单独设置的权限时，用
//! 已落盘的临时文件覆盖目标的内容。覆盖中途失败时临时文件留在磁盘上，其中有完整的新内容。

#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::fmt;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use super::Metadata;
use crate::local::{
    create_temporary, is_desktop, is_held_open, is_sharing_violation, remove_held,
    replace_file_within, restore_permissions, sync_dir, sync_file, truncate_for_overwrite,
};
use crate::{locate, remote};

/// UTF-8 的字节序标记。
const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
/// 写入时的缓冲区大小（字节，1 MiB）：内容按片段写出，缓冲区合并小片段，减少系统调用次数。
const BUFFER: usize = 1 << 20;

/// 替换已有文件之前的回调，参数依次为目标文件和写好的临时文件。
pub type BeforeReplace<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// [`save`] 的选项。
#[derive(Clone, Copy, Default)]
pub struct SaveOptions<'a> {
    /// 是否先写入 UTF-8 的字节序标记。
    pub bom: bool,
    /// 是否全部内容都在内存中。为真时，改名替换不可行或会改变文件属性的情况改为覆盖原文件的
    /// 内容。为假时内容引用着目标文件本身（大文件的片段），无法覆盖，这些情况返回错误。
    pub in_memory: bool,
    /// 在本机 Unix 上用私有权限原子替换，不继承原权限或改用原地写入。
    pub private: bool,
    /// 是否在目标已存在且 `in_memory` 为真时直接原地写入：改名替换会丢失文件属性的文件系统使用。
    pub prefer_in_place: bool,
    /// 替换已有文件之前调用，用于把目标文件的属性复制到临时文件；返回错误时放弃保存。
    pub before_replace: Option<BeforeReplace<'a>>,
    /// 保存要求的磁盘版本。引用的值为空时只可新建文件。本机指定版本时禁止原地写入。
    pub expected: Option<&'a Option<Metadata>>,
}

/// [`save`] 失败的原因。
#[derive(Debug)]
pub enum SaveError {
    /// 目标文件只读。
    ReadOnly,
    /// 改名替换会改变文件的身份（有多个硬链接，或属主不是当前用户），而内容无法原地写入。
    IdentityWouldChange,
    /// 无法创建临时文件：重试后名字仍被占用。
    TemporaryFile,
    /// 输入输出错误。
    Io(io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReadOnly => f.write_str("the file is read-only"),
            Self::IdentityWouldChange => {
                f.write_str("replacing the file would change its identity")
            }
            Self::TemporaryFile => f.write_str("cannot create a temporary file"),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// 把 `write` 写出的内容保存到 `path`，返回写入后的文件信息。
///
/// 文件所在的目录不存在时先创建。已有文件的权限和属组保留（macOS 和 Linux 上还有扩展属性和 ACL）；
/// 新文件使用默认权限。写入失败时删除临时文件，目标文件不变。Windows 桌面上的已有文件在内容
/// 全部在内存中时原地写入，图标保持原位。
///
/// 内容全部在内存中，而系统拒绝替换已有文件、目录中不能新建文件，或替换会丢失硬链接、属主或
/// Windows 上单独设置的权限时，用临时文件覆盖它的内容。此时开始覆盖后的失败会留下临时文件，错误
/// 的说明中带有它的路径。
///
/// # Errors
///
/// 见 [`SaveError`]；`path` 是虚拟路径时还有以 [`SaveError::Io`] 返回的连接的错误。
pub fn save(
    path: impl AsRef<Path>,
    options: &SaveOptions<'_>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<Metadata, SaveError> {
    save_resolved(path.as_ref(), options, write).map(|(metadata, _)| metadata)
}

/// 保存并返回写入后的文件信息和远端主机解析的目标路径。
///
/// # Errors
///
/// 文件无法写入或远端连接失效时返回保存错误。
pub fn save_resolved(
    path: &Path,
    options: &SaveOptions<'_>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<(Metadata, Option<std::path::PathBuf>), SaveError> {
    let private = cfg!(unix) && options.private;
    // 远端由服务进程保存；本机专用的私有保存不能降级成普通远端保存。
    if let Some(at) = locate(path) {
        if private {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "private save requires a local file",
            )
            .into());
        }
        let connection = remote::connection(&at.target)?;
        let (metadata, resolved) = connection.save(&at.path, options, write)?;
        let real = resolved.as_deref().unwrap_or(&at.path);
        return Ok((metadata, Some(crate::virtual_path(&at.target, real))));
    }
    // 本机受版本约束的内容尚未写出，不能先截断目标。远端收齐内容后才调用本机保存。
    let mut local = *options;
    local.in_memory &= local.expected.is_none();
    save_local(path, &local, write).map(|metadata| (metadata, None))
}

/// 保存到已解析的本机路径。
pub(crate) fn save_local(
    path: &Path,
    options: &SaveOptions<'_>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> Result<Metadata, SaveError> {
    // 符号链接写入其指向的文件，不替换链接本身。调用方已把能解析的路径换成了真实路径。到这里
    // 仍是符号链接的，指向的文件尚不存在，在它指向的位置新建。
    let linked = link_target(path);
    let path = linked.as_deref().unwrap_or(path);
    save_local_with(path, options, write, |tmp, dest| {
        if options.expected == Some(&None) {
            return crate::local::publish_new_file(tmp, dest);
        }
        // 替换不了还能覆盖内容时少等一些：保存可能在界面线程上进行。
        let tries = if can_overwrite(options) && dest.exists() {
            8
        } else {
            20
        };
        replace_file_within(tmp, dest, tries)
    })
}

/// 选项是否允许直接改写已有文件的内容。这样会先截断文件，无法在发布前再次核对版本，也不能换成
/// 私有权限。
fn can_overwrite(options: &SaveOptions<'_>) -> bool {
    options.in_memory && options.expected != Some(&None) && !(cfg!(unix) && options.private)
}

/// 保存到已解析的本机路径，由调用方决定如何发布写好的临时文件。
///
/// # Errors
///
/// 目标不可写、写入失败或发布失败时返回错误。
fn save_local_with(
    path: &Path,
    options: &SaveOptions<'_>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<Metadata, SaveError> {
    write_local(path, options, false, write, |tmp, dest| {
        publish(tmp, dest)?;
        sync_dir(dest.parent().unwrap_or(Path::new(".")));
        // 透明加密等过滤驱动（如 E-SafeNet）会在改名替换成受保护扩展名时改写文件并推进 mtime，
        // 重新读取发布后的目标文件信息，避免沿用临时文件的旧 mtime 触发保存后误重载。
        Ok(std::fs::metadata(dest).ok().map(|m| Metadata::from(&m)))
    })
}

/// 受限路径写入：不重建已删父目录，且检查目标元数据时不跟随符号链接。
pub(super) fn save_local_bounded(
    path: &Path,
    options: &SaveOptions<'_>,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<Metadata, SaveError> {
    write_local(path, options, true, write, |tmp, dest| {
        publish(tmp, dest)?;
        sync_dir(dest.parent().unwrap_or(Path::new(".")));
        Ok(std::fs::symlink_metadata(dest)
            .ok()
            .map(|m| Metadata::from(&m)))
    })
}

pub(super) fn check_version(path: &Path, expected: Option<&Option<Metadata>>) -> io::Result<()> {
    if let Some(expected) = expected {
        let found = match std::fs::symlink_metadata(path) {
            Ok(meta) => Some(Metadata::from(&meta)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        if found != *expected {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
    }
    Ok(())
}

/// 已写好但尚未发布的本机文件。取消操作或复核失败时自动清理。
#[derive(Debug)]
pub struct StagedSave {
    target: PathBuf,
    temporary: PathBuf,
    expected: Metadata,
    written: Metadata,
    anchor: super::bounded::anchor::Anchor,
}

impl StagedSave {
    /// 在工作区 `root` 内锁定父目录后准备替换，发布时复用同一目录句柄。
    ///
    /// # Errors
    ///
    /// 目标不在 `root` 内、未获允许经过 `.git`、遇到符号链接、版本不符或写入失败时返回保存错误。
    pub fn prepare_bounded(
        target: &Path,
        root: &Path,
        allow_git: bool,
        options: &SaveOptions<'_>,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> Result<Self, SaveError> {
        let Some(&Some(expected)) = options.expected else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput).into());
        };
        let (_real_root, real, anchor) =
            super::bounded::pin_bounded(target, root, allow_git, true)?;
        let mut temporary = PathBuf::new();
        let written = write_local(&anchor.path, options, true, write, |tmp, _| {
            temporary = tmp.to_owned();
            Ok(None)
        })?;
        Ok(Self {
            target: real,
            temporary,
            expected,
            written,
            anchor,
        })
    }

    /// 调用方复核文档和权限后才发布。
    ///
    /// # Errors
    ///
    /// 临时文件或目标已变化、改名失败时返回错误。
    pub fn publish(mut self) -> io::Result<()> {
        let _guard = super::bounded::publication(&self.target)
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        check_version(&self.temporary, Some(&Some(self.written)))?;
        check_version(&self.anchor.path, Some(&Some(self.expected)))?;
        #[cfg(unix)]
        {
            self.anchor.check_parent(&self.target)?;
            self.anchor.replace(&self.temporary)?;
        }
        #[cfg(windows)]
        super::bounded::replace_windows_checked(&self.temporary, &self.anchor.path, || {
            check_version(&self.anchor.path, Some(&Some(self.expected)))
        })?;
        #[cfg(not(any(unix, windows)))]
        crate::local::replace_file(&self.temporary, &self.anchor.path)?;
        self.temporary.clear();
        sync_dir(self.target.parent().unwrap_or(Path::new(".")));
        Ok(())
    }
}

impl Drop for StagedSave {
    fn drop(&mut self) {
        if !self.temporary.as_os_str().is_empty() {
            #[cfg(unix)]
            let _ = self.anchor.unlink_temp(&self.temporary);
            #[cfg(not(unix))]
            let _ = std::fs::remove_file(&self.temporary);
        }
    }
}

fn write_local(
    path: &Path,
    options: &SaveOptions<'_>,
    bounded: bool,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    publish: impl FnOnce(&Path, &Path) -> io::Result<Option<Metadata>>,
) -> Result<Metadata, SaveError> {
    let private = cfg!(unix) && options.private;
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .map_or(Cow::Borrowed("file"), |n| n.to_string_lossy());
    if !bounded {
        // 文件所在的目录可能已被删除（例如在文件树中删除了整个目录，而该文件的标签仍保留）：
        // 重新创建后再保存。
        std::fs::create_dir_all(dir)?;
    }
    let existing = match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            super::open::check_regular(meta.file_type().into())?;
            Some(meta)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    check_version(path, options.expected)?;
    // `rename` 只检查目录的写权限，不检查目标文件的权限；目标文件只读时必须在此拒绝，
    // 否则该文件会被替换。
    if existing
        .as_ref()
        .is_some_and(|m| m.permissions().readonly())
    {
        return Err(SaveError::ReadOnly);
    }
    // 原地写入会先截断文件，无法在发布前再次核对版本或锁住父目录句柄。
    let in_place = !bounded && can_overwrite(options) && existing.is_some();
    // 桌面上图标的位置按目录项记录：改名替换删除原有的目录项，图标会移到第一个空位。
    if in_place && (options.prefer_in_place || is_desktop(dir)) {
        return Ok(write_in_place(path, options.bom, write)?);
    }
    // Windows 上只在能覆盖内容时检查，其余的保存仍改名替换。
    let changes_identity = (in_place || cfg!(unix))
        && existing
            .as_ref()
            .is_some_and(|metadata| rename_changes_identity(path, metadata));
    if changes_identity && !in_place {
        return Err(SaveError::IdentityWouldChange);
    }
    // 为真时不改名，用临时文件覆盖目标的内容。
    let mut overwrite = changes_identity;
    // 临时文件名带随机后缀且只新建、不跟随符号链接（`create_new`）：目录其他用户也能写时，
    // 对方预先放一个同名的符号链接就能让保存写进链接指向的文件。
    let (tmp, file) = match create_temporary(dir, &name, private || existing.is_some()) {
        Ok(created) => created,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(SaveError::TemporaryFile),
        // 目录中不能新建文件而文件可写（没有目录的写权限，或容器中单独挂载的文件）：临时文件放在
        // 主目录中，那里也不能新建时放在系统的临时目录中。后者可能在内存中，断电后内容不保留。
        Err(e)
            if in_place
                && matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
                ) =>
        {
            overwrite = true;
            [std::env::home_dir(), Some(std::env::temp_dir())]
                .into_iter()
                .flatten()
                .find_map(|dir| create_temporary(&dir, &name, true).ok())
                .ok_or(e)?
        }
        Err(e) => return Err(e.into()),
    };
    // 为真时目标只有部分内容，保留临时文件。
    let mut keep = false;
    let result = (|| {
        let file = write_content(file, options.bom, write)?;
        if let Some(metadata) = existing.as_ref().filter(|_| !private && !overwrite) {
            // 新文件的属组是当前用户的默认组（macOS 上是目录的属组），改回原文件的属组；当前用户
            // 不在该组里时系统拒绝，沿用新文件的属组。改属组会清掉 setuid、setgid 位，所以要先于
            // 恢复权限。
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                let _ = std::os::unix::fs::fchown(&file, None, Some(metadata.gid()));
            }
            // 临时文件新建时只给自己读写，写完再换成原文件的权限，写的过程中其他用户读不到内容。
            restore_permissions(&file, metadata.permissions())?;
            // ACL 的掩码写在权限的属组位里，所以后于恢复权限。
            #[cfg(any(target_vendor = "apple", target_os = "linux"))]
            copy_extended_attributes(path, &file);
            if let Some(before_replace) = options.before_replace {
                before_replace(path, &tmp)?;
            }
        }
        // 关闭之后再取文件信息：部分系统在关闭句柄时才更新修改时间。临时文件的名字是随机的，
        // 其他程序不会在此期间修改它；改名不改变文件信息。
        drop(file);
        let written = Metadata::from(&std::fs::metadata(&tmp)?);
        check_version(path, options.expected)?;
        if !overwrite {
            match publish(&tmp, path) {
                Err(e) if in_place && replace_refused(&e) => {}
                result => return result.map(|fresh| fresh.unwrap_or(written)),
            }
        }
        overwrite_from(&tmp, path, &mut keep)
    })();
    if result.is_err() && !keep {
        remove_held(&tmp);
    }
    result.map_err(SaveError::Io)
}

/// 沿符号链接最多经过的层数（层）：与 Linux 解析路径时的上限（40）相同，超过时视为循环。
const MAX_LINKS: usize = 40;

/// 沿本机符号链接 `path` 找到第一个不是符号链接的路径，目标可以尚不存在。
/// `path` 不是符号链接、读不到链接或链接成环时返回 `None`。
pub fn link_target(path: &Path) -> Option<std::path::PathBuf> {
    let is_link = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink());
    if !is_link(path) {
        return None;
    }
    let mut at = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        if !is_link(&at) {
            return Some(at);
        }
        // 相对的目标相对于链接所在的目录。
        let target = std::fs::read_link(&at).ok()?;
        at = at.parent().unwrap_or(Path::new(".")).join(target);
    }
    None
}

/// 向 `file` 写入字节序标记（`bom` 为真时）和 `write` 写出的内容，同步到磁盘后返回该文件。
fn write_content(
    file: std::fs::File,
    bom: bool,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<std::fs::File> {
    let mut out = io::BufWriter::with_capacity(BUFFER, file);
    if bom {
        out.write_all(&UTF8_BOM)?;
    }
    write(&mut out)?;
    let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    sync_file(&file)?;
    Ok(file)
}

/// 原地写入 `path`：截断后写入新内容，再同步到磁盘，返回写入后的文件信息。
///
/// 不经过临时文件：写入中途失败（磁盘已满、进程中止）时文件只剩部分内容，因此只在调用方指定时
/// 和 Windows 桌面上使用，见 [`save`]。
fn write_in_place(
    path: &Path,
    bom: bool,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<Metadata> {
    let file = std::fs::OpenOptions::new().write(true).open(path)?;
    truncate_for_overwrite(&file)?;
    // 关闭之后再取文件信息，原因见 [`save`] 中的说明。
    drop(write_content(file, bom, write)?);
    Ok(Metadata::from(&std::fs::metadata(path)?))
}

/// 改名替换的错误 `error` 是否表示系统不允许替换目标，而直接写入目标仍可能成功：目标是单独挂载的
/// 文件，或 Windows 上有程序打开着文件而不允许删除它。
fn replace_refused(error: &io::Error) -> bool {
    is_held_open(error) || cfg!(unix) && error.kind() == io::ErrorKind::ResourceBusy
}

/// 用已写好并落盘的临时文件 `tmp` 覆盖 `path` 的内容，成功后删除 `tmp`，返回写入后的文件信息。
///
/// 目标截断之后把 `keep` 设为真：此后出错或进程中止时目标只有部分内容，完整的内容在 `tmp` 中，
/// 错误的说明中带有它的路径。
fn overwrite_from(tmp: &Path, path: &Path, keep: &mut bool) -> io::Result<Metadata> {
    let mut source = std::fs::File::open(tmp)?;
    let mut tries = 0;
    let target = loop {
        match std::fs::OpenOptions::new().write(true).open(path) {
            // 正在读取文件的程序可能不允许同时写入，通常很快关闭：每隔几毫秒重试，累计约 0.9 秒。
            Err(e) if is_sharing_violation(&e) && tries < 18 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(5 * tries));
            }
            result => break result?,
        }
    };
    // 截断之前先让临时文件的目录项落盘，断电后仍能找到它。
    sync_dir(tmp.parent().unwrap_or(Path::new(".")));
    truncate_for_overwrite(&target)?;
    *keep = true;
    let written = write_content(target, false, |out| io::copy(&mut source, out).map(drop))
        .and_then(|target| {
            // 关闭之后再取文件信息，原因见 [`save`] 中的说明。
            drop(target);
            std::fs::metadata(path)
        })
        .map_err(|e| io::Error::new(e.kind(), format!("{e} ({})", tmp.display())))?;
    drop(source);
    remove_held(tmp);
    Ok(Metadata::from(&written))
}

/// 改名替换是否会改变已有文件 `metadata` 的身份：有多个硬链接（改名只替换一个名字，其他名字
/// 仍指向旧内容），或属主不是当前用户（改名后属主变为当前用户）。
#[cfg(unix)]
// 本函数只有对 `libc::geteuid` 的一次调用需要 `unsafe`，因此只在此处放开 `unsafe_code`。
#[allow(unsafe_code)]
fn rename_changes_identity(_path: &Path, metadata: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: `geteuid` 没有参数，不访问内存，总是成功。
    let user = unsafe { libc::geteuid() };
    metadata.nlink() > 1 || metadata.uid() != user
}

/// 改名替换是否会改变已有文件 `path` 的身份：有多个硬链接，或访问控制列表不是全部从目录继承的
/// （新文件只有从目录继承的权限）。读不到这些信息时视为不会改变。
///
/// 网络上的文件只检查硬链接：服务器可能把每个文件的权限都报为不继承，而覆盖内容时连接中断会使
/// 文件残缺。
#[cfg(windows)]
// 本函数读取链接数和访问控制列表的系统调用需要 `unsafe`，因此只在此处放开 `unsafe_code`。
#[allow(unsafe_code)]
fn rename_changes_identity(path: &Path, _metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use std::ptr::null_mut;
    use windows_sys::Win32::Security::{
        ACE_HEADER, DACL_SECURITY_INFORMATION, GetAce, GetKernelObjectSecurity,
        GetSecurityDescriptorControl, GetSecurityDescriptorDacl, INHERITED_ACE, SE_DACL_PROTECTED,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_READ_ATTRIBUTES, FILE_REMOTE_PROTOCOL_INFO,
        FileRemoteProtocolInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        READ_CONTROL,
    };
    let Ok(file) = std::fs::OpenOptions::new()
        .access_mode(READ_CONTROL | FILE_READ_ATTRIBUTES)
        .open(path)
    else {
        return false;
    };
    let handle = file.as_raw_handle();
    // SAFETY: 这个结构只有整数字段，全零是有效的值。
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: `handle` 有效，`info` 可写。
    if unsafe { GetFileInformationByHandle(handle, &mut info) } != 0 && info.nNumberOfLinks > 1 {
        return true;
    }
    // SAFETY: 这个结构只有整数字段，全零是有效的值。
    let mut remote: FILE_REMOTE_PROTOCOL_INFO = unsafe { std::mem::zeroed() };
    let size = size_of_val(&remote) as u32;
    // SAFETY: `handle` 有效，`remote` 可写，长度与传入的一致。本机的文件没有这项信息，调用失败。
    if unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileRemoteProtocolInfo,
            (&raw mut remote).cast(),
            size,
        )
    } != 0
    {
        return false;
    }
    let mut size = 0;
    // SAFETY: `handle` 有效，缓冲区大小为 0 时只写入所需的大小。
    unsafe {
        GetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION, null_mut(), 0, &mut size);
    }
    // 安全描述符要求按指针大小对齐。
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    let descriptor = buffer.as_mut_ptr().cast();
    let (mut control, mut revision) = (0, 0);
    let (mut present, mut defaulted, mut acl) = (0, 0, null_mut());
    // SAFETY: `descriptor` 指向至少 `size` 字节的缓冲区，前一个调用成功后其中是有效的安全描述符，
    // 其余的指针都指向可写的局部变量。
    let read = unsafe {
        GetKernelObjectSecurity(
            handle,
            DACL_SECURITY_INFORMATION,
            descriptor,
            size,
            &mut size,
        ) != 0
            && GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) != 0
            && GetSecurityDescriptorDacl(descriptor, &mut present, &mut acl, &mut defaulted) != 0
    };
    if !read || acl.is_null() {
        return false;
    }
    if control & SE_DACL_PROTECTED != 0 {
        return true;
    }
    // SAFETY: `acl` 指向 `buffer` 中有效的访问控制列表，`GetAce` 成功时 `ace` 指向其中的一项，
    // 每一项都以 `ACE_HEADER` 开头。
    unsafe {
        (0..(*acl).AceCount).any(|index| {
            let mut ace = null_mut();
            GetAce(acl, index.into(), &mut ace) != 0
                && u32::from((*ace.cast::<ACE_HEADER>()).AceFlags) & INHERITED_ACE == 0
        })
    }
}

/// 其他平台不检查。
#[cfg(not(any(unix, windows)))]
fn rename_changes_identity(_path: &Path, _metadata: &std::fs::Metadata) -> bool {
    false
}

/// 把 `source` 的扩展属性（包括彩色标签）和 ACL 复制到 `target`。
///
/// 尽力而为：读不到原文件或文件系统不支持时不复制，保存本身不受影响。
#[cfg(target_vendor = "apple")]
// 本函数只有对 `libc::fcopyfile` 的一次调用需要 `unsafe`，因此只在此处放开 `unsafe_code`。
#[allow(unsafe_code)]
fn copy_extended_attributes(source: &Path, target: &std::fs::File) {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(source) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(source)
    else {
        return;
    };
    if !source.metadata().is_ok_and(|meta| meta.is_file()) {
        return;
    }
    // SAFETY: 两个参数都是调用期间被借用、保持打开的有效文件描述符；状态参数传空指针，
    // `fcopyfile` 允许这样做且不会写入；失败时只返回 -1。
    unsafe {
        libc::fcopyfile(
            source.as_raw_fd(),
            target.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_ACL | libc::COPYFILE_XATTR,
        );
    }
}

/// 把 `source` 的访问 ACL、SELinux 标签和 `user.` 开头的扩展属性复制到 `target`，其余的属性属于原来
/// 的内容或文件系统，不复制。`source` 没有访问 ACL 时去掉 `target` 从目录的默认 ACL 继承的条目。
///
/// 尽力而为：读不到原文件、文件系统不支持或系统拒绝时不复制，保存本身不受影响。
#[cfg(target_os = "linux")]
// 本函数只有对 `libc` 中读写扩展属性的函数的调用需要 `unsafe`，因此只在此处放开 `unsafe_code`。
#[allow(unsafe_code)]
fn copy_extended_attributes(source: &Path, target: &std::fs::File) {
    use std::ffi::CStr;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    const ACL: &CStr = c"system.posix_acl_access";

    /// `call` 按给出的缓冲区和大小读取一次，大小为 0 时只返回需要的大小，失败时返回负数并立即捕获 `errno`。
    fn read(call: impl Fn(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
        let size = call(std::ptr::null_mut(), 0);
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let size =
            usize::try_from(size).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        let mut bytes = vec![0; size];
        let size = call(bytes.as_mut_ptr(), size);
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let size =
            usize::try_from(size).map_err(|_| io::Error::from(io::ErrorKind::InvalidData))?;
        bytes.truncate(size);
        Ok(bytes)
    }
    let Ok(source) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(source)
    else {
        return;
    };
    if !source.metadata().is_ok_and(|meta| meta.is_file()) {
        return;
    }
    let value = |file: &std::fs::File, name: &CStr| {
        // SAFETY: 描述符有效，`name` 以 NUL 结尾，`read` 给出的指针可写 `size` 字节或大小为 0。
        read(|to, size| unsafe {
            libc::fgetxattr(file.as_raw_fd(), name.as_ptr(), to.cast(), size)
        })
    };
    // SAFETY: 描述符有效，`read` 给出的指针可写 `size` 字节或大小为 0。
    let names = read(|to, size| unsafe { libc::flistxattr(source.as_raw_fd(), to.cast(), size) })
        .unwrap_or_default();
    let user = names
        .split_inclusive(|byte| *byte == 0)
        .filter(|name| name.starts_with(b"user."))
        .filter_map(|name| CStr::from_bytes_with_nul(name).ok());
    for name in [ACL, c"security.selinux"].into_iter().chain(user) {
        match value(&source, name) {
            Ok(new) if value(target, name).ok().as_ref() != Some(&new) => {
                // SAFETY: 描述符有效，`name` 以 NUL 结尾，`new` 在调用期间有效，长度与传入的一致。
                unsafe {
                    libc::fsetxattr(
                        target.as_raw_fd(),
                        name.as_ptr(),
                        new.as_ptr().cast(),
                        new.len(),
                        0,
                    );
                }
            }
            Err(error) if name == ACL && error.raw_os_error() == Some(libc::ENODATA) => {
                // SAFETY: 描述符有效，`name` 以 NUL 结尾。
                unsafe { libc::fremovexattr(target.as_raw_fd(), name.as_ptr()) };
            }
            _ => {}
        }
    }
}
