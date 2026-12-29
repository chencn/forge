//! TIFF（含 BigTIFF）图片解码：读取首页位图并转换为 RGBA8。
//!
//! 解码前先核对 IFD 尺寸、色彩类型与内存上限（[`PIXELS_MAX`] 及 `tiff::decoder::Limits`）；
//! 需要缩小时按行转换为 RGBA 并直接送入 [`Shrinker`]，避免在原图缓冲区之外再分配一整份 RGBA
//! 缓冲区。不按 EXIF Orientation 标签旋转，与 JPEG/PNG 保持一致。

use std::io::Cursor;

use tiff::ColorType;
use tiff::decoder::{BufferLayoutPreference, Decoder, DecodingResult, Limits};
use tiff::tags::Tag;

use super::{PIXELS_MAX, Pixels, Shrinker, check_size, kept_size};

/// 解码缓冲区字节上限（约 381 MiB，与 1 亿像素 RGBA8 的 400 MB 上限对齐）。
const DECODING_BUFFER_LIMIT: usize = (PIXELS_MAX as usize) * 4;
/// 单个条带/瓦片解压中间缓冲区上限（128 MiB）。
const INTERMEDIATE_BUFFER_LIMIT: usize = 128 << 20;
/// 单个 IFD 标签值的字节上限（1 MiB），防止畸形元数据耗尽内存。
const IFD_VALUE_LIMIT: usize = 1 << 20;

fn limits() -> Limits {
    let mut lim = Limits::default();
    lim.decoding_buffer_size = DECODING_BUFFER_LIMIT;
    lim.intermediate_buffer_size = INTERMEDIATE_BUFFER_LIMIT;
    lim.ifd_value_size = IFD_VALUE_LIMIT;
    lim
}

type SliceDecoder<'a> = Decoder<Cursor<&'a [u8]>>;

/// 打开 TIFF 解码器并校验首页尺寸，不分配像素缓冲区。
fn open(bytes: &[u8]) -> Result<(SliceDecoder<'_>, u32, u32), String> {
    let mut decoder = Decoder::new(Cursor::new(bytes))
        .map_err(|e| e.to_string())?
        .with_limits(limits());
    let (width, height) = decoder.dimensions().map_err(|e| e.to_string())?;
    check_size(width, height)?;
    Ok((decoder, width, height))
}

/// 仅读取 TIFF 首页 IFD 的尺寸并做合法性校验，不分配像素缓冲区。
pub(super) fn size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let (_, width, height) = open(bytes)?;
    Ok((width, height))
}

/// 解码 TIFF 首页，按 `max`（[`super::KEEP_MAX`] 或 [`super::FULL`]）缩小，返回缩小后的图和原图尺寸。
pub(super) fn decode(bytes: &[u8], max: u32) -> Result<(Pixels, (u32, u32)), String> {
    let (mut decoder, width, height) = open(bytes)?;
    let color = decoder.colortype().map_err(|e| e.to_string())?;
    // 分配像素缓冲区之前先确认色彩类型与位深受支持，避免对不支持格式浪费巨额解码内存。
    let channels = channels_of(color)?;
    let bit_depth = color.bit_depth();
    if bit_depth < 8 && !matches!(bit_depth, 1 | 2 | 4) {
        return Err(winc_i18n::t!("preview-image-format-unsupported").to_owned());
    }
    let palette = if matches!(color, ColorType::Palette(_)) {
        Some(parse_colormap(
            &decoder
                .get_tag_u16_vec(Tag::ColorMap)
                .map_err(|e| e.to_string())?,
        )?)
    } else {
        None
    };

    let mut result = DecodingResult::U8(Vec::new());
    let layout = decoder
        .read_image_to_buffer(&mut result)
        .map_err(|e| e.to_string())?;
    // 超过解码缓冲区上限时 `tiff` 可能只读出第 1 个平面；此处显式拦截，避免渲染半成品。
    if result.as_buffer(0).as_bytes().len() < layout.complete_len {
        return Err(winc_i18n::t!("preview-image-too-large").to_owned());
    }
    drop(decoder);

    let pixels = convert_and_shrink(
        &result,
        &layout,
        color,
        channels,
        palette.as_deref(),
        (width, height),
        max,
    )?;
    Ok((pixels, (width, height)))
}

