//! 磁盘上的原文：分段并行扫描以建立检查点索引，按行号或字符位置定位并读取字节。
//!
//! 远端的原文先复制到本机（[`Mirror`]）：界面线程上按需读取的都是本机的副本。

use super::*;

/// 原文件中某一行行首的位置记录。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Checkpoint {
    /// 行号（从 0 起）。
    pub(super) line: u64,
    /// 行首的字节偏移，相对于内容起点（不含 BOM）。
    pub(super) byte: u64,
    /// 行首的字符偏移（从 0 起）。
    pub(super) char: u64,
}

/// 远端文件在本机的副本：[`Original::file`] 指向副本，内容都从副本读取；远端的文件只用来核对
/// 原有的末尾、取回末尾追加的内容（见 `LargeText::grow`）。
pub(super) struct Mirror {
    /// 远端的文件。
    remote: Handle,
    /// 本机的副本，可写：取回的追加内容写在副本的同一位置。
    copy: Arc<std::fs::File>,
}

impl Mirror {
    /// 创建副本 `copy`（内容已与 `remote` 相同）对应的记录。
    pub(super) fn new(remote: Handle, copy: std::fs::File) -> Self {
        Self {
            remote,
            copy: Arc::new(copy),
        }
    }

    /// 取回远端文件字节偏移 `from..to` 的内容，写到副本的同一位置；应在后台线程调用。
    pub(super) fn fetch(&self, from: u64, to: u64) -> io::Result<()> {
        let mut buf = vec![0; CHUNK];
        let mut at = from;
        while at < to {
            let want = usize::try_from(to - at).map_or(buf.len(), |n| n.min(buf.len()));
            let n = self.remote.read_full(at, &mut buf[..want])?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            winc_backend::local::write_at(&self.copy, at, &buf[..n])?;
            at += n as u64;
        }
        Ok(())
    }

    fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            remote: self.remote.try_clone()?,
            copy: Arc::clone(&self.copy),
        })
    }
}

/// 磁盘上的原文件及其行索引。
pub(super) struct Original {
    pub(super) file: Handle,
    /// 原文在远端时，本机副本与远端文件的对应；`file` 指向副本。
    pub(super) mirror: Option<Mirror>,
    /// 文件开头是否有 UTF-8 BOM。
    pub(super) bom: bool,
    /// 内容在文件中的起点（字节偏移）：有 BOM 时跳过它。
    pub(super) base: u64,
    /// 建索引时文件的大小（字节），与 `mtime` 一起用于发现外部修改。
    pub(super) size: u64,
    /// 建索引时文件的修改时间。
    pub(super) mtime: Option<Stamp>,
    /// 扫描到的内容字节数（不含 BOM）。
    pub(super) len: u64,
    /// 扫描到的内容字符数。
    pub(super) chars: u64,
    /// 扫描到的内容中的换行数（`\n` 的个数）。
    pub(super) newlines: u64,
    /// 检查点，行号和字符偏移均升序。
    pub(super) checkpoints: Arc<Vec<Checkpoint>>,
    /// 超长行内部的位置记录，字符偏移升序；`line` 是所在行的行号。
    ///
    /// 检查点只设在行首，按字符位置查找时最多要从行首读到目标。超长行可达数 MB，
    /// 因此在行内每隔一个读取块（[`CHUNK`]）另记一处，查找时最多读一个读取块。
    pub(super) marks: Arc<Vec<Checkpoint>>,
    /// 内容是否全部是合法的 UTF-8。
    pub(super) utf8: bool,
    /// 内容中第一个换行是否为 `\r\n`。
    pub(super) crlf: bool,
    /// 最长一行的字节数（不含 `\n`）。
    pub(super) longest_line: u64,
    /// 建索引时内容开头的最多 4 KiB。
    ///
    /// `tail` 只能发现末尾未变，当文件被整个重写且新内容的末尾恰好与旧内容相同时，`tail`
    /// 仍然匹配，但行索引已经失效。同时核对开头可排除这种情况：整个重写后开头通常也不同；
    /// 文件大于 8 KiB 时开头和末尾合计覆盖 8 KiB，更难以同时伪造。
    pub(super) head: Vec<u8>,
    /// 建索引时内容末尾的最多 4 KiB。
    ///
    /// 发现外部修改时文件已经改变，`Original` 里只剩当时的行索引。`grow` 用这份记录确认
    /// 原有的末尾没有变动；重新读取文件得到的已是修改后的内容，无法用于比较。
    pub(super) tail: Arc<Vec<u8>>,
    /// 最近换算过的字符位置：字符偏移到（字节偏移，所在行号），见 [`MEMO_CAP`]。
    ///
    /// 原文的内容不变，这些位置就一直有效：末尾追加的内容不改变已有字符的位置。
    memo: Mutex<std::collections::BTreeMap<u64, (u64, u64)>>,
}

