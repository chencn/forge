//! 分段接收的保存：收齐内容后写入目标文件。

use super::*;

/// 正在接收的一次保存。
pub(super) struct Upload {
    /// 受版本约束的保存还需接收的字节数。
    pub(super) remaining: Option<u64>,
    pub(super) path: Vec<u8>,
    pub(super) root: Option<PathBuf>,
    pub(super) bom: bool,
    pub(super) in_memory: bool,
    pub(super) content: Vec<u8>,
    /// 超过 [`UPLOAD_MAX`] 之后存放内容的临时文件：已从目录中删除，只由这个句柄引用，关闭后
    /// 占用的空间随即释放。
    pub(super) spilled: Option<std::fs::File>,
}

impl Upload {
    /// 解析 [`kind::SAVE_BEGIN`] 的载荷，并在创建临时文件前校验受约束保存的范围。
    pub(super) fn begin(payload: &[u8]) -> io::Result<Self> {
        let mut input = Reader::new(payload);
        let path = input.bytes()?.to_vec();
        let (bom, in_memory) = (input.u8()? != 0, input.u8()? != 0);
        let remaining = input.has_more().then(|| input.u64()).transpose()?;
        let root = if remaining.is_some() && input.has_more() {
            let raw = input.bytes()?;
            (!raw.is_empty())
                .then(|| host_path::native(raw))
                .transpose()?
        } else {
            None
        };
        input.finish()?;
        if remaining.is_some_and(|len| len > 256 << 20) {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        let upload = Self {
            remaining,
            path,
            root,
            bom,
            in_memory,
            content: Vec::new(),
            spilled: None,
        };
        if upload.remaining.is_some() {
            upload.checked_target()?;
        }
        Ok(upload)
    }

    /// 核对目标路径属于本机且未越出受约束保存的 `root`，返回主机路径。
    fn checked_target(&self) -> io::Result<PathBuf> {
        let target = host_path::native(&self.path)?;
        crate::ensure_local(&target)?;
        if let Some(root) = self.root.as_deref() {
            crate::ensure_local(root)?;
            let access = crate::fs::FileAccess {
                root: Some(root),
                limit: 256 << 20,
                session: None,
                deadline: Instant::now() + Duration::from_secs(60),
                cancelled: &|| false,
            };
            access.check_local_write(&target, &[])?;
            let parent = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
            let name = target.file_name().ok_or(io::ErrorKind::InvalidInput)?;
            return Ok(real_path(parent)?.join(name));
        }
        Ok(target)
    }

    pub(super) fn accept(&mut self, count: usize) -> io::Result<()> {
        if let Some(left) = &mut self.remaining {
            if *left > 256 << 20 || count as u64 > *left {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            *left -= count as u64;
        }
        Ok(())
    }

    pub(super) fn append(&mut self, data: &[u8], id: u32) -> io::Result<()> {
        self.accept(data.len())?;
        if let Some(file) = &mut self.spilled {
            return file.write_all(data);
        }
        let mut file = self.spill(id)?;
        file.write_all(&std::mem::take(&mut self.content))?;
        file.write_all(data)?;
        self.spilled = Some(file);
        Ok(())
    }

    /// 在目标所在的目录里建一个只有本进程能访问的临时文件并立即从目录中删除；`id` 是这次
    /// 保存的请求号，用来区分同时进行的几次保存。与目标在同一个文件系统上：那里原本就要有
    /// 放下这些内容的空间。
    pub(super) fn spill(&self, id: u32) -> io::Result<std::fs::File> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);

        let target = self.checked_target()?;
        let dir = target.parent().unwrap_or(&target);
        if self.remaining.is_none() {
            std::fs::create_dir_all(dir)?;
        }
        let serial = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!(".winc-upload-{}-{id}-{serial}", std::process::id());
        let path = dir.join(name);
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const ACCESS: u32 = 0x8000_0000 | 0x4000_0000 | 0x0001_0000;
            const DELETE_ON_CLOSE: u32 = 0x0400_0000;
            const SHARE_ALL: u32 = 0x7;
            options
                .access_mode(ACCESS)
                .share_mode(SHARE_ALL)
                .custom_flags(DELETE_ON_CLOSE);
        }
        let file = options.open(&path)?;
        // Windows 已带 `FILE_FLAG_DELETE_ON_CLOSE` 打开，关闭后由系统删除。
        #[cfg(unix)]
        std::fs::remove_file(&path)?;
        Ok(file)
    }
}

/// 结束一次保存：`payload` 是 [`kind::SAVE_END`] 的载荷；`upload` 为 `None` 说明没有收到合法的
/// 开始一帧。
pub(super) fn finish_upload(upload: Option<Upload>, payload: &[u8]) -> io::Result<Vec<u8>> {
    let mut input = Reader::new(payload);
    let commit = input.u8()?;
    let expected = if input.has_more() {
        Some(
            (input.u8()? != 0)
                .then(|| wire::read_metadata(&mut input))
                .transpose()?,
        )
    } else {
        None
    };
    input.finish()?;
    let upload = upload.ok_or_else(|| wire::invalid("save was not started"))?;
    if commit == 0 {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "save abandoned"));
    }
    let mut upload = upload;
    let options = crate::fs::SaveOptions {
        bom: upload.bom,
        in_memory: upload.in_memory,
        expected: expected.as_ref(),
        ..Default::default()
    };
    // 符号链接写入其指向的文件，不替换链接本身；文件尚不存在时按原路径新建。
    let path = host_path::native(&upload.path)?;
    let resolved = real_path(&path).ok();
    let target = resolved.as_deref().unwrap_or(&path);
    let saved = crate::fs::save_local(target, &options, |out| match &mut upload.spilled {
        Some(file) => {
            use std::io::Seek;
            file.rewind()?;
            io::copy(file, out).map(drop)
        }
        None => out.write_all(&upload.content),
    });
    let result = match saved {
        Ok(metadata) => {
            let mut reply = wire::write_metadata(Writer::default().u8(kind::SAVED), &metadata);
            if commit == kind::SAVE_RESOLVED {
                let resolved = resolved.or_else(|| real_path(&path).ok()).unwrap_or(path);
                reply = reply.bytes(&host_path::wire(&resolved));
            }
            return Ok(reply.finish());
        }
        Err(crate::fs::SaveError::ReadOnly) => kind::SAVE_READ_ONLY,
        Err(crate::fs::SaveError::IdentityWouldChange) => kind::SAVE_IDENTITY,
        Err(crate::fs::SaveError::TemporaryFile) => kind::SAVE_TEMPORARY,
        Err(crate::fs::SaveError::Io(error)) => return Err(error),
    };
    Ok(Writer::default().u8(result).finish())
}
