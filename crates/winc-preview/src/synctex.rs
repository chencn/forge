//! 读 TeX 写出的 `.synctex.gz`：源码的行与 PDF 上位置（bp，从页面左上角算起）的对照。

use std::borrow::Cow;
use std::path::{Path, PathBuf};

/// 1 个 PostScript 点（bp）是多少 TeX 的 sp。
const SP_PER_BP: f64 = 65781.76;
/// 读入的对照最大的字节数（解压后）。
const MAX_TEXT: usize = 256 << 20;

/// 一条位置记录：源码的哪一行排在哪一页的什么位置（bp，从页面左上角算起）。
#[derive(Debug, Clone, Copy, PartialEq)]
struct Record {
    input: u32,
    line: u32,
    page: u32,
    h: f32,
    v: f32,
    /// 是否是排出的内容而不是盒子。
    content: bool,
}

/// 读出的对照。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Synctex {
    /// 输入文件的编号和路径（按编译时的工作目录解析）。
    inputs: Vec<(u32, PathBuf)>,
    records: Vec<Record>,
    /// 按输入文件、记录类型和行号排列的下标，每行只保留最靠前的位置。
    by_line: Vec<usize>,
}

impl Synctex {
    /// 读取 gzip 或纯文本格式的 `bytes`，并按工作目录 `dir` 解析相对路径。
    /// 推断非 UTF-8 路径的编码时，参考可选的地区代码 `region`（如 `cn`、`tw`、`jp`）。
    pub fn read(bytes: &[u8], dir: &Path, region: Option<&str>) -> Option<Synctex> {
        let raw = if bytes.starts_with(&[0x1f, 0x8b]) {
            let body = gzip_body(bytes)?;
            miniz_oxide::inflate::decompress_to_vec_with_limit(body, MAX_TEXT).ok()?
        } else {
            bytes.to_vec()
        };
        if let Ok(text) = std::str::from_utf8(&raw) {
            if !raw.is_ascii() {
                let inputs = non_ascii_inputs(&raw);
                // 极少数本地编码短路径（如 `GBK` 的「小」`D0 A1`）恰好是合法 UTF-8，按工作目录核对一次。
                if !utf8_inputs_match_dir(&inputs, dir)
                    && let Some(encoding) = encoding_from_dir(&inputs, dir)
                {
                    let (decoded, _) = encoding.decode_without_bom_handling(&raw);
                    return Some(Synctex::parse(&decoded, dir));
                }
            }
            return Some(Synctex::parse(text, dir));
        }
        let text = decode_legacy(&raw, dir, region);
        Some(Synctex::parse(&text, dir))
    }