/// 一段内容的扫描结果。
///
/// 检查点的行号和字符偏移相对于该段开头，字节偏移相对于内容起点（不含 BOM）。
pub(super) struct Segment {
    pub(super) checkpoints: Vec<Checkpoint>,
    /// 超长行内部的位置记录，坐标的含义同 `checkpoints`。
    pub(super) marks: Vec<Checkpoint>,
    /// 段内换行数（个，`\n` 的个数）。
    pub(super) newlines: u64,
    /// 段内字符数（个，非法字节按一个字符计）。
    pub(super) chars: u64,
    /// 实际扫描到的位置（字节偏移）。
    ///
    /// 文件在扫描中被截短时小于计划的终点。
    pub(super) end: u64,
    /// 段内内容是否全部是合法 UTF-8。
    pub(super) utf8: bool,
    /// 段内第一个换行是否为 `\r\n`；段内没有换行时为 `None`。
    pub(super) first_crlf: Option<bool>,
    /// 段内最长一行的字节数（字节，不含 `\n`）。
    pub(super) longest_line: u64,
}

impl Original {
    /// 复制结构体：另建一个指向同一文件的文件句柄，其余字段原样复制。
    pub(super) fn try_clone(&self) -> io::Result<Self> {
        Ok(Self {
            file: self.file.try_clone()?,
            mirror: self.mirror.as_ref().map(Mirror::try_clone).transpose()?,
            checkpoints: self.checkpoints.clone(),
            marks: self.marks.clone(),
            head: self.head.clone(),
            tail: self.tail.clone(),
            memo: Mutex::default(),
            ..*self
        })
    }

    /// 记下第 `char` 个字符在（字节偏移 `byte`，所在行号 `line`）。
    fn remember(&self, char: u64, byte: u64, line: u64) {
        let mut memo = self.memo.lock().unwrap_or_else(PoisonError::into_inner);
        if memo.len() >= MEMO_CAP {
            memo.clear();
        }
        memo.insert(char, (byte, line));
    }

    /// 原文实际所在的文件：远端的原文是远端的文件，否则是 `file`。
    pub(super) fn source(&self) -> &Handle {
        self.mirror
            .as_ref()
            .map_or(&self.file, |mirror| &mirror.remote)
    }

    /// 原有内容的开头（最多 4 KiB）是否与建索引时记录的 `head` 相同；远端的原文与远端的文件
    /// 比较。
    ///
    /// 与 [`tail_intact`] 配合使用：仅核对末尾时，整体重写但末尾恰好相同的文件无法发现；
    /// 同时核对开头，可排除这种情况，避免对失效的行索引继续使用。
    pub(super) fn head_intact(&self) -> bool {
        let check = self.head.len();
        let mut now = vec![0; check];
        self.source()
            .read_full(self.base, &mut now)
            .is_ok_and(|n| n == check && now == self.head)
    }

    /// 原有内容的末尾（最多 4 KiB）是否与建索引时记录的 `tail` 相同；远端的原文与远端的文件
    /// 比较。
    ///
    /// 相同时认定原有内容没有变化，文件变长只是因为在末尾追加了内容。
    pub(super) fn tail_intact(&self) -> bool {
        tail_intact(self.source(), self.base, self.len, &self.tail)
    }

    /// 打开 `file` 并按 `workers` 个线程分段扫描并建立索引（实际线程数见 [`LargeText::open`]）。
    pub(super) fn open(
        file: Handle,
        workers: u64,
        progress: Option<&ReadProgress>,
    ) -> io::Result<Self> {
        let metadata = file.metadata()?;
        let mut head = [0u8; 3];
        let bom = file.read_full(0, &mut head)? == 3 && head == UTF8_BOM;
        let base = if bom { 3 } else { 0 };

        let mut original = Original {
            file,
            mirror: None,
            bom,
            base,
            size: metadata.len,
            mtime: metadata.modified,
            len: metadata.len.saturating_sub(base),
            chars: 0,
            newlines: 0,
            checkpoints: Arc::default(),
            marks: Arc::default(),
            utf8: true,
            crlf: false,
            longest_line: 0,
            head: Vec::new(),
            tail: Arc::default(),
            memo: Mutex::default(),
        };
        original.index(workers, progress)?;
        Ok(original)
    }

