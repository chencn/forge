//! 大文件文本 [`LargeText`]：原文留在磁盘上按需读取，内存里只保存行索引和改动（piece table）。
//!
//! 打开时扫描一遍文件，每隔一定行数或字节数记录一个检查点；按位置或行号查找时，只需从最近的
//! 检查点向后读取少量字节。编辑记录为对原文件和新增缓冲的片段引用，原文件本身不被修改。
//! 存在超长行时只读打开。

mod lines;
mod original;
mod utf8;

pub(crate) use lines::sorted_ranges;
use original::*;
pub(crate) use utf8::*;

use std::io::{self, Write};
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};
use winc_backend::fs::{Handle, Metadata, Stamp};

use winc_core::text::{EditBuffer, Line, Lines};
use winc_i18n::t;

use crate::document::encoding::{self, Encoding, UTF8_BOM};
use crate::document::progress::ReadProgress;
pub(crate) use winc_search::{LINE_CAP, complete_prefix, visible_len};

/// 相邻检查点之间的行数（行）：隔了该行数、并且相距不少于 [`CHECKPOINT_MIN_BYTES`] 时设置
/// 新的检查点。
const CHECKPOINT_LINES: u64 = 64;
/// 相邻检查点之间的最大字节数（字节，64 KiB）：超过时不论行数都设置新的检查点。
const CHECKPOINT_BYTES: u64 = 64 << 10;
/// 相邻检查点之间的最小字节数（字节，4 KiB）。
const CHECKPOINT_MIN_BYTES: u64 = 4 << 10;
/// 按顺序读取时每次最多读取的字节数（字节，128 KiB）。
const CHUNK: usize = 128 << 10;
/// 建索引时每次读取的字节数（字节，1 MiB）。
const SCAN_CHUNK: usize = 1 << 20;
/// 建索引时每段至少包含的字节数（字节，32 MiB）。
///
/// 线程数为 `size / SEGMENT_MIN`，限制在 1 到 [`MAX_WORKERS`]（且不超过 CPU 核数）之间，
/// 因此小文件只用一个线程。
const SEGMENT_MIN: u64 = 32 << 20;
/// 建索引最多使用的线程数（个）。
///
/// 扫描是顺序读取，耗时趋近磁盘的读取带宽，再增加线程也不会缩短建索引的时间，反而加大分段结果
/// 合并的开销。该值取自调参，实际线程数同时受 CPU 核数与 `SEGMENT_MIN` 限制。
const MAX_WORKERS: usize = 8;
/// 从检查点向后查找时每次读取的字节数（字节，16 KiB）。
///
/// 相邻检查点通常相距不超过 [`CHECKPOINT_BYTES`]，一般读取数次即可到达目标位置。
const PROBE: usize = 16 << 10;

/// 按字符位置查找时一次读取的最少字节数（字节，64）：目标很近时不必读满一块。
const MIN_LOCATE_READ: usize = 64;

/// 记住的字符位置的个数上限（个，1024）：存满即清空重记。
///
/// 画面每帧为可见的各行换算同样的位置，而检查点相隔 64 行；记住换算过的位置，之后的查找直接命中，
/// 或只从最近的一个位置往前读。一屏只有数十行，1024 个足够留住滚动时来回经过的位置。
const MEMO_CAP: usize = 1024;
/// 按顺序读取时第一次读取的字节数（字节，4 KiB），之后每次翻倍，直到 [`CHUNK`]。
///
/// 读取短行时只需一次小规模读取。
const FIRST_READ: usize = 4 << 10;

/// 片段内容的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Original,
    /// 内存中的新增缓冲（`LargeText::added`）。
    Added,
}

/// 一个片段：来源里的一段字节，以及其中的字符数和换行数。
#[derive(Debug, Clone, Copy)]
struct Piece {
    source: Source,
    /// 片段在来源中的起始字节偏移。
    start: u64,
    bytes: u64,
    chars: u64,
    newlines: u64,
    /// 片段起点在原文件中的字符偏移，用来查行索引，仅对原文件的片段有意义。
    orig_char: u64,
    /// 片段起点在原文件中的行号（从 0 起），用途同 `orig_char`。
    orig_line: u64,
}

/// 文本中的一个位置：第 `piece` 个片段（从 0 起）内的第 `offset` 个字节。
///
/// `piece` 等于片段数时表示文本末尾。
#[derive(Debug, Clone, Copy)]
struct Loc {
    piece: usize,
    offset: u64,
}

/// 本机转码前的原文件版本。UTF-8 副本用于读文本，保存前仍核对原文件。
struct EncodedOriginal {
    file: Handle,
    size: u64,
    mtime: Option<Stamp>,
    tail: Arc<Vec<u8>>,
}

/// 大文件的文本：原文留在磁盘上按需读取，内存里只保存新增的文字和片段表。
///
/// 位置使用 `char` 偏移，遵循 [`Lines`] 的约定；读取时按片段换算成文件偏移，因此改动少的
/// 文件不必整篇读入内存。
pub struct LargeText {
    original: Original,
    /// 转码副本所对应的本机原文件。保存前核对原文件的版本；副本自身不会被外部修改。
    decoded_from: Option<Arc<EncodedOriginal>>,
    /// 新增缓冲：插入的文字都追加在这里，只增不减。
    added: Arc<String>,
    pieces: Arc<Vec<Piece>>,
    /// `chars_before[i]`、`lines_before[i]` 是前 `i` 个片段的字符数和换行数，比片段多一项。
    chars_before: Arc<Vec<u64>>,
    lines_before: Arc<Vec<u64>>,
    /// 单行可访问的字节数上限（字节），默认为 `LINE_CAP`。
    line_cap: usize,
    /// 最近读出的一行：（行号，文字，字符数）。
    ///
    /// 一次按键需要多次读取光标所在的行（换算行列、查找字素边界、上下移动），每次都要从磁盘读出
    /// 并解码整行；缓存最近读出的一行后，再次读取同一行时不访问磁盘。片段表变化时清空缓存
    /// （`LargeText::rebuild_from`）。
    last_line: Mutex<Option<(usize, String, usize)>>,
}

