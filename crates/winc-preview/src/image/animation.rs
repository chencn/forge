//! 图片标签中的 GIF 顺序解码与帧合成。

use super::{Cursor, FILE_MAX, KEEP_MAX, Picture, Pixels, Source, kept_size, read, resize};
use gif::{ColorOutput, DecodeOptions, DisposalMethod, Repeat};
use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// 跳过压缩数据，读到第二帧的描述符即可确认是动画。
pub(super) fn animated(bytes: &[u8]) -> bool {
    let mut options = DecodeOptions::new();
    options.skip_frame_decoding(true);
    let Ok(mut reader) = options.read_info(bytes) else {
        return false;
    };
    matches!(reader.next_frame_info(), Ok(Some(_)))
        && matches!(reader.next_frame_info(), Ok(Some(_)))
}

type Frames = <gif::Decoder<Box<dyn io::BufRead + Send>> as IntoIterator>::IntoIter;

/// 本地文件流式读取（仅占 8 KiB 缓冲），远端文件回退到内存缓冲。
fn open_stream(path: &Path) -> Option<Box<dyn io::BufRead + Send>> {
    let meta = winc_backend::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len > FILE_MAX {
        return None;
    }
    if !winc_backend::is_remote(path) {
        #[allow(
            clippy::disallowed_methods,
            reason = "已确认本机路径，按流读取避免整份 GIF 常驻内存"
        )]
        let file = File::open(path).ok()?;
        return Some(Box::new(BufReader::new(file)));
    }
    let (_, bytes, _) = read(path).ok()?;
    Some(Box::new(Cursor::new(bytes)))
}

/// 多帧 GIF 的播放状态。本地文件按流解码，不把整份 GIF 留存在内存中。
pub struct Gif {
    path: PathBuf,
    frames: Option<Box<Frames>>,
    remaining: Repeat,
    canvas: Pixels,
    /// `DisposalMethod::Previous` 复用的备份画布，避免每帧重复分配整张画布。
    previous: Vec<u8>,
    /// 从上一帧回收的输出像素缓冲，避免播放期间每帧重复分配整张 RGBA 缓冲。
    recycle: Vec<u8>,
    /// 任一帧含透明像素后保持为真，避免播放期间棋盘格底纹在帧间闪烁。
    transparent: bool,
    density: u32,
    file_size: u64,
}

impl Gif {
    /// 首帧已通过尺寸检查，开始播放时才分配原尺寸画布。
    pub(super) fn new(path: &Path, picture: &Picture) -> Self {
        Self {
            path: path.to_path_buf(),
            frames: None,
            remaining: Repeat::default(),
            canvas: Pixels {
                width: picture.width,
                height: picture.height,
                rgba: Vec::new(),
            },
            previous: Vec::new(),
            recycle: Vec::new(),
            transparent: picture.transparent,
            density: picture.density,
            file_size: picture.file_size,
        }
    }

    fn read_frame(&mut self) -> Option<gif::Frame<'static>> {
        let first = self.frames.is_none();
        if let Some(frames) = &mut self.frames {
            if let Some(frame) = frames.next() {
                return frame.ok();
            }
            self.frames = None;
            if let Repeat::Finite(n) = &mut self.remaining {
                *n = n.checked_sub(1)?;
            }
        }

        // 每轮从磁盘流式重读，画布尺寸必须与标签中的图片一致。
        let stream = open_stream(&self.path)?;
        let mut options = DecodeOptions::new();
        options.set_color_output(ColorOutput::RGBA);
        let reader = options.read_info(stream).ok()?;
        let canvas = &mut self.canvas;
        let size = (u32::from(reader.width()), u32::from(reader.height()));
        if size != (canvas.width, canvas.height) {
            return None;
        }
        if first {
            self.remaining = reader.repeat();
        }
        let mut frames = Box::new(reader.into_iter());
        let frame = frames.next()?.ok()?;
        self.frames = Some(frames);
        canvas.rgba.clear();
        canvas
            .rgba
            .resize((canvas.width * canvas.height * 4) as usize, 0);
        Some(frame)
    }

    /// 回收已退出的上一帧像素缓冲，供下一帧原尺寸合成复用。
    pub fn recycle(&mut self, rgba: Vec<u8>) {
        let expected = (self.canvas.width * self.canvas.height * 4) as usize;
        if rgba.capacity() >= expected && rgba.capacity() <= expected.saturating_mul(2) {
            self.recycle = rgba;
        }
    }

    /// 释放解码器持有的流与合成画布，下次播放从首帧重新开始。
    pub fn release(&mut self) {
        self.frames = None;
        self.canvas.rgba = Vec::new();
        self.previous = Vec::new();
        self.recycle = Vec::new();
    }

    /// 在后台合成下一帧并返回显示时长。播放结束或数据损坏时返回空值，再次播放从首帧开始。
    pub fn next_frame(&mut self) -> Option<(Picture, Duration)> {
        let Some(frame) = self.read_frame() else {
            self.release();
            return None;
        };
        let delay = match frame.delay {
            0 | 1 => 100,
            n => u64::from(n) * 10,
        };
        let pixels = self.composite(&frame);
        if !self.transparent {
            self.transparent = pixels.rgba.as_chunks::<4>().0.iter().any(|p| p[3] < 255);
        }
        let picture = Picture {
            width: self.canvas.width,
            height: self.canvas.height,
            format: "GIF",
            file_size: self.file_size,
            transparent: self.transparent,
            source: Source::Raster(pixels),
            density: self.density,
        };
        Some((picture, Duration::from_millis(delay)))
    }
    /// 先按逻辑屏幕尺寸合成并取出显示图，再按本帧的处置方式为下一帧准备画布。
    fn composite(&mut self, frame: &gif::Frame<'_>) -> Pixels {
        let canvas = &mut self.canvas;
        let (w, h) = (canvas.width as usize, canvas.height as usize);
        let (x, y) = (usize::from(frame.left), usize::from(frame.top));
        let stride = usize::from(frame.width) * 4;
        let cols = stride.min(w.saturating_sub(x) * 4);
        let rows = usize::from(frame.height).min(h.saturating_sub(y));
        let save_previous = frame.dispose == DisposalMethod::Previous;
        if save_previous {
            self.previous.clear();
            self.previous.extend_from_slice(&canvas.rgba);
        }
        let region = |row| {
            let at = ((y + row) * w + x.min(w)) * 4;
            at..at + cols
        };
        for row in 0..rows {
            let src = &frame.buffer[row * stride..row * stride + cols];
            let dst = &mut canvas.rgba[region(row)];
            for (from, to) in src
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst.as_chunks_mut::<4>().0)
            {
                if from[3] != 0 {
                    *to = *from;
                }
            }
        }
        let size = kept_size(canvas.width, canvas.height, KEEP_MAX);
        let pixels = if size == (canvas.width, canvas.height) {
            let mut rgba = std::mem::take(&mut self.recycle);
            rgba.clear();
            rgba.extend_from_slice(&canvas.rgba);
            Pixels {
                width: canvas.width,
                height: canvas.height,
                rgba,
            }
        } else {
            self.recycle = Vec::new();
            resize(canvas, size.0, size.1)
        };
        if save_previous {
            canvas.rgba.copy_from_slice(&self.previous);
        } else if frame.dispose == DisposalMethod::Background {
            for row in 0..rows {
                canvas.rgba[region(row)].fill(0);
            }
        }
        pixels
    }
}
