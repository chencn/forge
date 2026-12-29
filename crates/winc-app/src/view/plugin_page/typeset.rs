//! Markdown、公式和表格的排版与绘制：排版引擎的上下文按页面配色建立，绘制时只画与可视范围
//! 相交的项。比正文列宽的表格按页面记下的位置横向平移，两侧有渐隐，底边有滚动条。

use std::collections::{HashMap, HashSet};

use winc_typeset::{Colors, Cx, DETAILS, Env, Item, LaidBlock, Memo, Out};

use super::*;
use crate::app::ScrollArea;
use crate::app::plugins::page_input::PageTable;
use crate::app::plugins::pages::MAX_SPAN_LINKS;
use crate::plugin_page::{TypesetJob, TypesetRow};
use crate::view::preview::markdown::table::draw_table_fades;
use crate::view::preview::typeset_items::{draw_check, draw_typeset_items};
use winc_layout::hscrollbar_thumb;

/// 页面配色的标识，换主题时变化：排版引擎把正文、链接、代码和表格的颜色算进了排版结果。
pub(super) fn theme_key(p: &Palette, surface: Color) -> u64 {
    winc_typeset::memo_key(|hasher| {
        use std::hash::Hash;
        p.dark.hash(hasher);
        let colors = [
            surface,
            p.text,
            p.text_muted,
            p.text_dim,
            p.accent,
            p.error,
            p.warning,
            p.syntax_text,
            p.syntax_keyword,
            p.syntax_builtin,
            p.syntax_string,
            p.syntax_number,
            p.syntax_comment,
            p.syntax_function,
            p.syntax_decorator,
            p.syntax_property,
            p.syntax_interpolation,
        ];
        for c in colors {
            [c.r, c.g, c.b, c.a].map(f32::to_bits).hash(hasher);
        }
    })
}

/// 为排版引擎提供插件图片的槽位，未识别的地址显示替代文字。
pub(super) fn lay(
    measure: &mut Measurer<'_, '_>,
    job: &TypesetJob<'_>,
    memo: &mut Memo,
) -> Vec<LaidBlock> {
    let app = measure.app;
    let p = &*app.palette;
    // 排版引擎按路径索引，只有排版时才转换标识，只提供尺寸。
    let mut images = HashMap::new();
    let mut refs = HashMap::new();
    for image in job.images {
        if let Some(id) = app.page_image_id(measure.doc, &image.source) {
            let path = std::path::PathBuf::from(id.to_string());
            {
                let slot = app.page_image_size_slot(measure.doc, id);
                let size = match slot.unwrap_or(&ImageSlot::Loading) {
                    ImageSlot::Ready {
                        width,
                        height,
                        density,
                        ..
                    } => ImageSlot::Ready {
                        width: *width,
                        height: *height,
                        density: *density,
                        picture: None,
                        pixels: Vec::new(),
                        drawing: Vec::new(),
                    },
                    // 未解码时保留可见占位，进入视口才请求图片。
                    ImageSlot::Loading => ImageSlot::Ready {
                        width: job.size.ceil() as u32,
                        height: job.size.ceil() as u32,
                        density: 1,
                        picture: None,
                        pixels: Vec::new(),
                        drawing: Vec::new(),
                    },
                    ImageSlot::Failed => ImageSlot::Failed,
                };
                images.insert(path.clone(), size);
            }
            measure.images.insert(id, image.source.clone());
            refs.insert(image.url.as_str(), path);
        }
    }
    let token = |kind| p.token(kind);
    memo.limit_image_edge(crate::app::plugins::pages::MAX_BOX);
    let mut cx = Cx {
        frame: measure.frame,
        base: job.size,
        prose: PROSE_FONT,
        token: &token,
        surface: measure.base,
        accent: p.accent,
        colors: Colors::new(p.text, p.text_muted, p.accent, p.dark),
        dark: p.dark,
        images: &images,
        image_path: &|url| refs.get(url).cloned(),
        wanted: Vec::new(),
        memo,
        toggled: job.toggled,
        text: String::new(),
        chars: 0,
        raw: None,
        cell: None,
        preedit: false,
        line_numbers: false,
        code_wrap: true,
        tall: f32::INFINITY,
        repeat: 0,
        toggles: HashMap::new(),
        bleed: (0.0, 0.0),
        heading_number: None,
    };
    let env = Env {
        color: cx.colors.text,
        depth: 0,
    };
    let mut laid = Vec::with_capacity(job.blocks.len());
    for (index, block) in job.blocks.iter().enumerate() {
        cx.repeat = job.repeats.get(index).copied().unwrap_or(0);
        let mut out = Out::default();
        cx.text.clear();
        cx.chars = 0;
        cx.toggles.clear();
        cx.memo.take_touched();
        let flow = cx.block(block, 0.0, 0.0, job.width, env, &mut out);
        let mut block = LaidBlock::new(
            flow.height,
            out.items,
            out.anchors,
            cx.text.as_str().into(),
            cx.chars,
            cx.memo.take_touched(),
        );
        block.scrolls = out.scrolls;
        laid.push(block);
    }
    laid
}