impl LargeText {
    /// 打开大文件：扫描整个文件建立行索引，同时检测 UTF-8 合法性、换行风格和超长行。
    ///
    /// # Errors
    ///
    /// 读取文件失败时返回对应的 `std::io::Error`。
    pub fn open(file: impl Into<Handle>) -> io::Result<Self> {
        Self::open_with(file.into(), LINE_CAP, None)
    }

    #[cfg(test)]
    pub(crate) fn open_with_cap(file: impl Into<Handle>, line_cap: usize) -> io::Result<Self> {
        Self::open_with(file.into(), line_cap, None)
    }

    /// 与 [`LargeText::open`] 相同，扫描过的字节计入 `progress`。
    pub(crate) fn open_counting(file: Handle, progress: Option<&ReadProgress>) -> io::Result<Self> {
        Self::open_with(file, LINE_CAP, progress)
    }

    /// 打开远端的大文件 `remote`：在本机的副本 `copy`（内容已与 `remote` 相同）上建索引和按需
    /// 读取，界面线程上的读取不等待远端（见 `winc_backend::remote::forbid_blocking`）。`modified`
    /// 是复制时远端文件的修改时间。耗时与文件大小成正比，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// 读取副本失败时返回对应的 `std::io::Error`。
    pub(crate) fn open_mirror(
        remote: Handle,
        copy: std::fs::File,
        modified: Option<Stamp>,
    ) -> io::Result<Self> {
        let mut text = Self::open_with(Handle::from(copy.try_clone()?), LINE_CAP, None)?;
        text.original.mirror = Some(Mirror::new(remote, copy));
        text.original.mtime = modified;
        Ok(text)
    }

    fn open_with(
        file: Handle,
        line_cap: usize,
        progress: Option<&ReadProgress>,
    ) -> io::Result<Self> {
        let size = file.metadata()?.len;
        let cores = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(MAX_WORKERS);
        let workers = (size / SEGMENT_MIN).clamp(1, cores as u64);
        let original = Original::open(file, workers, progress)?;

        let pieces = if original.len > 0 {
            vec![Piece {
                source: Source::Original,
                start: 0,
                bytes: original.len,
                chars: original.chars,
                newlines: original.newlines,
                orig_char: 0,
                orig_line: 0,
            }]
        } else {
            Vec::new()
        };

        let mut text = LargeText {
            original,
            decoded_from: None,
            added: Arc::default(),
            pieces: Arc::new(pieces),
            chars_before: Arc::default(),
            lines_before: Arc::default(),
            line_cap,
            last_line: Mutex::new(None),
        };
        text.rebuild();
        Ok(text)
    }

    /// 是否原文件的全部内容都是合法的 UTF-8。
    pub fn is_utf8(&self) -> bool {
        self.original.utf8
    }

    /// 需要转码时在 UTF-8 副本上按需读取，自动识别与搜索共用同一规则。
    pub(super) fn decode_file(
        self,
        chosen: Option<Encoding>,
        progress: Option<&ReadProgress>,
    ) -> io::Result<(Self, Encoding)> {
        let source = &self.original;
        let check = || match progress.is_some_and(ReadProgress::is_cancelled) {
            true => Err(crate::document::progress::cancelled()),
            false => Ok(()),
        };
        // 副本与原文件一样大小，放在缓存目录：系统的临时目录可能在内存中。
        let dir = winc_config::files::cache_dir()
            .map_or_else(std::env::temp_dir, |dir| dir.join("decoded"));
        let decoded_file = encoding::decode_file(&source.file, source.size, chosen, &dir, &check)?;
        let Some(copy) = decoded_file.copy else {
            return Ok((self, decoded_file.encoding));
        };
        let mut decoded = Self::open_with(copy.into(), self.line_cap, progress)?;
        // 有损解码的副本含替换字符，不能格式化后写回。
        decoded.original.utf8 &= decoded_file.encoding.writable();
        // 远端文档的外部修改由文档的磁盘同步发现；界面线程只访问本机文件。
        if source.mirror.is_none() {
            decoded.decoded_from = Some(Arc::new(EncodedOriginal {
                file: self.original.file,
                size: self.original.size,
                mtime: self.original.mtime,
                tail: self.original.tail,
            }));
        }
        Ok((decoded, decoded_file.encoding))
    }

    /// 创建用于大文件流式改写的匿名临时写入器（位于缓存目录 `formatted` 下）。
    pub(crate) fn open_formatted_scratch() -> io::Result<io::BufWriter<std::fs::File>> {
        let dir = winc_config::files::cache_dir()
            .map_or_else(std::env::temp_dir, |dir| dir.join("formatted"));
        let copy = winc_backend::local::scratch_file(&dir)?;
        Ok(io::BufWriter::with_capacity(CHUNK, copy))
    }

    /// 把写完的匿名临时文件刷盘、倒回开头并建索引为新的 [`LargeText`]，保留原文件版本信息。
    pub(crate) fn finish_formatted(
        &self,
        mut writer: io::BufWriter<std::fs::File>,
    ) -> io::Result<Self> {
        use std::io::Seek;

        writer.flush()?;
        let mut file = writer
            .into_inner()
            .map_err(io::IntoInnerError::into_error)?;
        file.rewind()?;
        let mut formatted = Self::open_with(file.into(), self.line_cap, None)?;
        formatted.decoded_from = match &self.decoded_from {
            Some(origin) => Some(Arc::clone(origin)),
            None if self.original.mirror.is_none() => Some(Arc::new(EncodedOriginal {
                file: self.original.file.try_clone()?,
                size: self.original.size,
                mtime: self.original.mtime,
                tail: self.original.tail.clone(),
            })),
            None => None,
        };
        Ok(formatted)
    }

    /// 当前大文件内容的逻辑总字节数（不含 BOM）。
    pub(crate) fn total_bytes(&self) -> u64 {
        self.pieces.iter().map(|p| p.bytes).sum()
    }

