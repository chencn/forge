//! 后台保存，以及后台和同步保存共用的磁盘写入。大文件写出与远端操作在后台完成。
//!
//! 大文件：发起时复制片段表（[`LargeText::try_clone`]，与原文件共用，不复制内容），后台按这份
//! 片段表写出并替换原文件，界面线程上可以继续编辑。写完时期间没有再改就改为引用刚写好的文件；
//! 期间又改过则继续引用原文件（已被改名替换，打开着的文件句柄仍指向原来的内容）。
//!
//! 远端主机上的普通文档：发起时复制文本（与文档共用，不复制内容），后台先确认远端的文件自上次
//! 读写后没有被其他程序修改，再写出。界面线程上不能等待远端的应答，这项检查因此放在这里。

use super::*;

use winc_backend::fs::{SaveError, SaveOptions};
use winc_i18n::t;

/// 一次要在后台做的保存，由 [`Document::begin_save`] 创建。
pub struct SaveJob {
    /// 发起时文档的路径。
    path: PathBuf,
    /// 写给哪个文件：路径是符号链接时取链接指向的文件。
    target: PathBuf,
    /// 发起时的内容。
    text: Snapshot,
    /// 发起时的撤销版本，即 [`winc_core::History::seal`] 的返回值。
    version: u64,
    /// 发起时的文档版本号（`revision`）。
    revision: u64,
    private: bool,
}

/// 发起保存时的内容。
enum Snapshot {
    /// 大文件的片段表副本和写出编码。
    Large {
        text: Box<LargeText>,
        encoding: Encoding,
    },
    /// 普通文档的文本、编码，以及上次读写时文件的修改时间和大小。
    Rope {
        rope: Rope,
        encoding: Encoding,
        known: (Option<Stamp>, u64),
        /// 按 Unicode 转义保存时各行原来的写法。
        origin: Option<std::sync::Arc<super::charset::EscapeOrigin>>,
    },
}

/// 后台保存的结果，交给 [`Document::finish_save`]。
pub struct Saved {
    path: PathBuf,
    version: u64,
    revision: u64,
    result: io::Result<Written>,
    /// 文件已被其他程序修改而没有写入时，文件当前的修改时间和大小。
    changed: Option<(Option<Stamp>, u64)>,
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
                mtime: metadata.modified,
                len: metadata.len,
            })
        });
        Saved {
            path: self.path,
            version: self.version,
            revision: self.revision,
            result,
            changed: None,
        }
    }
}

/// 写好的文件。
struct Written {
    /// 重新打开的刚写好的文件；打不开时为 `None`，继续引用原来的原文件。
    fresh: Option<LargeText>,
    mtime: Option<Stamp>,
    len: u64,
}

impl SaveJob {
    /// 在本机 Unix 上使用私有权限原子替换目标。
    pub fn require_private_permissions(&mut self) {
        self.private = true;
    }

