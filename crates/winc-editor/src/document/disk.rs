//! 文档与磁盘文件的同步：保存、另存为、磁盘文件被其他程序修改后的冲突与同步、按指定编码
//! 重新打开、恢复现场时尚未读取的文档，以及读文件和原子写入。

use super::*;

use winc_backend::fs::{Metadata, Stamp};
use winc_i18n::t;

use super::progress::{Counted, ReadProgress};

mod append;
mod save_job;
pub(super) use save_job::write_atomic;
use save_job::write_rope;
pub use save_job::{HandedSave, SaveJob, Saved};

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
            append,
        } = self;
        let outcome = match append.and_then(|a| a.read(&path)) {
            Some(appended) => Outcome::Appended(appended),
            None => Outcome::Loaded(load_chosen(&path, chosen, allow_binary, encoding, None)),
        };
        DiskRead {
            path,
            revision,
            outcome,
        }
    }
}

/// 后台读好的文件内容，交给 [`Document::apply_reread`]。
pub struct DiskRead {
    path: PathBuf,
    revision: u64,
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
            loaded: load_as(&self.path, self.encoding, None),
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
            OpenedContent::Text(Err(_)) => false,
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
    /// docx 文字文档：只有修改时间，读取和转换另外做。
    Docx(Option<Stamp>),
    /// EPUB 电子书：只有修改时间，读取和转换另外做。
    Epub(Option<Stamp>),
    /// PDF：只有修改时间，读取和渲染另外做。
    Pdf(Option<Stamp>),
    /// 十六进制视图：打开的文件，字节按需读取。
    Hex(Box<crate::hex::HexView>),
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
        let written = self.write_content(&target, private)?;
        self.history.mark_saved();
        (self.disk_mtime, self.disk_len) = (written.modified, written.len);
        self.conflict = false;
        self.deleted_on_disk = false;
        Ok(())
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