/// 绘制上沿在 `y` 处的一行排好的内容 `laid`：各项、链接和折叠块标题的命中范围、勾选框，以及
/// 横向滚动的表格的渐隐和滚动条。
pub(super) fn draw(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &mut RowPaint,
    row: &PageRow,
    (laid, y): (&TypesetRow, f32),
    images: &HashMap<ImageId, MediaSource>,
) {
    let (area, doc, page) = (paint.area, paint.doc, paint.base);
    let left = paint.left + row.x;
    // 横排的容器中各行并排，内容裁剪到自己的宽度，两侧留出字形伸出的余量。
    let clip = Rect::new(left - 2.0, area.y, row.w + 4.0, area.h).intersect(area);
    let palette = Arc::clone(&app.palette);
    let p = &*palette;
    let block = &laid.laid;
    let mut shown = std::mem::take(&mut paint.shown);
    block.visible(clip.y - y, clip.bottom() - y, &mut shown);
    for &k in &shown {
        let item = &block.items[k as usize];
        let (off, strip) = match block.scroller_of(k as usize) {
            Some(s) => {
                let scroller = &block.scrolls[s];
                let off = paint.scrolled((laid.key, s as u16), scroller.max());
                let rect = scroller.rect;
                (
                    off,
                    Some(Rect::new(left + rect.x, y + rect.y, rect.w, rect.h)),
                )
            }
            None => (0.0, None),
        };
        let clip = strip.map_or(clip, |strip| clip.intersect(strip));
        let at = |r: &Rect| Rect::new(left - off + r.x, y + r.y, r.w, r.h);
        if let Some(range) = &paint.mark
            && let Item::Text {
                x,
                baseline,
                text,
                font,
                span: Some(span),
                ..
            } = item
            && span.source.is_some()
        {
            let local = |at: usize| {
                span.chars_before(text, at.saturating_sub(laid.base))
                    .min(span.advances.len())
            };
            let (a, b) = (local(range.start), local(range.end));
            if a < b {
                let x0 = left - off + x + span.advances[..a].iter().sum::<f32>();
                let width = span.advances[a..b].iter().sum();
                let (top, h) =
                    crate::app::preview::markdown::laid::line_box(y + baseline, font.size);
                frame.rect_clipped(Rect::new(x0, top, width, h), 2.0, p.selection, clip);
            }
        }
        match item {
            Item::Link {
                rect,
                url,
                occurrence,
                ..
            } => {
                let rect = at(rect);
                let visible = rect.intersect(clip);
                if visible.w <= 0.0 || visible.h <= 0.0 {
                    continue;
                }
                let focused = paint.ring_key().is_some_and(|focus| laid.links.iter().any(|(at,key)| {
                    &**key == focus && matches!(&block.items[*at], Item::Link { occurrence: first, .. } if first == occurrence)
                }));
                if focused {
                    let ring = rect.inset(-2.0, -2.0);
                    let accent = p.accent;
                    super::super::dialog::focus_outline(frame, ring, RADIUS_ROW, accent, clip);
                }
                let hit = match url.strip_prefix(DETAILS) {
                    Some(_) => PageHit {
                        stamp: paint.stamp,
                        doc,
                        id: Arc::clone(url),
                        url: None,
                        kind: HitKind::Details(laid.scope),
                        tip: None,
                    },
                    None => PageHit {
                        stamp: paint.stamp,
                        doc,
                        id: empty_id(),
                        url: Some(Arc::clone(url)),
                        kind: HitKind::Link,
                        tip: None,
                    },
                };
                app.hits.plugin_page.push((visible, hit));
            }
            Item::Image { rect, path, .. } => {
                let rect = at(rect);
                let visible = rect.intersect(clip);
                if visible.w > 0.0
                    && visible.h > 0.0
                    && let Some(id) = path.to_str().and_then(|s| s.parse::<ImageId>().ok())
                    && let Some(source) = images.get(&id)
                {
                    media::pixels(app, frame, (paint.doc, source), rect, clip, true);
                }
            }
            Item::Check { rect, checked, .. } => draw_check(frame, p, at(rect), *checked, clip),
            _ => draw_typeset_items(frame, [item], (left - off, y), page, clip),
        }
    }
    paint.shown = shown;
    for (s, scroller) in block.scrolls.iter().enumerate() {
        draw_scroller(app, frame, paint, (laid.key, s as u16), scroller, (left, y));
    }
}