    /// 写出并改名替换原文件（在后台线程上调用）。大文件随后打开写好的文件并建好行索引，耗时
    /// 和文件大小成正比。
    pub fn run(self) -> Saved {
        let mut changed = None;
        let result = match &self.text {
            // 片段引用原文件的字节范围，不用原地写入（会先截断原文件）。
            Snapshot::Large { text, encoding } => write_atomic(
                &self.target,
                *encoding == Encoding::Utf8Bom,
                false,
                self.private,
                |out| text.write_as(out, *encoding),
            )
            .map(|written| Written {
                fresh: winc_backend::fs::open(&self.target, 0)
                    .and_then(|opened| read_large(&self.target, opened, Some(*encoding), None))
                    .inspect_err(|e| {
                        eprintln!(
                            "winc: 无法为保存后的文件 {} 重建索引（{e}）",
                            self.target.display()
                        )
                    })
                    .ok()
                    .and_then(|(text, found)| (found == *encoding).then_some(text)),
                mtime: written.modified,
                len: written.len,
            }),
            Snapshot::Rope {
                rope,
                encoding,
                known,
                origin,
            } => {
                let found = winc_backend::fs::metadata(&self.target).ok();
                let found = found.map(|metadata| (metadata.modified, metadata.len));
                if found.is_some_and(|found| found != *known) {
                    changed = found;
                    Err(io::Error::other(t!("editor-original-changed")))
                } else {
                    let origin = origin.as_deref();
                    write_rope(&self.target, rope, *encoding, origin, self.private).map(|written| {
                        Written {
                            fresh: None,
                            mtime: written.modified,
                            len: written.len,
                        }
                    })
                }
            }
        };
        Saved {
            path: self.path,
            version: self.version,
            revision: self.revision,
            result,
            changed,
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
                encoding: self.encoding,
                known: (self.disk_mtime, self.disk_len),
                origin: self.escape_origin.clone(),
            },
            Content::Large(large) if large.original_changed() => {
                return Err(io::Error::other(t!("editor-original-changed")));
            }
            Content::Large(large) => Snapshot::Large {
                text: Box::new(large.try_clone()?),
                encoding: self.encoding,
            },
        };
        Ok(Some(SaveJob {
            path: path.clone(),
            target: winc_config::files::canonicalize(path).unwrap_or_else(|_| path.clone()),
            text,
            version: self.history.seal(),
            revision: self.revision,
            private: false,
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
        self.disk_mtime = written.mtime;
        self.disk_len = written.len;
        self.conflict = false;
        self.deleted_on_disk = false;
        Ok(())
    }
}

/// 把 `write` 写出的内容原子地保存到 `path`，返回写入后的文件信息，见 [`winc_backend::fs::save`]。
///
/// `bom` 为 `true` 时先写入 UTF-8 BOM；`in_memory` 为 `true` 时写出的内容全部在内存中，改名替换
/// 不可行或会改变文件属性的情况改为原地写入。WSL 发行版中的文件经 Windows 改名替换会丢失 Linux
/// 权限和属主：内存中的内容原地写入，大文件由发行版把权限复制到临时文件。
///
/// # Errors
///
/// 目标文件只读、改名替换会改变文件身份，或写入失败时返回 `std::io::Error`。
pub(in crate::document) fn write_atomic(
    path: &Path,
    bom: bool,
    in_memory: bool,
    private: bool,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<Metadata> {
    let in_distro = crate::wsl::locate_here(path).is_some();
    let keep_identity = |target: &Path, temp: &Path| crate::wsl::keep_identity(target, temp);
    let options = SaveOptions {
        bom,
        in_memory,
        private,
        prefer_in_place: in_distro,
        before_replace: in_distro.then_some(&keep_identity),
    };
    match winc_backend::fs::save(path, &options, write) {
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

/// 把 `rope` 按编码 `encoding` 写到 `target`，先写临时文件再改名替换，返回写入后的文件信息。
///
/// 非 UTF-8 编码（GBK、UTF-16 等）按原编码写回；遇到该编码无法表示的字符时不写入，并在错误
/// 信息中指出该字符。
///
/// 按 Unicode 转义保存时未修改的行按 `origin` 中原来的写法写回。
pub(super) fn write_rope(
    target: &Path,
    rope: &Rope,
    encoding: Encoding,
    origin: Option<&charset::EscapeOrigin>,
    private: bool,
) -> io::Result<Metadata> {
    if matches!(encoding, Encoding::Utf8 | Encoding::Utf8Bom) {
        return write_atomic(
            target,
            encoding == Encoding::Utf8Bom,
            true,
            private,
            |out| {
                rope.chunks()
                    .try_for_each(|chunk| out.write_all(chunk.as_bytes()))
            },
        );
    }
    let bytes = charset::encode_with(&rope.to_string(), encoding, origin)
        .map_err(|c| unencodable(c, encoding))?;
    write_atomic(target, false, true, private, |out| out.write_all(&bytes))
}
