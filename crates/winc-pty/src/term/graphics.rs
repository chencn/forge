//! Kitty 图形协议（`ESC _ G <k=v,...>;<payload> ESC \`）解析与终端侧状态管理。
//!
//! 辅助进程不引入图片解码依赖：只负责解析控制参数、拼装分块载荷、读取本地文件（`t=f`/`t=t`）、
//! 按图片像素和单元格大小推进光标、写回协议应答，并将事件转发给主程序解码与绘制。

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::protocol::{Event, GraphicsEvent, ImageDelete, ImageFormat, ImagePlacement};

use super::Emulator;

/// 单张图片原始载荷上限（字节，16 MiB）。
pub(super) const MAX_IMAGE_BYTES: usize = 16 << 20;
/// 单条 Kitty APC 序列（base64 编码前）的长度上限（字节，24 MiB）。
pub(super) const MAX_KITTY_APC: usize = 24 << 20;
/// 辅助进程最多记录多少张图片的宽高（用于 `a=p` 复用时计算占格）。
const MAX_TRACKED_DIMS: usize = 4096;
/// 自动计算的图片占高上限（行），防止异常尺寸导致光标无限滚动。
const MAX_PLACEMENT_ROWS: usize = 256;

/// Kitty 图形协议状态：分块上传缓冲、自增图片编号、已传图片宽高表。
#[derive(Debug, Default)]
pub(super) struct Graphics {
    /// 正在接收的分块传输（`m=1`）。
    chunk: Option<PendingChunk>,
    /// 下一个自动分配的图片编号（从 1 起，跳过 0）。
    next_id: u32,
    /// 已传图片的像素宽高 `(width, height)`，供 `a=p` 计算占格。
    dims: HashMap<u32, (u32, u32)>,
}

#[derive(Debug)]
struct PendingChunk {
    params: Params,
    /// 累积的 base64 原始字节（已去除空白），收到 `m=0` 时统一解码。
    b64: Vec<u8>,
}

impl Graphics {
    /// 中断正在接收的分块传输并释放缓冲。
    pub(super) fn abort_chunk(&mut self) {
        self.chunk = None;
    }

    /// 复位全部图形状态（RIS）。
    pub(super) fn clear(&mut self) {
        self.chunk = None;
        self.dims.clear();
    }

    fn alloc_id(&mut self) -> u32 {
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        self.next_id
    }

    fn record_dims(&mut self, id: u32, w: u32, h: u32) {
        if w == 0 || h == 0 {
            return;
        }
        if self.dims.len() >= MAX_TRACKED_DIMS && !self.dims.contains_key(&id) {
            self.dims.clear();
        }
        self.dims.insert(id, (w, h));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Transmit,
    TransmitAndDisplay,
    Query,
    Place,
    Delete,
    Unsupported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Medium {
    Direct,
    File,
    TempFile,
    Unsupported,
}

#[derive(Debug, Clone, Copy)]
struct Params {
    action: Action,
    quiet: u8,
    id: u32,
    number: u32,
    placement_id: u32,
    format: Option<ImageFormat>,
    medium: Medium,
    compressed: bool,
    width: u32,
    height: u32,
    size: Option<usize>,
    offset: u64,
    more: bool,
    src_x: u32,
    src_y: u32,
    src_w: u32,
    src_h: u32,
    cell_x: u16,
    cell_y: u16,
    cols: u16,
    rows: u16,
    z: i32,
    no_cursor_move: bool,
    delete: u8,
    has_action: bool,
    has_quiet: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            action: Action::Transmit,
            quiet: 0,
            id: 0,
            number: 0,
            placement_id: 0,
            format: Some(ImageFormat::Rgba),
            medium: Medium::Direct,
            compressed: false,
            width: 0,
            height: 0,
            size: None,
            offset: 0,
            more: false,
            src_x: 0,
            src_y: 0,
            src_w: 0,
            src_h: 0,
            cell_x: 0,
            cell_y: 0,
            cols: 0,
            rows: 0,
            z: 0,
            no_cursor_move: false,
            delete: b'a',
            has_action: false,
            has_quiet: false,
        }
    }
}

