//! 编辑区右侧的缩略图：按语法颜色绘制微缩字形，半透明的滑块标出当前显示的范围。
//!
//! 只绘制缩略图容纳得下的行；文档长于缩略图时，缩略图随滚动位置按比例移动。自动换行时每个显示行
//! 各占一行；按整行断开的长行只读取缩略图范围内的若干段。每个显示行栅格化成位图后按文档行缓存，
//! 滚动时只绘制新出现的行。

use std::collections::HashMap;
use std::rc::Rc;

use winc_editor::panes::PaneId;
use winc_syntax::{Token, TokenContext};

use super::*;
use raster::{Geometry, Raster};

mod raster;

/// 微缩文字的字体大小（逻辑像素）。
const FONT_SIZE: f32 = 2.0;
/// 显示列之间的距离（逻辑像素），独立于实际字形的宽度。
const COLUMN_WIDTH: f32 = 0.75;
/// 文字左边留出的空隙（逻辑像素）。
const PAD: f32 = 4.0;
/// 滑块的圆角半径（逻辑像素）。
const SLIDER_RADIUS: f32 = 3.0;
/// 注释字形的不透明度（0 到 1）。
const COMMENT_OPACITY: f32 = 0.85;

/// 缩略图跨帧复用的内容：窗口内共用的微缩字形，以及每个窗格各自的行位图。
///
/// 字体、缩放比例或配色改变时全部丢弃。
#[derive(Default)]
pub(crate) struct MinimapCache {
    panes: HashMap<PaneId, MinimapRows>,
    font_revision: u64,
    scale: f32,
    palette: Option<Arc<Palette>>,
    raster: Option<Raster>,
}

impl MinimapCache {
    /// 渲染器的字体版本为 `revision`：与缓存所依据的版本不同时（本窗口或共用字体的其他窗口改了
    /// 字体）丢弃全部内容。
    pub(crate) fn sync_fonts(&mut self, revision: u64) {
        if self.font_revision != revision {
            *self = Self {
                font_revision: revision,
                ..Self::default()
            };
        }
    }

    /// 只保留仍然存在的窗格 `alive` 的行位图。
    pub(crate) fn retain_panes(&mut self, alive: &[PaneId]) {
        self.panes.retain(|pane, _| alive.contains(pane));
    }

    /// 按缩放比例 `scale` 和当前配色准备字形的栅格化；两者之一改变时重建，并丢弃各窗格的行位图。
    fn prepare(&mut self, palette: &Arc<Palette>, config: &winc_config::Config, scale: f32) {
        if self.scale != scale
            || self
                .palette
                .as_ref()
                .is_none_or(|old| !Arc::ptr_eq(old, palette))
        {
            self.scale = scale;
            self.palette = Some(Arc::clone(palette));
            self.raster = Raster::new(scale, palette.frame_bg, &crate::app::font_set(config));
            self.panes.clear();
        }
    }
}

/// 一个窗格的缩略图行：按文档行号缓存的绘制内容。
#[derive(Default)]
struct MinimapRows {
    key: Option<RowsKey>,
    revision: u64,
    line_count: usize,
    rows: HashMap<usize, CachedRow>,
    /// 按整行断开的超长行按（行号，段号）缓存的可见段位图，避免滚动和重绘时退化为逐字绘制。
    window_parts: HashMap<(usize, usize), RowInk>,
    last_bitmap: Option<(Vec<MinimapGlyph>, Rc<[u8]>)>,
    #[cfg(test)]
    prepared: usize,
}

/// 决定行内容的条件；任一项改变时缓存的行全部作废。
#[derive(PartialEq)]
struct RowsKey {
    document: winc_editor::DocumentId,
    columns: usize,
    rule: text::CellRule,
    language: &'static str,
    delimiter: Option<char>,
    /// 自动换行的（断行宽度，Tab 宽度）：改变时各行的分段随之改变。
    wrap: Option<(usize, usize)>,
    /// 后台断行是否仍在进行：完成后各行段数会更新，自动清空缓存。
    wrap_pending: bool,
    geometry: Geometry,
}

