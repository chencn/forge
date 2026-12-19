//! 绘制图片差异的可见部分，两侧共用缩放比例。

use super::*;
use winc_editor::diff_view::{ImageDiff, ImageSide};
use winc_preview::image::{Picture, Source};

/// 图片与栏边之间的留白（逻辑像素）。
const MARGIN: f32 = 16.0;
/// 底部图片信息的高度（逻辑像素）。
const CAPTION_H: f32 = 24.0;

/// Draw an image diff with the shared diff header, banner, and file list.
pub(super) fn draw_diff(app: &mut App, frame: &mut Frame<'_>, view: &DiffView, parts: &DiffParts) {
    let Some(image) = view.image.as_deref() else {
        return;
    };
    let mut hits = Vec::new();
    draw(
        app,
        frame,
        image,
        parts,
        (parts.body.y, parts.body.h),
        &mut hits,
    );
    super::draw_header(app, frame, view, parts, 0.0, &mut hits);
    super::draw_banner(app, frame, view, parts, &mut hits);
    super::files::draw(app, frame, parts, &mut hits);
    app.hits.diff = hits;
}

pub(super) fn draw(
    app: &App,
    frame: &mut Frame<'_>,
    image: &ImageDiff,
    parts: &DiffParts,
    (y, height): (f32, f32),
    hits: &mut Vec<(Rect, DiffTarget)>,
) {
    let clip = parts.body;
    frame.surface(clip, app.palette.editor_bg);
    frame.rect(parts.ribbon, app.palette.separator);
    let panes = parts
        .panes
        .each_ref()
        .map(|pane| Rect::new(pane.rect.x, y, pane.rect.w, height));
    let areas = panes.map(picture_area);
    let scale = if image.fit {
        image
            .sides
            .iter()
            .zip(areas)
            .filter_map(|(side, (area, _))| {
                let picture = side.picture()?;
                Some((area.w / picture.width as f32).min(area.h / picture.height as f32))
            })
            .reduce(f32::min)
            .unwrap_or(1.0)
    } else {
        // 一个原图像素对应一个屏幕像素，含高分屏。
        1.0 / frame.scale()
    };
    for ((side, pane), (area, caption)) in image.sides.iter().zip(panes).zip(areas) {
        match side {
            ImageSide::Picture(picture) => {
                if let Some(hit) = draw_picture(app, frame, picture, (area, caption), scale, clip) {
                    hits.push((hit, DiffTarget::ImageZoom));
                }
            }
            ImageSide::Unavailable(error) => draw_message(app, frame, pane, error, clip),
            ImageSide::Missing => {
                draw_message(app, frame, pane, t!("git-image-diff-missing"), clip)
            }
        }
    }
}

/// 绘制图片和信息，返回可点击的图片区域。裁剪在绘制时完成，原始尺寸也无需整图缩放缓存。
fn draw_picture(
    app: &App,
    frame: &mut Frame<'_>,
    picture: &Picture,
    (area, caption): (Rect, Rect),
    scale: f32,
    clip: Rect,
) -> Option<Rect> {
    let text_clip = caption.intersect(clip);
    if text_clip.w > 0.0 && text_clip.h > 0.0 {
        let text = format!(
            "{} · {}×{} · {}",
            picture.format,
            picture.width,
            picture.height,
            winc_preview::image::size_label(picture.file_size)
        );
        let text = ellipsize(frame, &text, app.fonts.ui_small, caption.w);
        ui_text_small(
            frame,
            app,
            caption.x,
            caption,
            &text,
            app.palette.text_dim,
            text_clip,
        );
    }

    let (w, h) = (picture.width as f32 * scale, picture.height as f32 * scale);
    let rect = Rect::new(
        area.x + (area.w - w) / 2.0,
        area.y + (area.h - h) / 2.0,
        w,
        h,
    );
    let clip = area.intersect(clip);
    let hit = rect.intersect(clip);
    if hit.w <= 0.0 || hit.h <= 0.0 {
        return None;
    }
    if picture.transparent {
        super::super::editor::picture_checker(frame, &app.palette, rect, clip);
    }
    if let Source::Raster(pixels) = &picture.source {
        frame.pixels_scaled(rect, pixels.width, pixels.height, &pixels.rgba, clip);
    }
    // 很小的图也保留足够的命中范围，方便切回适应窗格。
    let pad = |edge: f32| ((16.0 - edge) / 2.0).max(0.0);
    Some(rect.inset(-pad(rect.w), -pad(rect.h)).intersect(clip))
}

fn picture_area(pane: Rect) -> (Rect, Rect) {
    let caption_h = CAPTION_H.min(pane.h);
    let body_h = (pane.h - caption_h).max(0.0);
    let area = Rect::new(pane.x, pane.y, pane.w, body_h).inset(MARGIN, MARGIN);
    let caption = Rect::new(pane.x, pane.y + body_h, pane.w, caption_h).inset(MARGIN, 0.0);
    (area, caption)
}

fn draw_message(app: &App, frame: &mut Frame<'_>, pane: Rect, message: &str, clip: Rect) {
    let row = pane.inset(MARGIN, 0.0);
    let clip = row.intersect(clip);
    if clip.w <= 0.0 || clip.h <= 0.0 {
        return;
    }
    let text = ellipsize(frame, message, app.fonts.ui, row.w);
    let width = frame.measure(Font::ui(app.fonts.ui), &text);
    let x = row.x + ((row.w - width) / 2.0).max(0.0);
    ui_text(frame, app, x, row, &text, app.palette.text_muted, clip);
}