fn parse_params(control: &[u8]) -> Option<Params> {
    let text = std::str::from_utf8(control).ok()?;
    let mut p = Params::default();
    if text.is_empty() {
        return Some(p);
    }
    for part in text.split(',') {
        let Some((k, v)) = part.split_once('=') else {
            continue;
        };
        match k {
            "a" => {
                p.has_action = true;
                p.action = match v {
                    "t" => Action::Transmit,
                    "T" => Action::TransmitAndDisplay,
                    "q" => Action::Query,
                    "p" => Action::Place,
                    "d" => Action::Delete,
                    _ => Action::Unsupported,
                };
            }
            "q" => {
                p.quiet = v.parse().ok()?;
                p.has_quiet = true;
            }
            "i" => p.id = v.parse().ok()?,
            "I" => p.number = v.parse().ok()?,
            "p" => p.placement_id = v.parse().ok()?,
            "f" => {
                p.format = match v {
                    "24" => Some(ImageFormat::Rgb),
                    "32" => Some(ImageFormat::Rgba),
                    "100" => Some(ImageFormat::Png),
                    _ => None,
                };
            }
            "t" => {
                p.medium = match v {
                    "d" => Medium::Direct,
                    "f" => Medium::File,
                    "t" => Medium::TempFile,
                    _ => Medium::Unsupported,
                };
            }
            "o" => {
                p.compressed = match v {
                    "z" => true,
                    _ => return None,
                };
            }
            "s" => p.width = v.parse().ok()?,
            "v" => p.height = v.parse().ok()?,
            "S" => p.size = Some(v.parse().ok()?),
            "O" => p.offset = v.parse().ok()?,
            "m" => p.more = v == "1",
            "x" => p.src_x = v.parse().ok()?,
            "y" => p.src_y = v.parse().ok()?,
            "w" => p.src_w = v.parse().ok()?,
            "h" => p.src_h = v.parse().ok()?,
            "X" => p.cell_x = v.parse().ok()?,
            "Y" => p.cell_y = v.parse().ok()?,
            "c" => p.cols = v.parse().ok()?,
            "r" => p.rows = v.parse().ok()?,
            "z" => p.z = v.parse().ok()?,
            "C" => p.no_cursor_move = v == "1",
            "d" => {
                if let Some(&b) = v.as_bytes().first() {
                    p.delete = b;
                }
            }
            _ => {}
        }
    }
    Some(p)
}

/// 从编码图片头读取像素宽高（支持 PNG / GIF / JPEG），避免在辅助进程引入图片解码库。
fn image_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    png_dimensions(data)
        .or_else(|| gif_dimensions(data))
        .or_else(|| jpeg_dimensions(data))
}