/// 解析 TIFF `ColorMap`（3×N 个 16 位分量：先全部 R，再全部 G，再全部 B）为 8 位 RGB 表。
fn parse_colormap(raw: &[u16]) -> Result<Vec<[u8; 3]>, String> {
    if raw.is_empty() || !raw.len().is_multiple_of(3) {
        return Err(winc_i18n::t!("preview-image-size-mismatch").to_owned());
    }
    let n = raw.len() / 3;
    let (rs, rest) = raw.split_at(n);
    let (gs, bs) = rest.split_at(n);
    Ok((0..n)
        .map(|i| [(rs[i] >> 8) as u8, (gs[i] >> 8) as u8, (bs[i] >> 8) as u8])
        .collect())
}

/// 将解码结果逐行转为 RGBA8；需要缩小时边转边送入 [`Shrinker`]，不另分配整张原图 RGBA。
fn convert_and_shrink(
    result: &DecodingResult,
    layout: &BufferLayoutPreference,
    color: ColorType,
    channels: usize,
    palette: Option<&[[u8; 3]]>,
    (width, height): (u32, u32),
    max: u32,
) -> Result<Pixels, String> {
    let (w, h) = (width as usize, height as usize);
    let kept = kept_size(width, height, max);
    let shrinking = kept != (width, height);

    let mut shrinker = shrinking.then(|| Shrinker::new(width, height, kept));
    let mut full_rgba = (!shrinking).then(|| Vec::with_capacity(w * h * 4));
    let mut row_rgba = vec![0u8; w * 4];

    let bit_depth = color.bit_depth();
    if bit_depth < 8 {
        let DecodingResult::U8(raw) = result else {
            return Err(winc_i18n::t!("preview-image-size-mismatch").to_owned());
        };
        if layout.planes > 1 {
            return Err(winc_i18n::t!("preview-image-format-unsupported").to_owned());
        }
        let bits = usize::from(bit_depth);
        let min_row_bytes = (w * channels * bits).div_ceil(8);
        let row_bytes = layout.row_stride.map_or(min_row_bytes, |s| s.get());
        if row_bytes < min_row_bytes {
            return Err(winc_i18n::t!("preview-image-size-mismatch").to_owned());
        }
        let mask = ((1u16 << bits) - 1) as u8;
        let scale = |v: u8| ((u16::from(v) * 255) / u16::from(mask)) as u8;
        let mut unpacked = vec![0u8; w * channels];

        for y in 0..h {
            let start = y
                .checked_mul(row_bytes)
                .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
            let src = raw
                .get(start..start + min_row_bytes)
                .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
            for (i, slot) in unpacked.iter_mut().enumerate() {
                let bit_pos = i * bits;
                let byte = src[bit_pos / 8];
                let shift = 8 - bits - (bit_pos % 8);
                let v = (byte >> shift) & mask;
                *slot = if palette.is_some() { v } else { scale(v) };
            }
            pack_rgba_row(color, palette, &unpacked, &mut row_rgba)?;
            emit_row(&row_rgba, shrinker.as_mut(), full_rgba.as_mut());
        }
    } else if matches!(color, ColorType::Palette(16)) {
        // 16 位调色板索引不能右移 8 位，需保留完整 0..65535 索引查 ColorMap。
        let DecodingResult::U16(indices) = result else {
            return Err(winc_i18n::t!("preview-image-size-mismatch").to_owned());
        };
        let map =
            palette.ok_or_else(|| winc_i18n::t!("preview-image-palette-unexpanded").to_owned())?;
        let row_stride = sample_stride(layout.row_stride, 2, w)?;
        for y in 0..h {
            let start = y
                .checked_mul(row_stride)
                .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
            let row = indices
                .get(start..start + w)
                .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
            for (p, &idx) in row_rgba.as_chunks_mut::<4>().0.iter_mut().zip(row) {
                let rgb = map.get(usize::from(idx)).copied().unwrap_or([0, 0, 0]);
                *p = [rgb[0], rgb[1], rgb[2], 255];
            }
            emit_row(&row_rgba, shrinker.as_mut(), full_rgba.as_mut());
        }
    } else {
        let bytes_per_sample = sample_byte_width(result);
        let planes = layout.planes.max(1);
        let expected_row = if planes == 1 { w * channels } else { w };
        let row_stride = sample_stride(layout.row_stride, bytes_per_sample, expected_row)?;
        let plane_samples = if planes > 1 {
            if planes < channels {
                return Err(winc_i18n::t!("preview-image-size-mismatch").to_owned());
            }
            sample_stride(layout.plane_stride, bytes_per_sample, h * row_stride)?
        } else {
            0
        };
        let mut row_samples = vec![0u8; w * channels];
        let mut plane_row = (planes > 1).then(|| vec![0u8; w]);

        for y in 0..h {
            let row_off = y
                .checked_mul(row_stride)
                .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
            if planes == 1 {
                extract_u8_slice(result, row_off, &mut row_samples)?;
            } else {
                // 平面布局（PlanarConfiguration = 2）：各通道分平面存放，按行交织为 chunky 样本。
                let plane_row = plane_row.as_mut().unwrap();
                for ch in 0..channels {
                    let src_start = ch
                        .checked_mul(plane_samples)
                        .and_then(|p| p.checked_add(row_off))
                        .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
                    extract_u8_slice(result, src_start, plane_row)?;
                    for (x, &val) in plane_row.iter().enumerate() {
                        row_samples[x * channels + ch] = val;
                    }
                }
            }
            pack_rgba_row(color, palette, &row_samples, &mut row_rgba)?;
            emit_row(&row_rgba, shrinker.as_mut(), full_rgba.as_mut());
        }
    }

    if let Some(shrinker) = shrinker {
        shrinker.finish()
    } else {
        Ok(Pixels {
            width,
            height,
            rgba: full_rgba.unwrap_or_default(),
        })
    }
}

