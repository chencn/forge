//! 后台保存，以及后台和同步保存共用的磁盘写入。大文件写出与远端操作在后台完成。
//!
//! 大文件：发起时复制片段表（[`LargeText::try_clone`]，与原文件共用，不复制内容），后台按这份
//! 片段表写出并替换原文件，界面线程上可以继续编辑。写完时期间没有再改就改为引用刚写好的文件；
//! 期间又改过则继续引用原文件（已被改名替换，打开着的文件句柄仍指向原来的内容）。
//!
//! 远端主机上的普通文档：发起时复制文本（与文档共用，不复制内容），在后台写出。
//!
//! 远端主机上的文件，后台写出前先确认它自上次读写后没有被其他程序修改。界面线程上不能等待远端的
//! 应答，这项检查因此放在这里。

use super::*;

use winc_backend::fs::{SaveError, SaveOptions, StagedSave};
use winc_i18n::t;

/// 一次要在后台做的保存，由 [`Document::begin_save`] 创建。
pub struct SaveJob {
    /// 发起时文档的路径。
    path: PathBuf,
    /// 写给哪个文件：路径是符号链接时取链接指向的文件。
    target: PathBuf,
    /// 发起时的内容。
    text: Snapshot,
    /// 发起时记录的上次读写时文件的修改时间和大小。
    known: (Option<Stamp>, u64),
    /// 发起时的撤销版本，即 [`winc_core::History::seal`] 的返回值。
    version: u64,
    /// 发起时的文档版本号（`revision`）。
    revision: u64,
    private: bool,
    /// 远端的文件已被删除时不重新创建。
    keep_deleted: bool,
}

/// 发起保存时的内容。
enum Snapshot {
    /// 大文件的片段表副本、写出编码，以及 UTF-16 是否带 BOM。
    Large {
        text: Box<LargeText>,
        encoding: Encoding,
        utf16_bom: bool,
    },
    /// 普通文档的文本和编码。
    Rope { rope: Rope, format: SaveFormat },
}

/// 后台保存的结果，交给 [`Document::finish_save`]。
pub struct Saved {
    path: PathBuf,
    version: u64,
    revision: u64,
    result: io::Result<Written>,
    /// 文件已被其他程序修改而没有写入时，文件当前的修改时间和大小。
    changed: Option<(Option<Stamp>, u64)>,
    /// 文件已被删除而没有写入。
    deleted: bool,
}

impl Saved {
    /// 后台写入的文本版本。
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

/// 交给另一个进程写出的保存（以管理员身份写入），由 [`Document::begin_handed_save`] 创建：内容已
/// 按文档的编码写进一个临时文件，那个进程把它写进 [`HandedSave::target`]。
pub struct HandedSave {
    path: PathBuf,
    target: PathBuf,
    version: u64,
    revision: u64,
}

impl HandedSave {
    /// 要写入的文件：路径是符号链接时为链接指向的文件。
    pub fn target(&self) -> &Path {
        &self.target
    }

    /// 那个进程写完，结果为 `result`：读取文件此刻的状态，得到交给 [`Document::finish_save`] 的
    /// 结果。在后台线程上调用。
    pub fn finish(self, result: io::Result<()>) -> Saved {
        let result = result.and_then(|()| {
            let metadata = winc_backend::fs::metadata(&self.target)?;
            Ok(Written {
                fresh: None,
                remote: None,
                metadata,
            })
        });
        Saved {
            path: self.path,
            version: self.version,
            revision: self.revision,
            result,
            changed: None,
            deleted: false,
        }
    }
}

/// 写好的文件。
struct Written {
    /// 重新打开的刚写好的文件；打不开时为 `None`，继续引用原来的原文件。
    fresh: Option<LargeText>,
    remote: Option<PathBuf>,
    metadata: Metadata,
}

impl SaveJob {
    /// 在本机 Unix 上使用私有权限原子替换目标。
    pub fn require_private_permissions(&mut self) {
        self.private = true;
    }

    /// 远端的文件自上次读写后已被删除时不写入，用于自动保存。
    pub fn keep_deleted(&mut self) {
        self.keep_deleted = true;
    }