    /// 按块比较当前大文件内容与已打开文件 `file`（从开头起）是否逐字节相同，内存占用 O(1)。
    pub(crate) fn equals_file(&self, file: &mut std::fs::File) -> io::Result<bool> {
        use std::io::{Read, Seek};

        file.rewind()?;
        let mut buf = vec![0u8; CHUNK];
        let mut equal = true;
        let mut error: Option<io::Error> = None;
        self.stream(
            Loc {
                piece: 0,
                offset: 0,
            },
            |chunk| {
                let mut offset = 0;
                while offset < chunk.len() {
                    let want = (chunk.len() - offset).min(buf.len());
                    match file.read(&mut buf[..want]) {
                        Ok(0) => {
                            equal = false;
                            return ControlFlow::Break(());
                        }
                        Ok(n) => {
                            if buf[..n] != chunk[offset..offset + n] {
                                equal = false;
                                return ControlFlow::Break(());
                            }
                            offset += n;
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            error = Some(e);
                            return ControlFlow::Break(());
                        }
                    }
                }
                ControlFlow::Continue(())
            },
        );
        if let Some(err) = error {
            return Err(err);
        }
        if !equal {
            return Ok(false);
        }
        let mut extra = [0u8; 1];
        Ok(file.read(&mut extra)? == 0)
    }

    /// 流式读取全文并校验未取消、未截短、原文件未被外部改写。
    fn stream_checked(
        &self,
        cancel: &crate::tools::format::Cancel,
        mut on_chunk: impl FnMut(&[u8]) -> Result<(), crate::tools::format::FormatError>,
    ) -> Result<(), crate::tools::format::FormatError> {
        use crate::tools::format::FormatError;

        let mut error: Option<FormatError> = None;
        let mut read = 0u64;
        self.stream(
            Loc {
                piece: 0,
                offset: 0,
            },
            |chunk| {
                if cancel.is_cancelled() {
                    error = Some(FormatError::Cancelled);
                    return ControlFlow::Break(());
                }
                if let Err(err) = on_chunk(chunk) {
                    error = Some(err);
                    return ControlFlow::Break(());
                }
                read += chunk.len() as u64;
                ControlFlow::Continue(())
            },
        );
        if let Some(err) = error {
            return Err(err);
        }
        if cancel.is_cancelled() {
            return Err(FormatError::Cancelled);
        }
        let expected = self.total_bytes();
        if read != expected {
            return Err(FormatError::Failed(
                t!("editor-large-original-truncated").to_owned(),
            ));
        }
        if self.original_changed() {
            return Err(FormatError::Failed(
                t!("editor-original-changed").to_owned(),
            ));
        }
        Ok(())
    }

    /// 按 RFC 8259 流式格式化大 JSON 文件，把结果写入缓存目录下的匿名临时文件并重建索引。
    ///
    /// 内存占用只与 JSON 嵌套深度和读写缓冲成正比，不把全文读入内存。内容本就整齐时返回
    /// `Ok(None)`；有改动时返回新的 [`LargeText`]（保留原文件版本信息供保存前冲突检查）与
    /// 格式化后的行数。
    ///
    /// # Errors
    ///
    /// JSON 语法错误、嵌套过深、已取消、磁盘读写失败或原文件在读取期间被外部修改时返回
    /// [`crate::tools::format::FormatError`]。
    pub fn format_json(
        &self,
        indent: &str,
        newline: &str,
        cancel: &crate::tools::format::Cancel,
    ) -> Result<Option<(Self, u64)>, crate::tools::format::FormatError> {
        self.format_json_with(indent, newline, false, cancel)
    }

    /// 与 [`Self::format_json`] 相同，`compact` 为 `true` 时压缩为单行无多余空白的 JSON。
    ///
    /// # Errors
    ///
    /// 同 [`Self::format_json`]。
    pub fn format_json_with(
        &self,
        indent: &str,
        newline: &str,
        compact: bool,
        cancel: &crate::tools::format::Cancel,
    ) -> Result<Option<(Self, u64)>, crate::tools::format::FormatError> {
        use crate::tools::format::FormatError;
        use crate::tools::format::json::{JsonFormatOptions, JsonStreamFormatter};

        let writer =
            Self::open_formatted_scratch().map_err(|e| FormatError::Failed(e.to_string()))?;
        let mut formatter = JsonStreamFormatter::new(
            writer,
            JsonFormatOptions {
                indent,
                newline,
                compact,
            },
        );
        self.stream_checked(cancel, |chunk| formatter.push(chunk))?;

        let (writer, summary) = formatter.finish()?;
        if !summary.changed {
            return Ok(None);
        }
        let formatted = self
            .finish_formatted(writer)
            .map_err(|e| FormatError::Failed(e.to_string()))?;
        Ok(Some((formatted, summary.lines)))
    }

    /// 单遍流式转换大文件的所有换行符为 `ending`（`\n` 或 `\r\n`）。
    ///
    /// 全部换行本就符合 `ending` 时返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// 已取消、磁盘读写失败或原文件被外部改写时返回 [`crate::tools::format::FormatError`]。
    pub fn convert_line_endings(
        &self,
        ending: winc_core::LineEnding,
        cancel: &crate::tools::format::Cancel,
    ) -> Result<Option<Self>, crate::tools::format::FormatError> {
        use crate::tools::format::FormatError;

        let target = ending.as_str().as_bytes();
        let mut writer =
            Self::open_formatted_scratch().map_err(|e| FormatError::Failed(e.to_string()))?;
        let mut pending_cr = false;
        let mut changed = false;

        self.stream_checked(cancel, |chunk| {
            let mut start = 0;
            for (i, &b) in chunk.iter().enumerate() {
                if pending_cr {
                    pending_cr = false;
                    if b == b'\n' {
                        if target != b"\r\n" {
                            changed = true;
                        }
                        writer
                            .write_all(target)
                            .map_err(|e| FormatError::Failed(e.to_string()))?;
                        start = i + 1;
                        continue;
                    }
                    // 单独的 `\r`
                    changed = true;
                    writer
                        .write_all(target)
                        .map_err(|e| FormatError::Failed(e.to_string()))?;
                }
                if b == b'\r' {
                    if i > start {
                        writer
                            .write_all(&chunk[start..i])
                            .map_err(|e| FormatError::Failed(e.to_string()))?;
                    }
                    pending_cr = true;
                    start = i + 1;
                } else if b == b'\n' {
                    if i > start {
                        writer
                            .write_all(&chunk[start..i])
                            .map_err(|e| FormatError::Failed(e.to_string()))?;
                    }
                    if target != b"\n" {
                        changed = true;
                    }
                    writer
                        .write_all(target)
                        .map_err(|e| FormatError::Failed(e.to_string()))?;
                    start = i + 1;
                }
            }
            if start < chunk.len() {
                writer
                    .write_all(&chunk[start..])
                    .map_err(|e| FormatError::Failed(e.to_string()))?;
            }
            Ok(())
        })?;

        if pending_cr {
            changed = true;
            writer
                .write_all(target)
                .map_err(|e| FormatError::Failed(e.to_string()))?;
        }
        if !changed {
            return Ok(None);
        }
        self.finish_formatted(writer)
            .map(Some)
            .map_err(|e| FormatError::Failed(e.to_string()))
    }

