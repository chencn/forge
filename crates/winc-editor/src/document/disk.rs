//! 文档与磁盘文件的同步：保存、另存为、磁盘文件被其他程序修改后的冲突与同步、按指定编码
//! 重新打开、恢复现场时尚未读取的文档，以及读文件和原子写入。

use super::*;

use winc_backend::fs::{Metadata, Stamp};
use winc_i18n::t;

use super::progress::ReadProgress;

mod append;
mod load;
mod save_job;
mod snapshot;
pub(super) use load::load;
pub use load::saved_text;
use load::{load_as, load_chosen, read_large, unicode_escapes};
pub(super) use save_job::write_atomic;
use save_job::write_rope;
pub use save_job::{HandedSave, SaveJob, Saved};

/// 把文档的内容写到给定路径的操作，由 [`Document::copy_job`] 创建。
pub type CopyJob = Box<dyn FnOnce(&Path) -> io::Result<()> + Send>;

/// [`Document::check_disk`] 的结果。
#[derive(Debug)]
pub enum DiskSync {
    /// 已经就地处理完。
    Done(DiskChange),
    /// 要读文件（只读末尾追加的部分，或者整个重读）：在后台 [`Reread::read`]，读好后交给
    /// [`Document::apply_reread`]。
    Reread(Reread),
}

/// 一次要在后台执行的读取：文件路径、编码、发出时文档的版本号，以及试读追加部分时使用的内容
/// 副本。
#[derive(Debug)]
pub struct Reread {
    path: PathBuf,
    allow_binary: bool,
    encoding: Encoding,
    /// 用户选的编码（见 `Document::chosen`）：有时按它解码。
    chosen: Option<Encoding>,
    revision: u64,
    mtime: Option<Stamp>,
    append: Option<append::Append>,
}

impl Reread {
    /// 读取文件，在后台线程上调用；文件只在末尾追加了内容时只读取追加的部分，否则整个重读。
    ///
    /// 耗时与文件大小成正比，发出读取时已备好追加部分的内容副本。
    pub fn read(self) -> DiskRead {
        let Reread {
            path,
            allow_binary,
            encoding,
            chosen,
            revision,
            mtime,
            append,
        } = self;
        let outcome = match append.and_then(|a| a.read(&path)) {
            Some(appended) => Outcome::Appended(appended),
            None => Outcome::Loaded(load_chosen(&path, chosen, allow_binary, encoding, None)),
        };
        DiskRead {
            path,
            revision,
            mtime,
            outcome,
        }
    }
}

/// 后台读好的文件内容，交给 [`Document::apply_reread`]。
pub struct DiskRead {
    path: PathBuf,
    revision: u64,
    mtime: Option<Stamp>,
    outcome: Outcome,
}

/// 按用户选择的编码重新读取文件的任务：在后台 [`EncodingReread::read`]，读好后交给
/// [`Document::finish_reopen_with_encoding`]。
#[derive(Debug)]
pub struct EncodingReread {
    path: PathBuf,
    encoding: Encoding,
    revision: u64,
}

impl EncodingReread {
    /// 读取文件并按指定编码解码（耗时与文件大小成正比，在后台线程上调用）。
    pub fn read(self) -> EncodingRead {
        EncodingRead {
            loaded: load_as(&self.path, self.encoding, None, |_| {}),
            path: self.path,
            encoding: self.encoding,
            revision: self.revision,
        }
    }
}

/// 按用户选择的编码读好的文件内容，见 [`EncodingReread`]。
pub struct EncodingRead {
    path: PathBuf,
    encoding: Encoding,
    revision: u64,
    loaded: Result<Loaded, OpenError>,
}

impl EncodingRead {
    /// 用户选择的编码。
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }
}

/// 「使用磁盘版本」要在后台执行的读取和比较，见 [`Document::begin_take_disk_version`]。
pub struct DiskTake {
    path: PathBuf,
    /// 发起时文档的编码：非 UTF-8 的文件按该编码重新解码。
    encoding: Encoding,
    /// 用户选的编码（见 `Document::chosen`）：有时按它解码。
    chosen: Option<Encoding>,
    /// 发起时文档的内容；可以逐行比较、按一次编辑换上新内容时为 `Some`。
    current: Option<Rope>,
    revision: u64,
}

impl DiskTake {
    /// 读取文件，可以逐行比较时算出改动（耗时与文件大小成正比，在后台线程上调用）。
    pub fn read(self) -> DiskTaken {
        let binary = self.encoding == Encoding::Binary;
        let loaded = load_chosen(&self.path, self.chosen, binary, self.encoding, None);
        let changes = match (&loaded, &self.current) {
            (Ok(fresh), Some(current))
                if !matches!(fresh.encoding, Encoding::Lossy | Encoding::Binary) =>
            {
                match &fresh.text {
                    Content::Rope(rope) => {
                        let (old, new) = (current.to_string(), rope.to_string());
                        Some(if old == new {
                            Vec::new()
                        } else {
                            diff::line_changes(&old, &new)
                        })
                    }
                    Content::Large(_) => None,
                }
            }
            _ => None,
        };
        DiskTaken {
            path: self.path,
            revision: self.revision,
            loaded,
            changes,
        }
    }
}

/// 后台读好的磁盘版本，交给 [`Document::finish_take_disk_version`]。
pub struct DiskTaken {
    path: PathBuf,
    revision: u64,
    loaded: Result<Loaded, OpenError>,
    /// 从发起时的内容到磁盘内容的逐行改动；无法逐行比较时为 `None`，整个重新读取。
    changes: Option<Vec<winc_core::Change>>,
}

/// 后台读好的一个文件，见 [`Document::read_any`]。
pub struct Opened {
    config: FileConfig,
    content: OpenedContent,
}

impl Opened {
    /// 返回后台读好的普通可编辑文本，供应用在打开标签前校验批量编辑。
    pub fn editable_rope(&self) -> Option<&Rope> {
        let OpenedContent::Text(Ok(loaded)) = &self.content else {
            return None;
        };
        if matches!(loaded.encoding, Encoding::Lossy | Encoding::Binary) {
            return None;
        }
        loaded.text.rope()
    }