fn png_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    const SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || &data[..8] != SIG || &data[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(data[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(data[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn gif_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 10 || (&data[..6] != b"GIF87a" && &data[..6] != b"GIF89a") {
        return None;
    }
    let w = u32::from(u16::from_le_bytes(data[6..8].try_into().ok()?));
    let h = u32::from(u16::from_le_bytes(data[8..10].try_into().ok()?));
    (w > 0 && h > 0).then_some((w, h))
}

fn jpeg_dimensions(data: &[u8]) -> Option<(u32, u32)> {
    if data.len() < 4 || data[0] != 0xff || data[1] != 0xd8 {
        return None;
    }
    let mut i = 2;
    while i + 3 < data.len() {
        while i < data.len() && data[i] != 0xff {
            i += 1;
        }
        while i < data.len() && data[i] == 0xff {
            i += 1;
        }
        if i >= data.len() {
            break;
        }
        let marker = data[i];
        i += 1;
        if matches!(marker, 0xd8 | 0xd9 | 0x01 | 0xd0..=0xd7) {
            continue;
        }
        if i + 1 >= data.len() {
            break;
        }
        let len = usize::from(u16::from_be_bytes([data[i], data[i + 1]]));
        if len < 2 || i + len > data.len() {
            break;
        }
        // SOF0 / SOF1 / SOF2 帧头含宽高（大端 u16，位于段内偏移 5..9）。
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) && len >= 7 {
            let h = u32::from(u16::from_be_bytes([data[i + 3], data[i + 4]]));
            let w = u32::from(u16::from_be_bytes([data[i + 5], data[i + 6]]));
            return (w > 0 && h > 0).then_some((w, h));
        }
        i += len;
    }
    None
}

/// 解析 iTerm2 `width`/`height` 尺寸规格：纯数字为格/行，`px` 为像素，`%` 为终端宽/高百分比。
fn parse_iterm2_dim(value: &str, cells_total: usize, cell_px: f64) -> Option<u16> {
    if value.is_empty() || value == "auto" {
        return None;
    }
    if let Some(px) = value.strip_suffix("px") {
        let px: f64 = px.parse().ok()?;
        if px <= 0.0 {
            return None;
        }
        return Some((px / cell_px).ceil().clamp(1.0, f64::from(u16::MAX)) as u16);
    }
    if let Some(pct) = value.strip_suffix('%') {
        let pct: f64 = pct.parse().ok()?;
        if pct <= 0.0 {
            return None;
        }
        return Some(
            ((cells_total as f64) * pct / 100.0)
                .ceil()
                .clamp(1.0, f64::from(u16::MAX)) as u16,
        );
    }
    let n: u16 = value.parse().ok()?;
    (n > 0).then_some(n)
}

/// 读取本地文件介质（`t=f`）或临时文件介质（`t=t`）的内容，读取成功后删除临时文件。
///
/// 所有读取失败都返回同一个错误，应答不透露本地路径是否存在及其类型。
fn read_medium_file(
    path_bytes: &[u8],
    offset: u64,
    size: Option<usize>,
    temp: bool,
) -> Result<Vec<u8>, &'static str> {
    const UNREADABLE: &str = "EBADF:cannot read file";
    let text = std::str::from_utf8(path_bytes).map_err(|_| UNREADABLE)?;
    let path = if temp {
        temp_file(Path::new(text)).ok_or(UNREADABLE)?
    } else {
        PathBuf::from(text)
    };
    let meta = std::fs::metadata(&path).map_err(|_| UNREADABLE)?;
    if !meta.is_file() {
        return Err(UNREADABLE);
    }
    let mut file = File::open(&path).map_err(|_| UNREADABLE)?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset)).map_err(|_| UNREADABLE)?;
    }
    let limit = size.unwrap_or(MAX_IMAGE_BYTES).min(MAX_IMAGE_BYTES);
    let mut buf = Vec::new();
    file.take((limit + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| UNREADABLE)?;
    if buf.len() > MAX_IMAGE_BYTES {
        return Err(UNREADABLE);
    }
    if let Some(exact) = size {
        buf.truncate(exact);
    }
    if temp {
        let _ = std::fs::remove_file(&path);
    }
    Ok(buf)
}

/// 校验临时文件介质的路径，返回解析后的路径。
///
/// 只接受文件名包含 `tty-graphics-protocol`、本身不是链接、所在目录解析后位于系统临时目录
/// 之内的普通文件。路径中不得有 `.` 或 `..`。
#[allow(
    clippy::disallowed_methods,
    reason = "两边都用同一种解析结果比较，不需要去掉 Windows 的前缀"
)]
fn temp_file(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return None;
    }
    let name = path.file_name()?;
    if !name.to_str()?.contains("tty-graphics-protocol") {
        return None;
    }
    if !std::fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let dir = std::fs::canonicalize(path.parent()?).ok()?;
    let mut roots = vec![std::env::temp_dir()];
    if cfg!(unix) {
        roots.extend([PathBuf::from("/tmp"), PathBuf::from("/dev/shm")]);
    }
    let inside = roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .any(|root| dir.starts_with(root));
    inside.then(|| dir.join(name))
}