    /// 单遍流式删除大文件每行末尾的空格和制表符。
    ///
    /// 使用游程编码暂存连续空白，单行含数百 MB 连续空格也仅占常量内存；没有任何行尾空白时
    /// 返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// 已取消、磁盘读写失败、异常交替空白段超限或原文件被外部改写时返回
    /// [`crate::tools::format::FormatError`]。
    pub fn trim_trailing_whitespace(
        &self,
        cancel: &crate::tools::format::Cancel,
    ) -> Result<Option<Self>, crate::tools::format::FormatError> {
        use crate::tools::format::FormatError;

        const MAX_WS_RUNS: usize = 1 << 20;

        let mut writer =
            Self::open_formatted_scratch().map_err(|e| FormatError::Failed(e.to_string()))?;
        let mut pending_ws: Vec<(u8, usize)> = Vec::new();
        let mut changed = false;

        let flush_ws = |runs: &mut Vec<(u8, usize)>,
                        writer: &mut io::BufWriter<std::fs::File>|
         -> Result<(), FormatError> {
            for &(byte, count) in runs.iter() {
                write_repeated(writer, byte, count)?;
            }
            runs.clear();
            Ok(())
        };

        self.stream_checked(cancel, |chunk| {
            let mut i = 0;
            while i < chunk.len() {
                let b = chunk[i];
                if b == b' ' || b == b'\t' {
                    if let Some((last_b, count)) = pending_ws.last_mut()
                        && *last_b == b
                    {
                        *count = count.saturating_add(1);
                    } else {
                        if pending_ws.len() >= MAX_WS_RUNS {
                            return Err(FormatError::Failed(
                                t!("format-file-too-large").to_owned(),
                            ));
                        }
                        pending_ws.push((b, 1));
                    }
                    i += 1;
                    continue;
                }
                if b == b'\n' || b == b'\r' {
                    if !pending_ws.is_empty() {
                        pending_ws.clear();
                        changed = true;
                    }
                    writer
                        .write_all(&[b])
                        .map_err(|e| FormatError::Failed(e.to_string()))?;
                    i += 1;
                    continue;
                }
                if !pending_ws.is_empty() {
                    flush_ws(&mut pending_ws, &mut writer)?;
                }
                let start = i;
                while i < chunk.len() && !matches!(chunk[i], b' ' | b'\t' | b'\n' | b'\r') {
                    i += 1;
                }
                writer
                    .write_all(&chunk[start..i])
                    .map_err(|e| FormatError::Failed(e.to_string()))?;
            }
            Ok(())
        })?;

        if !pending_ws.is_empty() {
            changed = true;
        }
        if !changed {
            return Ok(None);
        }
        self.finish_formatted(writer)
            .map(Some)
            .map_err(|e| FormatError::Failed(e.to_string()))
    }

    /// 单遍流式把大文件每行行首的缩进转换为空格（`to_tabs == false`）或制表符（`to_tabs == true`）。
    ///
    /// 行首缩进仅以常量标量统计，不分配临时缓冲；没有任何行首缩进发生变化时返回 `Ok(None)`。
    ///
    /// # Errors
    ///
    /// 已取消、磁盘读写失败或原文件被外部改写时返回 [`crate::tools::format::FormatError`]。
    pub fn convert_indentation(
        &self,
        to_tabs: bool,
        tab_width: usize,
        cancel: &crate::tools::format::Cancel,
    ) -> Result<Option<Self>, crate::tools::format::FormatError> {
        use crate::tools::format::FormatError;

        let width = tab_width.max(1);
        let mut writer =
            Self::open_formatted_scratch().map_err(|e| FormatError::Failed(e.to_string()))?;
        let mut at_line_start = true;
        let mut cols = 0usize;
        let mut raw_tabs = 0usize;
        let mut raw_spaces = 0usize;
        let mut space_before_tab = false;
        let mut changed = false;

        let flush_lead = |cols: &mut usize,
                          raw_tabs: &mut usize,
                          raw_spaces: &mut usize,
                          space_before_tab: &mut bool,
                          writer: &mut io::BufWriter<std::fs::File>,
                          changed: &mut bool|
         -> Result<(), FormatError> {
            if *raw_tabs == 0 && *raw_spaces == 0 {
                return Ok(());
            }
            let (tabs, spaces) = if to_tabs {
                (*cols / width, *cols % width)
            } else {
                (0, *cols)
            };
            if !*changed && (*space_before_tab || *raw_tabs != tabs || *raw_spaces != spaces) {
                *changed = true;
            }
            write_repeated(writer, b'\t', tabs)?;
            write_repeated(writer, b' ', spaces)?;
            *cols = 0;
            *raw_tabs = 0;
            *raw_spaces = 0;
            *space_before_tab = false;
            Ok(())
        };

        self.stream_checked(cancel, |chunk| {
            let mut i = 0;
            while i < chunk.len() {
                if at_line_start {
                    let b = chunk[i];
                    if b == b' ' {
                        cols = cols.saturating_add(1);
                        raw_spaces = raw_spaces.saturating_add(1);
                        i += 1;
                        continue;
                    }
                    if b == b'\t' {
                        if raw_spaces > 0 {
                            space_before_tab = true;
                        }
                        cols = cols.saturating_add(width - (cols % width));
                        raw_tabs = raw_tabs.saturating_add(1);
                        i += 1;
                        continue;
                    }
                    flush_lead(
                        &mut cols,
                        &mut raw_tabs,
                        &mut raw_spaces,
                        &mut space_before_tab,
                        &mut writer,
                        &mut changed,
                    )?;
                    if b == b'\n' {
                        writer
                            .write_all(b"\n")
                            .map_err(|e| FormatError::Failed(e.to_string()))?;
                        i += 1;
                        continue;
                    }
                    at_line_start = false;
                }
                let start = i;
                match memchr::memchr(b'\n', &chunk[start..]) {
                    Some(pos) => {
                        let end = start + pos + 1;
                        writer
                            .write_all(&chunk[start..end])
                            .map_err(|e| FormatError::Failed(e.to_string()))?;
                        i = end;
                        at_line_start = true;
                    }
                    None => {
                        writer
                            .write_all(&chunk[start..])
                            .map_err(|e| FormatError::Failed(e.to_string()))?;
                        break;
                    }
                }
            }
            Ok(())
        })?;

        flush_lead(
            &mut cols,
            &mut raw_tabs,
            &mut raw_spaces,
            &mut space_before_tab,
            &mut writer,
            &mut changed,
        )?;
        if !changed {
            return Ok(None);
        }
        self.finish_formatted(writer)
            .map(Some)
            .map_err(|e| FormatError::Failed(e.to_string()))
    }