    /// 返回文件能否作为文本或内置预览打开。
    pub fn can_open_in_editor(&self) -> bool {
        match &self.content {
            OpenedContent::Text(Ok(loaded)) => loaded.encoding != Encoding::Binary,
            OpenedContent::Text(Err(_)) | OpenedContent::Binary { .. } => false,
            _ => true,
        }
    }

    /// 文件是否已不存在（其他读取错误不算）。
    pub(crate) fn missing(&self) -> bool {
        matches!(
            &self.content,
            OpenedContent::Text(Err(OpenError::Io(error))) if winc_backend::fs::is_absent(error)
        )
    }

    /// 文件不存在、可以在该路径新建：路径中间的一段不是目录时建不出来，不算。
    pub(crate) fn creatable(&self) -> bool {
        let OpenedContent::Text(Err(OpenError::Io(error))) = &self.content else {
            return false;
        };
        error.kind() == io::ErrorKind::NotFound
    }
}

/// 打开时读到了什么。
enum OpenedContent {
    /// 图片：只有修改时间，解码另外做。
    Image(Option<Stamp>),
    /// xlsx 工作簿：只有修改时间，读取另外做。
    Workbook(Option<Stamp>),
    /// SQLite 数据库：只有修改时间，读取另外做。
    Sqlite(Option<Stamp>),
    /// docx 文字文档：只有修改时间，读取和转换另外做。
    Docx(Option<Stamp>),
    /// pptx 演示文稿：只有修改时间，读取和转换另外做。
    Pptx(Option<Stamp>),
    /// EPUB 电子书：只有修改时间，读取和转换另外做。
    Epub(Option<Stamp>),
    /// PDF：只有修改时间，读取和渲染另外做。
    Pdf(Option<Stamp>),
    /// 十六进制视图：打开的文件，字节按需读取。
    Hex(Box<crate::hex::HexView>),
    /// 二进制文件：记录大小和修改时间，外部换回文本或再次修改时可重新检测。
    Binary { size: u64, mtime: Option<Stamp> },
    /// 文本，或者打不开的原因。
    Text(Result<Loaded, OpenError>),
}

/// 后台读到了什么。
enum Outcome {
    /// 整个重读的内容。
    Loaded(Result<Loaded, OpenError>),
    /// 只读了末尾追加的部分。
    Appended(append::Appended),
}

impl DiskRead {
    /// 读的时候文档还和 `doc` 一样：版本、路径都没变，也没有未保存的修改。
    pub fn applies_to(&self, doc: &Document) -> bool {
        doc.revision == self.revision
            && doc.path.as_deref() == Some(self.path.as_path())
            && !doc.is_dirty()
    }
}

impl Document {
    /// 把文档写回磁盘文件，成功后标记为已保存并清除冲突标记。
    ///
    /// 先写同目录下的临时文件，成功后再改名替换目标文件，不会留下写了一半的文件。
    ///
    /// # Errors
    ///
    /// 文档没有路径或只读、文本含当前编码无法表示的字符、大文件的原文件在打开后被其他程序
    /// 修改，或写入失败时返回 `std::io::Error`。
    pub fn save(&mut self) -> io::Result<()> {
        self.save_with_privacy(false)
    }

    /// 保存用户配置；本机 Unix 上的目标以私有权限原子替换。
    ///
    /// # Errors
    ///
    /// 与普通保存相同；无法私有地替换目标时不写入。
    pub fn save_private(&mut self, to: Option<PathBuf>) -> io::Result<()> {
        match to {
            Some(path) => self.save_as_with_privacy(path, true),
            None => self.save_with_privacy(true),
        }
    }

