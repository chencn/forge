//! 大文件外部格式化：流式传输、校验 UTF-8 并统一换行符。

use super::*;

impl Formatter {
    /// 以流式 I/O 运行外部格式化工具处理大文件（> 16 MiB），不把全文载入内存，也不受 64 MiB
    /// `MAX_OUTPUT` 缓冲上限约束。
    ///
    /// 原文通过 [`LargeText::write_to`] 边读边写进子进程标准输入（或同目录临时文件），子进程
    /// 标准输出边校验 UTF-8、去 BOM、统一换行符，边落盘到缓存目录匿名临时文件，结束后并行
    /// 建索引为新的 [`LargeText`]。
    ///
    /// # Errors
    ///
    /// 远端大文件、ESLint 报告模式、找不到程序、工具出错/超时/取消或输出不是合法 UTF-8 时
    /// 返回 [`FormatError`]。
    pub fn run_large(
        &self,
        job: LargeJob,
        cancel: &Cancel,
    ) -> Result<Option<LargeFormatted>, FormatError> {
        use std::io::Write;

        let plan = &self.resolve(&job.plan)?;
        let tool = plan.tool().into_owned();
        if plan.args.iter().any(|a| a == ESLINT_DRY_RUN) {
            return Err(FormatError::Unavailable(
                t!("format-file-too-large").to_owned(),
            ));
        }
        let remote = winc_backend::is_remote(&plan.file);
        if remote {
            return Err(FormatError::Unavailable(
                t!("format-file-too-large").to_owned(),
            ));
        }

        let program = self.locate_program(plan, &tool)?;

        let file = plan.file.clone();
        let temp = if uses_temp_file(&plan.args) {
            Some(copy_of(plan, &job.text)?)
        } else {
            None
        };

        // 读磁盘文件的命令处理副本，见 `passed.rs`。
        let snapshot = if temp.is_none() && passes_file(&plan.args) {
            Some(copy_of(plan, &job.text)?)
        } else {
            None
        };
        let (mut command, args) = self.build_command(
            plan,
            &program,
            &file,
            temp.as_ref().map(temp::TempFile::path),
            snapshot.as_ref().map(temp::TempFile::path),
            &[],
        );

        let stdin_writer: Option<process::StdinWriter> = if temp.is_some() {
            None
        } else {
            let input_text = job
                .text
                .try_clone()
                .map_err(|e| FormatError::Failed(e.to_string()))?;
            Some(Box::new(move |stdin| {
                let mut writer = std::io::BufWriter::with_capacity(128 << 10, stdin);
                let _ = input_text.write_to(&mut writer);
                let _ = writer.flush();
            }))
        };

        let max_output = job.text.total_bytes().saturating_mul(4).max(256 << 20);
        let scratch =
            LargeText::open_formatted_scratch().map_err(|e| FormatError::Failed(e.to_string()))?;
        let norm = Arc::new(Mutex::new(Some(NormalizeWriter::new(
            scratch,
            job.line_ending,
            max_output,
        ))));
        let sink_norm = Arc::clone(&norm);
        let use_temp = temp.is_some();
        let stdout_sink: process::StdoutSink = if use_temp {
            Box::new(|_| Ok(()))
        } else {
            Box::new(move |chunk| {
                let mut guard = sink_norm.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(writer) = guard.as_mut() {
                    writer.push(chunk)?;
                }
                Ok(())
            })
        };

        let (status, stderr_bytes) =
            process::run_streaming(&mut command, stdin_writer, stdout_sink, job.timeout, cancel)
                .map_err(|e| match e {
                    RunError::TooLarge => FormatError::Failed(t!(
                        "format-output-too-large",
                        tool = tool.as_str(),
                        size = max_output >> 20
                    )),
                    other => map_run_error(other, &tool, job.timeout),
                })?;

        let stderr = winc_backend::local::decode_console_output(&stderr_bytes);
        let name = display_name(&plan.file);
        let transcript = || build_transcript(&tool, &args, &name, status, &stderr);

        if !status.success() {
            return Err(tool_failed(&tool, &name, status, &stderr, transcript()));
        }

        let mut writer = norm
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or_else(|| FormatError::Failed(t!("format-no-output", tool = tool.as_str())))?;

        let mut rewritten = None;
        if let Some(snapshot) = &snapshot {
            let mut after = snapshot.open().map_err(|e| temp_file_failed(&e))?;
            let same = job.text.equals_file(&mut after);
            if !same.map_err(|e| temp_file_failed(&e))? {
                rewritten = Some(snapshot);
                // 标准输出里是处理情况，结果从副本读。
                let scratch = LargeText::open_formatted_scratch()
                    .map_err(|e| FormatError::Failed(e.to_string()))?;
                writer = NormalizeWriter::new(scratch, job.line_ending, max_output);
            }
        }
        if let Some(result) = temp.as_ref().or(rewritten) {
            push_file(&mut writer, result, &tool, max_output)?;
        }

        let (out, bytes, lines, not_utf8) = writer
            .finish()
            .map_err(|e| FormatError::Failed(e.to_string()))?;

        // 副本没有被改写、输出又不到原文的一半：打印的是处理情况，内容没有变化。
        if snapshot.is_some() && rewritten.is_none() && bytes < job.text.total_bytes() / 2 {
            return Ok(None);
        }
        if not_utf8 {
            return Err(FormatError::Failed(t!(
                "format-output-not-utf8",
                tool = tool.as_str()
            )));
        }
        if bytes == 0 {
            let message = t!("format-no-output", tool = tool.as_str());
            return Err(if stderr.trim().is_empty() {
                FormatError::Failed(message)
            } else {
                FormatError::Tool {
                    message,
                    output: transcript(),
                }
            });
        }
        if job.text.original_changed() {
            return Err(FormatError::Failed(
                t!("editor-original-changed").to_owned(),
            ));
        }

        let mut out = out;
        if bytes == job.text.total_bytes() {
            out.flush()
                .map_err(|e| FormatError::Failed(e.to_string()))?;
            let mut file = out
                .into_inner()
                .map_err(|e| FormatError::Failed(e.into_error().to_string()))?;
            if job
                .text
                .equals_file(&mut file)
                .map_err(|e| FormatError::Failed(e.to_string()))?
            {
                return Ok(None);
            }
            out = std::io::BufWriter::with_capacity(128 << 10, file);
        }

        let formatted = job
            .text
            .finish_formatted(out)
            .map_err(|e| FormatError::Failed(e.to_string()))?;
        Ok(Some(LargeFormatted {
            text: formatted,
            lines,
            tool,
        }))
    }
}

