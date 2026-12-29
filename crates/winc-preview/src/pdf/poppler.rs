//! macOS 与 Windows 以外的平台（Linux、BSD）上用 poppler-utils 的命令行工具打开和渲染 PDF。
//!
//! `pdfinfo` 读出页数和各页的裁切框大小、旋转角度，`pdftoppm` 把一页按裁切框渲染成 PPM 位图，
//! 从标准输出读回。工具作为子进程运行，不链接 Poppler 的库，没有安装时返回提示安装的原因。
//! 所用的参数在多年前的 Poppler 版本中已经存在，发行版自带的旧版本同样可用。
//!
//! 内存中的 PDF 先写进本进程私有的临时文件，由文档持有，文档释放时删除。

use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, PoisonError};

use winc_i18n::t;

use super::PageSize;
use crate::image::Pixels;

/// 读取 `pdfinfo` 输出的字节数上限。每页约 70 字节，足够容纳几十万页。
const MAX_INFO: u64 = 64 << 20;

/// `pdftoppm` 输出的位图每条边最多比请求的大小多出的像素：按分辨率换算时的舍入误差。
const SLACK: u32 = 2;

/// 交给 `pdfinfo` 的末页页号，大于页数时按页数处理。给出末页时各版本都逐页输出带页号的大小。
const LAST_PAGE: &str = "2147483647";

/// 各文档的临时文件的路径。[`remove_temporary`] 之后为 `None`，不再创建临时文件。
static TEMPORARY: Mutex<Option<Vec<PathBuf>>> = Mutex::new(Some(Vec::new()));

/// 删除所有文档的临时文件，之后不能再打开内存中的 PDF。
pub(super) fn remove_temporary() {
    let mut paths = TEMPORARY.lock().unwrap_or_else(PoisonError::into_inner);
    for path in paths.take().into_iter().flatten() {
        let _ = winc_backend::fs::remove_file(&path);
    }
}

/// 用 poppler-utils 打开的 PDF 文档。
pub(super) struct Document {
    /// 交给工具的文件路径。
    path: PathBuf,
    /// `path` 是否是由内存中的内容写成的临时文件，是时随文档删除。
    temporary: bool,
    /// 各页显示时的大小，用来换算渲染的分辨率。
    pages: Vec<PageSize>,
}

impl Drop for Document {
    fn drop(&mut self) {
        if self.temporary {
            let _ = winc_backend::fs::remove_file(&self.path);
            let mut paths = TEMPORARY.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(paths) = paths.as_mut() {
                paths.retain(|path| *path != self.path);
            }
        }
    }
}

impl Document {
    /// 打开 `path`，返回文档和各页大小。
    pub(super) fn open(path: &Path) -> Result<(Document, Vec<PageSize>), String> {
        // 相对路径以 `-` 开头时会被工具当成选项。
        let path = if path.is_relative() {
            Path::new(".").join(path)
        } else {
            path.to_owned()
        };
        Self::read(Document {
            path,
            temporary: false,
            pages: Vec::new(),
        })
    }

    /// 把内存中的 PDF 内容 `bytes` 写进临时文件后打开，返回文档和各页大小。
    pub(super) fn from_bytes(bytes: &[u8]) -> Result<(Document, Vec<PageSize>), String> {
        let dir = std::env::temp_dir();
        // 创建和登记之间不释放锁，退出时不会漏掉刚创建的文件。
        let mut paths = TEMPORARY.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(live) = paths.as_mut() else {
            return Err(t!("preview-pdf-invalid").to_owned());
        };
        let (path, mut file) =
            winc_backend::local::create_temporary(&dir, "pdf", true).map_err(|e| e.to_string())?;
        live.push(path.clone());
        drop(paths);
        // 先建文档再写入：写入失败时临时文件随文档删除。
        let doc = Document {
            path,
            temporary: true,
            pages: Vec::new(),
        };
        file.write_all(bytes).map_err(|e| e.to_string())?;
        drop(file);
        Self::read(doc)
    }

