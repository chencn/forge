//! 解码前按图片格式读取尺寸。

use super::Cursor;

/// GIF 同时核对画布和首帧的范围，其余格式使用解码器报告的尺寸。
///
/// # Errors
///
/// 文件头不完整或格式不受支持时返回原因。
pub(super) fn size(bytes: &[u8]) -> Result<(u32, u32), String> {
    match super::sniff(bytes) {
        Some("PNG") => {
            let reader = png::Decoder::new(Cursor::new(bytes))
                .read_info()
                .map_err(|e| e.to_string())?;
            Ok((reader.info().width, reader.info().height))
        }
        Some("JPEG") => super::jpeg_size(bytes),
        Some("GIF") => {
            let mut options = gif::DecodeOptions::new();
            options.check_frame_consistency(true);
            let mut reader = options
                .read_info(Cursor::new(bytes))
                .map_err(|e| e.to_string())?;
            reader.next_frame_info().map_err(|e| e.to_string())?;
            Ok((u32::from(reader.width()), u32::from(reader.height())))
        }
        Some("WebP") => {
            let reader =
                image_webp::WebPDecoder::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
            Ok(reader.dimensions())
        }
        Some("TIFF") => super::tiff::size(bytes),
        _ => Err(winc_i18n::t!("preview-image-format-unknown").to_owned()),
    }
}