    /// 把文档的内容按当前的编码写到 `target`，先写临时文件再改名替换，返回写入后的文件信息。
    fn write_content(&self, target: &Path, private: bool) -> io::Result<Metadata> {
        let bom = self.encoding == Encoding::Utf8Bom;

        let written = match &self.text {
            Content::Rope(rope) => write_rope(
                target,
                rope,
                self.encoding,
                self.escape_origin.as_deref(),
                private,
            )?,
            Content::Large(large) => {
                // 改动表中的片段引用原文件的字节范围；原文件被其他程序原地修改后，按这些范围
                // 写出的内容是错误的。
                if large.original_changed() {
                    return Err(io::Error::other(t!("editor-original-changed")));
                }

                // 片段引用原文件的字节范围，原地写入会在读取这些片段之前截断原文件。
                write_atomic(target, bom, false, private, |out| {
                    large.write_as(out, self.encoding)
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
            self.lookup_defaults();
            self.revision += 1;
            self.columns = None;
        } else {
            self.opened_path = None;
        }
        result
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
        winc_backend::fs::metadata(path).map_or_else(
            |_| crate::wsl::reachable(path),
            |metadata| !metadata.readonly && !self.disk_differs(&metadata),
        )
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
            && winc_backend::fs::metadata(path).is_err_and(|e| winc_backend::fs::is_absent(&e))
            && crate::wsl::reachable(path)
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

    /// 读出磁盘上的当前内容（按文档的编码解码，换行统一为 `\n`），用于和未保存的内容比较。
    ///
    /// # Errors
    ///
    /// 没有路径、读取失败、文件变成二进制、超过大小上限，或是按需读取的大文件时返回 [`OpenError`]。
    pub fn disk_text(&self) -> Result<String, OpenError> {
        let path = self
            .path
            .as_deref()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("editor-file-no-path")))?;
        saved_text(path, self.encoding)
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
                if winc_backend::fs::is_absent(&error) && crate::wsl::reachable(path) {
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
                    | Unsupported::Docx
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
        // 无法打开的文件在用户点「重试」后才读取；尚未读取的文档在切换到对应标签时才读取。
        if self.unsupported.is_some() || self.pending {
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
    /// 重读失败（读取出错、内容变成二进制或超过大小上限）时返回 [`OpenError`]，文档不变。
    pub fn apply_reread(&mut self, reread: DiskRead) -> Result<DiskChange, OpenError> {
        if !reread.applies_to(self) {
            return Ok(DiskChange::Unchanged);
        }
        match reread.outcome {
            Outcome::Loaded(loaded) => {
                self.replace_content(loaded?);
                Ok(DiskChange::Reloaded)
            }
            Outcome::Appended(appended) => {
                self.apply_append(appended);
                Ok(DiskChange::Appended)
            }
        }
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
    pub(super) fn set_path(&mut self, path: PathBuf) {
        let config = editorconfig::lookup(&path);
        self.set_path_with(path, config);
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
            self.path = Some(path);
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
        let content = || {
            if !as_text && winc_preview::image::is_image(path) {
                OpenedContent::Image(mtime())
            } else if !as_text && winc_preview::table::is_workbook(path) {
                OpenedContent::Workbook(mtime())
            } else if !as_text && winc_preview::docx::is_docx(path) {
                OpenedContent::Docx(mtime())
            } else if !as_text && winc_preview::epub::is_epub(path) {
                OpenedContent::Epub(mtime())
            } else if !as_text && winc_preview::pdf::is_pdf(path) {
                OpenedContent::Pdf(mtime())
            } else {
                let loaded = load_chosen(path, encoding, as_text, Encoding::Utf8, progress);
                OpenedContent::Text(loaded)
            }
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
            OpenedContent::Docx(mtime) => {
                document.readonly = true;
                document.unsupported = Some(Unsupported::Docx);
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
        self.escape_origin = loaded.origin;
        self.disk_mtime = loaded.mtime;
        self.disk_len = loaded.len;
        self.deleted_on_disk = false;
        self.conflict = false;
    }

    /// 把文本整体换成 `text`，换行风格记为 `line_ending`，并重置依赖原文位置的状态。
    ///
    /// 不改动撤销记录、选区、编码和磁盘信息，由调用方处理。
    pub(crate) fn replace_text(&mut self, text: Content, line_ending: LineEnding) {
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

/// 读入文件并按 `encoding` 解码（「通过编码重新打开」）。
///
/// 无法解码的字节替换为 U+FFFD，编码记为 `Lossy`；大文件使用支持按块读取的编码。修改时间
/// 和大小取自同一个已打开的文件、在读取内容之前获取：读取期间文件被其他程序修改时，记录的
/// 修改时间早于实际内容，之后的磁盘同步仍能发现这次修改。
fn load_as(
    path: &Path,
    encoding: Encoding,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    let mut opened = winc_backend::fs::open(path, 0)?;
    let mtime = opened.metadata.modified;
    if opened.metadata.len > OPEN_LIMIT
        && (!cfg!(target_pointer_width = "64") || winc_backend::is_remote(path))
    {
        return Err(OpenError::TooLarge(opened.metadata.len));
    }
    if opened.metadata.len > LARGE_FILE {
        if !charset::large_reopen_encoding(encoding) {
            return Err(io::Error::other(t!("editor-large-no-unicode-escapes")).into());
        }
        if let Some(progress) = progress {
            progress.begin(opened.metadata.len);
        }
        return load_large(path, opened, Some(encoding), progress);
    }
    // 读取期间文件可能继续增长，不按小文件的方式无限读入。
    let mut bytes = Vec::new();
    (opened.reader()?)
        .take(LARGE_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGE_FILE {
        return Err(io::Error::other(t!("editor-original-changed")).into());
    }
    // 按 Unicode 转义读：先按文件的编码解码，再把转义换成字符并记录各行原来的写法。依据
    // `java.util.PropertyResourceBundle`，不是合法的 UTF-8 时按 ISO-8859-1 读。
    let escapes = matches!(encoding, Encoding::UnicodeEscapes { .. });
    let base = match encoding {
        Encoding::UnicodeEscapes { latin1, .. }
            if latin1 || std::str::from_utf8(&bytes).is_err() =>
        {
            Encoding::Legacy(encoding_rs::WINDOWS_1252)
        }
        Encoding::UnicodeEscapes { .. } => Encoding::Utf8,
        other => other,
    };
    let (text, damaged) = charset::decode_as(&bytes, base);
    let rope = Rope::from_str(&text);
    let loaded = Loaded {
        line_ending: LineEnding::detect(&rope),
        text: Content::Rope(rope),
        encoding: if damaged { Encoding::Lossy } else { base },
        mtime,
        len: bytes.len() as u64,
        origin: None,
    };
    Ok(if escapes && !damaged {
        unicode_escapes(loaded, path, encoding)
    } else {
        loaded
    })
}

/// 按用户选的编码 `chosen` 读文件；没有选时同 [`load_auto`]，沿用文档当前的编码 `encoding`。
/// 已读的字节计入 `progress`。
fn load_chosen(
    path: &Path,
    chosen: Option<Encoding>,
    allow_binary: bool,
    encoding: Encoding,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    match chosen {
        Some(chosen) => load_as(path, chosen, progress),
        None => load_auto(path, allow_binary, encoding, progress),
    }
}

/// 读入文件；开头 `BINARY_SNIFF` 字节内含 NUL 时视为二进制文件，`allow_binary` 为 `true` 时
/// 仍然读入，编码记为 `Binary`。
pub(super) fn load(path: &Path, allow_binary: bool) -> Result<Loaded, OpenError> {
    load_auto(path, allow_binary, Encoding::Utf8, None)
}

/// 读出磁盘上文件 `path` 的内容（按编码 `encoding` 解码，换行统一为 `\n`），用于和编辑器中的
/// 内容比较。耗时与文件大小成正比，应在后台线程调用。
///
/// # Errors
///
/// 读取失败、文件变成二进制、超过大小上限，或是按需读取的大文件时返回 [`OpenError`]。
pub fn saved_text(path: &Path, encoding: Encoding) -> Result<String, OpenError> {
    let too_large = || io::Error::other(t!("editor-large-cannot-compare")).into();
    // 大文件读入时要先把整个文件扫一遍建索引，无法逐行比较，因此先按大小排除。
    if winc_backend::fs::metadata(path)?.len > LARGE_FILE {
        return Err(too_large());
    }
    match load_auto(path, false, encoding, None)?.text {
        Content::Rope(rope) => Ok(rope.to_string()),
        Content::Large(_) => Err(too_large()),
    }
}

/// 与 [`load_with`] 相同，读好后再按 [`unicode_escapes`] 判断是否改按 Unicode 转义显示。
fn load_auto(
    path: &Path,
    allow_binary: bool,
    prefer: Encoding,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    // 按 ISO-8859-1 存放的转义文件重读时直接按它解码，不再识别编码。
    let base = match prefer {
        Encoding::UnicodeEscapes { latin1: true, .. } => {
            Encoding::Legacy(encoding_rs::WINDOWS_1252)
        }
        other => other,
    };
    load_with(path, allow_binary, base, progress)
        .map(|loaded| unicode_escapes(loaded, path, prefer))
}

/// `.properties` 文件中有 `\uXXXX` 转义时，改按 [`Encoding::UnicodeEscapes`] 读入：编辑区中显示
/// 字符，保存时写回转义，见 [`charset::unicode_escapes_view`]。
///
/// 文档已按 Unicode 转义显示（`prefer`）时，重读后没有转义也转换。
fn unicode_escapes(loaded: Loaded, path: &Path, prefer: Encoding) -> Loaded {
    let forced = matches!(prefer, Encoding::UnicodeEscapes { .. }).then_some(prefer);
    let name = path.file_name().map(|n| n.to_string_lossy());
    let properties = name.is_some_and(|n| winc_syntax::detect(&n).id == "properties");
    let Content::Rope(rope) = &loaded.text else {
        return loaded;
    };
    if !properties && forced.is_none() {
        return loaded;
    }
    match charset::unicode_escapes_view(&rope.to_string(), loaded.encoding, forced) {
        Some((shown, encoding, origin)) => Loaded {
            text: Content::Rope(Rope::from_str(&shown)),
            encoding,
            origin: Some(std::sync::Arc::new(origin)),
            ..loaded
        },
        None => loaded,
    }
}

impl Document {
    /// 换了语言以后按新的语言决定是否按 Unicode 转义显示：换成 Properties 时转换（见
    /// [`charset::unicode_escapes_view`]），换成其他语言时恢复原文的转义。
    ///
    /// 有未保存的修改，或用户选过编码时不变，下次打开时再按语言决定。
    pub(super) fn follow_unicode_escapes(&mut self) {
        if self.is_dirty() || self.chosen.is_some() || self.path.is_none() {
            return;
        }
        let Content::Rope(rope) = &self.text else {
            return;
        };
        let properties = self.highlighter.language().id == "properties";
        let converted = match self.encoding {
            Encoding::UnicodeEscapes { .. } if !properties => {
                let origin = self.escape_origin.as_deref();
                let Ok(bytes) = charset::encode_with(&rope.to_string(), self.encoding, origin)
                else {
                    return;
                };
                let decoded = charset::decode(&bytes);
                (decoded.text.into_owned(), decoded.encoding, None)
            }
            Encoding::UnicodeEscapes { .. } => return,
            encoding if properties => {
                match charset::unicode_escapes_view(&rope.to_string(), encoding, None) {
                    Some((shown, encoding, origin)) => {
                        (shown, encoding, Some(std::sync::Arc::new(origin)))
                    }
                    None => return,
                }
            }
            _ => return,
        };
        self.replace_content(Loaded {
            text: Content::Rope(Rope::from_str(&converted.0)),
            encoding: converted.1,
            line_ending: self.line_ending,
            mtime: self.disk_mtime,
            len: self.disk_len,
            origin: converted.2,
        });
    }
}

/// 打开远端的大文件：先复制到本机（[`copy_remote`]），再在副本上按需读取（见
/// [`LargeText::open_mirror`]）。耗时与文件大小成正比，应在后台线程调用。
fn open_remote_large(
    opened: winc_backend::fs::Opened,
    progress: Option<&ReadProgress>,
) -> io::Result<LargeText> {
    let modified = opened.metadata.modified;
    let (remote, copy) = copy_remote(opened, progress)?;
    LargeText::open_mirror(remote, copy, modified)
}

/// 把打开的远端文件 `opened` 复制到本机缓存目录中关闭即删除的临时文件，返回远端文件的句柄和
/// 该临时文件：界面线程不能等待远端的应答（`winc_backend::remote::forbid_blocking`），按需读取的
/// 内容要在本机。
///
/// 只复制打开时的大小，副本与 `opened.metadata` 对应。打开时已取回的开头部分直接写入，其余按
/// [`MAX_READ`](winc_backend::fs::MAX_READ) 分块、同时发出 [`IN_FLIGHT`] 个请求：顺序读取时
/// 每块都要等一次往返，速度受网络延迟而不是带宽限制。复制的字节计入 `progress`，`progress`
/// 取消时停止。耗时与文件大小成正比，应在后台线程调用。
///
/// # Errors
///
/// 无法确定缓存目录、读取远端文件、写入副本失败（例如磁盘已满）或复制期间文件变短时返回原因。
fn copy_remote(
    mut opened: winc_backend::fs::Opened,
    progress: Option<&ReadProgress>,
) -> io::Result<(winc_backend::fs::Handle, std::fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};

    let block = u64::from(winc_backend::fs::MAX_READ);
    let dir = winc_config::files::cache_dir()
        .ok_or_else(|| io::Error::other(t!("editor-remote-copy-no-cache")))?;
    let copy = winc_backend::local::scratch_file(&dir.join("remote"))?;
    let size = opened.metadata.len;
    // 第一次读取给出打开时已取回的开头部分，不发请求。
    let mut buf = vec![0; size.min(block) as usize];
    let head = opened.reader()?.read(&mut buf)?;
    winc_backend::local::write_at(&copy, 0, &buf[..head])?;
    if let Some(progress) = progress {
        progress.add(head as u64);
    }
    let remote = opened.into_handle();
    let next = AtomicU64::new(head as u64);
    let fetch = || -> io::Result<()> {
        let mut buf = vec![0; block as usize];
        let mut chunk = || -> io::Result<()> {
            loop {
                let at = next.fetch_add(block, Ordering::Relaxed);
                if at >= size {
                    return Ok(());
                }
                if progress.is_some_and(ReadProgress::is_cancelled) {
                    return Err(super::progress::cancelled());
                }
                let want = (size - at).min(block) as usize;
                if remote.read_full(at, &mut buf[..want])? < want {
                    return Err(io::ErrorKind::UnexpectedEof.into());
                }
                winc_backend::local::write_at(&copy, at, &buf[..want])?;
                if let Some(progress) = progress {
                    progress.add(want as u64);
                }
            }
        };
        // 失败时让其余的线程不再领取新的块。
        chunk().inspect_err(|_| next.store(size, Ordering::Relaxed))
    };
    std::thread::scope(|scope| {
        let helpers: Vec<_> = (1..IN_FLIGHT).map(|_| scope.spawn(fetch)).collect();
        let mine = fetch();
        (helpers.into_iter())
            .map(|helper| {
                helper
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e))
            })
            .fold(mine, Result::and)
    })?;
    Ok((remote, copy))
}

/// 复制远端文件时同时在途的读取请求数（个）。
///
/// 取值由两方面约束：每个请求至多 `MAX_READ`（1 MiB），4 个在途时每次往返取回 4 MiB，往返
/// 100 ms 的连接上约 40 MB/s；在途的应答在连接上排队，过多时同一连接上的其他请求（列目录、
/// 保存）等待变长。
const IN_FLIGHT: usize = 4;

/// 与 [`load`] 相同，但非 UTF-8 的文件优先按 `prefer`（用户通过「通过编码重新打开」选择的编码）
/// 解码；已读的字节计入 `progress`。
///
/// 按文档当前的编码重新读取时传入它，避免自动猜测的编码一旦错误，每次重读都得到乱码。
fn load_with(
    path: &Path,
    allow_binary: bool,
    prefer: Encoding,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    let mut opened = winc_backend::fs::open(path, BINARY_SNIFF)?;
    let size = opened.metadata.len;
    let mtime = opened.metadata.modified;
    if let Some(progress) = progress {
        progress.begin(size);
    }

    if size > OPEN_LIMIT && (!cfg!(target_pointer_width = "64") || winc_backend::is_remote(path)) {
        return Err(OpenError::TooLarge(size));
    }
    let head = &opened.head;
    let bom = head.starts_with(&UTF8_BOM);

    let large = size > LARGE_FILE;
    let binary = looks_binary(head);

    if binary && !allow_binary {
        return Err(OpenError::Binary(size));
    }

    // 与下面的普通文件相同：重读时沿用上次识别出的旧式编码，不再重新识别。
    if large {
        let chosen = match prefer {
            _ if binary => Some(Encoding::Binary),
            Encoding::Legacy(_) => Some(prefer),
            _ => None,
        };
        return load_large(path, opened, chosen, progress);
    }

    // 合法的 UTF-8 边读边建 rope，内存中不会同时存在整个文件的另一份副本；BOM 的处理与
    // `decode` 相同。只有非 UTF-8（GBK、UTF-16 等）才把整个文件读入内存，交给 `decode` 识别编码。
    // 不带 BOM 的 UTF-16 也可能是合法的 UTF-8（夹着 NUL）：直接整个读入识别编码。
    let read = match utf16_unmarked(head) {
        Some(_) => Err(io::ErrorKind::InvalidData.into()),
        None => {
            let inner = opened.reader()?;
            Rope::from_reader(BufReader::with_capacity(
                64 << 10,
                Counted { inner, progress },
            ))
        }
    };
    let (rope, encoding) = match read {
        Ok(mut rope) => {
            if bom {
                rope.remove(..1);
            }
            let encoding = if bom {
                Encoding::Utf8Bom
            } else {
                Encoding::Utf8
            };
            (rope, encoding)
        }
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            let mut bytes = Vec::with_capacity(size as usize);
            opened.reader()?.read_to_end(&mut bytes)?;
            // 二进制文件以文本方式打开：不检测编码，非法字节显示为 U+FFFD。
            if binary {
                (
                    Rope::from_str(&String::from_utf8_lossy(&bytes)),
                    Encoding::Binary,
                )
            } else if let Encoding::Legacy(_) = prefer {
                // 用户指定了编码：按该编码解码，无法解码的字节替换为 U+FFFD（文档只读）。
                let (text, damaged) = charset::decode_as(&bytes, prefer);
                (
                    Rope::from_str(&text),
                    if damaged { Encoding::Lossy } else { prefer },
                )
            } else {
                let decoded = charset::decode(&bytes);
                (Rope::from_str(&decoded.text), decoded.encoding)
            }
        }
        Err(e) => return Err(e.into()),
    };
    let encoding = if binary { Encoding::Binary } else { encoding };

    let line_ending = LineEnding::detect(&rope);
    Ok(Loaded {
        text: Content::Rope(rope),
        encoding,
        line_ending,
        mtime,
        len: size,
        origin: None,
    })
}

/// 建立大文件的行索引，按所选或检测到的字符编码分块解码。
fn load_large(
    path: &Path,
    opened: winc_backend::fs::Opened,
    chosen: Option<Encoding>,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    let (len, mtime) = (opened.metadata.len, opened.metadata.modified);
    let (large, encoding) = read_large(path, opened, chosen, progress)?;
    Ok(Loaded {
        line_ending: if large.is_crlf() {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        },
        text: Content::Large(Box::new(large)),
        encoding,
        mtime,
        len,
        origin: None,
    })
}

fn read_large(
    path: &Path,
    opened: winc_backend::fs::Opened,
    chosen: Option<Encoding>,
    progress: Option<&ReadProgress>,
) -> io::Result<(LargeText, Encoding)> {
    let wide = utf16_text(&opened.head);
    let raw = if winc_backend::is_remote(path) {
        open_remote_large(opened, progress)?
    } else {
        LargeText::open_counting(opened.into_handle(), progress)?
    };
    match chosen {
        Some(Encoding::Binary) => Ok((raw, Encoding::Binary)),
        Some(Encoding::Utf8) if raw.has_bom() => raw.decode_file(chosen, progress),
        Some(Encoding::Utf8 | Encoding::Utf8Bom) if !raw.is_utf8() => Ok((raw, Encoding::Lossy)),
        Some(e @ (Encoding::Utf8 | Encoding::Utf8Bom)) => Ok((raw, e)),
        None if !wide && raw.is_utf8() => {
            let e = if raw.has_bom() {
                Encoding::Utf8Bom
            } else {
                Encoding::Utf8
            };
            Ok((raw, e))
        }
        None if raw.has_bom() => Ok((raw, Encoding::Lossy)),
        _ => raw.decode_file(chosen, progress),
    }
}

pub(super) fn unencodable(c: char, encoding: Encoding) -> io::Error {
    io::Error::other(t!(
        "editor-encoding-unencodable",
        char = c.to_string(),
        encoding = charset::label(encoding)
    ))
}