impl MinimapRows {
    /// 与文档 `doc` 同步：条件 `key` 改变时清空；文档改动后只丢弃从第一处改动到改动末尾的行，
    /// 行数改变时丢弃其后的全部行。
    fn sync_document(&mut self, doc: &winc_editor::Document, key: RowsKey) {
        let line_count = doc.text().line_count();
        if self.key.as_ref() != Some(&key) {
            self.key = Some(key);
            self.rows.clear();
            self.window_parts.clear();
            self.last_bitmap = None;
        } else if self.revision != doc.revision {
            let start = doc.unchanged_lines_since(self.revision);
            let end = doc
                .text()
                .rope()
                .filter(|_| self.line_count == line_count)
                .zip(doc.byte_span_since(self.revision))
                .map_or(usize::MAX, |(rope, edit)| {
                    rope.byte_to_line(edit.new.end.min(rope.len_bytes()))
                });
            // 行号未改变的行可以复用。后续的词法状态在逐行绘制时另行核对。
            self.rows.retain(|&line, _| line < start || line > end);
            // 编辑可能改变后续超长行行首的词法上下文，直接清空按段缓存即可。
            self.window_parts.clear();
        }
        self.revision = doc.revision;
        self.line_count = line_count;
    }
}

/// 一行的着色范围及各显示段的绘制内容。
struct CachedRow {
    revision: u64,
    /// 折行时的字符数上限和内联提示版本，未折行时为 `None`。
    wrap: Option<(usize, u64)>,
    context: Option<TokenContext>,
    tokens: Box<[Token]>,
    /// 表格的行首所在的引号内字段，见 `Document::open_field`。
    open: Option<usize>,
    parts: Vec<RowInk>,
}

/// 一行的绘制内容：空行、逐字绘制的字形（无法栅格化时），或栅格化好的行位图。
enum RowInk {
    Blank,
    Glyphs(Vec<MinimapGlyph>),
    Bitmap(Rc<[u8]>),
}

/// 缩略图中一个字符的内容、显示列、占用列数及语法类别。
#[derive(Clone, Copy, PartialEq, Eq)]
struct MinimapGlyph {
    ch: char,
    column: u16,
    width: u8,
    kind: TokenKind,
}

/// [`MinimapRows`] 的行数回收阈值；超出时保留当前显示的行。
///
/// 远大于缩略图通常可同时显示的行数，连续滚动时不会反复清空。
const ROWS_MAX: usize = 4096;
/// 每个窗格的位图和着色范围共用 4 MiB，超出时只保留当前显示的行。
///
/// 一行位图至多是缩略图宽度乘行高的 RGBA 像素，2 倍缩放下约 2 KiB。4 MiB 至少容纳约两千行，远多于
/// 缩略图一次显示的行数，又不随缩放比例或缩略图宽度增大而无限增长。
const BITMAP_BYTES: usize = 4 << 20;