    /// 写出并改名替换原文件（在后台线程上调用）。大文件随后打开写好的文件并建好行索引，耗时
    /// 和文件大小成正比。
    pub fn run(self) -> Saved {
        let found =
            winc_backend::is_remote(&self.target).then(|| winc_backend::fs::metadata(&self.target));
        let expected = match &found {
            Some(Ok(metadata)) => Some(Some(*metadata)),
            Some(Err(e)) if winc_backend::fs::is_absent(e) => Some(None),
            _ => None,
        };
        let deleted = self.keep_deleted && self.known.0.is_some() && expected == Some(None);
        let changed = expected
            .flatten()
            .map(|metadata| (metadata.modified, metadata.len))
            .filter(|found| *found != self.known);
        let result = if deleted {
            Err(io::ErrorKind::NotFound.into())
        } else if changed.is_some() {
            Err(io::Error::other(t!("editor-original-changed")))
        } else {
            // 传输内容期间文件又被修改时，远端以 `AlreadyExists` 拒绝写入。
            self.write(expected.as_ref()).map_err(|e| match e.kind() {
                io::ErrorKind::AlreadyExists if expected.is_some() => {
                    io::Error::other(t!("editor-original-changed"))
                }
                _ => e,
            })
        };
        Saved {
            path: self.path,
            version: self.version,
            revision: self.revision,
            result,
            changed,
            deleted,
        }
    }

    /// 写出内容，`expected` 是要求的磁盘版本（见 [`SaveOptions::expected`]）。
    fn write(&self, expected: Option<&Option<Metadata>>) -> io::Result<Written> {
        match &self.text {
            // 片段引用原文件的字节范围，不用原地写入（会先截断原文件）。
            Snapshot::Large {
                text,
                encoding,
                utf16_bom,
            } => write_checked(
                &self.target,
                *encoding == Encoding::Utf8Bom,
                false,
                self.private,
                expected,
                None,
                &mut |out| text.write_as(out, *encoding, *utf16_bom),
            )
            .map(|(written, remote)| Written {
                remote,
                fresh: winc_backend::fs::open(&self.target, 0)
                    .and_then(|opened| {
                        read_large(&self.target, opened, Some(*encoding), false, None)
                    })
                    .inspect_err(|e| {
                        eprintln!(
                            "winc: 无法为保存后的文件 {} 重建索引（{e}）",
                            self.target.display()
                        )
                    })
                    .ok()
                    .and_then(|(text, found)| (found == *encoding).then_some(text)),
                metadata: written,
            }),
            Snapshot::Rope { rope, format } => write_rope(
                &self.target,
                rope,
                format,
                self.private,
                expected,
                None,
                |_| {},
            )
            .map(|(written, remote)| Written {
                remote,
                fresh: None,
                metadata: written,
            }),
        }
    }
}

impl Document {
    /// 发起后台保存；本机上的普通文档返回 `None`。
    ///
    /// 返回的 [`SaveJob`] 在后台线程上调用 `SaveJob::run`，写完交给 [`Document::finish_save`]；
    /// 返回 `None` 时调用方走 [`Document::save`]。
    ///
    /// # Errors
    ///
    /// 与 [`Document::save`] 能发现的错误相同：没有路径、只读、原文件在打开后被其他程序修改。
    /// 复制文件句柄失败时同样返回错误。写入时的错误在 [`Document::finish_save`] 里返回。
    pub fn begin_save(&mut self) -> io::Result<Option<SaveJob>> {
        let Some(path) = &self.path else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                t!("editor-file-no-path"),
            ));
        };
        if let Some(reason) = self.unwritable_reason() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
        }
        let text = match &self.text {
            Content::Rope(_) if !winc_backend::is_remote(path) => return Ok(None),
            Content::Rope(rope) => Snapshot::Rope {
                rope: rope.clone(),
                format: self.save_format(),
            },
            Content::Large(large) if large.original_changed() => {
                return Err(io::Error::other(t!("editor-original-changed")));
            }
            Content::Large(large) => Snapshot::Large {
                text: Box::new(large.try_clone()?),
                encoding: self.encoding,
                utf16_bom: self.utf16_bom,
            },
        };
        Ok(Some(SaveJob {
            path: path.clone(),
            target: winc_config::files::canonicalize(path).unwrap_or_else(|_| path.clone()),
            text,
            known: (self.disk_mtime, self.disk_len),
            version: self.history.seal(),
            revision: self.revision,
            private: false,
            keep_deleted: false,
        }))
    }

    /// 发起交给另一个进程的保存：把内容按当前的编码写到 `copy`，返回之后用的 [`HandedSave`]。
    ///
    /// # Errors
    ///
    /// 与 [`Document::save`] 相同：没有路径、只读、内容无法按当前的编码写出，或写 `copy` 失败。
    /// 大文件不交给其他进程：片段引用原文件的字节范围，那个进程原地写入后就对不上了。
    pub fn begin_handed_save(&mut self, copy: &Path) -> io::Result<HandedSave> {
        if self.is_large() {
            return Err(io::Error::other(t!("editor-large-handed-save")));
        }
        let Some(path) = self.path.clone() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                t!("editor-file-no-path"),
            ));
        };
        if let Some(reason) = self.unwritable_reason() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
        }
        self.write_copy(copy, true)?;
        Ok(HandedSave {
            target: winc_config::files::canonicalize(&path).unwrap_or_else(|_| path.clone()),
            path,
            version: self.history.seal(),
            revision: self.revision,
        })
    }

    /// 收下后台保存的结果：把发起时的版本记为已保存，记下磁盘文件的当前状态，清除冲突标记。
    ///
    /// # Errors
    ///
    /// 写入失败时返回 `std::io::Error`，文档不变。保存期间文档的路径改变（重命名、移动）时同样
    /// 返回错误且文档不变：写入的是原来的路径，新路径上的文件没有保存。
    pub fn finish_save(&mut self, saved: Saved) -> io::Result<()> {
        // 文件已被其他程序修改：记下它当前的状态并标记冲突，由用户决定保留哪一边。
        if let Some(found) = saved.changed
            && self.path.as_deref() == Some(saved.path.as_path())
        {
            (self.disk_mtime, self.disk_len) = found;
            self.conflict = true;
        }
        if saved.deleted && self.path.as_deref() == Some(saved.path.as_path()) {
            self.deleted_on_disk = true;
        }
        let written = saved.result?;
        if self.path.as_deref() != Some(saved.path.as_path()) {
            return Err(io::Error::other(t!("editor-moved-while-saving")));
        }
        if self.revision == saved.revision {
            // 期间没改过：和 `save` 一样封口，之后的键入另起一个撤销单元。
            self.history.mark_saved();
            if let Some(fresh) = written.fresh {
                self.text = Content::Large(Box::new(fresh));
            }
        } else {
            self.history.mark_saved_version(saved.version);
        }
        self.source = Some(loaded::Source::new(
            written.remote.map(Arc::from),
            &written.metadata,
        ));
        self.disk_mtime = written.metadata.modified;
        self.disk_len = written.metadata.len;
        self.conflict = false;
        self.deleted_on_disk = false;
        Ok(())
    }
}