impl Emulator {
    /// 处理一条完整的 iTerm2 内联图片协议 OSC 1337 载荷（不含 `ESC ] 1337;File=` 和结束符）。
    ///
    /// 复用与 Kitty 协议相同的 `Event::Graphics` 与光标推进管线，零额外依赖。
    pub(super) fn handle_iterm2_image(&mut self, payload: &[u8]) {
        let Some(colon) = payload.iter().position(|&b| b == b':') else {
            return;
        };
        let Ok(args) = std::str::from_utf8(&payload[..colon]) else {
            return;
        };
        let data_b64 = &payload[colon + 1..];
        let (cell_w, cell_h) = self.cell_pixels();

        let mut inline = false;
        let mut cols = 0u16;
        let mut rows = 0u16;
        for part in args.split(';') {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            match k {
                "inline" => inline = v == "1",
                "width" => {
                    if let Some(c) = parse_iterm2_dim(v, self.cols, cell_w) {
                        cols = c;
                    }
                }
                "height" => {
                    if let Some(r) = parse_iterm2_dim(v, self.rows, cell_h) {
                        rows = r;
                    }
                }
                _ => {}
            }
        }
        if !inline {
            return;
        }
        let Some(data) = super::perform::base64(data_b64) else {
            return;
        };
        if data.is_empty() || data.len() > MAX_IMAGE_BYTES {
            return;
        }

        let (width, height) = image_dimensions(&data).unwrap_or((0, 0));
        let id = self.graphics.alloc_id();
        self.graphics.record_dims(id, width, height);
        let params = Params {
            action: Action::TransmitAndDisplay,
            id,
            format: Some(ImageFormat::Png),
            cols,
            rows,
            ..Params::default()
        };
        let placement = self.build_placement(params, (width, height));
        self.events.push(Event::Graphics(GraphicsEvent::Transmit {
            id,
            format: ImageFormat::Png,
            compressed: false,
            width,
            height,
            data,
            placement: Some(placement),
        }));
    }

    /// 处理一条完整的 Kitty 图形协议 APC 载荷（不含开头的 `ESC _ G` 和结尾的 `ESC \`）。
    pub(super) fn handle_kitty_graphics(&mut self, payload: &[u8]) {
        let (control, data_b64) = match payload.iter().position(|&b| b == b';') {
            Some(at) => (&payload[..at], &payload[at + 1..]),
            None => (payload, &[][..]),
        };
        let Some(params) = parse_params(control) else {
            self.graphics.abort_chunk();
            return;
        };

        // 正在接收分块传输：若新包显式指定了非传输动作（如 `a=q`/`a=d`/`a=p`），中止旧分块并按新命令处理；
        // 否则作为后续块继承首块的参数，只看 `m` 与可选的 `q`。
        if self.graphics.chunk.is_some()
            && params.has_action
            && !matches!(params.action, Action::Transmit | Action::TransmitAndDisplay)
        {
            self.graphics.abort_chunk();
        }
        if let Some(mut pending) = self.graphics.chunk.take() {
            if params.has_quiet {
                pending.params.quiet = params.quiet;
            }
            if pending.b64.len() + data_b64.len() > MAX_KITTY_APC {
                self.reply_graphics(pending.params, Some("EFBIG:chunk payload too large"));
                return;
            }
            pending.b64.extend(
                data_b64
                    .iter()
                    .copied()
                    .filter(|b| !b.is_ascii_whitespace()),
            );
            if params.more {
                self.graphics.chunk = Some(pending);
                return;
            }
            self.finish_graphics(pending.params, &pending.b64);
            return;
        }

        if params.more && matches!(params.action, Action::Transmit | Action::TransmitAndDisplay) {
            if data_b64.len() > MAX_KITTY_APC {
                self.reply_graphics(params, Some("EFBIG:chunk payload too large"));
                return;
            }
            let b64 = data_b64
                .iter()
                .copied()
                .filter(|b| !b.is_ascii_whitespace())
                .collect();
            self.graphics.chunk = Some(PendingChunk { params, b64 });
            return;
        }

        self.finish_graphics(params, data_b64);
    }