    fn save_with_privacy(&mut self, private: bool) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                t!("editor-file-no-path"),
            ));
        };

        if let Some(reason) = self.unwritable_reason() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
        }

        // 符号链接写入其指向的文件，不替换链接本身。
        let target = winc_config::files::canonicalize(path).unwrap_or_else(|_| path.clone());
        let (written, remote) = self.write_content(&target, private)?;
        self.saved_content(written, remote);
        Ok(())
    }

    /// 按保留的编码和转义规则应用并保存一次编辑。`bounded` 指定工作区根目录及是否允许经过
    /// `.git`。`observe` 依次接收保存的字节（含 BOM），仅保存成功时结果有效。
    ///
    /// # Errors
    ///
    /// 文档只读、状态不适合保存、编码无法表示文字或写入失败时返回错误，编辑不会计入历史。
    #[allow(
        clippy::too_many_arguments,
        reason = "单次事务保存需要同时传入编辑、格式、版本及边界信息"
    )]
    pub fn save_transaction_with_format(
        &mut self,
        edit: Transaction,
        target_text: &str,
        private: bool,
        format: &SaveFormat,
        expected: Option<Metadata>,
        bounded: (&Path, bool),
        observe: impl FnMut(&[u8]),
    ) -> io::Result<()> {
        if let Some(reason) = self.readonly_reason() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, reason));
        }
        let (Some(path), Some(rope)) = (&self.path, self.text.rope()) else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        if self.in_provisional() || self.is_dirty() || self.in_conflict() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut next = rope.clone();
        edit.apply(&mut next);
        if next != target_text {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        let target = winc_config::files::canonicalize(path).unwrap_or_else(|_| path.clone());
        let (written, remote) = write_rope(
            &target,
            &next,
            format,
            private,
            Some(&expected),
            Some(bounded),
            observe,
        )?;
        if !edit.changes.is_empty() {
            self.history.seal();
            self.apply(edit);
            self.history.seal();
        }
        self.saved_content(written, remote);
        self.encoding = format.encoding;
        self.line_ending = format.line_ending;
        self.utf16_bom = format.utf16_bom;
        self.chosen = format.chosen;
        self.escape_origin = format.escape_origin.clone();
        Ok(())
    }

    /// 记录保存所用的编码、换行风格和各行转义写法。
    pub fn save_format(&self) -> SaveFormat {
        SaveFormat {
            encoding: self.encoding,
            line_ending: self.line_ending,
            utf16_bom: self.utf16_bom,
            chosen: self.chosen,
            escape_origin: self.escape_origin.clone(),
        }
    }

    fn saved_content(&mut self, written: Metadata, remote: Option<PathBuf>) {
        self.history.mark_saved();
        self.source = Some(loaded::Source::new(remote.map(Arc::from), &written));
        (self.disk_mtime, self.disk_len) = (written.modified, written.len);
        self.conflict = false;
        self.deleted_on_disk = false;
    }

    /// 把文档的内容按当前的编码写到 `path`，文档对应的路径与保存状态不变。
    /// `private` 为真时，Unix 上使用私有权限原子替换目标。
    ///
    /// # Errors
    ///
    /// 文本含当前编码无法表示的字符、大文件的原文件在打开后被其他程序修改，或写入失败时返回
    /// `std::io::Error`。
    pub fn write_copy(&self, path: &Path, private: bool) -> io::Result<()> {
        let target = winc_config::files::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.write_content(&target, private).map(drop)
    }

    /// 同 [`Document::write_copy`]，返回在后台线程上调用的写入操作。
    ///
    /// # Errors
    ///
    /// 大文件的原文件在打开后被其他程序修改，或复制文件句柄失败时返回 `std::io::Error`。
    pub fn copy_job(&self) -> io::Result<CopyJob> {
        Ok(match &self.text {
            Content::Rope(rope) => {
                let (rope, format) = (rope.clone(), self.save_format());
                Box::new(move |target| {
                    write_rope(target, &rope, &format, false, None, None, |_| {}).map(drop)
                })
            }
            Content::Large(large) if large.original_changed() => {
                return Err(io::Error::other(t!("editor-original-changed")));
            }
            Content::Large(large) => {
                let (text, encoding) = (large.try_clone()?, self.encoding);
                let utf16_bom = self.utf16_bom;
                let bom = encoding == Encoding::Utf8Bom;
                Box::new(move |target| {
                    write_atomic(target, bom, false, false, |out| {
                        text.write_as(out, encoding, utf16_bom)
                    })
                    .map(drop)
                })
            }
        })
    }

    /// 把文档的内容按当前的编码写到 `target`，先写临时文件再改名替换，返回写入后的文件信息。
    fn write_content(
        &self,
        target: &Path,
        private: bool,
    ) -> io::Result<(Metadata, Option<PathBuf>)> {
        let bom = self.encoding == Encoding::Utf8Bom;

        let written = match &self.text {
            Content::Rope(rope) => write_rope(
                target,
                rope,
                &self.save_format(),
                private,
                None,
                None,
                |_| {},
            )?,
            Content::Large(large) => {
                // 改动表中的片段引用原文件的字节范围；原文件被其他程序原地修改后，按这些范围
                // 写出的内容是错误的。
                if large.original_changed() {
                    return Err(io::Error::other(t!("editor-original-changed")));
                }

                // 片段引用原文件的字节范围，原地写入会在读取这些片段之前截断原文件。
                write_atomic(target, bom, false, private, |out| {
                    large.write_as(out, self.encoding, self.utf16_bom)
                })?
                // 继续引用被替换掉的原文件（打开着的句柄仍指向原来的内容），与新文件内容相同：
                // 重新打开要按文件大小重建行索引，同步保存在界面线程上执行（另存为、关闭前保存），
                // 不在这里做。原文件占的磁盘空间在文档关闭或重新载入时释放。
            }
        };
        Ok(written)
    }

    /// 另存为：换成新路径（语言按新文件名重新识别）并保存。
    ///
    /// 保存失败时文档仍对应原来的路径（语言、`.editorconfig` 也恢复），不会指向一个没有写成的文件。
    /// 保存成功后不再保留打开时选用的写法（[`Document::opened_path`]）。
    ///
    /// # Errors
    ///
    /// 与 [`Document::save`] 相同。
    pub fn save_as(&mut self, path: PathBuf) -> io::Result<()> {
        self.save_as_with_privacy(path, false)
    }

    fn save_as_with_privacy(&mut self, path: PathBuf, private: bool) -> io::Result<()> {
        let before = (
            self.path.clone(),
            self.highlighter.clone(),
            self.language_chosen,
            self.editorconfig.clone(),
        );
        self.set_path(path);
        let result = self.save_with_privacy(private);
        if result.is_err() {
            (
                self.path,
                self.highlighter,
                self.language_chosen,
                self.editorconfig,
            ) = before;
            let previous = self.path.clone();
            self.move_subscriptions(previous.as_deref());
            self.lookup_defaults();
            self.revision += 1;
            self.columns = None;
            self.plugin_changed();
        } else {
            self.opened_path = None;
        }
        result
    }

    /// 使未命名的文档对应磁盘上已有的文件 `path`，`found` 是该文件此刻的信息，文件不存在时为
    /// `None`，`config` 是适用于它的 `.editorconfig` 设置，自身不访问磁盘。文档的内容仍算
    /// 未保存，由随后的保存写入，写入前按 `found` 检查文件有没有变化。
    pub fn assign_path(&mut self, path: PathBuf, found: Option<&Metadata>, config: FileConfig) {
        self.set_path_with(path, config);
        self.opened_path = None;
        (self.disk_mtime, self.disk_len) = found.map_or((None, 0), |m| (m.modified, m.len));
    }

    /// 是否能不询问用户直接保存（自动保存）：磁盘文件自上次读写后没有被其他程序修改或删除，
    /// 且文件不是只读的。
    ///
    /// 磁盘文件已被修改即为冲突，需要用户决定保留哪一边；已被删除的文件不会自动写回
    /// （[`Document::deleted_on_disk`]），用户手动保存时由 [`Document::save`] 提示。
    pub fn can_save_quietly(&self) -> bool {
        if self.conflict || self.deleted_on_disk() {
            return false;
        }
        let Some(path) = &self.path else {
            return false;
        };
        winc_backend::fs::metadata(path).map_or(true, |metadata| {
            !metadata.readonly && !self.disk_differs(&metadata)
        })
    }

    /// 文件在最近一次读写时还在，现在磁盘上没有了（被其他程序删除、移动、重命名，或切换分支）。
    ///
    /// 这时自动保存不写（[`Document::can_save_quietly`]）：自动保存写回后，删掉的文件重新出现在
    /// 磁盘上，用户无从得知原因。用户自己按保存时仍然新建。从来没在磁盘上的（新建还没保存的、
    /// 另存为的目标）不算。
    pub fn deleted_on_disk(&self) -> bool {
        let Some(path) = &self.path else {
            return false;
        };
        self.disk_mtime.is_some()
            && winc_backend::fs::metadata(path).is_err_and(|e| match e.kind() {
                // 界面线程上不能查询远端的文件，以磁盘同步的记录为准。
                io::ErrorKind::WouldBlock => self.deleted_on_disk,
                _ => winc_backend::fs::is_absent(&e),
            })
    }

    /// 磁盘文件是否与最近一次读写时不同：修改时间或大小变了。
    ///
    /// 仅比较修改时间不足：有的文件系统时间只精确到 1～2 秒（FAT、exFAT、HFS+、一些网络文件
    /// 系统），保存后同一秒内别的程序再写一次，修改时间可能不变，大小通常会变。最近一次读写时
    /// 文件还不存在（`disk_mtime` 为 `None`）而现在有了，也算不同。
    fn disk_differs(&self, metadata: &Metadata) -> bool {
        metadata.modified != self.disk_mtime || metadata.len != self.disk_len
    }

    /// 磁盘文件是否已被其他程序修改，而文档也有未保存的修改，用户还没有决定保留哪一边。
    pub fn in_conflict(&self) -> bool {
        self.conflict
    }

    /// 是否在保存时会覆盖其他程序对磁盘文件所做的修改：已经标记为冲突，或者磁盘文件自上次读写后
    /// 又被修改了（文件监视还没来得及通知）。
    ///
    /// 后一种情况同时标记为冲突。
    ///
    /// 磁盘上已没有该文件、没有路径时返回 `false`：保存只会新建文件。
    pub fn check_overwrite(&mut self) -> bool {
        if self.conflict {
            return true;
        }
        let Some(path) = &self.path else {
            return false;
        };
        let Ok(metadata) = winc_backend::fs::metadata(path) else {
            return false;
        };
        if self.disk_differs(&metadata) {
            (self.disk_mtime, self.disk_len) = (metadata.modified, metadata.len);
            self.conflict = true;
        }
        self.conflict
    }

    /// 解决冲突：换成磁盘上的内容，放弃未保存的修改。
    ///
    /// 在调用的线程上读取和比较；界面线程上用 [`Document::begin_take_disk_version`]，交给后台。
    /// 返回值的含义见 [`Document::finish_take_disk_version`]。
    ///
    /// # Errors
    ///
    /// 读取失败时返回 [`OpenError`]，文档不变。
    pub fn take_disk_version(&mut self) -> Result<bool, OpenError> {
        let Some(take) = self.begin_take_disk_version() else {
            return Ok(false);
        };
        Ok(self.finish_take_disk_version(take.read())?.unwrap_or(false))
    }

    /// 准备「使用磁盘版本」：返回要在后台执行的读取和比较，自身不访问磁盘。
    ///
    /// 文档没有路径时返回 `None`。
    pub fn begin_take_disk_version(&self) -> Option<DiskTake> {
        let path = self.path.clone()?;
        let current = match &self.text {
            Content::Rope(rope) if self.text_editable() => Some(rope.clone()),
            _ => None,
        };
        Some(DiskTake {
            path,
            encoding: self.encoding,
            chosen: self.chosen,
            current,
            revision: self.revision,
        })
    }

    /// 换上后台读好的磁盘版本 `taken`，放弃未保存的修改。
    ///
    /// 换内容算一次修改，⌘Z 可以回到放弃之前的内容，返回 `Some(true)`；大文件、只读文档或内容有
    /// 无法解码的字节时整个重新读取，撤销记录清空并返回 `Some(false)`；读取期间文档被编辑过或换了
    /// 路径时不换，返回 `None`。
    ///
    /// # Errors
    ///
    /// 读取失败时返回 [`OpenError`]，文档不变。
    pub fn finish_take_disk_version(
        &mut self,
        taken: DiskTaken,
    ) -> Result<Option<bool>, OpenError> {
        if self.revision != taken.revision || self.path.as_deref() != Some(taken.path.as_path()) {
            return Ok(None);
        }
        let loaded = taken.loaded?;
        let Some(changes) = taken.changes.filter(|_| self.text_editable()) else {
            self.replace_content(loaded);
            return Ok(Some(false));
        };

        if !changes.is_empty() {
            let before = self.selection;
            let mapped = diff::map_positions(&changes, &[before.anchor, before.head]);
            let after = Selection {
                anchor: mapped[0],
                head: mapped[1],
            };
            // 预览中的 SVG 暂时只读，`apply` 会忽略修改：替换内容时临时解除。
            let readonly = std::mem::replace(&mut self.readonly, false);
            self.apply_unlocked(Transaction::new(changes, before, after, EditKind::Other));
            self.readonly = readonly;
            self.selection = after.clamped(self.text.end_pos());
        }
        self.encoding = loaded.encoding;
        self.utf16_bom = loaded.utf16_bom;
        self.source = loaded.source;
        self.escape_origin = loaded.origin;
        self.line_ending = loaded.line_ending;
        self.disk_mtime = loaded.mtime;
        self.disk_len = loaded.len;
        self.deleted_on_disk = false;
        self.history.mark_saved();
        self.conflict = false;
        self.deleted_on_disk = false;
        Ok(Some(true))
    }

    /// 解决冲突：保留未保存的修改，下次保存时覆盖磁盘上的内容（之后自动保存也仍然进行）。
    pub fn keep_mine(&mut self) {
        if let Some(path) = &self.path
            && let Ok(metadata) = winc_backend::fs::metadata(path)
        {
            (self.disk_mtime, self.disk_len) = (metadata.modified, metadata.len);
        }
        self.conflict = false;
    }

    /// 检查磁盘文件是否被其他程序修改；文档没有未保存的修改时直接重新加载。
    ///
    /// 整个重读就在调用的线程上读；界面线程上用 [`Document::check_disk`]，把重读交给后台。
    ///
    /// # Errors
    ///
    /// 重新加载时读取失败、内容变成二进制或超过大小上限时返回 [`OpenError`]。
    pub fn sync_with_disk(&mut self) -> Result<DiskChange, OpenError> {
        match self.check_disk() {
            DiskSync::Done(change) => Ok(change),
            DiskSync::Reread(reread) => self.apply_reread(reread.read()),
        }
    }

    /// 和 [`Document::sync_with_disk`] 一样检查磁盘文件，但不读文件内容：要读时返回
    /// [`DiskSync::Reread`]，调用方在后台 [`Reread::read`]，读好后交给
    /// [`Document::apply_reread`]。
    ///
    /// 其余情况（没变、冲突、图片、xlsx 工作簿、docx、PDF）只看文件的元数据，就地处理完。元数据在
    /// 文档对应的磁盘文件是否已被删除。
    pub fn is_deleted_on_disk(&self) -> bool {
        self.deleted_on_disk
    }

    /// 更新磁盘文件已删除状态，返回状态是否发生变化。
    ///
    /// 尚未在磁盘上存在过的新文件（`disk_mtime` 为 `None`）不标记为已删除。
    pub fn set_deleted_on_disk(&mut self, deleted: bool) -> bool {
        let deleted = deleted && self.disk_mtime.is_some();
        let changed = self.deleted_on_disk != deleted;
        self.deleted_on_disk = deleted;
        changed
    }

    /// 调用的线程上读；界面线程上在后台读好元数据，再调用 [`Document::check_disk_with`]。
    pub fn check_disk(&mut self) -> DiskSync {
        let Some(path) = self.path.as_deref() else {
            return DiskSync::Done(DiskChange::Unchanged);
        };
        match winc_backend::fs::metadata(path) {
            Ok(metadata) => self.check_disk_with(Some(&metadata)),
            Err(error) => {
                if winc_backend::fs::is_absent(&error) {
                    self.set_deleted_on_disk(true);
                }
                self.check_disk_with(None)
            }
        }
    }

    /// 和 [`Document::check_disk`] 一样，但用调用方读好的文件元数据 `metadata`（文件不存在或
    /// 无法访问时为 `None`），自身不访问磁盘。
    pub fn check_disk_with(&mut self, metadata: Option<&Metadata>) -> DiskSync {
        let Some(path) = self.path.clone() else {
            return DiskSync::Done(DiskChange::Unchanged);
        };
        if metadata.is_some() {
            self.deleted_on_disk = false;
        }

        // 十六进制视图被其他程序修改：读过的字节作废，下次读取时重新打开文件。
        if let Some(view) = &mut self.hex {
            let Some(metadata) = metadata.filter(|m| view.outdated(m)) else {
                return DiskSync::Done(DiskChange::Unchanged);
            };
            view.refresh(metadata);
            self.revision += 1;
            return DiskSync::Done(DiskChange::Reloaded);
        }

        // 图片、工作簿、docx、EPUB、PDF 被其他程序修改：重新读取。递增 `revision` 使正在进行的
        // 那次读取结果被丢弃（见 `set_picture`、`set_table`），工作簿随后按新版本重新读
        // （`table_to_load`），docx、EPUB、PDF 由界面按新版本重新转换、渲染。
        if matches!(
            self.unsupported,
            Some(
                Unsupported::Image
                    | Unsupported::Workbook
                    | Unsupported::Sqlite
                    | Unsupported::Docx
                    | Unsupported::Pptx
                    | Unsupported::Epub
                    | Unsupported::Pdf
            )
        ) {
            let mtime = metadata.and_then(|m| m.modified);
            if mtime.is_none() || mtime == self.disk_mtime {
                return DiskSync::Done(DiskChange::Unchanged);
            }
            self.disk_mtime = mtime;
            self.revision += 1;
            if self.unsupported == Some(Unsupported::Image) {
                self.picture = Some(PictureState::Loading);
            }
            return DiskSync::Done(DiskChange::Reloaded);
        }
        // 无法打开的文件（二进制除外）在用户点「重试」后才读取；尚未读取的文档在切换到对应标签时才读取。
        // 二进制文件仍跟踪磁盘修改，以便外部解密/替换回文本或更新大小时自动切换视图。
        if (self.unsupported.is_some() && !matches!(self.unsupported, Some(Unsupported::Binary(_))))
            || self.pending
        {
            return DiskSync::Done(DiskChange::Unchanged);
        }

        // 文件被删除或暂时无法访问时保留文档，不当作修改。
        let Some(metadata) = metadata else {
            return DiskSync::Done(DiskChange::Unchanged);
        };

        if !self.disk_differs(metadata) {
            return DiskSync::Done(DiskChange::Unchanged);
        }

        if self.is_dirty() {
            // 记录新的修改时间和大小，使同一次外部修改只提示一次。
            (self.disk_mtime, self.disk_len) = (metadata.modified, metadata.len);
            self.conflict = true;
            return DiskSync::Done(DiskChange::Conflict);
        }

        DiskSync::Reread(Reread {
            path,
            allow_binary: self.encoding == Encoding::Binary,
            encoding: self.encoding,
            chosen: self.chosen,
            revision: self.revision,
            mtime: metadata.modified,
            append: self.append_source(),
        })
    }

    /// 换上后台读好的内容 `reread`（见 [`Document::check_disk`]）：整个重读的返回
    /// [`DiskChange::Reloaded`]，只读末尾追加部分的接上后返回 [`DiskChange::Appended`]。
    ///
    /// 读取期间文档变了（编辑过、换了路径）时读好的内容不能用，返回 [`DiskChange::Unchanged`]。
    ///
    /// # Errors
    ///
    /// 重读失败（读取出错或超过大小上限）时返回 [`OpenError`]，文档不变。
    pub fn apply_reread(&mut self, reread: DiskRead) -> Result<DiskChange, OpenError> {
        if !reread.applies_to(self) {
            return Ok(DiskChange::Unchanged);
        }
        match reread.outcome {
            Outcome::Loaded(Ok(loaded)) => {
                // 透明加密驱动异步回写、备份程序或 `touch` 仅推进了磁盘 mtime 而解码后的文本、编码与
                // 换行风格完全未变时，只刷新磁盘记录，保留已有的撤销历史、折叠与编辑状态。
                let loaded_eol = if loaded.text.line_count() <= 1 {
                    self.editorconfig.end_of_line.unwrap_or(loaded.line_ending)
                } else {
                    loaded.line_ending
                };
                if self.unsupported.is_none()
                    && self.encoding == loaded.encoding
                    && self.utf16_bom == loaded.utf16_bom
                    && self.line_ending == loaded_eol
                    && self.escape_origin == loaded.origin
                    && matches!((&self.text, &loaded.text), (Content::Rope(a), Content::Rope(b)) if a == b)
                {
                    self.source = loaded.source;
                    self.disk_mtime = loaded.mtime;
                    self.disk_len = loaded.len;
                    self.deleted_on_disk = false;
                    self.conflict = false;
                    return Ok(DiskChange::Unchanged);
                }
                self.unsupported = None;
                self.replace_content(loaded);
                Ok(DiskChange::Reloaded)
            }
            Outcome::Loaded(Err(OpenError::Binary(size))) => {
                self.become_unsupported(Unsupported::Binary(size), size, reread.mtime);
                Ok(DiskChange::Reloaded)
            }
            Outcome::Loaded(Err(OpenError::TooLarge(size))) => {
                self.become_unsupported(Unsupported::TooLarge(size), size, reread.mtime);
                Ok(DiskChange::Reloaded)
            }
            Outcome::Loaded(Err(error)) => Err(error),
            Outcome::Appended(appended) => {
                self.apply_append(appended);
                Ok(DiskChange::Appended)
            }
        }
    }

    /// 转为只读的不可编辑视图（文件被外部替换为二进制内容，或体积超过上限时）。
    fn become_unsupported(&mut self, unsupported: Unsupported, size: u64, mtime: Option<Stamp>) {
        if self.previewing() {
            self.set_preview_mode(PreviewMode::Source);
        }
        self.unsupported = Some(unsupported);
        self.readonly = true;
        self.encoding = Encoding::Utf8;
        self.chosen = None;
        self.escape_origin = None;
        self.disk_mtime = mtime;
        self.disk_len = size;
        self.deleted_on_disk = false;
        self.conflict = false;
        self.replace_text(Content::Rope(Rope::new()), LineEnding::default());
        self.history.clear();
        self.forget_replaced();
        self.selection = Selection::point(0);
        self.goal_cell = None;
        self.after_change(0);
    }

    /// 换成新读入的内容 `loaded`：清空撤销历史，光标尽量保持在原来的行和列。
    fn replace_content(&mut self, loaded: Loaded) {
        let (line, col) = self.text.pos_to_line_col(self.selection.head);
        self.set_content(loaded);
        self.history.clear();
        self.forget_replaced();
        self.selection = Selection::point(self.text.line_col_to_pos(line, col));
        self.goal_cell = None;
        self.after_change(0);
    }

    /// 按 `encoding` 重新读取磁盘文件（丢弃未保存的修改），光标尽量保持在原来的行和列。
    ///
    /// 存在无法解码的字节时文档转为只读：坏字节显示为 U+FFFD，保存会改写原文件。在调用的线程上
    /// 读取；界面线程上用 [`Document::begin_reopen_with_encoding`]，把读取交给后台。
    ///
    /// # Errors
    ///
    /// 文档没有路径、大文件不支持所选编码，或读取失败时返回原因（显示给用户的文字）。
    pub fn reopen_with_encoding(&mut self, encoding: Encoding) -> Result<(), String> {
        let read = self.begin_reopen_with_encoding(encoding)?.read();
        self.finish_reopen_with_encoding(read).map(|_| ())
    }

    /// 准备按 `encoding` 重新读取磁盘文件，返回要在后台执行的读取任务，本方法自身不访问磁盘。
    ///
    /// # Errors
    ///
    /// 文档没有路径或大文件不支持所选编码时返回原因（显示给用户的文字）。
    pub fn begin_reopen_with_encoding(&self, encoding: Encoding) -> Result<EncodingReread, String> {
        let Some(path) = &self.path else {
            return Err(t!("editor-file-no-path").to_owned());
        };
        if self.is_large() && !charset::large_reopen_encoding(encoding) {
            return Err(t!("editor-large-no-unicode-escapes").to_owned());
        }
        Ok(EncodingReread {
            path: path.clone(),
            encoding,
            revision: self.revision,
        })
    }

    /// 换上按用户选择的编码读好的内容 `read`（丢弃未保存的修改），返回是否换上。
    ///
    /// 读取期间文档被编辑过或换了路径时不换，返回 `Ok(false)`。
    ///
    /// # Errors
    ///
    /// 读取失败时返回原因（显示给用户的文字），文档不变。
    pub fn finish_reopen_with_encoding(&mut self, read: EncodingRead) -> Result<bool, String> {
        if self.revision != read.revision || self.path.as_deref() != Some(read.path.as_path()) {
            return Ok(false);
        }
        let loaded = read.loaded.map_err(|e| e.to_string())?;
        self.replace_content(loaded);
        self.chosen = Some(read.encoding);
        Ok(true)
    }

    /// 设置之后保存使用的编码 `encoding`，返回是否设置成功；保存由调用方随后执行。
    ///
    /// 不能按该编码保存（[`Document::can_save_with`]）时不设置，返回 `false`。
    pub fn set_save_encoding(&mut self, encoding: Encoding) -> bool {
        if !self.can_save_with(encoding) {
            return false;
        }
        // 菜单中的 Unicode 转义只有一项：已按转义保存的沿用原来的写法，ISO-8859-1 的文件仍按它存。
        let encoding = match (encoding, self.encoding) {
            (Encoding::UnicodeEscapes { .. }, current @ Encoding::UnicodeEscapes { .. }) => current,
            (Encoding::UnicodeEscapes { lowercase, .. }, Encoding::Legacy(codec))
                if codec == encoding_rs::WINDOWS_1252 =>
            {
                Encoding::UnicodeEscapes {
                    lowercase,
                    latin1: true,
                }
            }
            _ => encoding,
        };
        if matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be) {
            if self.encoding != encoding {
                self.utf16_bom = true;
            }
        } else {
            self.utf16_bom = false;
        }
        self.encoding = encoding;
        self.chosen = self.chosen.map(|_| encoding);
        true
    }

    /// 能否改用 `encoding` 保存。
    ///
    /// 文档只读或该编码不支持写入时不能；大文件还不能用 Unicode 转义（见
    /// [`charset::large_reopen_encoding`]）。
    pub fn can_save_with(&self, encoding: Encoding) -> bool {
        !self.readonly
            && encoding.writable()
            && (!self.is_large() || charset::large_reopen_encoding(encoding))
    }

    /// 文件在磁盘上被重命名或移动（例如在文件树中重命名）后更新路径。
    ///
    /// 按新文件名重新识别语言，内容、撤销记录和修改状态保持不变。
    pub fn moved_to(&mut self, path: PathBuf) {
        if let Some(old) = self.path.as_deref()
            && let Some(source) = &mut self.source
        {
            source.moved(old, &path);
        }
        self.set_path(path);
    }

    /// 创建尚未读取的文档：只记录路径，文本为空，文档只读，不检查磁盘。
    ///
    /// 恢复现场时当前标签以外的文档先按本方法占位，切换到该标签时再读取
    /// （[`crate::Editor::load`]），几十个标签的启动不必逐个读文件。占位的文档不会被保存、不随
    /// 磁盘同步，也不备份。
    pub fn pending(id: DocumentId, path: PathBuf) -> Self {
        let mut document = Document::empty(id);
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            document.set_language(name);
        }
        document.path = Some(path);
        document.readonly = true;
        document.pending = true;
        document
    }

    /// 是否是尚未读取的文档（见 [`Document::pending`]）。
    ///
    /// 这样的文档文本为空，不代表文件的内容：要文件内容时读磁盘，或先 [`crate::Editor::load`]。
    pub fn is_pending(&self) -> bool {
        self.pending
    }

    /// 创建尚未读取的文档（见 [`Document::pending`]），读取时把二进制内容也按文本读入，只读。
    pub(crate) fn pending_as_text(id: DocumentId, path: PathBuf) -> Self {
        let mut document = Self::pending(id, path);
        document.pending_as_text = true;
        document
    }

    /// 创建尚未读取的文档（见 [`Document::pending`]），读取时打开成十六进制视图。
    pub(crate) fn pending_hex(id: DocumentId, path: PathBuf) -> Self {
        let mut document = Self::pending(id, path);
        document.pending_hex = true;
        document
    }

    /// 尚未读取的文档读取时是否打开成十六进制视图（见 [`Document::pending_hex`]）。
    pub(crate) fn reads_as_hex(&self) -> bool {
        self.pending_hex
    }

    /// 尚未读取的文档读取时文件不存在则成为新文件（见 [`Document::new_file`]）。
    pub(crate) fn read_as_new(&mut self) {
        self.pending_new = true;
    }

    /// 尚未读取的文档读取时文件不存在是否成为新文件（见 [`Document::read_as_new`]）。
    pub(crate) fn reads_as_new(&self) -> bool {
        self.pending_new
    }

    /// 用后台读到文件不存在的 `opened` 建一个对应 `path` 的空文档：新文件，保存时才写入磁盘。
    ///
    /// 语言按文件名识别，`.editorconfig` 取自 `opened`，自身不访问磁盘。
    pub(crate) fn new_file(id: DocumentId, path: PathBuf, opened: Opened) -> Self {
        let mut document = Document::empty(id);
        document.set_path_with(path, opened.config);
        if let Some(eol) = document.editorconfig.end_of_line {
            document.line_ending = eol;
        }
        document
    }

    /// 是否是还没写入过磁盘的新文件：有路径、显示的是文本，但从未读写过磁盘上的文件。
    pub fn is_new_file(&self) -> bool {
        self.path.is_some() && self.disk_mtime.is_none() && self.holds_file_text()
    }

    /// 文本是否就是文件的内容：已经读取，不是十六进制视图，也不是打不开的文件的占位标签。
    pub fn holds_file_text(&self) -> bool {
        !self.pending && self.hex.is_none() && self.unsupported.is_none()
    }

    /// 用户通过「通过编码重新打开」选的编码（见 `Document::chosen`），没有选时为 `None`：
    /// 尚未读取的文档读取时，以及之后从磁盘重新读取时，按该编码解码。
    pub fn chosen_encoding(&self) -> Option<Encoding> {
        self.chosen
    }

    /// 恢复现场时记下用户选过的编码 `encoding`，自身不读取：尚未读取的文档读取时按该编码解码，
    /// 已有内容的文档（取自备份）之后从磁盘重新读取时按该编码解码。
    pub fn restore_chosen_encoding(&mut self, encoding: Encoding) {
        self.chosen = Some(encoding);
    }

    /// 读好以后按 `encoding` 解码时记下它，之后从磁盘重新读取仍按它解码。
    pub(crate) fn keep_chosen(&mut self, encoding: Option<Encoding>) {
        self.chosen = encoding.or(self.chosen);
    }

    /// 尚未读取的文档在读取时是否把二进制内容也按文本读入（见 [`Document::pending_as_text`]）。
    pub(crate) fn reads_as_text(&self) -> bool {
        self.pending_as_text
    }

    /// 设置文档对应的路径 `path`，按新文件名重新识别语言，并从磁盘读取适用的 `.editorconfig`。
    /// 界面线程上不能读远端的配置，沿用原有的。
    pub(super) fn set_path(&mut self, path: PathBuf) {
        if let Some(config) = editorconfig::lookup_ready(&path) {
            self.editorconfig = config;
        }
        self.set_file_path(path);
    }

    /// 和 [`Document::set_path`] 一样，但用已经读好的 `.editorconfig` 设置 `config`，不访问磁盘。
    fn set_path_with(&mut self, path: PathBuf, config: FileConfig) {
        self.editorconfig = config;
        self.set_file_path(path);
    }

    /// 记录路径并按文件名和已有的首行内容识别语言。
    pub(super) fn set_file_path(&mut self, path: PathBuf) {
        if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
            self.set_language(name);
        }
        if self.path.as_ref() != Some(&path) {
            self.clear_plugin_diagnostics();
            self.move_subscriptions(Some(&path));
            self.path = Some(path);
            self.plugin_changed();
        }
    }

    /// 打开文件：图片作为预览打开，其余文件作为文本打开。
    ///
    /// 图片的解码由界面交给后台线程，见 [`PictureState::Loading`]。无法打开的文件也返回文档，
    /// 由 `unsupported` 字段说明原因。就在调用的线程上读；界面线程上在后台
    /// [`Document::read_any`]，再 [`Document::from_opened`]。
    pub fn open_any(id: DocumentId, path: PathBuf) -> Self {
        let opened = Document::read_any(&path);
        Document::from_opened(id, path, opened)
    }

    /// 读文件 `path`，供 [`Document::from_opened`] 建文档（耗时和文件大小成正比，在后台线程上
    /// 调用）：图片、xlsx 工作簿、docx 和 PDF 只读修改时间（解码、读取另由界面交给后台），其余按
    /// 文本读；同时读适用的 `.editorconfig`。
    pub fn read_any(path: &Path) -> Opened {
        Self::read(path, false, None, None)
    }

    /// 按上次写入时的编码重新读取，避免自动识别改变转义或无 BOM 文件的含义。
    /// 可编辑的小文件在解码前将同一次读取的完整字节交给 `observe`。
    pub fn read_with_encoding(
        path: &Path,
        encoding: Encoding,
        observe: impl FnOnce(&[u8]),
    ) -> Opened {
        Opened {
            config: editorconfig::lookup(path),
            content: snapshot::content(
                path,
                false,
                || None,
                || load_as(path, encoding, None, observe),
            ),
        }
    }

    /// 打开文件 `path` 的十六进制视图（会访问磁盘，在后台线程上调用）。
    pub(crate) fn read_hex(path: &Path) -> Opened {
        Opened {
            config: FileConfig::default(),
            content: OpenedContent::Hex(Box::new(crate::hex::HexView::open(path))),
        }
    }

    /// 与 [`Document::read_any`] 相同；`as_text` 为 `true` 时图片和二进制文件也按文本读入
    /// （「以文本方式打开」），`encoding` 是用户选的编码时按 [`load_chosen`] 读，读过的字节计入
    /// `progress`。
    pub(crate) fn read(
        path: &Path,
        as_text: bool,
        encoding: Option<Encoding>,
        progress: Option<&ReadProgress>,
    ) -> Opened {
        let mtime = || {
            winc_backend::fs::metadata(path)
                .ok()
                .and_then(|m| m.modified)
        };
        let content = || match snapshot::content(path, as_text, mtime, || {
            load_chosen(path, encoding, as_text, Encoding::Utf8, progress)
        }) {
            OpenedContent::Text(Err(OpenError::Binary(size))) => OpenedContent::Binary {
                size,
                mtime: mtime(),
            },
            content => content,
        };
        // 远端的文件：内容和 `.editorconfig` 各要一次往返，互不依赖，同时进行。
        let remote = winc_backend::is_remote(path);
        let lookup = || editorconfig::lookup(path);
        let (config, content) = crate::background::both(remote, lookup, content);
        Opened { config, content }
    }

    /// 用后台读好的 `opened`（[`Document::read_any`]）建文档，自身不访问磁盘；结果和
    /// [`Document::open_any`] 相同。
    pub fn from_opened(id: DocumentId, path: PathBuf, opened: Opened) -> Self {
        let mut document = Document::empty(id);
        document.editorconfig = opened.config;
        match opened.content {
            OpenedContent::Image(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Image);
                document.picture = Some(PictureState::Loading);
                document.disk_mtime = mtime;
            }
            OpenedContent::Workbook(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Workbook);
                document.table = Some(TableView::loading(document.revision));
                document.disk_mtime = mtime;
            }
            OpenedContent::Sqlite(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Sqlite);
                document.table = Some(TableView::loading(document.revision));
                document.disk_mtime = mtime;
            }
            OpenedContent::Docx(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Docx);
                document.disk_mtime = mtime;
            }
            OpenedContent::Pptx(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Pptx);
                document.disk_mtime = mtime;
            }
            OpenedContent::Epub(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Epub);
                document.disk_mtime = mtime;
            }
            OpenedContent::Pdf(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Pdf);
                document.disk_mtime = mtime;
            }
            OpenedContent::Hex(view) => {
                document.readonly = true;
                document.hex = Some(view);
            }
            OpenedContent::Binary { size, mtime } => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Binary(size));
                document.disk_mtime = mtime;
                document.disk_len = size;
            }
            OpenedContent::Text(Ok(loaded)) => document.set_content(loaded),
            OpenedContent::Text(Err(e)) => {
                document.readonly = true;
                document.unsupported = Some(e.into());
            }
        }
        document.set_file_path(path);
        document
    }

    /// 换上读好的内容 `loaded`：按编码决定是否只读，更新编码、换行风格、修改时间和缩进检测。
    pub(super) fn set_content(&mut self, loaded: Loaded) {
        let overlong = matches!(&loaded.text, Content::Large(large) if large.has_overlong_lines());
        self.readonly = matches!(loaded.encoding, Encoding::Lossy | Encoding::Binary) || overlong;
        // 正在预览时与进入预览时一样（见 `Document::set_preview_mode`）：Markdown 的预览可以直接
        // 编辑，不改只读状态，其余预览仍保持只读。种类只按语言判断，不受换入前后的文本是否为
        // 大文件影响。切回源代码时恢复为新读取内容对应的 `readonly`。
        if self.previewing() {
            self.readonly_before_preview = self.readonly;
            let kind = PreviewKind::of(self.highlighter.language());
            self.readonly |= kind != Some(PreviewKind::Markdown);
        }
        self.replace_text(loaded.text, loaded.line_ending);
        self.encoding = loaded.encoding;
        self.utf16_bom = loaded.utf16_bom;
        self.source = loaded.source;
        self.escape_origin = loaded.origin;
        self.disk_mtime = loaded.mtime;
        self.disk_len = loaded.len;
        self.deleted_on_disk = false;
        self.conflict = false;
    }

    /// 把文本整体换成 `text`，换行风格记为 `line_ending`，并重置依赖原文位置的状态。
    ///
    /// 不改动撤销记录、当前窗格的选区、编码和磁盘信息，由调用方处理。
    pub(crate) fn replace_text(&mut self, text: Content, line_ending: LineEnding) {
        self.parked.replace_text(&self.text, &text);
        self.text = text;
        self.reset_run_text();
        self.reset_lsp_text();
        self.whole.forget();
        self.clear_folds();
        self.line_ending = line_ending;
        self.detected_indent = indent::detect(&self.text);
        // 尚不含换行符的文本（例如新建的空文件）使用 `.editorconfig` 指定的换行风格。
        if let Some(eol) = self.editorconfig.end_of_line
            && self.text.line_count() <= 1
        {
            self.line_ending = eol;
        }
    }
}

pub(crate) fn unencodable(c: char, encoding: Encoding) -> io::Error {
    io::Error::other(t!(
        "editor-encoding-unencodable",
        char = c.to_string(),
        encoding = charset::label(encoding)
    ))
}
