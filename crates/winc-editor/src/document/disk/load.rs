//! 从磁盘读取文件内容：按编码解码、大文件的行索引、远端大文件复制到本机，以及
//! `.properties` 文件的 Unicode 转义显示。

use super::*;

use super::super::progress::{Counted, ReadProgress};

/// 读入文件并按 `encoding` 解码（「通过编码重新打开」）。
///
/// 无法解码的字节替换为 U+FFFD，编码记为 `Lossy`；大文件使用支持按块读取的编码。修改时间
/// 和大小取自同一个已打开的文件、在读取内容之前获取：读取期间文件被其他程序修改时，记录的
/// 修改时间早于实际内容，之后的磁盘同步仍能发现这次修改。
pub(super) fn load_as(
    path: &Path,
    encoding: Encoding,
    progress: Option<&ReadProgress>,
    observe: impl FnOnce(&[u8]),
) -> Result<Loaded, OpenError> {
    // 开头两个字节用来判断有没有 UTF-16 的 BOM。
    let mut opened = winc_backend::fs::open(path, 2)?;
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
        return load_large(path, opened, Some(encoding), false, progress);
    }
    // 读取期间文件可能继续增长，不按小文件的方式无限读入。
    let mut bytes = Vec::new();
    (opened.reader()?)
        .take(LARGE_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LARGE_FILE {
        return Err(io::Error::other(t!("editor-original-changed")).into());
    }
    observe(&bytes);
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
        source: Some(loaded::Source::opened(&opened)),
        line_ending: LineEnding::detect(&rope),
        text: Content::Rope(rope),
        encoding: if damaged { Encoding::Lossy } else { base },
        utf16_bom: matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be)
            && charset::utf16_bom(&bytes),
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
pub(super) fn load_chosen(
    path: &Path,
    chosen: Option<Encoding>,
    allow_binary: bool,
    encoding: Encoding,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    match chosen {
        Some(chosen) => load_as(path, chosen, progress, |_| {}),
        None => load_auto(path, allow_binary, encoding, progress),
    }
}

/// 读入文件；开头 `BINARY_SNIFF` 字节内含 NUL 时视为二进制文件，`allow_binary` 为 `true` 时
/// 仍然读入，编码记为 `Binary`。
pub(in crate::document) fn load(path: &Path, allow_binary: bool) -> Result<Loaded, OpenError> {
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
pub(super) fn unicode_escapes(loaded: Loaded, path: &Path, prefer: Encoding) -> Loaded {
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
    pub(in crate::document) fn follow_unicode_escapes(&mut self) {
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
            utf16_bom: self.utf16_bom,
            line_ending: self.line_ending,
            mtime: self.disk_mtime,
            len: self.disk_len,
            origin: converted.2,
            source: self.source.clone(),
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
                    return Err(crate::document::progress::cancelled());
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
    let utf16_bom = charset::utf16_bom(head);

    let large = size > LARGE_FILE;
    let binary = looks_binary(head);

    if binary && !allow_binary {
        return Err(OpenError::Binary(size));
    }

    // 与下面的普通文件相同：重读时沿用上次识别出的旧式编码，不再重新识别，合法的 UTF-8 除外。
    if large {
        let chosen = match prefer {
            _ if binary => Some(Encoding::Binary),
            Encoding::Legacy(_) => Some(prefer),
            _ => None,
        };
        return load_large(path, opened, chosen, !binary, progress);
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
        source: Some(loaded::Source::opened(&opened)),
        text: Content::Rope(rope),
        encoding,
        utf16_bom,
        line_ending,
        mtime,
        len: size,
        origin: None,
    })
}

/// 建立大文件的行索引，按所选或检测到的字符编码分块解码。`detected` 见 [`read_large`]。
fn load_large(
    path: &Path,
    opened: winc_backend::fs::Opened,
    chosen: Option<Encoding>,
    detected: bool,
    progress: Option<&ReadProgress>,
) -> Result<Loaded, OpenError> {
    let (len, mtime) = (opened.metadata.len, opened.metadata.modified);
    let source = Some(loaded::Source::opened(&opened));
    let utf16_bom = charset::utf16_bom(&opened.head);
    let (large, encoding) = read_large(path, opened, chosen, detected, progress)?;
    Ok(Loaded {
        source,
        line_ending: if large.is_crlf() {
            LineEnding::CrLf
        } else {
            LineEnding::Lf
        },
        text: Content::Large(Box::new(large)),
        encoding,
        utf16_bom,
        mtime,
        len,
        origin: None,
    })
}

/// 打开大文件并按 `chosen` 解码，没有时识别编码。`detected` 为真时 `chosen` 是上次识别出的编码，
/// 不是用户选的：内容是合法的 UTF-8 时不用它。
pub(super) fn read_large(
    path: &Path,
    opened: winc_backend::fs::Opened,
    chosen: Option<Encoding>,
    detected: bool,
    progress: Option<&ReadProgress>,
) -> io::Result<(LargeText, Encoding)> {
    let wide = utf16_text(&opened.head);
    let raw = if winc_backend::is_remote(path) {
        open_remote_large(opened, progress)?
    } else {
        LargeText::open_counting(opened.into_handle(), progress)?
    };
    let chosen = chosen.filter(|_| !detected || wide || !raw.is_utf8());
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