    /// 是否原文件开头有 UTF-8 BOM。
    pub fn has_bom(&self) -> bool {
        self.original.bom
    }

    /// 是否原文件的第一个换行是 CRLF（`\r\n`）。
    pub fn is_crlf(&self) -> bool {
        self.original.crlf
    }

    /// 是否存在长于 `LINE_CAP` 的行。
    ///
    /// 存在这样的行时只读打开，超出的部分不可访问。
    pub fn has_overlong_lines(&self) -> bool {
        self.original.longest_line > self.line_cap as u64
    }

    /// 原文件在打开之后是否被其他程序原地修改过，且不只是在末尾追加内容。
    ///
    /// 片段引用原文件中的字节，原文件变化后再保存会写出错误的内容。只在末尾追加（例如日志）
    /// 时，片段引用的部分没有变化，仍然可以写出；追加的内容不在文档中，保存后被文档的内容覆盖。
    /// 远端的原文：片段引用的是本机的副本，只有本进程能写，总是返回 `false`；远端的文件被修改
    /// 由文档的磁盘同步发现。
    pub fn original_changed(&self) -> bool {
        if self.original.mirror.is_some() {
            return false;
        }
        let (file, size, mtime) = match self.decoded_from.as_deref() {
            Some(raw) => (&raw.file, raw.size, raw.mtime),
            None => (&self.original.file, self.original.size, self.original.mtime),
        };
        let Ok(metadata) = file.metadata() else {
            return true;
        };
        if metadata.len == size && metadata.modified == mtime {
            return false;
        }
        metadata.len <= size
            || match self.decoded_from.as_deref() {
                Some(raw) => !tail_intact(&raw.file, 0, raw.size, &raw.tail),
                None => !self.original.tail_intact(),
            }
    }

    /// 原文件只在末尾增长（如日志持续写入）时，只扫描新增的部分并接到索引之后。
    ///
    /// 返回新增的字符数，以及读取新增部分之前原文件的信息。
    ///
    /// 以下情况返回 `None`，由调用方重新打开整个文件：文档已被修改（片段表不止一个原文件
    /// 片段，或新增缓冲非空）；文件没有变长；原有末尾的内容变了；新增部分不是合法 UTF-8。
    /// 末尾尚未写完的多字节字符留到下一次再接入。
    pub fn grow(&mut self) -> Option<(u64, Metadata)> {
        let only_original = match self.pieces.as_slice() {
            // 没有片段：只有原文件本身为空时才视为未修改，否则说明内容已被全部删除。
            [] => self.original.len == 0,
            [p] => p.source == Source::Original && p.start == 0 && p.bytes == self.original.len,
            _ => false,
        };
        if !only_original || !self.added.is_empty() {
            return None;
        }
        let metadata = self.original.source().metadata().ok()?;
        let size = metadata.len;
        if size <= self.original.size {
            return None;
        }
        // 原有的末尾与建索引时记录的一致，且开头也一致，才能认定只是在末尾追加：文件也可能被
        // 整个重写，新内容末尾恰好相同；此时行索引已不再对应，只能重新打开。
        let o = &self.original;
        if !o.tail_intact() || !o.head_intact() {
            return None;
        }
        // 远端的原文：先把追加的部分取回到副本，之后的扫描都在副本上进行。
        if let Some(mirror) = &o.mirror {
            mirror.fetch(o.size, size).ok()?;
        }

        // 末尾尚未写完的多字节字符暂不接入，留到下一次。
        let mut tail = [0u8; 4];
        let tail_len = (size - o.base - o.len).min(4) as usize;
        let n = o
            .file
            .read_full(size - tail_len as u64, &mut tail[..tail_len])
            .ok()?;
        let new_len = size - o.base - (n - complete_prefix(&tail[..n])) as u64;
        if new_len <= o.len {
            return None;
        }

        // 从最后一行的行首开始扫描，使最后一行的长度和检查点都能与原索引衔接。
        let (line_byte, line_char) = o.locate_line(o.newlines);
        let start = Checkpoint {
            line: o.newlines,
            byte: line_byte,
            char: line_char,
        };
        let stride = CheckpointStride::for_len(new_len);
        let mut segment = scan_segment(&o.file, o.base, line_byte, new_len, stride, None).ok()?;
        if !segment.utf8 || segment.end < new_len {
            return None;
        }

        let added_chars = line_char + segment.chars - o.chars;
        let original = &mut self.original;
        // 接入新内容后内容末尾已经变化，重新记录末尾的 4 KiB；开头不变，不必重新记录。
        let check = new_len.min(4 << 10) as usize;
        let mut tail = vec![0; check];
        if original
            .file
            .read_full(original.base + new_len - check as u64, &mut tail)
            .is_ok()
        {
            original.tail = Arc::new(tail);
        }
        let checkpoints = Arc::make_mut(&mut original.checkpoints);
        let marks = Arc::make_mut(&mut original.marks);
        checkpoints.retain(|c| c.byte < line_byte);
        marks.retain(|m| m.byte < line_byte);
        segment.checkpoints[0] = Checkpoint {
            line: 0,
            byte: line_byte,
            char: 0,
        };
        let shift = |c: &Checkpoint| Checkpoint {
            line: start.line + c.line,
            byte: c.byte,
            char: start.char + c.char,
        };
        checkpoints.extend(segment.checkpoints.iter().map(shift));
        marks.extend(segment.marks.iter().map(shift));
        original.len = segment.end;
        original.chars = start.char + segment.chars;
        original.newlines = start.line + segment.newlines;
        original.longest_line = original.longest_line.max(segment.longest_line);
        // 原内容没有任何换行时，换行风格取决于新增的部分。
        if start.line == 0 {
            original.crlf = segment.first_crlf.unwrap_or(false);
        }
        // 记录的大小只到已接入的位置：尚未写完的字符留到下一次接入。
        original.size = original.base + segment.end;
        original.mtime = metadata.modified;

        self.pieces = Arc::new(vec![Piece {
            source: Source::Original,
            start: 0,
            bytes: original.len,
            chars: original.chars,
            newlines: original.newlines,
            orig_char: 0,
            orig_line: 0,
        }]);
        self.rebuild();
        Some((added_chars, metadata))
    }