    /// 解析文本形式的对照。
    pub fn parse(text: &str, dir: &Path) -> Synctex {
        let mut out = Synctex::default();
        let (mut unit, mut magnification) = (1.0_f64, 1000.0_f64);
        let (mut x_offset, mut y_offset) = (0.0_f64, 0.0_f64);
        let mut page = 0u32;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Input:") {
                // 空路径不记。
                if let Some((tag, path)) = rest.split_once(':')
                    && let Ok(tag) = tag.parse()
                    && !path.is_empty()
                {
                    let path = Path::new(path.strip_prefix("./").unwrap_or(path));
                    out.inputs.push((tag, normalize(&dir.join(path))));
                }
                continue;
            }
            let number = |key: &str| {
                line.strip_prefix(key)
                    .and_then(|v| v.trim().parse::<f64>().ok())
            };
            if let Some(v) = number("Unit:") {
                unit = v;
            } else if let Some(v) = number("Magnification:") {
                magnification = v;
            } else if let Some(v) = number("X Offset:") {
                x_offset = v;
            } else if let Some(v) = number("Y Offset:") {
                y_offset = v;
            }
            let Some(kind) = line.chars().next() else {
                continue;
            };
            let body = &line[kind.len_utf8()..];
            match kind {
                '{' => page = body.trim().parse().unwrap_or(page),
                '[' | '(' | 'h' | 'x' | 'k' | 'g' | '$' => {
                    let scale = unit * magnification / 1000.0 / SP_PER_BP;
                    let bp = |v: f64, offset: f64| ((v + offset) * scale) as f32;
                    if let Some((input, number, h, v)) = record(body) {
                        out.records.push(Record {
                            input,
                            line: number,
                            page,
                            h: bp(h, x_offset),
                            v: bp(v, y_offset),
                            content: matches!(kind, 'x' | 'k' | 'g' | '$'),
                        });
                    }
                }
                _ => {}
            }
        }
        let records = &out.records;
        let key = |i: usize| {
            let r = &records[i];
            (r.input, r.content, r.line)
        };
        out.by_line = (0..records.len()).collect();
        out.by_line.sort_unstable_by_key(|&i| key(i));
        out.by_line.dedup_by(|a, b| {
            if key(*a) != key(*b) {
                return false;
            }
            let position = |i: usize| (records[i].page, records[i].v, i);
            if position(*a) < position(*b) {
                *b = *a;
            }
            true
        });
        out.by_line.shrink_to_fit();
        out
    }

    /// 返回文件 `file` 第 `line` 行（从 1 起）的位置：（页，从 0 起；横，纵）。
    pub fn forward(&self, file: &Path, line: usize) -> Option<(usize, f32, f32)> {
        let file = normalize(file);
        let groups = || {
            self.inputs
                .iter()
                .filter(|(_, path)| *path == file)
                .map(|&(tag, _)| {
                    let start = self
                        .by_line
                        .partition_point(|&i| self.records[i].input < tag);
                    let end = self
                        .by_line
                        .partition_point(|&i| self.records[i].input <= tag);
                    &self.by_line[start..end]
                })
        };
        let line = line as u32;
        // 盒子的行号不可靠，有内容的记录时只看内容。
        let content = groups().any(|ids| ids.last().is_some_and(|&i| self.records[i].content));
        let rank = |i: usize| {
            let r = &self.records[i];
            (r.line > line, r.line.abs_diff(line), r.page, r.v, i)
        };
        let best = groups()
            .filter_map(|ids| {
                let start = ids.partition_point(|&i| {
                    let r = &self.records[i];
                    (content && !r.content) || r.line == 0
                });
                let lines = &ids[start..];
                // 取不超过目标行的最后一行，目标行之前没有记录时取首行。
                let end = lines.partition_point(|&i| self.records[i].line <= line);
                lines.get(end.saturating_sub(1)).copied()
            })
            .min_by(|&a, &b| {
                rank(a)
                    .partial_cmp(&rank(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })?;
        let first = &self.records[best];
        Some((first.page.saturating_sub(1) as usize, first.h, first.v))
    }

    /// 返回第 `page` 页（从 0 起）上 (`h`, `v`) 处的文件和行（从 1 起）。
    pub fn inverse(&self, page: usize, h: f32, v: f32) -> Option<(PathBuf, usize)> {
        let page = page as u32 + 1;
        let score = |r: &Record| (r.v - v).abs() * 8.0 + (r.h - h).abs();
        let on_page = || (self.records.iter()).filter(|r| r.page == page && r.line > 0);
        let content = on_page().any(|r| r.content);
        let best = on_page().filter(|r| r.content || !content).min_by(|a, b| {
            score(a)
                .partial_cmp(&score(b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })?;
        let path = self
            .inputs
            .iter()
            .find(|(tag, _)| *tag == best.input)?
            .1
            .clone();
        Some((path, best.line as usize))
    }
}

/// `编号,行:横,纵` 开头的记录（后面的宽高、列号不用）。
fn record(body: &str) -> Option<(u32, u32, f64, f64)> {
    let (link, point) = body.split_once(':')?;
    let (tag, line) = link.split_once(',')?;
    // `行,列` 时只取行。
    let line = line.split(',').next()?;
    let point = point.split(':').next()?;
    let (h, v) = point.split_once(',')?;
    Some((
        tag.parse().ok()?,
        line.parse().ok()?,
        h.parse().ok()?,
        v.parse().ok()?,
    ))
}

/// 去掉路径里的 `.` 和 `..`，使 `Input:` 中的 `/./` 等写法与编辑器路径一致。
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// 常见 Windows ANSI 代码页对应的编码。
///
/// TeX Live 在非 UTF-8 的 Windows 系统上按当前代码页（如简体中文 `CP936`/`GBK`、繁体中文 `Big5`、
/// 日文 `Shift_JIS`、西欧 `Windows-1252`）把路径写入 `.synctex.gz` 的 `Input:` 行。
const LEGACY_ENCODINGS: &[&encoding_rs::Encoding] = &[
    encoding_rs::GB18030,
    encoding_rs::BIG5,
    encoding_rs::SHIFT_JIS,
    encoding_rs::EUC_KR,
    encoding_rs::WINDOWS_1252,
    encoding_rs::WINDOWS_1250,
    encoding_rs::WINDOWS_1251,
    encoding_rs::WINDOWS_1253,
    encoding_rs::WINDOWS_1254,
];

/// 解码含非 UTF-8 字节的 `.synctex` 内容：优先与工作目录 `dir` 比对，否则对 `Input:` 行猜测编码。
fn decode_legacy<'a>(bytes: &'a [u8], dir: &Path, region: Option<&str>) -> Cow<'a, str> {
    let inputs = non_ascii_inputs(bytes);
    if inputs.is_empty() {
        return String::from_utf8_lossy(bytes);
    }
    let encoding =
        encoding_from_dir(&inputs, dir).unwrap_or_else(|| guess_encoding(&inputs, region));
    encoding.decode_without_bom_handling(bytes).0
}

/// 取出所有含非 ASCII 字节的 `Input:` 路径片段（不含行首的 `Input:<编号>:`）。
///
/// `.synctex` 绝大部分内容是纯 ASCII 坐标数字；只收集 `Input:` 路径可避免样本被坐标行冲淡。
fn non_ascii_inputs(bytes: &[u8]) -> Vec<&[u8]> {
    bytes
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
        .filter_map(|line| line.strip_prefix(b"Input:"))
        .filter_map(|rest| {
            let colon = rest.iter().position(|&b| b == b':')?;
            let path = &rest[colon + 1..];
            (!path.is_empty() && !path.is_ascii()).then_some(path)
        })
        .collect()
}

/// 返回工作目录 `dir` 中含非 ASCII 字符的各段目录名。
fn dir_non_ascii_parts(dir: &Path) -> Vec<&str> {
    dir.to_str()
        .map(|s| {
            s.split(['/', '\\'])
                .filter(|part| !part.is_empty() && !part.is_ascii())
                .collect()
        })
        .unwrap_or_default()
}

/// 非 ASCII 的 `Input:` 路径按 UTF-8 解读时是否已包含工作目录 `dir` 的非 ASCII 目录段。
fn utf8_inputs_match_dir(inputs: &[&[u8]], dir: &Path) -> bool {
    let parts = dir_non_ascii_parts(dir);
    if parts.is_empty() || inputs.is_empty() {
        return true;
    }
    inputs.iter().any(|raw| {
        std::str::from_utf8(raw).is_ok_and(|s| parts.iter().all(|part| s.contains(part)))
    })
}

/// 按工作目录 `dir` 的非 ASCII 目录段确定编码：能无损解码全部 `inputs` 且还原出工作目录名的编码。
fn encoding_from_dir(inputs: &[&[u8]], dir: &Path) -> Option<&'static encoding_rs::Encoding> {
    let parts = dir_non_ascii_parts(dir);
    if parts.is_empty() || inputs.is_empty() {
        return None;
    }
    LEGACY_ENCODINGS.iter().copied().find(|encoding| {
        let mut matched = false;
        for raw in inputs {
            let Some(decoded) = encoding.decode_without_bom_handling_and_without_replacement(raw)
            else {
                return false;
            };
            if parts.iter().all(|part| decoded.contains(part)) {
                matched = true;
            }
        }
        matched
    })
}

/// 用 `chardetng` 对非 ASCII 的 `Input:` 路径猜测本地编码。
fn guess_encoding(inputs: &[&[u8]], region: Option<&str>) -> &'static encoding_rs::Encoding {
    let mut detector = chardetng::EncodingDetector::new();
    for (i, path) in inputs.iter().enumerate() {
        detector.feed(path, false);
        detector.feed(b"\n", i + 1 == inputs.len());
    }
    let guess = detector.guess(region.map(str::as_bytes), false);
    if guess == encoding_rs::GBK {
        encoding_rs::GB18030
    } else {
        guess
    }
}

/// 返回 gzip 文件中压缩数据的部分。
fn gzip_body(bytes: &[u8]) -> Option<&[u8]> {
    let flags = *bytes.get(3)?;
    if bytes.get(2) != Some(&8) {
        return None;
    }
    let mut at = 10;
    if flags & 4 != 0 {
        let len = u16::from_le_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]) as usize;
        at += 2 + len;
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            at += bytes.get(at..)?.iter().position(|&b| b == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    bytes.get(at..)
}

#[cfg(test)]
mod tests;
