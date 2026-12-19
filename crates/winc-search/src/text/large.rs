//! 大文件与普通文件使用相同的编码判断，分块校验和解码。

use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use winc_backend::fs::Handle;

use super::{
    DETECT_SAMPLE, Encoding, UTF8_BOM, Utf8Counts, codec_and_bom, guess_legacy, region,
    unicode_encoding,
};

/// 识别出的大文件编码，以及读取时是否需要解码。
pub struct FileEncoding {
    /// 用于显示及写回的编码；损坏的输入记为 [`Encoding::Lossy`]。
    pub encoding: Encoding,
    /// 需要解码时的解码器和开头要跳过的 BOM 字节数；文件可直接按 UTF-8 读取时为 `None`。
    decode: Option<(&'static encoding_rs::Encoding, u64)>,
}

impl FileEncoding {
    /// 返回把 `file` 解码成 UTF-8 的读取器；文件可直接按 UTF-8 读取时返回 `None`。
    pub fn reader<'a>(
        &self,
        file: &'a Handle,
        size: u64,
        check: &'a dyn Fn() -> io::Result<()>,
    ) -> Option<Decoding<'a>> {
        let (codec, skip) = self.decode?;
        Some(Decoding {
            file,
            size,
            at: skip,
            check,
            decoder: codec.new_decoder_without_bom_handling(),
            input: vec![0; DETECT_SAMPLE],
            output: Vec::new(),
            pos: 0,
            done: skip == size,
            damaged: false,
        })
    }
}

/// 自动识别，或核对用户指定的字符编码。调用者负责区分二进制文件。
///
/// # Errors
///
/// 取消（`check` 返回错误）、原文件读取失败或变短，或指定的是 Unicode 转义时返回错误。
pub fn file_encoding(
    file: &Handle,
    size: u64,
    chosen: Option<Encoding>,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<FileEncoding> {
    let read = |at: u64, buf: &mut [u8]| read_block(file, size, at, buf, check);
    let mut input = vec![0; DETECT_SAMPLE];
    let head = read(0, &mut input)?;
    let marked = unicode_encoding(&input[..head]);
    let specified = chosen.or(marked);
    let skip = specified
        .map(Encoding::bom)
        .filter(|bom| input[..head].starts_with(bom))
        .unwrap_or_default()
        .len() as u64;
    // 明确选择无 BOM 的 UTF-8 时，开头的 U+FEFF 属于内容，不能由原文索引跳过。
    let keep_bom = chosen == Some(Encoding::Utf8) && marked == Some(Encoding::Utf8Bom);
    let encoding = match specified {
        Some(Encoding::UnicodeEscapes { .. }) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unicode escapes are not a character encoding",
            ));
        }
        Some(e @ (Encoding::Utf8 | Encoding::Utf8Bom)) if !keep_bom => {
            detect(size, &mut input, read, Some(e))?
        }
        Some(e) => e,
        None => detect(size, &mut input, read, None)?,
    };
    let direct = matches!(
        encoding,
        Encoding::Utf8 | Encoding::Utf8Bom | Encoding::Lossy | Encoding::Binary
    );
    Ok(FileEncoding {
        encoding,
        decode: (keep_bom || !direct).then(|| (codec_and_bom(encoding).0, skip)),
    })
}

/// 把文件按识别出的编码逐块解码成 UTF-8 的读取器，见 [`FileEncoding::reader`]。
pub struct Decoding<'a> {
    file: &'a Handle,
    size: u64,
    /// 下一块在文件中的偏移。
    at: u64,
    check: &'a dyn Fn() -> io::Result<()>,
    decoder: encoding_rs::Decoder,
    input: Vec<u8>,
    /// 已解码、尚未读走的内容是 `output[pos..]`。
    output: Vec<u8>,
    pos: usize,
    done: bool,
    damaged: bool,
}

impl Decoding<'_> {
    /// 已读到的部分是否有无法解码的字节（替换为 U+FFFD）。
    pub fn damaged(&self) -> bool {
        self.damaged
    }

    /// 读入并解码下一块。
    fn fill(&mut self) -> io::Result<()> {
        let n = read_block(self.file, self.size, self.at, &mut self.input, self.check)?;
        self.at += n as u64;
        self.done = self.at == self.size;
        let most = (self.decoder)
            .max_utf8_buffer_length(n)
            .ok_or_else(|| io::Error::other("decoded block is too large"))?;
        self.output.resize(most, 0);
        let (_, _, written, errors) =
            (self.decoder).decode_to_utf8(&self.input[..n], &mut self.output, self.done);
        self.output.truncate(written);
        self.pos = 0;
        self.damaged |= errors;
        Ok(())
    }
}