    /// 返回新增缓冲、片段表及行列索引占用的内存字节数，不含磁盘原文。
    pub fn held_bytes(&self) -> usize {
        let pieces = self.pieces.capacity() * size_of::<Piece>();
        let index =
            (self.chars_before.capacity() + self.lines_before.capacity()) * size_of::<u64>();
        let original = &self.original;
        let checkpoints =
            (original.checkpoints.capacity() + original.marks.capacity()) * size_of::<Checkpoint>();
        self.added.capacity()
            + pieces
            + index
            + checkpoints
            + original.tail.capacity()
            + self
                .decoded_from
                .as_ref()
                .map_or(0, |raw| raw.tail.capacity())
            + size_of::<Self>()
    }

    /// 返回 `from` 到 `to`（字符偏移）之间的字节数，用于复制之前判断是否超过上限。
    pub fn byte_len(&self, from: usize, to: usize) -> u64 {
        let (a, b) = (
            self.locate_char(from.min(to) as u64),
            self.locate_char(to as u64),
        );
        let mut total = 0;
        self.for_each_range(a, b, |_, start, end| total += end - start);
        total
    }

    /// 快照共享新增文字、片段表和行列索引，后续修改时才复制相应缓冲区。
    ///
    /// # Errors
    ///
    /// 复制文件句柄失败（打开的文件太多）时返回对应的 `std::io::Error`。
    pub fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            original: self.original.try_clone()?,
            decoded_from: self.decoded_from.clone(),
            added: self.added.clone(),
            pieces: self.pieces.clone(),
            chars_before: self.chars_before.clone(),
            lines_before: self.lines_before.clone(),
            line_cap: self.line_cap,
            last_line: Mutex::new(None),
        })
    }

    /// 把整个文本按原样（不含 BOM）写出。
    ///
    /// # Errors
    ///
    /// 写入失败（磁盘已满、管道关闭等）时返回对应的 `std::io::Error`。无法读取原文件（读取出错、
    /// 写出过程中被其他程序截短）时返回 [`io::ErrorKind::UnexpectedEof`]：写出的内容不完整，
    /// 调用方不能用它替换原文件。写完时原文件已被其他程序修改（`LargeText::original_changed`）
    /// 同样返回错误：写出的内容可能混有修改前后的字节，替换原文件还会丢失该程序的修改。
    pub fn write_to(&self, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
        self.write_as(out, Encoding::Utf8, false)
    }

    /// 按 `encoding` 写出，编码是 UTF-16 且 `utf16_bom` 为真时先写 BOM。其余同 [`Self::write_to`]。
    pub(super) fn write_as(
        &self,
        out: &mut (impl Write + ?Sized),
        encoding: Encoding,
        utf16_bom: bool,
    ) -> io::Result<()> {
        let mut result = Ok(());
        let mut written = 0u64;

        let mut encoder = match encoding {
            Encoding::Legacy(codec) => Some(codec.new_encoder()),
            _ => None,
        };
        let wide = matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be);
        if wide && utf16_bom {
            out.write_all(encoding.bom())?;
        }
        let mut buffer = if encoder.is_some() {
            vec![0; CHUNK]
        } else {
            Vec::new()
        };
        let mut write = |chunk: &[u8], last: bool| -> io::Result<()> {
            if encoder.is_none() && !wide {
                return out.write_all(chunk);
            }
            let mut text = std::str::from_utf8(chunk).map_err(io::Error::other)?;
            if let Some(encoder) = encoder.as_mut() {
                loop {
                    let (status, consumed, n) =
                        encoder.encode_from_utf8_without_replacement(text, &mut buffer, last);
                    out.write_all(&buffer[..n])?;
                    match status {
                        encoding_rs::EncoderResult::InputEmpty => return Ok(()),
                        encoding_rs::EncoderResult::Unmappable(c) => {
                            return Err(super::disk::unencodable(c, encoding));
                        }
                        encoding_rs::EncoderResult::OutputFull => text = &text[consumed..],
                    }
                }
            }
            while !text.is_empty() {
                let end = complete_prefix(&text.as_bytes()[..CHUNK.min(text.len())]);
                let (part, rest) = text.split_at(end);
                let bytes = encoding
                    .encode(part)
                    .map_err(|c| super::disk::unencodable(c, encoding))?;
                out.write_all(&bytes[encoding.bom().len()..])?; // UTF-16 BOM 只在文件开头写。
                text = rest;
            }
            Ok(())
        };
        self.stream(
            Loc {
                piece: 0,
                offset: 0,
            },
            |chunk| match write(chunk, false) {
                Ok(()) => {
                    written += chunk.len() as u64;
                    ControlFlow::Continue(())
                }
                Err(e) => {
                    result = Err(e);
                    ControlFlow::Break(())
                }
            },
        );

        result?;
        write(&[], true)?;
        let expected = self.total_bytes();
        if written != expected {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                t!("editor-large-original-truncated"),
            ));
        }
        if self.original_changed() {
            return Err(io::Error::other(t!("editor-original-changed")));
        }
        Ok(())
    }

    fn total_chars(&self) -> u64 {
        *self.chars_before.last().expect("至少有一项")
    }

    fn total_newlines(&self) -> u64 {
        *self.lines_before.last().expect("至少有一项")
    }

    /// 按片段表重建 `chars_before` 和 `lines_before`。
    fn rebuild(&mut self) {
        Arc::make_mut(&mut self.chars_before).clear();
        Arc::make_mut(&mut self.lines_before).clear();
        Arc::make_mut(&mut self.chars_before).push(0);
        Arc::make_mut(&mut self.lines_before).push(0);
        self.rebuild_from(0);
    }

    /// 从第 `i` 个片段起重算 `chars_before` 和 `lines_before`：前 `i` 个片段没有变，
    /// `chars_before[..i]` 等前缀和仍然有效，只重算之后的部分。
    fn rebuild_from(&mut self, i: usize) {
        *self
            .last_line
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let chars_before = Arc::make_mut(&mut self.chars_before);
        chars_before.truncate(i + 1);
        let lines_before = Arc::make_mut(&mut self.lines_before);
        lines_before.truncate(i + 1);

        for p in &self.pieces[i..] {
            chars_before.push(chars_before.last().expect("至少有一项") + p.chars);
            lines_before.push(lines_before.last().expect("至少有一项") + p.newlines);
        }
    }

    fn added_bytes(&self, p: &Piece) -> &[u8] {
        &self.added.as_bytes()[p.start as usize..(p.start + p.bytes) as usize]
    }

    /// 返回包含第 `char` 个字符的片段的序号。
    ///
    /// `char` 必须小于总字符数。
    fn piece_at(&self, char: u64) -> usize {
        self.chars_before.partition_point(|&c| c <= char) - 1
    }

    /// 返回片段 `i` 中第 `c` 个字符的（字节偏移，该字符之前的换行数），偏移相对于片段起点。
    fn split_point(&self, i: usize, c: u64) -> (u64, u64) {
        self.cut_point(&self.pieces[i], c)
    }

    /// 返回片段 `p` 中第 `c` 个字符的（片段内字节偏移，之前的换行数）。
    fn cut_point(&self, p: &Piece, c: u64) -> (u64, u64) {
        match p.source {
            Source::Original => {
                let (byte, line) = self.original.locate_char(p.orig_char + c);
                (
                    byte.saturating_sub(p.start).min(p.bytes),
                    line.saturating_sub(p.orig_line).min(p.newlines),
                )
            }
            Source::Added => {
                let bytes = self.added_bytes(p);
                let b = byte_of_char(bytes, c as usize);
                (
                    b as u64,
                    memchr::memchr_iter(b'\n', &bytes[..b]).count() as u64,
                )
            }
        }
    }

    /// 返回第 `char` 个字符所在的位置；`char` 不小于总字符数时返回文本末尾。
    fn locate_char(&self, char: u64) -> Loc {
        if char >= self.total_chars() {
            return Loc {
                piece: self.pieces.len(),
                offset: 0,
            };
        }

        let i = self.piece_at(char);
        let (offset, _) = self.split_point(i, char - self.chars_before[i]);
        Loc { piece: i, offset }
    }

    /// 返回第 `line` 行（从 0 起）行首的（片段内位置，字符偏移）；`line` 超出时取最后一行。
    fn locate_line(&self, line: usize) -> (Loc, u64) {
        let line = (line as u64).min(self.total_newlines());

        if line == 0 {
            return (
                Loc {
                    piece: 0,
                    offset: 0,
                },
                0,
            );
        }

        // `i` 是包含第 `line` 个换行的片段，`k` 是该换行在片段中的序号（从 1 起）。
        let i = self.lines_before[1..].partition_point(|&l| l < line);
        let k = line - self.lines_before[i];
        let p = &self.pieces[i];

        let (offset, chars) = match p.source {
            Source::Original => {
                let (byte, char) = self.original.locate_line(p.orig_line + k);
                (
                    byte.saturating_sub(p.start),
                    char.saturating_sub(p.orig_char),
                )
            }
            Source::Added => {
                let bytes = self.added_bytes(p);
                let at = memchr::memchr_iter(b'\n', bytes)
                    .nth(k as usize - 1)
                    .expect("片段里有这么多换行");
                (at as u64 + 1, char_count(&bytes[..=at]))
            }
        };

        let loc = if offset >= p.bytes {
            Loc {
                piece: i + 1,
                offset: 0,
            }
        } else {
            Loc { piece: i, offset }
        };
        (loc, self.chars_before[i] + chars)
    }

    /// 从 `from` 开始按顺序把文本的字节交给 `f`，`f` 返回 `Break` 时停止。
    ///
    /// 每一块都在完整字符处结束。
    fn stream(&self, from: Loc, mut f: impl FnMut(&[u8]) -> ControlFlow<()>) {
        let mut buf = Vec::new();
        let mut size = FIRST_READ;

        for (i, p) in self.pieces.iter().enumerate().skip(from.piece) {
            let mut offset = if i == from.piece { from.offset } else { 0 };

            match p.source {
                Source::Added => {
                    let bytes = self.added_bytes(p);

                    if f(&bytes[offset as usize..]).is_break() {
                        return;
                    }
                }
                Source::Original => {
                    while offset < p.bytes {
                        let want = ((p.bytes - offset) as usize).min(size);

                        if buf.len() < want {
                            buf.resize(want, 0);
                        }

                        let chunk = self
                            .original
                            .read_aligned(p.start + offset, &mut buf[..want]);
                        let n = chunk.len();

                        // 原文件被截短，该片段剩下的部分无法读取。
                        if n == 0 {
                            break;
                        }

                        if f(chunk).is_break() {
                            return;
                        }

                        offset += n as u64;
                        size = (size * 2).min(CHUNK);
                    }
                }
            }
        }
    }

    /// 对 `a` 到 `b` 覆盖的每个片段调用 `f(片段, 起始字节, 结束字节)`，偏移相对于片段起点。
    fn for_each_range(&self, a: Loc, b: Loc, mut f: impl FnMut(&Piece, u64, u64)) {
        for i in a.piece..(b.piece + 1).min(self.pieces.len()) {
            let p = &self.pieces[i];
            let start = if i == a.piece { a.offset } else { 0 };
            let end = if i == b.piece { b.offset } else { p.bytes };

            if end > start {
                f(p, start, end);
            }
        }
    }

    /// 返回一行的字节（不含 `\n`，最多 `cap` 字节），以及是否读到了换行符。
    fn read_line(&self, line: usize, cap: usize) -> (Vec<u8>, bool) {
        let (loc, _) = self.locate_line(line);
        let mut bytes = Vec::new();
        let mut ended = false;

        self.stream(loc, |chunk| match memchr::memchr(b'\n', chunk) {
            Some(i) => {
                push_capped(&mut bytes, &chunk[..i], cap);
                ended = true;
                ControlFlow::Break(())
            }
            None => {
                push_capped(&mut bytes, chunk, cap);
                if bytes.len() >= cap {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            }
        });

        (bytes, ended)
    }

    /// 单行可访问的字节数上限：存在超长行时为 `line_cap`，否则不限制。
    fn cap(&self) -> usize {
        if self.has_overlong_lines() {
            self.line_cap
        } else {
            usize::MAX
        }
    }

    /// 在第 `start` 个字符处切开其所在的片段，返回以该字符开头的片段的序号。
    ///
    /// `start` 不小于总字符数时不切开，返回片段数。
    fn split(&mut self, start: u64) -> usize {
        if start >= self.total_chars() {
            return self.pieces.len();
        }

        let i = self.piece_at(start);
        let c = start - self.chars_before[i];

        if c == 0 {
            return i;
        }

        let (left, right) = self.cut(self.pieces[i], c);
        let pieces = Arc::make_mut(&mut self.pieces);
        pieces[i] = left;
        pieces.insert(i + 1, right);
        // 切开不改变总数：只在两半之间插入一项前缀和，之后的各项不变。
        let chars_before = Arc::make_mut(&mut self.chars_before);
        chars_before.insert(i + 1, chars_before[i] + left.chars);
        let lines_before = Arc::make_mut(&mut self.lines_before);
        lines_before.insert(i + 1, lines_before[i] + left.newlines);
        i + 1
    }

    /// 把片段 `p` 在第 `c` 个字符处切成两段。
    fn cut(&self, p: Piece, c: u64) -> (Piece, Piece) {
        let (offset, newlines) = self.cut_point(&p, c);
        let left = Piece {
            bytes: offset,
            chars: c,
            newlines,
            ..p
        };
        let right = Piece {
            start: p.start + offset,
            bytes: p.bytes - offset,
            chars: p.chars - c,
            newlines: p.newlines - newlines,
            orig_char: p.orig_char + c,
            orig_line: p.orig_line + newlines,
            ..p
        };
        (left, right)
    }

    /// 一次做完多处修改：`ranges` 是改动之前的（起点、终点、插入的文字），按位置排好、互不重叠。
    ///
    /// 一次遍历旧的片段表拼出新表，最后重算一次前缀和。
    fn replace_sorted(&mut self, ranges: &[(u64, u64, &str)]) {
        let added: Vec<Option<Piece>> = ranges
            .iter()
            .map(|&(_, _, text)| (!text.is_empty()).then(|| self.add(text)))
            .collect();
        let old = std::mem::take(&mut self.pieces);
        let mut out = Vec::with_capacity(old.len() + 2 * ranges.len());
        let mut rest = old.iter().copied();
        // 旧表中尚未处理的部分：当前片段的剩余部分，及其在旧文字中的起点。
        let (mut cur, mut pos) = (rest.next(), 0u64);
        // 把旧文字中到 `to` 为止的部分移入新表（`keep` 为 `true`）或舍弃。
        let mut walk = |to: u64, keep: bool, out: &mut Vec<Piece>| {
            while let Some(p) = cur {
                if pos + p.chars <= to {
                    if keep {
                        out.push(p);
                    }
                    pos += p.chars;
                    cur = rest.next();
                } else {
                    if pos < to {
                        let (left, right) = self.cut(p, to - pos);
                        if keep {
                            out.push(left);
                        }
                        pos = to;
                        cur = Some(right);
                    }
                    break;
                }
            }
        };
        for (&(from, to, _), piece) in ranges.iter().zip(added) {
            walk(from, true, &mut out);
            walk(to, false, &mut out);
            out.extend(piece);
        }
        walk(u64::MAX, true, &mut out);
        self.pieces = Arc::new(out);
        self.rebuild();
    }

    /// 把 `text` 写入新增缓冲，返回指向这段文字的片段。
    fn add(&mut self, text: &str) -> Piece {
        let piece = Piece {
            source: Source::Added,
            start: self.added.len() as u64,
            bytes: text.len() as u64,
            chars: text.chars().count() as u64,
            newlines: memchr::memchr_iter(b'\n', text.as_bytes()).count() as u64,
            orig_char: 0,
            orig_line: 0,
        };
        Arc::make_mut(&mut self.added).push_str(text);
        piece
    }

    fn delete(&mut self, from: u64, to: u64) {
        let a = self.split(from);
        let b = self.split(to);
        Arc::make_mut(&mut self.pieces).drain(a..b);
        self.rebuild_from(a);
    }

    fn insert(&mut self, at: u64, text: &str) {
        let piece = self.add(text);

        // 连续输入：前一个片段正好位于新增缓冲末尾时，直接延长该片段，片段数不增加。
        if at > 0 {
            let i = self.piece_at(at - 1);
            let p = &mut Arc::make_mut(&mut self.pieces)[i];

            if self.chars_before[i] + p.chars == at
                && p.source == Source::Added
                && p.start + p.bytes == piece.start
            {
                p.bytes += piece.bytes;
                p.chars += piece.chars;
                p.newlines += piece.newlines;
                self.rebuild_from(i);
                return;
            }
        }

        let i = self.split(at);
        Arc::make_mut(&mut self.pieces).insert(i, piece);
        self.rebuild_from(i);
    }
}

/// 按 64 字节块重复写出 `count` 个空格或制表符，避免分配临时缓冲。
fn write_repeated(
    writer: &mut io::BufWriter<std::fs::File>,
    byte: u8,
    mut count: usize,
) -> Result<(), crate::tools::format::FormatError> {
    const SPACES: [u8; 64] = [b' '; 64];
    const TABS: [u8; 64] = [b'\t'; 64];
    let fill = if byte == b'\t' { &TABS } else { &SPACES };
    while count > 0 {
        let n = count.min(fill.len());
        writer
            .write_all(&fill[..n])
            .map_err(|e| crate::tools::format::FormatError::Failed(e.to_string()))?;
        count -= n;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