/// 将字节跨度换算为样本数跨度，并校验对齐与下界。
fn sample_stride(
    stride: Option<std::num::NonZeroUsize>,
    bytes_per_sample: usize,
    min_samples: usize,
) -> Result<usize, String> {
    let Some(bytes) = stride else {
        return Ok(min_samples);
    };
    let bytes = bytes.get();
    if !bytes.is_multiple_of(bytes_per_sample) || bytes / bytes_per_sample < min_samples {
        return Err(winc_i18n::t!("preview-image-size-mismatch").to_owned());
    }
    Ok(bytes / bytes_per_sample)
}

fn emit_row(row_rgba: &[u8], shrinker: Option<&mut Shrinker>, full_rgba: Option<&mut Vec<u8>>) {
    if let Some(s) = shrinker {
        s.push(row_rgba);
    } else if let Some(out) = full_rgba {
        out.extend_from_slice(row_rgba);
    }
}

fn channels_of(color: ColorType) -> Result<usize, String> {
    Ok(match color {
        ColorType::Gray(_) | ColorType::Palette(_) => 1,
        ColorType::GrayA(_) => 2,
        ColorType::RGB(_) | ColorType::YCbCr(_) => 3,
        ColorType::RGBA(_) | ColorType::CMYK(_) => 4,
        ColorType::CMYKA(_) => 5,
        ColorType::Multiband { num_samples, .. } if num_samples >= 1 => usize::from(num_samples),
        _ => return Err(winc_i18n::t!("preview-image-format-unsupported").to_owned()),
    })
}

fn sample_byte_width(result: &DecodingResult) -> usize {
    match result {
        DecodingResult::U8(_) | DecodingResult::I8(_) => 1,
        DecodingResult::U16(_) | DecodingResult::I16(_) | DecodingResult::F16(_) => 2,
        DecodingResult::U32(_) | DecodingResult::I32(_) | DecodingResult::F32(_) => 4,
        DecodingResult::U64(_) | DecodingResult::I64(_) | DecodingResult::F64(_) => 8,
    }
}

/// 从任意位深/有符号/浮点 [`DecodingResult`] 中按 `start..start + dst.len()` 取出样本并归一化到 `u8`。
fn extract_u8_slice(result: &DecodingResult, start: usize, dst: &mut [u8]) -> Result<(), String> {
    match result {
        DecodingResult::U8(v) => {
            let end = start
                .checked_add(dst.len())
                .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
            dst.copy_from_slice(
                v.get(start..end)
                    .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?,
            );
            Ok(())
        }
        DecodingResult::U16(v) => map_slice(v, start, dst, |s| (s >> 8) as u8),
        DecodingResult::U32(v) => map_slice(v, start, dst, |s| (s >> 24) as u8),
        DecodingResult::U64(v) => map_slice(v, start, dst, |s| (s >> 56) as u8),
        DecodingResult::I8(v) => map_slice(v, start, dst, |s| (s as u8).wrapping_add(0x80)),
        DecodingResult::I16(v) => map_slice(v, start, dst, |s| {
            ((s as u16).wrapping_add(0x8000) >> 8) as u8
        }),
        DecodingResult::I32(v) => map_slice(v, start, dst, |s| {
            ((s as u32).wrapping_add(0x8000_0000) >> 24) as u8
        }),
        DecodingResult::I64(v) => map_slice(v, start, dst, |s| {
            ((s as u64).wrapping_add(0x8000_0000_0000_0000) >> 56) as u8
        }),
        DecodingResult::F16(v) => map_slice(v, start, dst, |s| float_to_u8(s.to_f32())),
        DecodingResult::F32(v) => map_slice(v, start, dst, float_to_u8),
        DecodingResult::F64(v) => map_slice(v, start, dst, |s| float_to_u8(s as f32)),
    }
}