/// 在 `plan` 的文件旁创建内容为 `text` 的临时文件。
fn copy_of(plan: &Plan, text: &LargeText) -> Result<temp::TempFile, FormatError> {
    use std::io::Write;

    let created = temp::TempFile::create_with(&plan.file, |f| {
        let mut writer = std::io::BufWriter::with_capacity(128 << 10, f);
        text.write_to(&mut writer)?;
        writer.flush()
    });
    created.map_err(|e| temp_file_failed(&e))
}

/// 把工具写在 `file` 中的结果送进 `writer`。
fn push_file<W: std::io::Write>(
    writer: &mut NormalizeWriter<W>,
    file: &temp::TempFile,
    tool: &str,
    max_output: u64,
) -> Result<(), FormatError> {
    use std::io::Read;

    let mut reader = file.open().map_err(|e| temp_file_failed(&e))?;
    let mut buf = vec![0u8; 128 << 10];
    loop {
        let n = reader.read(&mut buf).map_err(|e| temp_file_failed(&e))?;
        if n == 0 {
            return Ok(());
        }
        writer.push(&buf[..n]).map_err(|e| {
            if e.kind() == std::io::ErrorKind::FileTooLarge {
                let size = max_output >> 20;
                FormatError::Failed(t!("format-output-too-large", tool = tool, size = size))
            } else {
                FormatError::Failed(e.to_string())
            }
        })?;
    }
}

/// 流式规范化外部工具输出：跳过开头可选 UTF-8 BOM、跨块校验 UTF-8、统一换行符并统计行数。
struct NormalizeWriter<W: std::io::Write> {
    out: W,
    target: &'static [u8],
    max_bytes: u64,
    bom_pos: u8,
    utf8_tail: [u8; 4],
    utf8_tail_len: usize,
    pending_cr: bool,
    not_utf8: bool,
    bytes: u64,
    lines: u64,
}

impl<W: std::io::Write> NormalizeWriter<W> {
    fn new(out: W, ending: LineEnding, max_bytes: u64) -> Self {
        Self {
            out,
            target: ending.as_str().as_bytes(),
            max_bytes,
            bom_pos: 0,
            utf8_tail: [0; 4],
            utf8_tail_len: 0,
            pending_cr: false,
            not_utf8: false,
            bytes: 0,
            lines: 0,
        }
    }