impl Read for Decoding<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.pos == self.output.len() {
            if self.done {
                return Ok(0);
            }
            self.fill()?;
        }
        let n = buf.len().min(self.output.len() - self.pos);
        buf[..n].copy_from_slice(&self.output[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

/// 解码结果。原文件可直接按 UTF-8（包括有损 UTF-8）读取时无需副本。
pub struct DecodedFile {
    /// 用于显示及写回的编码；损坏的输入记为只读。
    pub encoding: Encoding,
    /// UTF-8 副本，含一个供索引跳过的 BOM，关闭后自动删除。
    pub copy: Option<File>,
}

/// 识别或按所选编码解码文件，需要时在 `dir` 中写出 UTF-8 副本。
///
/// 自动识别出的旧式编码遇到无法解码的字节时，与普通文件一样改按有损 UTF-8 读原文件。
///
/// # Errors
///
/// 同 [`file_encoding`]；副本无法创建或写入时也返回错误。
pub fn decode_file(
    file: &Handle,
    size: u64,
    chosen: Option<Encoding>,
    dir: &Path,
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<DecodedFile> {
    let found = file_encoding(file, size, chosen, check)?;
    let original = |encoding| DecodedFile {
        encoding,
        copy: None,
    };
    let Some(mut reader) = found.reader(file, size, check) else {
        return Ok(original(found.encoding));
    };
    let guessed = chosen.is_none() && matches!(found.encoding, Encoding::Legacy(_));
    let mut copy = winc_backend::local::scratch_file(dir)?;
    copy.write_all(&UTF8_BOM)?;
    let mut block = vec![0; DETECT_SAMPLE];
    loop {
        let n = reader.read(&mut block)?;
        if guessed && reader.damaged() {
            return Ok(original(Encoding::Lossy));
        }
        if n == 0 {
            break;
        }
        copy.write_all(&block[..n])?;
    }
    copy.rewind()?;
    Ok(DecodedFile {
        encoding: match reader.damaged() {
            true => Encoding::Lossy,
            false => found.encoding,
        },
        copy: Some(copy),
    })
}

/// 读 `file` 中 `at` 起的一块，填满 `buf` 或读到 `size` 为止；文件变短时返回错误。
fn read_block(
    file: &Handle,
    size: u64,
    at: u64,
    buf: &mut [u8],
    check: &dyn Fn() -> io::Result<()>,
) -> io::Result<usize> {
    check()?;
    let want = (size - at).min(buf.len() as u64) as usize;
    if file.read_full(at, &mut buf[..want])? != want {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(want)
}

// 与 decode_in 一样先校验整个文件的 UTF-8，再从首个非 ASCII 字节所在的行取样。
fn detect(
    size: u64,
    input: &mut [u8],
    read: impl Fn(u64, &mut [u8]) -> io::Result<usize>,
    utf8: Option<Encoding>,
) -> io::Result<Encoding> {
    let mut counts = Utf8Counts::default();
    let mut at = 0;
    let mut line_start = 0;
    let mut sample_start = None;
    while at < size {
        let n = read(at, input)?;
        let used = counts.feed(&input[..n], at + n as u64 == size);
        if utf8.is_some() && counts.bad > 0 {
            return Ok(Encoding::Lossy);
        }
        if utf8.is_none() && sample_start.is_none() {
            let block = &input[..used];
            let first = block.iter().position(|b| !b.is_ascii());
            if let Some(nl) = memchr::memrchr(b'\n', &block[..first.unwrap_or(used)]) {
                line_start = at + nl as u64 + 1;
            }
            if let Some(first) = first {
                sample_start = Some(super::sample_start(line_start, at + first as u64));
            }
        }
        at += used as u64;
    }
    if counts.bad == 0 {
        return Ok(utf8.unwrap_or(Encoding::Utf8));
    }
    if counts.mostly() {
        return Ok(Encoding::Lossy);
    }
    let start = sample_start.unwrap_or(0);
    let n = read(start, input)?;
    let guess = guess_legacy(&input[..n], start + n as u64 == size, region());
    Ok(if guess == encoding_rs::UTF_8 {
        Encoding::Lossy
    } else {
        Encoding::Legacy(guess)
    })
}