    fn finish_graphics(&mut self, params: Params, data_b64: &[u8]) {
        match params.action {
            Action::Query => self.handle_query(params),
            Action::Transmit | Action::TransmitAndDisplay => {
                self.handle_transmit(
                    params,
                    data_b64,
                    params.action == Action::TransmitAndDisplay,
                );
            }
            Action::Place => self.handle_place(params),
            Action::Delete => self.handle_delete(params),
            Action::Unsupported => {
                self.reply_graphics(params, Some("ENOTSUP:unsupported action"));
            }
        }
    }

    fn handle_query(&mut self, params: Params) {
        if params.format.is_none() {
            self.reply_graphics(params, Some("ENOTSUP:unsupported format"));
            return;
        }
        if params.medium == Medium::Unsupported {
            self.reply_graphics(params, Some("ENOTSUP:unsupported medium"));
            return;
        }
        self.reply_graphics(params, None);
    }

    fn handle_transmit(&mut self, mut params: Params, data_b64: &[u8], display: bool) {
        let Some(format) = params.format else {
            self.reply_graphics(params, Some("ENOTSUP:unsupported format"));
            return;
        };
        let Some(decoded) = super::perform::base64(data_b64) else {
            self.reply_graphics(params, Some("EINVAL:invalid base64"));
            return;
        };
        let data = match params.medium {
            Medium::Direct => {
                if decoded.len() > MAX_IMAGE_BYTES {
                    self.reply_graphics(params, Some("EFBIG:image too large"));
                    return;
                }
                decoded
            }
            Medium::File | Medium::TempFile => {
                match read_medium_file(
                    &decoded,
                    params.offset,
                    params.size,
                    params.medium == Medium::TempFile,
                ) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        self.reply_graphics(params, Some(err));
                        return;
                    }
                }
            }
            Medium::Unsupported => {
                self.reply_graphics(params, Some("ENOTSUP:unsupported medium"));
                return;
            }
        };

        let (mut width, mut height) = (params.width, params.height);
        if format == ImageFormat::Png
            && !params.compressed
            && (width == 0 || height == 0)
            && let Some((w, h)) = png_dimensions(&data)
        {
            width = w;
            height = h;
        }
        if format != ImageFormat::Png && (width == 0 || height == 0) {
            self.reply_graphics(params, Some("EINVAL:missing dimensions"));
            return;
        }

        let reply_params = params;
        if params.id == 0 {
            params.id = self.graphics.alloc_id();
        }
        self.graphics.record_dims(params.id, width, height);

        let placement = display.then(|| self.build_placement(params, (width, height)));
        self.events.push(Event::Graphics(GraphicsEvent::Transmit {
            id: params.id,
            format,
            compressed: params.compressed,
            width,
            height,
            data,
            placement,
        }));
        // 客户端显式指定了 `i=` 或 `I=` 时才回写应答（未指定 `i` 但指定了 `I` 时附带分配的 `i`）。
        if reply_params.id != 0 || reply_params.number != 0 {
            self.reply_graphics(params, None);
        }
    }

    fn handle_place(&mut self, params: Params) {
        if params.id == 0 {
            self.reply_graphics(params, Some("ENOENT:missing image id"));
            return;
        }
        let dims = self
            .graphics
            .dims
            .get(&params.id)
            .copied()
            .unwrap_or((0, 0));
        let placement = self.build_placement(params, dims);
        self.events
            .push(Event::Graphics(GraphicsEvent::Place(placement)));
        self.reply_graphics(params, None);
    }

    fn handle_delete(&mut self, params: Params) {
        let alt = self.alt;
        let free = params.delete.is_ascii_uppercase();
        let cursor = self.cursor();
        let cur_line = self.current_line(cursor.row);
        let del = match params.delete.to_ascii_lowercase() {
            b'a' => ImageDelete::All { alt, free },
            b'i' => {
                if free && params.placement_id == 0 {
                    self.graphics.dims.remove(&params.id);
                }
                ImageDelete::ById {
                    id: params.id,
                    placement_id: params.placement_id,
                    free,
                }
            }
            b'c' => ImageDelete::AtCursor {
                alt,
                line: cur_line,
                col: cursor.col as u16,
                free,
            },
            b'p' | b'q' => {
                let row = params.src_y.saturating_sub(1) as usize;
                let col = params.src_x.saturating_sub(1) as u16;
                let line = self.current_line(row.min(self.rows.saturating_sub(1)));
                ImageDelete::AtCell {
                    alt,
                    line,
                    col,
                    z: params
                        .delete
                        .eq_ignore_ascii_case(&b'q')
                        .then_some(params.z),
                    free,
                }
            }
            b'x' => ImageDelete::ByCol {
                alt,
                col: params.src_x.saturating_sub(1) as u16,
                free,
            },
            b'y' => {
                let row = params.src_y.saturating_sub(1) as usize;
                ImageDelete::ByRow {
                    alt,
                    line: self.current_line(row.min(self.rows.saturating_sub(1))),
                    free,
                }
            }
            b'z' => ImageDelete::ByZ {
                alt,
                z: params.z,
                free,
            },
            _ => return,
        };
        if matches!(del, ImageDelete::All { free: true, .. }) {
            self.graphics.dims.clear();
        }
        self.events
            .push(Event::Graphics(GraphicsEvent::Delete(del)));
    }

    fn current_line(&self, screen_row: usize) -> u64 {
        if self.alt {
            screen_row as u64
        } else {
            self.history.range().1 + screen_row as u64
        }
    }

    /// 计算图片占据的行列并按需推进光标，返回锚定到行号的 [`ImagePlacement`]。
    fn build_placement(&mut self, params: Params, dims: (u32, u32)) -> ImagePlacement {
        let cursor = self.cursor();
        let start_row = cursor.row;
        let start_col = cursor.col;
        let mut line = self.current_line(start_row);
        let (cols, rows) = self.placement_cells(params, dims);

        if !params.no_cursor_move && rows > 0 {
            let advance = rows.saturating_sub(1);
            for _ in 0..advance {
                self.linefeed();
            }
            if self.alt && start_row + rows > self.rows {
                let scrolled = (start_row + rows) - self.rows;
                line = line.saturating_sub(scrolled as u64);
            }
            let cur = self.cursor();
            let end_col = start_col + cols;
            if end_col >= self.cols {
                let last_col = self.cols.saturating_sub(1);
                let s = self.screen_mut();
                s.cursor.row = cur.row;
                s.cursor.col = last_col;
                s.cursor.pending_wrap = true;
            } else {
                self.set_cursor(cur.row, end_col);
            }
        }

        ImagePlacement {
            image_id: params.id,
            placement_id: params.placement_id,
            alt: self.alt,
            line,
            col: start_col as u16,
            cols: u16::try_from(cols).unwrap_or(u16::MAX),
            rows: u16::try_from(rows).unwrap_or(u16::MAX),
            fit_cells: params.cols > 0 || params.rows > 0,
            src_x: params.src_x,
            src_y: params.src_y,
            src_w: params.src_w,
            src_h: params.src_h,
            cell_x: params.cell_x,
            cell_y: params.cell_y,
            z: params.z,
        }
    }

    fn cell_pixels(&self) -> (f64, f64) {
        let cell_w = if self.pixels.0 > 0 && self.cols > 0 {
            f64::from(self.pixels.0) / self.cols as f64
        } else {
            8.0
        };
        let cell_h = if self.pixels.1 > 0 && self.rows > 0 {
            f64::from(self.pixels.1) / self.rows as f64
        } else {
            16.0
        };
        (cell_w, cell_h)
    }

    fn placement_cells(&self, params: Params, dims: (u32, u32)) -> (usize, usize) {
        let (cell_w, cell_h) = self.cell_pixels();
        let img_w = if params.src_w > 0 {
            params.src_w
        } else {
            dims.0.saturating_sub(params.src_x)
        };
        let img_h = if params.src_h > 0 {
            params.src_h
        } else {
            dims.1.saturating_sub(params.src_y)
        };

        let (c, r) = match (usize::from(params.cols), usize::from(params.rows)) {
            (c, r) if c > 0 && r > 0 => (c, r),
            (c, 0) if c > 0 => {
                let r = if img_w > 0 && img_h > 0 {
                    ((c as f64 * cell_w * f64::from(img_h) / f64::from(img_w)) / cell_h).ceil()
                        as usize
                } else {
                    1
                };
                (c, r.max(1))
            }
            (0, r) if r > 0 => {
                let c = if img_w > 0 && img_h > 0 {
                    ((r as f64 * cell_h * f64::from(img_w) / f64::from(img_h)) / cell_w).ceil()
                        as usize
                } else {
                    1
                };
                (c.max(1), r)
            }
            _ => {
                if img_w > 0 && img_h > 0 {
                    let c =
                        ((f64::from(img_w) + f64::from(params.cell_x)) / cell_w).ceil() as usize;
                    let r =
                        ((f64::from(img_h) + f64::from(params.cell_y)) / cell_h).ceil() as usize;
                    (c.max(1), r.max(1))
                } else {
                    (1, 1)
                }
            }
        };
        (c.clamp(1, self.cols.max(1)), r.clamp(1, MAX_PLACEMENT_ROWS))
    }

    fn reply_graphics(&mut self, params: Params, err: Option<&str>) {
        // 无编号/序号且不是查询时按规范不回写应答。
        if params.id == 0 && params.number == 0 && params.action != Action::Query {
            return;
        }
        if err.is_none() && params.quiet >= 1 {
            return;
        }
        if err.is_some() && params.quiet >= 2 {
            return;
        }
        let mut out = String::from("\x1b_G");
        let mut sep = false;
        if params.id != 0 {
            out.push_str(&format!("i={}", params.id));
            sep = true;
        }
        if params.number != 0 {
            if sep {
                out.push(',');
            }
            out.push_str(&format!("I={}", params.number));
            sep = true;
        }
        if params.placement_id != 0 {
            if sep {
                out.push(',');
            }
            out.push_str(&format!("p={}", params.placement_id));
        }
        out.push(';');
        out.push_str(err.unwrap_or("OK"));
        out.push_str("\x1b\\");
        self.responses.extend_from_slice(out.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;
    use crate::protocol::Size;

    #[test]
    fn kitty_graphics_query_chunked_transmit_and_delete() {
        let mut term = Terminal::new(40, 10, 100);
        term.resize(Size {
            cols: 40,
            rows: 10,
            width: 320,
            height: 160,
        });

        // 1. Query: replies OK with image id and leaves cursor untouched.
        term.feed(b"\x1b_Gi=31,s=1,v=1,a=q,t=d,f=24;AAAA\x1b\\");
        assert_eq!(term.take_responses(), b"\x1b_Gi=31;OK\x1b\\");
        assert!(term.take_events().is_empty());
        assert_eq!(term.cursor(), (0, 0));

        // 2. Chunked transmit+display (2x2 RGBA = 16 bytes -> base64 split across 2 chunks).
        // Base64 of 16 zero bytes: "AAAAAAAAAAAAAAAAAAAAAA=="
        term.feed(b"\x1b_Ga=T,f=32,s=2,v=2,i=5,c=4,r=2,m=1;AAAAAAAAAA\x1b\\");
        assert!(term.take_events().is_empty());
        term.feed(b"\x1b_Gm=0;AAAAAAAAAAAA==\x1b\\after");
        assert_eq!(term.take_responses(), b"\x1b_Gi=5;OK\x1b\\");
        let events = term.take_events();
        assert_eq!(events.len(), 1);
        match &events[0] {
            Event::Graphics(GraphicsEvent::Transmit {
                id,
                format,
                width,
                height,
                data,
                placement: Some(p),
                ..
            }) => {
                assert_eq!(
                    (*id, *format, *width, *height),
                    (5, ImageFormat::Rgba, 2, 2)
                );
                assert_eq!(data.len(), 16);
                assert_eq!((p.line, p.col, p.cols, p.rows), (0, 0, 4, 2));
            }
            other => panic!("unexpected event: {other:?}"),
        }
        // Cursor advanced 1 row down (r=2 -> row 1) and 4 cols right, then printed "after".
        assert_eq!(term.cursor(), (1, 9));
        assert_eq!(term.line(1).trimmed(), "    after");

        // 3. Delete by id with free.
        term.feed(b"\x1b_Ga=d,d=I,i=5\x1b\\");
        assert_eq!(
            term.take_events(),
            [Event::Graphics(GraphicsEvent::Delete(ImageDelete::ById {
                id: 5,
                placement_id: 0,
                free: true,
            }))]
        );

        // 4. iTerm2 OSC 1337 inline image (BEL terminated) + normal OSC 0 continuity.
        term.feed(b"\x1b]1337;File=inline=0;width=4:AAAA\x07");
        assert!(term.take_events().is_empty());
        // Minimal 1x1 GIF89a header ("GIF89a\x01\x00\x01\x00" -> base64 "R0lGODlhAQABAA==")
        term.feed(b"\x1b]1337;File=inline=1;width=6;height=2:R0lGODlhAQABAA==\x07\x1b]0;ok\x07");
        let events = term.take_events();
        assert_eq!(events.len(), 2);
        match &events[0] {
            Event::Graphics(GraphicsEvent::Transmit {
                format: ImageFormat::Png,
                width: 1,
                height: 1,
                placement: Some(p),
                ..
            }) => {
                assert_eq!((p.cols, p.rows), (6, 2));
                assert!(p.fit_cells);
            }
            other => panic!("unexpected event: {other:?}"),
        }
        assert_eq!(events[1], Event::Title("ok".into()));
    }

    /// 临时文件介质只删除临时目录里名字合规的文件，带 `..` 的路径不得删到目录之外的文件。
    #[test]
    fn temp_medium_deletes_only_named_temp_files() {
        let dir = std::env::temp_dir().join(format!("winc-medium-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("tty-graphics-protocol")).unwrap();
        let victim = dir.join("victim.txt");
        std::fs::write(&victim, b"keep").unwrap();
        let image = dir.join("x-tty-graphics-protocol.png");
        std::fs::write(&image, b"data").unwrap();

        let escape = dir
            .join("tty-graphics-protocol")
            .join("..")
            .join("victim.txt");
        let escape = escape.to_str().unwrap().as_bytes();
        assert!(read_medium_file(escape, 0, None, true).is_err());
        assert!(victim.exists());

        let named = image.to_str().unwrap().as_bytes();
        assert_eq!(read_medium_file(named, 0, None, true).unwrap(), b"data");
        assert!(!image.exists());

        std::fs::remove_dir_all(dir).unwrap();
    }
}