fn map_slice<T: Copy>(
    src: &[T],
    start: usize,
    dst: &mut [u8],
    f: impl Fn(T) -> u8,
) -> Result<(), String> {
    let end = start
        .checked_add(dst.len())
        .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
    let slice = src
        .get(start..end)
        .ok_or_else(|| winc_i18n::t!("preview-image-truncated").to_owned())?;
    for (d, &s) in dst.iter_mut().zip(slice) {
        *d = f(s);
    }
    Ok(())
}

fn float_to_u8(v: f32) -> u8 {
    if v.is_nan() {
        0
    } else {
        (v.clamp(0.0, 1.0) * 255.0).round() as u8
    }
}

/// 将一行已归一化到 8 位的像素按色彩空间写入 RGBA8 行缓冲 `out`。
fn pack_rgba_row(
    color: ColorType,
    palette: Option<&[[u8; 3]]>,
    src: &[u8],
    out: &mut [u8],
) -> Result<(), String> {
    let dst = out.as_chunks_mut::<4>().0;
    match color {
        ColorType::Gray(_) => {
            for (p, &g) in dst.iter_mut().zip(src) {
                *p = [g, g, g, 255];
            }
        }
        ColorType::GrayA(_) => {
            for (p, s) in dst.iter_mut().zip(src.as_chunks::<2>().0) {
                *p = [s[0], s[0], s[0], s[1]];
            }
        }
        ColorType::RGB(_) => {
            for (p, s) in dst.iter_mut().zip(src.as_chunks::<3>().0) {
                *p = [s[0], s[1], s[2], 255];
            }
        }
        ColorType::RGBA(_) => {
            out.copy_from_slice(src);
        }
        ColorType::Palette(_) => {
            let map = palette
                .ok_or_else(|| winc_i18n::t!("preview-image-palette-unexpanded").to_owned())?;
            for (p, &idx) in dst.iter_mut().zip(src) {
                let rgb = map.get(usize::from(idx)).copied().unwrap_or([0, 0, 0]);
                *p = [rgb[0], rgb[1], rgb[2], 255];
            }
        }
        ColorType::CMYK(_) => {
            for (p, s) in dst.iter_mut().zip(src.as_chunks::<4>().0) {
                let [r, g, b] = cmyk_to_rgb(s[0], s[1], s[2], s[3]);
                *p = [r, g, b, 255];
            }
        }
        ColorType::CMYKA(_) => {
            for (p, s) in dst.iter_mut().zip(src.as_chunks::<5>().0) {
                let [r, g, b] = cmyk_to_rgb(s[0], s[1], s[2], s[3]);
                *p = [r, g, b, s[4]];
            }
        }
        ColorType::YCbCr(_) => {
            for (p, s) in dst.iter_mut().zip(src.as_chunks::<3>().0) {
                let [r, g, b] = ycbcr_to_rgb(s[0], s[1], s[2]);
                *p = [r, g, b, 255];
            }
        }
        ColorType::Multiband { num_samples, .. } => {
            let n = usize::from(num_samples);
            for (p, s) in dst.iter_mut().zip(src.chunks_exact(n)) {
                *p = match n {
                    1 => [s[0], s[0], s[0], 255],
                    2 => [s[0], s[0], s[0], s[1]],
                    _ => [s[0], s[1], s[2], 255],
                };
            }
        }
        _ => return Err(winc_i18n::t!("preview-image-format-unsupported").to_owned()),
    }
    Ok(())
}