    /// 用 `pdfinfo` 读出 `doc` 的各页大小。
    fn read(mut doc: Document) -> Result<(Document, Vec<PageSize>), String> {
        let invalid = || t!("preview-pdf-invalid").to_owned();
        // 标准错误和标准输出走同一条管道：打不开文件时由其中的提示认出需要密码的文件。
        let (output, writer) = std::io::pipe().map_err(|_| invalid())?;
        let mut command = tool("pdfinfo");
        command
            .args(["-f", "1", "-l", LAST_PAGE])
            .arg(&doc.path)
            .stdout(writer.try_clone().map_err(|_| invalid())?)
            .stderr(writer);
        let mut running = Running::spawn(command, invalid)?;
        let mut out = Vec::new();
        output
            .take(MAX_INFO + 1)
            .read_to_end(&mut out)
            .map_err(|_| invalid())?;
        let text = String::from_utf8_lossy(&out);
        if out.len() as u64 > MAX_INFO || !running.success() {
            return Err(open_error(&text));
        }
        let pages = parse_info(&text).ok_or_else(invalid)?;
        doc.pages.clone_from(&pages);
        Ok((doc, pages))
    }

    /// 把第 `index` 页画成 `width × height` 像素的位图。
    ///
    /// 页面按自身比例缩放，居中放进白色底的位图。`pdftoppm` 只输出左上角 `width × height` 的
    /// 区域，舍入后小了的部分留白。
    pub(super) fn render(&self, index: usize, width: u32, height: u32) -> Result<Pixels, String> {
        let failed = || t!("preview-pdf-render-failed").to_owned();
        let page = self.pages.get(index).ok_or_else(failed)?;
        let (w, h) = (page.width.abs(), page.height.abs());
        // 按分辨率而不是 `-scale-to-x`、`-scale-to-y` 指定大小：`pdftoppm` 默认按旋转前的方向
        // 换算这两个参数，旋转 90 度的页面输出的宽高互换。两个方向用同一分辨率，页面保持自身比例。
        let dpi = 72.0 * (f64::from(width) / w).min(f64::from(height) / h);
        if !dpi.is_finite() || dpi <= 0.0 {
            return Err(failed());
        }
        let number = (index + 1).to_string();
        let mut command = tool("pdftoppm");
        command
            .args(["-f", &number, "-l", &number, "-cropbox"])
            .args(["-r", &dpi.to_string()])
            .args(["-W", &width.to_string(), "-H", &height.to_string()])
            .arg(&self.path);
        let mut running = Running::spawn(command, failed)?;
        let stdout = running.0.stdout.take().ok_or_else(failed)?;
        let pixels = read_ppm(&mut BufReader::new(stdout), width, height).ok_or_else(failed)?;
        // 读完位图后标准输出随即关闭：工具若还要输出，写入失败后退出，不会一直阻塞。
        if !running.success() {
            return Err(failed());
        }
        Ok(pixels)
    }
}