    /// 把内容切成约 `count` 段并行扫描，再按顺序合并各段的检查点。
    fn index(&mut self, count: u64, progress: Option<&ReadProgress>) -> io::Result<()> {
        let bounds = segment_bounds(&self.file, self.base, self.len, count)?;
        let stride = CheckpointStride::for_len(self.len);

        // 每段使用一个后台线程；线程不能借用 `self.file`，因此克隆文件句柄后以 `Arc` 共享。
        let file = Arc::new(self.file.try_clone()?);
        let (base, parts) = (self.base, bounds.len() - 1);
        let bounds: Arc<[u64]> = bounds.into();
        let progress = progress.cloned();
        let segments = crate::background::split(parts, parts, move |i| {
            scan_segment(
                &file,
                base,
                bounds[i],
                bounds[i + 1],
                stride,
                progress.as_ref(),
            )
        })
        .into_iter()
        .collect::<io::Result<Vec<_>>>()?;

        let total: usize = segments.iter().map(|s| s.checkpoints.len()).sum();
        let mut checkpoints = Vec::with_capacity(total);
        let mut marks = Vec::new();
        let (mut line, mut char) = (0, 0);

        for segment in &segments {
            let shift = |c: &Checkpoint| Checkpoint {
                line: line + c.line,
                byte: c.byte,
                char: char + c.char,
            };
            checkpoints.extend(segment.checkpoints.iter().map(shift));
            marks.extend(segment.marks.iter().map(shift));
            line += segment.newlines;
            char += segment.chars;
            self.utf8 &= segment.utf8;
            self.longest_line = self.longest_line.max(segment.longest_line);
        }

        self.checkpoints = Arc::new(checkpoints);
        self.marks = Arc::new(marks);
        self.crlf = segments.iter().find_map(|s| s.first_crlf).unwrap_or(false);
        self.len = segments.last().map_or(0, |s| s.end);
        // 记录内容开头和末尾的最多 4 KiB，供 `grow` 与文件当前的内容比较。
        let check = self.len.min(4 << 10) as usize;
        let mut head = vec![0; check];
        if self.file.read_full(self.base, &mut head).is_ok() {
            self.head = head;
        }
        let mut tail = vec![0; check];
        if self
            .file
            .read_full(self.base + self.len - check as u64, &mut tail)
            .is_ok()
        {
            self.tail = Arc::new(tail);
        }
        self.newlines = line;
        self.chars = char;
        Ok(())
    }

    /// 读取内容中从 `offset`（字节偏移）开始的字节，不超过建索引时的长度；返回读到的字节数。
    ///
    /// 读取出错时按已到达末尾处理，返回 0。
    pub(super) fn read(&self, offset: u64, buf: &mut [u8]) -> usize {
        let available = self.len.saturating_sub(offset).min(buf.len() as u64) as usize;
        self.file
            .read_full(self.base + offset, &mut buf[..available])
            .unwrap_or(0)
    }