/// 把 `write` 写出的内容原子地保存到 `path`，返回写入后的文件信息，见 [`winc_backend::fs::save`]。
///
/// `bom` 为 `true` 时先写入 UTF-8 BOM；`in_memory` 为 `true` 时写出的内容全部在内存中，改名替换
/// 不可行或会改变文件属性的情况改为覆盖原文件的内容。WSL 发行版中的文件经 Windows 改名替换会
/// 丢失 Linux 权限和属主，内存中的内容因此原地写入。
///
/// # Errors
///
/// 目标文件只读、改名替换会改变文件身份，或写入失败时返回 `std::io::Error`。
pub(in crate::document) fn write_atomic(
    path: &Path,
    bom: bool,
    in_memory: bool,
    private: bool,
    mut write: impl FnMut(&mut dyn Write) -> io::Result<()>,
) -> io::Result<(Metadata, Option<PathBuf>)> {
    write_checked(path, bom, in_memory, private, None, None, &mut write)
}

fn write_checked(
    path: &Path,
    bom: bool,
    in_memory: bool,
    private: bool,
    expected: Option<&Option<Metadata>>,
    bounded: Option<(&Path, bool)>,
    write: &mut dyn FnMut(&mut dyn Write) -> io::Result<()>,
) -> io::Result<(Metadata, Option<PathBuf>)> {
    let in_distro = crate::wsl::locate_here(path).is_some();
    with_save_options(bom, in_memory, private, in_distro, expected, |options| {
        if let Some((root, allow_git)) = bounded {
            winc_backend::fs::save_bounded(path, root, allow_git, options, write)
                .map(|metadata| (metadata, None))
        } else {
            winc_backend::fs::save_resolved(path, options, write)
        }
    })
}