fn cmyk_to_rgb(c: u8, m: u8, y: u8, k: u8) -> [u8; 3] {
    let inv_k = 255 - u16::from(k);
    let ch = |v: u8| (((255 - u16::from(v)) * inv_k + 127) / 255) as u8;
    [ch(c), ch(m), ch(y)]
}

fn ycbcr_to_rgb(y: u8, cb: u8, cr: u8) -> [u8; 3] {
    let y = f32::from(y);
    let cb = f32::from(cb) - 128.0;
    let cr = f32::from(cr) - 128.0;
    let clamp = |v: f32| v.clamp(0.0, 255.0).round() as u8;
    [
        clamp(y + 1.402 * cr),
        clamp(y - 0.344_136 * cb - 0.714_136 * cr),
        clamp(y + 1.772 * cb),
    ]
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use tiff::encoder::colortype::{Gray16, RGB8, RGBA8};
    use tiff::encoder::{Compression, TiffEncoder};

    use crate::image::{PAGE_PIXELS, load_bytes, load_bytes_within};

    #[test]
    fn decodes_tiff_rgb_rgba_gray16_lzw_deflate_multipage_and_enforces_pixel_limit() {
        // 1. 多页 TIFF：首页 RGBA8（Deflate 压缩、含半透明像素），第二页不同颜色 -> 正确解码首页且识别透明通道。
        let mut multipage = Vec::new();
        {
            let mut enc = TiffEncoder::new(Cursor::new(&mut multipage))
                .unwrap()
                .with_compression(Compression::Deflate(tiff::encoder::DeflateLevel::Fast));
            enc.write_image::<RGBA8>(
                2,
                2,
                &[
                    255, 0, 0, 255, 0, 255, 0, 128, // row 0
                    0, 0, 255, 255, 255, 255, 0, 255, // row 1
                ],
            )
            .unwrap();
            enc.write_image::<RGB8>(1, 1, &[10, 20, 30]).unwrap();
        }
        let pic = load_bytes(&multipage).expect("decode multipage deflate RGBA TIFF");
        assert_eq!(pic.format, "TIFF");
        assert_eq!((pic.width, pic.height), (2, 2));
        assert!(pic.transparent);
        let crate::image::Source::Raster(px) = &pic.source else {
            panic!("expected raster");
        };
        assert_eq!(&px.rgba[0..8], &[255, 0, 0, 255, 0, 255, 0, 128]);

        // 2. 16-bit 灰度 LZW BigTIFF：验证 BigTIFF 魔数识别与高字节映射到 RGBA8 灰度。
        let mut gray16 = Vec::new();
        {
            let mut enc = TiffEncoder::new_big(Cursor::new(&mut gray16))
                .unwrap()
                .with_compression(Compression::Lzw);
            enc.write_image::<Gray16>(2, 1, &[0x0000, 0x80ff]).unwrap();
        }
        let pic = load_bytes(&gray16).expect("decode LZW Gray16 BigTIFF");
        assert!(!pic.transparent);
        let crate::image::Source::Raster(px) = &pic.source else {
            panic!("expected raster");
        };
        assert_eq!(&px.rgba, &[0, 0, 0, 255, 0x80, 0x80, 0x80, 255]);

        // 3. 头部像素数超限时在解码前直接拒绝（与 PNG/JPEG/GIF/WebP 一致的防护）。
        assert!(load_bytes_within(&multipage, 3).is_err());
        assert!(load_bytes_within(&multipage, PAGE_PIXELS).is_ok());

        // 4. 畸形超大尺寸 IFD 在 check_size 阶段即被拦截，不分配像素缓冲区。
        let mut fake = multipage.clone();
        let mut huge = Vec::new();
        {
            let mut enc = TiffEncoder::new(Cursor::new(&mut huge)).unwrap();
            enc.write_image::<RGB8>(2, 2, &[0; 12]).unwrap();
        }
        let ifd_off = u32::from_le_bytes(huge[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(huge[ifd_off..ifd_off + 2].try_into().unwrap()) as usize;
        for i in 0..count {
            let entry = ifd_off + 2 + i * 12;
            let tag = u16::from_le_bytes(huge[entry..entry + 2].try_into().unwrap());
            if tag == 256 || tag == 257 {
                huge[entry + 8..entry + 12].copy_from_slice(&50_000u32.to_le_bytes());
            }
        }
        assert!(load_bytes(&huge).is_err());
        // 截断文件报错不 panic。
        fake.truncate(16);
        assert!(load_bytes(&fake).is_err());
    }
}