    /// 从 `offset` 读取一块，末尾被截断的多字节字符不计入返回的切片；到达末尾时返回空切片。
    pub(super) fn read_aligned<'b>(&self, offset: u64, buf: &'b mut [u8]) -> &'b [u8] {
        let n = self.read(offset, buf);
        let take = if n < buf.len() {
            n
        } else {
            complete_prefix(&buf[..n]).max(1)
        };
        &buf[..take]
    }

    /// 返回满足 `before` 的最后一个检查点；没有满足条件的检查点时返回第一个检查点。
    fn checkpoint_by(&self, before: impl Fn(&Checkpoint) -> bool) -> Checkpoint {
        self.checkpoints[self.checkpoints.partition_point(before).saturating_sub(1)]
    }

    /// 返回第 `line` 行（从 0 起）行首的（字节偏移，字符偏移）；`line` 超出时取最后一行。
    pub(super) fn locate_line(&self, line: u64) -> (u64, u64) {
        let line = line.min(self.newlines);
        let mut at = self.checkpoint_by(|c| c.line <= line);
        // 超长行的下一行行首恰好有检查点，无需读取；逐行跳过超长行时每行都会执行此分支。
        if at.line == line {
            return (at.byte, at.char);
        }
        let mut buf = [0u8; PROBE];

        while at.line < line {
            let chunk = self.read_aligned(at.byte, &mut buf);

            // 文件被截短，读不到足够的行。
            if chunk.is_empty() {
                break;
            }

            let need = (line - at.line) as usize;

            match memchr::memchr_iter(b'\n', chunk).nth(need - 1) {
                Some(i) => {
                    at = Checkpoint {
                        line,
                        byte: at.byte + i as u64 + 1,
                        char: at.char + char_count(&chunk[..=i]),
                    };
                }
                None => {
                    at.line += memchr::memchr_iter(b'\n', chunk).count() as u64;
                    at.char += char_count(chunk);
                    at.byte += chunk.len() as u64;
                }
            }
        }

        (at.byte, at.char)
    }

    /// 返回第 `char` 个字符的（字节偏移，所在行号）；`char` 超出时取末尾。
    pub(super) fn locate_char(&self, char: u64) -> (u64, u64) {
        let char = char.min(self.chars);
        let mut at = self.checkpoint_by(|c| c.char <= char);
        // 目标在超长行内部时，从行内最近的位置记录开始读。
        let i = self.marks.partition_point(|m| m.char <= char);
        if let Some(mark) = i.checked_sub(1).map(|i| self.marks[i])
            && mark.byte > at.byte
        {
            at = mark;
        }
        // 记住的位置比检查点更近时从它开始；每帧换算同样的位置，往往正好命中。
        let near = (self.memo.lock().unwrap_or_else(PoisonError::into_inner))
            .range(..=char)
            .next_back()
            .map(|(&char, &(byte, line))| Checkpoint { line, byte, char });
        if let Some(near) = near.filter(|near| near.byte > at.byte) {
            at = near;
        }
        let mut buf = [0u8; PROBE];

        while at.char < char {
            let need = usize::try_from(char - at.char).unwrap_or(usize::MAX);
            // 目标通常离检查点不远：只读装得下这些字符的字节，不必读满整块再校验。
            let want = need.saturating_mul(4).clamp(MIN_LOCATE_READ, PROBE);
            let chunk = self.read_aligned(at.byte, &mut buf[..want]);

            if chunk.is_empty() {
                break;
            }

            let (take, chars) = take_chars(chunk, need);

            at.line += memchr::memchr_iter(b'\n', &chunk[..take]).count() as u64;
            at.char += chars as u64;
            at.byte += take as u64;
        }

        // 文件被截短而没有到达目标时，位置不可靠，不记。
        if at.char == char {
            self.remember(char, at.byte, at.line);
        }
        (at.byte, at.line)
    }
}

/// 检查原文末尾是否与打开时相同。转码副本的字节位置不同，要核对原文的字节。
pub(super) fn tail_intact(file: &Handle, base: u64, len: u64, tail: &[u8]) -> bool {
    let check = len.min(4 << 10);
    let mut now = vec![0; check as usize];
    file.read_full(base + len - check, &mut now)
        .is_ok_and(|n| n == now.len() && now == tail)
}

/// 返回各段的分界字节偏移（含起点 0 和终点 `len`）。
///
/// 分界点从等分点后移到下一个换行之后，使每段都从行首开始；无法后移的分界点被舍弃。
fn segment_bounds(file: &Handle, base: u64, len: u64, count: u64) -> io::Result<Vec<u64>> {
    let mut bounds = vec![0];
    let mut buf = [0u8; PROBE];

    for k in 1..count {
        let last = *bounds.last().expect("至少有起点");
        let mut at = (((u128::from(len) * u128::from(k)) / u128::from(count)) as u64).max(last);

        while at < len {
            let n = file.read_full(base + at, &mut buf[..(len - at).min(PROBE as u64) as usize])?;

            if n == 0 {
                at = len;
                break;
            }

            if let Some(i) = memchr::memchr(b'\n', &buf[..n]) {
                at += i as u64 + 1;
                break;
            }

            at += n as u64;
        }

        // 其后没有换行，后面的等分点也找不到。
        if at >= len {
            break;
        }
        bounds.push(at);
    }

    bounds.push(len);
    Ok(bounds)
}

/// 检查点步长：4 GiB 以内保持默认 4 KiB / 64 KiB，超大文件按大小自适应放大，
/// 把检查点内存控制在约 24 MiB 以内（1M 条 × 24 B）。
#[derive(Debug, Clone, Copy)]
pub(super) struct CheckpointStride {
    min_bytes: u64,
    max_bytes: u64,
}