fn with_save_options<T>(
    bom: bool,
    in_memory: bool,
    private: bool,
    prefer_in_place: bool,
    expected: Option<&Option<Metadata>>,
    save: impl FnOnce(&SaveOptions<'_>) -> Result<T, SaveError>,
) -> io::Result<T> {
    let options = SaveOptions {
        bom,
        in_memory,
        private,
        prefer_in_place,
        before_replace: None,
        expected,
    };
    match save(&options) {
        Ok(written) => Ok(written),
        Err(SaveError::ReadOnly) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            t!("editor-file-read-only"),
        )),
        Err(SaveError::IdentityWouldChange) => Err(io::Error::other(t!("editor-large-identity"))),
        Err(SaveError::TemporaryFile) => Err(io::Error::other(t!("editor-temp-file-failed"))),
        Err(SaveError::Io(error)) => Err(error),
    }
}

/// 按文档格式保存文字。`observe` 按顺序接收写入的字节（含 BOM），仅保存成功时结果有效。
/// 非 UTF-8 编码遇到无法表示的字符时不写入。Unicode 转义保留未修改行的原有写法。
pub(super) fn write_rope(
    target: &Path,
    rope: &Rope,
    format: &SaveFormat,
    private: bool,
    expected: Option<&Option<Metadata>>,
    bounded: Option<(&Path, bool)>,
    mut observe: impl FnMut(&[u8]),
) -> io::Result<(Metadata, Option<PathBuf>)> {
    let encoding = format.encoding;
    if matches!(encoding, Encoding::Utf8 | Encoding::Utf8Bom) {
        return write_checked(
            target,
            encoding == Encoding::Utf8Bom,
            true,
            private,
            expected,
            bounded,
            &mut |out| {
                observe(encoding.bom());
                for chunk in rope.chunks() {
                    out.write_all(chunk.as_bytes())?;
                    observe(chunk.as_bytes());
                }
                Ok(())
            },
        );
    }
    let encoded = format.encode(&rope.to_string())?;
    let bytes = format.payload(&encoded);
    let mut write = |out: &mut dyn Write| {
        out.write_all(bytes)?;
        observe(bytes);
        Ok(())
    };
    write_checked(target, false, true, private, expected, bounded, &mut write)
}

impl SaveFormat {
    fn encode(&self, text: &str) -> io::Result<Vec<u8>> {
        charset::encode_with(text, self.encoding, self.escape_origin.as_deref())
            .map_err(|c| unencodable(c, self.encoding))
    }

    fn payload<'a>(&self, bytes: &'a [u8]) -> &'a [u8] {
        if matches!(self.encoding, Encoding::Utf16Le | Encoding::Utf16Be) && !self.utf16_bom {
            bytes.strip_prefix(self.encoding.bom()).unwrap_or(bytes)
        } else {
            bytes
        }
    }

    /// 在后台按原有编码写好关闭文档的基线，UTF-8 直接借用共享文字。
    ///
    /// # Errors
    ///
    /// 文件版本不符、只读、编码无法表示文字或写入失败时返回错误。
    pub fn stage_text_copy(
        &self,
        path: &Path,
        root: &Path,
        allow_git: bool,
        text: &str,
        private: bool,
        expected: Metadata,
    ) -> io::Result<StagedSave> {
        let encoded;
        let bytes = if matches!(self.encoding, Encoding::Utf8 | Encoding::Utf8Bom) {
            text.as_bytes()
        } else {
            encoded = self.encode(text)?;
            self.payload(&encoded)
        };
        with_save_options(
            self.encoding == Encoding::Utf8Bom,
            true,
            private,
            false,
            Some(&Some(expected)),
            |options| {
                StagedSave::prepare_bounded(path, root, allow_git, options, |out| {
                    out.write_all(bytes)
                })
            },
        )
    }
}
