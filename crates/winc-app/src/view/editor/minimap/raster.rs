//! 栅格化可复用的微缩字形，合成透明的行位图。

use std::collections::HashMap;
use std::rc::Rc;

use cpui_render::{Color, Font, FontSet, Renderer};

use super::{COLUMN_WIDTH, MinimapGlyph, Palette};

/// 行位图的物理尺寸、基线和文字起点。
#[derive(Clone, Copy, PartialEq)]
pub(super) struct Geometry {
    /// 宽度（物理像素）。
    pub width: usize,
    /// 高度（物理像素），即一行的高度。
    pub height: usize,
    /// 第 0 列文字的横坐标（物理像素，可为小数）。
    pub text_x: f32,
    /// 基线到行顶的距离（物理像素）。
    pub baseline: i32,
}

/// 把微缩字形栅格化成只记录着墨像素的小块，再拼成行位图。
///
/// 用自己的离屏渲染器绘制字形：绘制缩略图时窗口的渲染器正在使用中。
pub(super) struct Raster {
    renderer: Renderer,
    tiles: HashMap<TileKey, Box<[Ink]>>,
    row: Vec<u32>,
}

/// 区分字形小块的条件：字符、占用列数、横向的四分之一像素相位和语法类别（决定颜色）。
#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct TileKey {
    ch: char,
    width: u8,
    phase: u8,
    kind: u8,
}

/// 字形小块中的一个着墨像素：相对笔位的横坐标、行内的纵坐标和预乘透明度的 ARGB 颜色。
struct Ink {
    x: i32,
    y: usize,
    argb: u32,
}

/// 字形小块的数量上限，超出时全部丢弃重建。
///
/// 常见代码只用到数百个字符，乘以四种相位和语法类别也在数千以内；上限防止大量不同字符（例如
/// 中日韩文本）使缓存无限增长。
const MAX_TILES: usize = 8192;

impl Raster {
    /// 按缩放比例 `scale`、背景色 `background` 和字体 `fonts` 创建；没有可用字体时返回 `None`，
    /// 缩略图改为逐字绘制。
    pub fn new(scale: f32, background: Color, fonts: &FontSet) -> Option<Self> {
        let renderer = Renderer::offscreen_with(2.0, 2.0, scale, background, fonts).ok()?;
        Some(Self {
            renderer,
            tiles: HashMap::new(),
            row: Vec::new(),
        })
    }

    /// 按 `geometry` 拼出一行字形 `glyphs` 的位图，返回非预乘透明度的 RGBA 像素。位图只宽到最右边
    /// 的着墨像素，没有着墨像素时为空。
    pub fn row(
        &mut self,
        geometry: Geometry,
        font: Font,
        cell: f32,
        palette: &Palette,
        glyphs: &[MinimapGlyph],
    ) -> Rc<[u8]> {
        if self.tiles.len() >= MAX_TILES {
            self.tiles.clear();
        }
        self.row.resize(geometry.width * geometry.height, 0);
        self.row.fill(0);
        let scale = self.renderer.scale();
        let mut width = 0;
        for glyph in glyphs {
            // 与 `cell_char` 的字形相位一致，位图可跨整像素位置复用。
            let x = geometry.text_x + f32::from(glyph.column) * COLUMN_WIDTH * scale;
            let quarters = (x * 4.0).round() as i32;
            let pen = quarters / 4;
            let key = TileKey {
                ch: glyph.ch,
                width: glyph.width,
                phase: (quarters % 4) as u8,
                kind: glyph.kind as u8,
            };
            let ink = self.tiles.entry(key).or_insert_with(|| {
                tile(
                    &mut self.renderer,
                    geometry,
                    font,
                    cell,
                    key,
                    glyph.color(palette),
                )
            });
            for pixel in ink {
                let col = (pen + pixel.x) as usize;
                if col < geometry.width {
                    width = width.max(col + 1);
                    let dst = &mut self.row[pixel.y * geometry.width + col];
                    *dst = over(pixel.argb, *dst);
                }
            }
        }

        let mut rgba = vec![0; width * geometry.height * 4];
        let inked = self
            .row
            .chunks(geometry.width)
            .flat_map(|row| &row[..width]);
        for (&argb, pixel) in inked.zip(rgba.as_chunks_mut::<4>().0) {
            let [a, r, g, b] = argb.to_be_bytes();
            if a != 0 {
                let a32 = u32::from(a);
                let straight = |v| ((u32::from(v) * 255 + a32 / 2) / a32) as u8;
                *pixel = [straight(r), straight(g), straight(b), a];
            }
        }
        Rc::from(rgba)
    }
}

/// 栅格化一个字形小块，只保留着墨的像素。
fn tile(
    renderer: &mut Renderer,
    geometry: Geometry,
    font: Font,
    cell: f32,
    key: TileKey,
    color: Color,
) -> Box<[Ink]> {
    let scale = renderer.scale();
    // 字形可略微伸出单元格。左右各留出一个字宽，再只保存实际着墨的像素。
    let padding = (2.0 * cell * scale).ceil() as i32 + 1;
    let width = (cell * f32::from(key.width) * scale).ceil() as i32 + 2 * padding + 1;
    let (w, h) = (width as f32 / scale, geometry.height as f32 / scale);
    let x = (padding as f32 + f32::from(key.phase) * 0.25) / scale;
    let image = renderer.draw_transparent(w, h, |frame| {
        frame.cell_char(
            font,
            (x, geometry.baseline as f32 / scale),
            cell,
            usize::from(key.width),
            key.ch,
            color,
            frame.bounds(),
        );
    });
    image
        .pixels
        .into_iter()
        .enumerate()
        .filter(|(_, argb)| *argb != 0)
        .map(|(index, argb)| Ink {
            x: (index % width as usize) as i32 - padding,
            y: index / width as usize,
            argb,
        })
        .collect()
}

/// 把预乘透明度的 ARGB 颜色 `src` 叠在 `dst` 上。
fn over(src: u32, dst: u32) -> u32 {
    if dst == 0 {
        return src;
    }
    let keep = 255 - (src >> 24);
    let mut channels = src.to_be_bytes();
    for (src, dst) in channels.iter_mut().zip(dst.to_be_bytes()) {
        *src += ((u32::from(dst) * keep + 127) / 255) as u8;
    }
    u32::from_be_bytes(channels)
}