impl CheckpointStride {
    pub(super) fn for_len(len: u64) -> Self {
        const MAX_CHECKPOINTS: u64 = 1 << 20;
        let min_bytes = (len / MAX_CHECKPOINTS).max(CHECKPOINT_MIN_BYTES);
        let max_bytes = min_bytes.saturating_mul(16).max(CHECKPOINT_BYTES);
        Self {
            min_bytes,
            max_bytes,
        }
    }
}

/// 扫描内容中 `from..to`（字节偏移）这一段：设置检查点、统计换行和字符、找出最长的行、校验 UTF-8。
///
/// `from` 必须是行首。
pub(super) fn scan_segment(
    file: &Handle,
    base: u64,
    from: u64,
    to: u64,
    stride: CheckpointStride,
    progress: Option<&ReadProgress>,
) -> io::Result<Segment> {
    // 相邻检查点至少相距 `stride.min_bytes`，个数不超过这个上界：一次分配到位，不扩容。
    let mut checkpoints = Vec::with_capacity(((to - from) / stride.min_bytes) as usize + 1);
    let mut last = Checkpoint {
        line: 0,
        byte: from,
        char: 0,
    };
    checkpoints.push(last);

    let mut segment = Segment {
        checkpoints,
        marks: Vec::new(),
        newlines: 0,
        chars: 0,
        end: from,
        utf8: true,
        first_crlf: None,
        longest_line: 0,
    };
    let mut buf = vec![0u8; SCAN_CHUNK];
    let mut line_start = from;

    while segment.end < to {
        let want = ((to - segment.end) as usize).min(SCAN_CHUNK);
        let n = file.read_full(base + segment.end, &mut buf[..want])?;

        if n == 0 {
            break;
        }

        // 读到的内容按 `CHUNK` 一块依次处理。
        let mut done = 0;
        while done < n {
            let size = (n - done).min(CHUNK);
            // 块尾被截断的多字节字符留给下一块，使每块都能单独校验和统计字符。
            let take = if n < SCAN_CHUNK && done + size == n {
                size
            } else {
                complete_prefix(&buf[done..done + size])
            };
            // 读满的内容末尾只剩不完整的字符：留给下一次读取。
            if take == 0 && done > 0 {
                break;
            }
            let take = take.max(1);
            let chunk = &buf[done..done + take];
            done += take;
            // 全是 ASCII 的块字符数等于字节数，不必逐字节数。
            let ascii = chunk.is_ascii();
            let valid = ascii || std::str::from_utf8(chunk).is_ok();
            let count = |bytes: &[u8]| {
                if ascii {
                    bytes.len() as u64
                } else if valid {
                    count_valid(bytes)
                } else {
                    char_count(bytes)
                }
            };
            let mut counted = 0;
            segment.utf8 &= valid;

            for i in memchr::memchr_iter(b'\n', chunk) {
                let at = segment.end + i as u64;
                segment
                    .first_crlf
                    .get_or_insert(i > 0 && chunk[i - 1] == b'\r');
                segment.longest_line = segment.longest_line.max(at - line_start);
                segment.newlines += 1;
                line_start = at + 1;

                let bytes = line_start - last.byte;
                if (segment.newlines - last.line >= CHECKPOINT_LINES && bytes >= stride.min_bytes)
                    || bytes >= stride.max_bytes
                {
                    segment.chars += count(&chunk[counted..=i]);
                    counted = i + 1;
                    last = Checkpoint {
                        line: segment.newlines,
                        byte: line_start,
                        char: segment.chars,
                    };
                    segment.checkpoints.push(last);
                }
            }

            segment.chars += count(&chunk[counted..]);
            segment.end += take as u64;
            if let Some(progress) = progress {
                progress.add(take as u64);
            }

            // 块尾位于一行中间，且距这一行最近的记录已超过 `stride.max_bytes`：在块尾记录位置。
            let recorded = segment
                .marks
                .last()
                .map_or(last.byte, |m| m.byte.max(last.byte));
            if segment.end > line_start && segment.end - recorded >= stride.max_bytes {
                segment.marks.push(Checkpoint {
                    line: segment.newlines,
                    byte: segment.end,
                    char: segment.chars,
                });
            }
        }
    }

    segment.longest_line = segment.longest_line.max(segment.end - line_start);
    Ok(segment)
}