    fn push(&mut self, mut chunk: &[u8]) -> std::io::Result<()> {
        if self.not_utf8 || chunk.is_empty() {
            return Ok(());
        }
        if self.bom_pos < 3 {
            const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
            while !chunk.is_empty() && (self.bom_pos as usize) < 3 {
                if chunk[0] == BOM[self.bom_pos as usize] {
                    self.bom_pos += 1;
                    chunk = &chunk[1..];
                } else {
                    let prefix = &BOM[..self.bom_pos as usize];
                    self.bom_pos = 3;
                    if !prefix.is_empty() {
                        self.push_utf8(prefix)?;
                    }
                    break;
                }
            }
            if chunk.is_empty() {
                return Ok(());
            }
        }
        self.push_utf8(chunk)
    }

    fn push_utf8(&mut self, chunk: &[u8]) -> std::io::Result<()> {
        let mut slice = chunk;
        if self.utf8_tail_len > 0 {
            let mut combined = [0u8; 8];
            combined[..self.utf8_tail_len].copy_from_slice(&self.utf8_tail[..self.utf8_tail_len]);
            let take = slice.len().min(4);
            combined[self.utf8_tail_len..self.utf8_tail_len + take].copy_from_slice(&slice[..take]);
            let total = self.utf8_tail_len + take;
            let complete = crate::document::large::complete_prefix(&combined[..total]);
            if complete == 0 {
                if total >= 4 {
                    self.not_utf8 = true;
                    return Ok(());
                }
                self.utf8_tail[..total].copy_from_slice(&combined[..total]);
                self.utf8_tail_len = total;
                return Ok(());
            }
            if std::str::from_utf8(&combined[..complete]).is_err() {
                self.not_utf8 = true;
                return Ok(());
            }
            self.write_normalized(&combined[..complete])?;
            let consumed_from_slice = complete.saturating_sub(self.utf8_tail_len);
            self.utf8_tail_len = 0;
            slice = &slice[consumed_from_slice..];
        }

        let complete = crate::document::large::complete_prefix(slice);
        let head = &slice[..complete];
        let tail = &slice[complete..];
        if !head.is_empty() {
            if std::str::from_utf8(head).is_err() {
                self.not_utf8 = true;
                return Ok(());
            }
            self.write_normalized(head)?;
        }
        if !tail.is_empty() {
            if tail.len() >= 4 {
                self.not_utf8 = true;
                return Ok(());
            }
            self.utf8_tail[..tail.len()].copy_from_slice(tail);
            self.utf8_tail_len = tail.len();
        }
        Ok(())
    }

    fn write_normalized(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let mut start = 0;
        for (i, &b) in bytes.iter().enumerate() {
            if self.pending_cr {
                self.pending_cr = false;
                if b == b'\n' {
                    self.emit_newline()?;
                    start = i + 1;
                    continue;
                }
                self.emit_newline()?;
            }
            if b == b'\r' {
                if i > start {
                    self.emit_raw(&bytes[start..i])?;
                }
                self.pending_cr = true;
                start = i + 1;
            } else if b == b'\n' {
                if i > start {
                    self.emit_raw(&bytes[start..i])?;
                }
                self.emit_newline()?;
                start = i + 1;
            }
        }
        if start < bytes.len() {
            self.emit_raw(&bytes[start..])?;
        }
        Ok(())
    }

    fn emit_raw(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let next = self.bytes.saturating_add(bytes.len() as u64);
        if next > self.max_bytes {
            return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
        }
        self.out.write_all(bytes)?;
        self.bytes = next;
        Ok(())
    }

    fn emit_newline(&mut self) -> std::io::Result<()> {
        let next = self.bytes.saturating_add(self.target.len() as u64);
        if next > self.max_bytes {
            return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
        }
        self.out.write_all(self.target)?;
        self.bytes = next;
        self.lines += 1;
        Ok(())
    }

    fn finish(mut self) -> std::io::Result<(W, u64, u64, bool)> {
        if self.bom_pos > 0 && self.bom_pos < 3 {
            self.not_utf8 = true;
        }
        if self.utf8_tail_len > 0 {
            self.not_utf8 = true;
        }
        if !self.not_utf8 && self.pending_cr {
            self.emit_newline()?;
        }
        if self.bytes > 0 {
            self.lines = self.lines.max(1);
        }
        Ok((self.out, self.bytes, self.lines, self.not_utf8))
    }
}