/// 绘制缩略图；当前布局没有缩略图时不执行任何操作。
///
/// # Panics
///
/// `index` 超出 `documents` 的范围时 panic。
pub(super) fn draw_minimap(app: &mut App, frame: &mut Frame<'_>, index: usize) {
    let area = app.layout.minimap;
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let (first, slider, active) = app.minimap_view();
    let row_height = app.layout.minimap_row_height;
    let shown = app.layout.minimap_visible_rows();
    let doc = &mut app.editor.documents[index];
    let rule = doc.cell_rule(app.editor.tab_width.max(1));
    let segments = doc.folds().segments(first, shown, doc.text().line_count());
    let delimiter = doc.delimiter();
    if delimiter.is_none()
        && let (Some(start), Some(end)) = (segments.first(), segments.last())
    {
        app.caches.highlight_pending |= !doc.prepare_highlight_range(start.start..end.end);
    }
    let language = doc.highlighter.language();

    let color = p.text.alpha(if active { 0.16 } else { 0.08 });
    frame.rect_clipped(slider, SLIDER_RADIUS, color, area);

    // 光标所在行的底色绘制在代码下方，标出光标的位置。
    let caret = doc.row_of(doc.text().line_of(doc.selection.head));
    // 行号先相减再转为 `f32`：超过 2²⁴ 的行号 `f32` 无法逐一表示。
    let row_y = |row: usize| area.y + (row as f64 - first as f64) as f32 * row_height;
    let caret = Rect::new(area.x, row_y(caret), area.w, row_height);
    frame.rect_clipped(caret, 0.0, p.accent.alpha(p.accent.a * 0.5), area);

    let font = Font::mono(FONT_SIZE.min(row_height + 0.25)).bold();
    let metrics = frame.metrics(font);
    let glyph_cell = metrics.cell;
    // 行高是整物理像素，基线也对齐后，同一个字形滚到另一行时保持相同的像素形状。
    let scale = frame.scale();
    let baseline_px = ((row_height + metrics.cap_height) * 0.5 * scale).round();
    let baseline = ((area.y * scale).round() + baseline_px) / scale - area.y;
    let row_pixels = (row_height * scale).round();
    let row_clip = |y: f32| {
        // 文字裁剪向外取整。把上下边各缩进半个物理像素，使它们稳定取整到本行边界。
        let top = ((y * scale).round() + 0.5) / scale;
        let height = (row_pixels - 1.0) / scale;
        area.intersect(Rect::new(area.x, top, area.w, height))
    };
    let columns = ((area.w - PAD) / COLUMN_WIDTH) as usize;
    // 大文件未折行的行只读取缩略图可见列附近的字节（约 160 B），避免后台断行未完成期间
    // 每帧把数百条超长行各读 64 KiB 进主线程。
    let short_cap = (columns + 1) * 4;
    let large = doc.is_large();
    let (mut chars, mut tokens) = (Vec::new(), Vec::new());
    let text_x = area.x + PAD;
    let draw = |frame: &mut Frame<'_>, y: f32, glyphs: &[MinimapGlyph]| {
        let clip = row_clip(y);
        for glyph in glyphs {
            let x = text_x + f32::from(glyph.column) * COLUMN_WIDTH;
            let width = usize::from(glyph.width);
            let color = glyph.color(p);
            frame.cell_char(
                font,
                (x, y + baseline),
                glyph_cell,
                width,
                glyph.ch,
                color,
                clip,
            );
        }
    };

    let cache = &mut *app.caches.minimap.borrow_mut();
    cache.prepare(&app.palette, &app.config, scale);
    let mut raster = cache.raster.as_mut();
    let rows = cache.panes.entry(app.editor.panes.focused).or_default();
    let image_x = (area.x * scale).floor();
    let geometry = Geometry {
        width: ((area.right() * scale).ceil() - image_x) as usize,
        height: row_pixels as usize,
        text_x: text_x * scale - image_x,
        baseline: baseline_px as i32,
    };
    rows.sync_document(
        doc,
        RowsKey {
            document: doc.id,
            columns,
            rule,
            language: language.id,
            delimiter,
            wrap: doc.wrap_width(),
            wrap_pending: doc.wrap_pending(),
            geometry,
        },
    );
    let row_bytes = geometry.width * geometry.height * 4;
    let max_rows = (BITMAP_BYTES / row_bytes).min(ROWS_MAX).max(shown);
    let (parts, token_bytes) =
        rows.rows
            .values()
            .fold((rows.window_parts.len(), 0), |(parts, bytes), row| {
                (
                    parts + row.parts.len(),
                    bytes + std::mem::size_of_val(row.tokens.as_ref()),
                )
            });
    if parts > max_rows || parts * row_bytes + token_bytes > BITMAP_BYTES.max(shown * row_bytes) {
        rows.rows
            .retain(|line, _| segments.iter().any(|range| range.contains(line)));
        rows.window_parts.retain(|&(line, part), _| {
            segments.iter().any(|range| range.contains(&line))
                && (first..first + shown).contains(&(doc.row_of(line) + part))
        });
    }
    // 从显示行 `top` 起绘制一行的各段：行位图按整物理像素的位置绘制，其余逐字绘制。
    let paint = |frame: &mut Frame<'_>, parts: &[RowInk], top: usize| {
        for (part, ink) in parts.iter().enumerate() {
            let row = top + part;
            let y = row_y(row);
            if y + row_height <= area.y {
                continue;
            }
            if y >= area.bottom() {
                break;
            }
            match ink {
                RowInk::Blank => {}
                RowInk::Glyphs(glyphs) => draw(frame, y, glyphs),
                RowInk::Bitmap(bitmap) => {
                    let y = (area.y * scale).round() + ((row - first) * geometry.height) as f32;
                    let width = bitmap.len() / 4 / geometry.height;
                    let (at, height) = ((image_x / scale, y / scale), geometry.height as u32);
                    frame.pixels(at, width as u32, height, bitmap, area);
                }
            }
        }
    };

    for range in &segments {
        for line in range.clone() {
            let top = doc.row_of(line);
            if row_y(top) >= area.bottom() {
                break;
            }
            let mut context = doc.highlighter.token_context(line);
            let open = doc.open_field(line);
            let row_count = doc.rows_of(line);
            let wrapped = row_count > 1;
            let wrap = wrapped.then(|| {
                let epoch = if doc.inlay_gaps(line).is_empty() {
                    0
                } else {
                    doc.inlay_epoch()
                };
                (doc.wrap_limit_of(line), epoch)
            });
            let row = rows.rows.get_mut(&line).filter(|row| row.wrap == wrap);
            if let Some(row) = row.as_ref()
                && row.revision == doc.revision
                && (delimiter.is_some()
                    || row.context.is_some() && context.is_none_or(|now| row.context == Some(now)))
            {
                paint(frame, &row.parts, top);
                continue;
            }
            let visible_range = wrapped.then(|| {
                (
                    first.saturating_sub(top).min(row_count - 1),
                    (first + shown).saturating_sub(top).min(row_count),
                )
            });
            let mut window_range = visible_range;
            if let Some((from, to)) = visible_range
                && !rows.window_parts.is_empty()
                && doc.wrap_limit_of(line) == usize::MAX
            {
                let mut miss: Option<(usize, usize)> = None;
                for part in from..to {
                    if let Some(ink) = rows.window_parts.get(&(line, part)) {
                        paint(frame, std::slice::from_ref(ink), top + part);
                    } else {
                        miss = Some(match miss {
                            Some((lo, _)) => (lo, part + 1),
                            None => (part, part + 1),
                        });
                    }
                }
                if from < to && miss.is_none() {
                    continue;
                }
                if miss.is_some() {
                    window_range = miss;
                }
            }
            let load_known = |doc: &mut winc_editor::Document,
                              context: &mut Option<TokenContext>,
                              tokens: &mut Vec<Token>| {
                if context.is_none() {
                    doc.prepare_highlight(line);
                    *context = doc.highlighter.token_context(line);
                }
                doc.highlighter.known_tokens(line, tokens);
            };
            // 有行内断点索引的超长折行直接按缺失的可见段取窗口，跳过行首预读。
            let fast_window = if delimiter.is_none()
                && doc.has_long_rows(line)
                && let Some((from, to)) = window_range
            {
                doc.line_window(line, from..to)
            } else {
                None
            };
            let window = if let Some(w) = fast_window {
                tokens.clear();
                if w.col < MAX_LINE_CHARS {
                    load_known(doc, &mut context, &mut tokens);
                }
                Some(w)
            } else {
                let cap = if large && !wrapped {
                    short_cap
                } else {
                    MAX_LINE_BYTES
                };
                let read_chars = |doc: &winc_editor::Document, chars: &mut Vec<char>| {
                    let content = doc.text().line_prefix(line, cap);
                    let content = content.slice();
                    chars.clear();
                    chars.extend(content.chars().take(MAX_LINE_CHARS + 1));
                    content.len_bytes() + 3 >= cap
                };
                let capped = cap < MAX_LINE_BYTES;
                let mut clipped = capped && read_chars(doc, &mut chars);
                if delimiter.is_none() {
                    if clipped {
                        load_known(doc, &mut context, &mut tokens);
                    } else if !doc.known_highlight_tokens(line, &mut tokens) {
                        doc.highlight_tokens(line, &mut tokens);
                        context = doc.highlighter.token_context(line);
                    }
                }
                // 编辑可能改变未改动行的词法范围，即使分析窗口的起点相同。
                if let Some(row) = row
                    && row.open == open
                    && (delimiter.is_some() || row.tokens.as_ref() == tokens)
                {
                    row.revision = doc.revision;
                    row.context = context;
                    paint(frame, &row.parts, top);
                    continue;
                }
                if !capped {
                    clipped = read_chars(doc, &mut chars);
                }
                let long = chars.len() > MAX_LINE_CHARS || clipped;
                // 不断开的长行只需着色缩略图显示的列。
                chars.truncate(if long && !wrapped {
                    columns
                } else {
                    MAX_LINE_CHARS
                });
                if let Some(separator) = delimiter {
                    winc_syntax::columns::column_tokens(&chars, separator, open, &mut tokens);
                }
                // 按整行断开的长行只取缩略图范围内的行内窗口；着色只覆盖前
                // `MAX_LINE_CHARS` 个字符，其后按普通文本绘制。
                (wrapped && long)
                    .then(|| window_range.and_then(|(from, to)| doc.line_window(line, from..to)))
                    .flatten()
            };
            let (line_chars, breaks, first_part) = match &window {
                Some(w) => {
                    if w.col > 0 {
                        tokens.retain_mut(|token| {
                            token.start = token.start.saturating_sub(w.col);
                            token.end = token.end.saturating_sub(w.col);
                            token.end > 0
                        });
                    }
                    (&w.chars[..], w.breaks.clone(), w.part)
                }
                None => (
                    &chars[..],
                    fit_breaks(doc.line_breaks(line), chars.len()),
                    0,
                ),
            };
            let can_cache = delimiter.is_some()
                || context.is_some()
                || window.as_ref().is_some_and(|w| w.col >= MAX_LINE_CHARS);
            let cached = window.is_none() && can_cache;
            let len = line_chars.len();
            let base = top + first_part;
            let part_range = if cached {
                0..breaks.rows()
            } else {
                let start = first.saturating_sub(base).min(breaks.rows());
                let end = (first + shown).saturating_sub(base).min(breaks.rows());
                start..end
            };
            let mut parts = if cached {
                Vec::with_capacity(breaks.rows())
            } else {
                Vec::new()
            };
            for part in part_range {
                let abs_part = first_part + part;
                if window.is_some() && rows.window_parts.contains_key(&(line, abs_part)) {
                    continue;
                }
                let range = breaks.range(part, len);
                let segment = (range.start..range.end.min(len), breaks.indent_of(part));
                let mut row_glyphs = Vec::new();
                glyphs(
                    (line_chars, &tokens),
                    segment,
                    rule.with_advance(text::Advance::GRID),
                    columns,
                    |glyph| {
                        row_glyphs.push(glyph);
                    },
                );
                let ink = match raster.as_deref_mut() {
                    None => RowInk::Glyphs(row_glyphs),
                    Some(_) if row_glyphs.is_empty() => RowInk::Blank,
                    Some(raster) => {
                        #[cfg(test)]
                        {
                            rows.prepared += 1;
                        }
                        // 相邻的相同行（例如重复的代码）共用一份位图。
                        let (previous, bitmap) =
                            rows.last_bitmap.get_or_insert_with(Default::default);
                        if *previous != row_glyphs {
                            *bitmap = raster.row(geometry, font, glyph_cell, p, &row_glyphs);
                            *previous = row_glyphs;
                        }
                        RowInk::Bitmap(Rc::clone(bitmap))
                    }
                };
                if cached {
                    parts.push(ink);
                } else {
                    paint(frame, std::slice::from_ref(&ink), top + abs_part);
                    if window.is_some() && can_cache {
                        rows.window_parts.insert((line, abs_part), ink);
                    }
                }
            }
            if cached {
                paint(frame, &parts, top + first_part);
                rows.rows.insert(
                    line,
                    CachedRow {
                        revision: doc.revision,
                        wrap,
                        context,
                        open,
                        tokens: if delimiter.is_none() {
                            tokens.as_slice().into()
                        } else {
                            Box::new([])
                        },
                        parts,
                    },
                );
            }
        }
    }
}