/// 绘制第 `key.1` 个可横向滚动的表格 `scroller` 的渐隐和滚动条，并记下它的命中范围，`(left, y)`
/// 是所在行的左上角。
fn draw_scroller(
    app: &mut App,
    frame: &mut Frame<'_>,
    paint: &RowPaint,
    key: (u64, u16),
    scroller: &winc_typeset::Scroller,
    (left, y): (f32, f32),
) {
    let max = scroller.max();
    let rect = scroller.rect;
    let strip = Rect::new(left + rect.x, y + rect.y, rect.w, rect.h);
    let track = strip.intersect(paint.area);
    if max <= 0.0 || track.w <= 0.0 || track.h <= 0.0 {
        return;
    }
    let off = paint.scrolled(key, max);
    let palette = Arc::clone(&app.palette);
    let p = &*palette;
    draw_table_fades(
        app.has_wallpaper(),
        frame,
        p,
        scroller,
        strip,
        off,
        paint.area,
    );
    let thumb = hscrollbar_thumb(track, off, scroller.content);
    // 滚动条状态的所属对象按表格区分，换到另一个表格时立即隐藏上一个表格的滚动条。
    let owner = key.0.wrapping_add(u64::from(key.1));
    let look = app.scrollbar_look(ScrollArea::MarkdownTable, owner, off, thumb.map(|_| track));
    if let Some(thumb) = thumb {
        frame.within(paint.area, |frame| {
            crate::view::draw_thumb(frame, p, thumb, look)
        });
    }
    app.hits.page_tables.push(PageTable {
        doc: paint.doc,
        rect: track,
        key,
        max,
    });
}

/// 去掉页面 `doc` 中已不在布局里的表格的横向滚动位置。
pub(super) fn prune(app: &mut App, doc: DocumentId, layout: &PageLayout) {
    let Some(page) = app.plugin_page_mut(doc) else {
        return;
    };
    page.view.clear_focus_index();
    page.view.links.clear();
    let mut remaining = MAX_SPAN_LINKS;
    for row in layout.blocks.iter().flat_map(|block| block.laid.all_rows()) {
        if remaining == 0 {
            break;
        }
        if let RowKind::Typeset(typeset) = &row.kind {
            for (at, key) in typeset.links.iter().take(remaining) {
                if let Item::Link { url, .. } = &typeset.laid.items[*at] {
                    page.view
                        .links
                        .entry(typeset.scope)
                        .or_default()
                        .push((key.clone(), url.clone()));
                    remaining -= 1;
                }
            }
        }
    }
    if page.view.hscroll.is_empty() {
        return;
    }
    let mut alive: HashSet<u64> = HashSet::new();
    for block in &layout.blocks {
        for row in block.laid.all_rows() {
            if let RowKind::Typeset(typeset) = &row.kind
                && !typeset.laid.scrolls.is_empty()
            {
                alive.insert(typeset.key);
            }
        }
    }
    page.view.hscroll.retain(|(key, _), _| alive.contains(key));
}