/// 运行 poppler-utils 中的工具 `program` 的命令：只读标准输出，标准错误默认丢弃。
///
/// 标准错误不读时要丢弃：损坏的文件会让工具输出大量警告，不读的管道写满后工具会一直阻塞。数字
/// 按 C 区域设置输出，便于解析。
fn tool(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// 运行中的工具。释放时结束并回收子进程，读取出错提前返回时不留下子进程。
struct Running(Child);

impl Running {
    /// 启动 `command`。工具没有安装时返回提示安装的原因，其他错误返回 `other()`。
    fn spawn(mut command: Command, other: impl Fn() -> String) -> Result<Running, String> {
        match command.spawn() {
            Ok(child) => Ok(Running(child)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Err(t!("preview-pdf-needs-poppler").to_owned())
            }
            Err(_) => Err(other()),
        }
    }

    /// 等子进程退出，返回是否正常结束。
    fn success(&mut self) -> bool {
        self.0.wait().is_ok_and(|status| status.success())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // 已经回收过的子进程不会再收到信号，`wait` 返回保存的结果。
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `pdfinfo` 打不开文件时给用户的原因：输出里有需要密码的提示是加密的文件，其他是无效的 PDF。
fn open_error(output: &str) -> String {
    if output.contains("Incorrect password") {
        t!("preview-pdf-encrypted").to_owned()
    } else {
        t!("preview-pdf-invalid").to_owned()
    }
}

/// 从 `pdfinfo -f 1 -l <末页>` 的输出 `text` 中读出各页显示时的大小。
///
/// 每页先有一行 `Page N size: W x H pts`（裁切框，未旋转），再有一行 `Page N rot: R`。页号须
/// 从 1 起连续，页数须与 `Pages:` 一行相同。没有旋转一行时按不旋转处理。
fn parse_info(text: &str) -> Option<Vec<PageSize>> {
    let mut count = None;
    let mut pages: Vec<PageSize> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("Pages:") {
            count = Some(rest.trim().parse::<usize>().ok()?);
            continue;
        }
        let Some(rest) = line.strip_prefix("Page ") else {
            continue;
        };
        let mut words = rest.split_whitespace();
        let Some(number) = words.next().and_then(|n| n.parse::<usize>().ok()) else {
            continue;
        };
        match words.next() {
            Some("size:") => {
                if number != pages.len() + 1 {
                    return None;
                }
                let width = words.next()?.parse::<f64>().ok()?;
                let height = words.nth(1)?.parse::<f64>().ok()?;
                if !width.is_finite() || !height.is_finite() {
                    return None;
                }
                pages.push(PageSize {
                    width: width.abs(),
                    height: height.abs(),
                });
            }
            Some("rot:") => {
                if number != pages.len() {
                    return None;
                }
                let rotation = words.next()?.parse::<i64>().ok()?;
                if rotation.rem_euclid(180) != 0 {
                    let page = pages.last_mut()?;
                    *page = PageSize {
                        width: page.height,
                        height: page.width,
                    };
                }
            }
            _ => {}
        }
    }
    (count? == pages.len()).then_some(pages)
}

/// 从 `out` 读出 `pdftoppm` 输出的 P6 位图，居中放进 `width × height` 的白色 RGBA 位图。
///
/// 位图的宽高在分配内存之前与请求的大小比较，任一边超出 [`SLACK`] 以上时不读。超出请求的部分
/// 来自舍入，位于右侧和下侧，裁掉。
fn read_ppm(out: &mut impl Read, width: u32, height: u32) -> Option<Pixels> {
    let mut magic = [0u8; 2];
    out.read_exact(&mut magic).ok()?;
    if &magic != b"P6" {
        return None;
    }
    let (pw, ph, max) = (number(out)?, number(out)?, number(out)?);
    if max != 255 || pw == 0 || ph == 0 || pw > width + SLACK || ph > height + SLACK {
        return None;
    }
    let (w, h) = (width as usize, height as usize);
    let (pw, ph) = (pw as usize, ph as usize);
    let mut rgba = vec![255u8; w * h * 4];
    let (dx, dy) = (w.saturating_sub(pw) / 2, h.saturating_sub(ph) / 2);
    let mut row = vec![0u8; pw * 3];
    for y in 0..ph {
        out.read_exact(&mut row).ok()?;
        if y + dy >= h {
            continue;
        }
        let start = ((y + dy) * w + dx) * 4;
        let target = &mut rgba[start..start + pw.min(w) * 4];
        let pairs = target.as_chunks_mut::<4>().0.iter_mut();
        for (to, from) in pairs.zip(row.as_chunks::<3>().0) {
            to[..3].copy_from_slice(from);
        }
    }
    Some(Pixels {
        width,
        height,
        rgba,
    })
}

/// 读出 PPM 文件头里的下一个十进制数：跳过前面的空白和 `#` 起的注释，读到数后的一个空白为止。
fn number(out: &mut impl Read) -> Option<u32> {
    let mut byte = [0u8];
    let mut value: Option<u32> = None;
    let mut comment = false;
    loop {
        out.read_exact(&mut byte).ok()?;
        let b = byte[0];
        match b {
            b'\n' | b'\r' if comment => comment = false,
            _ if comment => {}
            b'#' if value.is_none() => comment = true,
            b'0'..=b'9' => {
                let digit = u32::from(b - b'0');
                value = Some(value.unwrap_or(0).checked_mul(10)?.checked_add(digit)?);
            }
            _ if b.is_ascii_whitespace() || b == 0x0b => {
                if value.is_some() {
                    return value;
                }
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests;