impl MinimapGlyph {
    fn color(&self, palette: &Palette) -> Color {
        let color = palette.token(self.kind);
        if self.kind == TokenKind::Comment {
            color.alpha(color.a * COMMENT_OPACITY)
        } else {
            color
        }
    }
}

/// 按编辑器的显示列计算前 `columns` 列的字形位置。空白推进列号，绘制时只提交有字形的字符。
///
/// `line` 是整行的字符和词法单元，`segment` 是该显示行的字符范围和缩进（列）。
fn glyphs(
    (chars, tokens): (&[char], &[Token]),
    (range, indent): (Range<usize>, usize),
    rule: text::CellRule,
    columns: usize,
    mut f: impl FnMut(MinimapGlyph),
) {
    let mut behind = text::Behind::before(chars, range.start);
    let mut cell = indent;
    let mut next = tokens.partition_point(|token| token.end <= range.start);
    for (i, &c) in chars.iter().enumerate().take(range.end).skip(range.start) {
        if cell >= columns {
            break;
        }
        let column = cell;
        let width = behind.cells(c, cell, rule);
        cell += width;
        if rule.controls
            && let Some(label) = text::control_label(c)
        {
            for (k, ch) in label.chars().enumerate() {
                if column + k >= columns {
                    break;
                }
                f(MinimapGlyph {
                    ch,
                    column: (column + k) as u16,
                    width: 1,
                    kind: TokenKind::Comment,
                });
            }
            continue;
        }
        if width == 0 || c.is_whitespace() {
            continue;
        }
        while next < tokens.len() && tokens[next].end <= i {
            next += 1;
        }
        let kind = tokens
            .get(next)
            .filter(|token| token.start <= i)
            .map_or(TokenKind::Text, |token| token.kind);
        f(MinimapGlyph {
            ch: c,
            column: column as u16,
            width: width as u8,
            kind,
        });
    }
}
