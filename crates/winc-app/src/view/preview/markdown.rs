//! Markdown 预览的排版和绘制，字号与间距都按逻辑像素算。
//!
//! 正文是编辑器字号的 16/13 倍，编辑器默认 13 时正文 16；行高 1.5 倍，段落之间 16 逻辑像素，
//! 标题为正文的 2/1.5/1.25/1/0.875/0.85 倍。排版在 `layout` 子模块里做，要量字宽，所以在绘制
//! 时进行，结果按顶层块缓存（[`Laid`]）：文字改了只重排变了的块，宽度、字号、配色或图片大小
//! 变了才整份重排。换行时不在「，。」这类标点前面、「（“」这类标点后面断。

use cpui_render::{Color, Font, Frame, Rect, Stroke};
use winc_i18n::t;
use winc_preview::markdown::syntax::WIKI;

use crate::app::Hover;
use crate::app::animation::CaretTarget;
use crate::app::preview::markdown::drag;
use crate::app::preview::markdown::resize::ImageAt;
use crate::app::preview::markdown::{ImageSlot, TableBar};
use crate::app::{App, Focus, ScrollArea};
use crate::icons;
use crate::view::find_bar::draw_match;
use crate::view::preview::typeset_items::draw_check;
use winc_theme::{PROSE_FONT, Palette, SCROLLBAR_HIT};

mod code_buttons;
mod layout;
mod outline;
mod resize;
pub(in crate::view) mod table;
mod toolbar;
mod viewer;
mod vim_caret;

use code_buttons::{code_button, code_toggle_button, copied_pill, language_button};
use outline::{draw_toc, has_outline, shows_outline};
use table::{draw_table_fades, draw_table_scrollbar, table_toolbar};

pub(crate) use code_buttons::copy_button;
pub(in crate::view) use viewer::draw_diagram_view;

mod drag_view;
mod overlay;
use overlay::{caret_bar, draw_heading_folds, draw_source_numbers, room_below};
use winc_typeset::Item;

use crate::app::preview::markdown::laid::*;
use winc_layout::drawn_scroll;

/// 为这一帧登记 `items` 中的图片：被拖动的块原位置不绘制，浮动卡片仍使用图片的像素。
fn note_images(
    items: &[Item],
    scale: f32,
    slots: &std::collections::HashMap<std::path::PathBuf, ImageSlot>,
    shown: &mut Vec<std::path::PathBuf>,
    wanted: &mut Vec<(std::path::PathBuf, (u32, u32))>,
) {
    for item in items {
        let Item::Image { rect, path, .. } = item else {
            continue;
        };
        let size = (
            (rect.w * scale).round() as u32,
            (rect.h * scale).round() as u32,
        );
        let ready = matches!(slots.get(path), Some(ImageSlot::Ready { pixels, .. })
            if pixels.iter().any(|px| (px.width, px.height) == size));
        if !ready {
            wanted.push((path.clone(), size));
        }
        shown.push(path.clone());
    }
}

/// 以 `(left, top)` 为块的左上角绘制 `items` 中的底色和文字，裁剪到 `clip`。
fn draw_plain(frame: &mut Frame<'_>, items: &[Item], (left, top): (f32, f32), clip: Rect) {
    let at = |r: &Rect| Rect::new(left + r.x, top + r.y, r.w, r.h);
    for item in items {
        match item {
            Item::Fill {
                rect,
                color,
                radius,
            } => frame.rect_clipped(at(rect), *radius, *color, clip),
            Item::Corners { rect, color, radii } => {
                frame.rect_clipped(at(rect), *radii, *color, clip);
            }
            Item::Text {
                x,
                baseline,
                text,
                font,
                color,
                ..
            } => {
                text.draw(frame, *font, (left + x, top + baseline), *color, clip);
            }
            _ => {}
        }
    }
}

/// 在指向不存在的文件或标题的链接下方绘制错误色的虚线。
fn draw_broken_links(app: &mut App, frame: &mut Frame<'_>, area: Rect) {
    let color = app.palette.error.alpha(0.7);
    // 检查链接需要可变借用 `app`，检查期间暂时移出本帧的链接。
    let links = std::mem::take(&mut app.hits.markdown_links);
    for (rect, url, ..) in &links {
        // 预览控件的地址以 `\u{1}` 开头，不检查。维基链接的地址也以它开头，需要检查。
        let control = url.starts_with('\u{1}') && !url.starts_with(WIKI);
        if control || app.check_markdown_link(url).is_none() {
            continue;
        }
        let y = (rect.bottom() - 1.5).round();
        let mut x = rect.x;
        while x < rect.right() {
            let w = 2.0f32.min(rect.right() - x);
            frame.rect_clipped(Rect::new(x, y, w, 1.0), 0.0, color, area);
            x += 4.0;
        }
    }
    app.hits.markdown_links = links;
}

/// 在 `area`（窗口坐标，逻辑像素）里画当前文档的 Markdown 预览。
///
/// 排版结果和光标位置写回 `app.preview.markdown`，可点击范围记入 `app.hits`；
/// 需要读取的图片记进请求，下一帧再画。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>, area: Rect) {
    // 终端最大化后编辑区零宽、零高：不按 1 像素宽重排全文，也不接收鼠标。
    if area.w <= 0.0 || area.h <= 0.0 {
        return;
    }
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    frame.surface(area, p.editor_bg);
    app.preview.markdown.area = area;
    // 可编辑的预览在排版之前取得当前文字的解析结果，本帧即按最新的结构显示。
    app.parse_markdown_inline();
    // 第一次解析还没回来：先留空。
    let Some(parsed) = app.preview.markdown.parsed.clone() else {
        return;
    };
    let pad = if area.w >= 600.0 { PAD } else { PAD_NARROW };
    let widest = match app.config.markdown_text_width.unwrap_or_default() {
        winc_config::TextWidth::Standard => MAX_WIDTH,
        winc_config::TextWidth::Wide => WIDE_WIDTH,
        winc_config::TextWidth::Full => f32::MAX,
    };
    let width = (area.w - pad * 2.0).clamp(1.0, widest).floor();
    let left = (area.x + (area.w - width) / 2.0).round();
    // 有标题列表时正文左侧为指示条留出位置，留白不足时正文右移并变窄。钉住的列表占一列，
    // 同样由正文让出；让出后正文窄于 `TOC_PINNED_BODY` 时只保留指示条的位置。
    let numbers = number_room(app, frame);
    let handles = drag::shows_handles(app);
    let gutter_w = drag::left_gutter(app, numbers);
    let narrowed = |to: f32| (area.right() - pad - to).floor();
    let outline = shows_outline(app) && has_outline(&parsed);
    let bars = area.x + TOC_ROOM + numbers;
    let max_toc = (area.w - pad - TOC_PINNED_EDGE - gutter_w - TOC_PINNED_BODY).floor();
    app.preview.markdown.toc_max_width = max_toc.clamp(0.0, TOC_PINNED_MAX);
    let pinned_col = (outline && app.state.markdown_toc_pinned)
        .then(|| match app.markdown_toc_width() {
            Some(custom) if max_toc >= TOC_PINNED_MIN => {
                Some(custom.clamp(TOC_PINNED_MIN, max_toc.min(TOC_PINNED_MAX)))
            }
            None if max_toc >= TOC_PINNED_COLUMN => Some(TOC_PINNED_COLUMN),
            _ => None,
        })
        .flatten();
    let (mut left, mut width) = match (outline, pinned_col) {
        (true, Some(col)) => {
            let pushed = area.x + TOC_PINNED_EDGE + col + numbers;
            if left < pushed {
                (pushed, width.min(narrowed(pushed)))
            } else {
                (left, width)
            }
        }
        (true, None) if left < bars => (bars, width.min(narrowed(bars)).max(1.0)),
        _ => (left, width),
    };
    // 可以拖动块时，正文左侧依次预留把手、折叠箭头和行号栏的位置；仅当居中后的左侧留白不足时右移。
    if handles {
        let floor = match (outline, pinned_col) {
            (true, Some(col)) => area.x + TOC_PINNED_EDGE + col,
            (true, None) => area.x + TOC_ROOM,
            (false, _) => area.x + pad,
        };
        (left, width) = drag_view::make_room(numbers, (left, width), floor, area.right() - pad);
    }
    app.hits.markdown_numbers = numbers;
    // 比正文宽的表格占用两侧留白，左侧让出行号、拖动把手和标题目录（含未钉住时的指示条），避免表格
    // 与左侧目录或指示条重叠。设置为限制在正文宽度以内时不占用留白。
    let fit = app.config.markdown_fit_tables == Some(true);
    let bleed = match !fit && has_tables(&parsed) {
        true => {
            let left_bleed = if numbers > 0.0 || handles || outline {
                0.0
            } else {
                (left - (area.x + pad)).max(0.0)
            };
            let right = (area.right() - pad - (left + width)).max(0.0);
            (left_bleed, right)
        }
        false => (0.0, 0.0),
    };
    // 钉住状态变化时正文按新宽度排版，左边缘从原位置过渡到新位置，与标题列表的过渡同步。
    app.preview.markdown.toc_left = left;
    let left = match (app.preview.markdown.toc_pin, app.preview.markdown.toc_slide) {
        (Some((_, clock)), Some(from)) => clock.between(from, left),
        _ => {
            app.preview.markdown.toc_slide = None;
            left
        }
    };
    let base = body_size(app);
    let key = Key {
        width,
        base,
        text: p.text,
        background: p.editor_bg,
        images: app.preview.markdown.images_version,
        // 可编辑的预览在左侧按原文编行号，代码块里不再另编。
        numbers: app.markdown_line_numbers_on() && !app.markdown_live(),
        code_wrap: !app.state.markdown_code_nowrap,
        tall: (area.h * TALL_SHARE).round().max(TALL_MIN),
        bleed,
        headings: app.markdown_numbers_on(),
    };
    let source = app.preview.markdown.parse_serial;
    let live = app.live_editing().then(|| app.live_leaf()).flatten();
    let live_key = (live.as_ref()).map(|l| live_key(l, app.preedit_at(Focus::Editor)));
    let blank = live.as_ref().is_some_and(|l| l.blank);
    let loaded = std::mem::take(&mut app.preview.markdown.loaded);
    let toggled = app.preview.markdown.toggled_now.take();
    let refold = std::mem::take(&mut app.preview.markdown.refold);
    // 很长的文档只保留这个范围内的块的排版结果：视口前后各两屏，以及光标、选区所在的块前后。
    let near = {
        let view = drawn_scroll(app.preview.markdown.scroll()) - pad;
        let around = |block: usize| block.saturating_sub(NEAR_BLOCKS)..block + NEAR_BLOCKS + 1;
        let chosen = app.preview.markdown.selection;
        let picked = (app.preview.markdown.layout.as_ref().zip(chosen)).map(|(laid, (a, b))| {
            let block = |at: usize| laid.starts.partition_point(|&s| s <= at).saturating_sub(1);
            block(a.min(b)).saturating_sub(1)..block(a.max(b)) + 2
        });
        let caret = live.as_ref().map(|live| around(live.block));
        Near {
            rows: (view - area.h * 2.0, view + area.h * 3.0),
            blocks: caret.into_iter().chain(picked).collect(),
        }
    };
    let layout::LayoutOutput {
        mut laid,
        still,
        before,
    } = layout::resolve_layout(
        app,
        frame,
        layout::LayoutInput {
            parsed: &parsed,
            key,
            source,
            live: live.as_ref(),
            live_key: live_key.as_ref(),
            near,
            area,
            pad,
            loaded,
            toggled,
            refold,
        },
    );
    laid.left = left;
    laid.pad = pad;
    laid.set_upstream(app.live_upstream());
    app.preview.markdown.height = laid.height + pad * 2.0;
    // 可编辑的预览与编辑区相同：内容高于一屏时，最后一行下方可以滚出一段空白。
    if app.markdown_live() && app.preview.markdown.height > area.h {
        app.preview.markdown.height += area.h * winc_layout::OVERSCROLL;
    }
    keep_caret_still(app, still, &laid);
    app.preview.markdown.layout = Some(laid);
    app.follow_live_caret();
    // 分栏时预览跟随源代码滚动，切到仅预览时对齐一次。
    if area != app.layout.editor {
        app.sync_markdown_scroll();
    } else {
        app.align_markdown_once();
    }
    app.scroll_to_pending_target();
    app.scroll_to_pending_anchor();
    app.scroll_to_pending_reading();
    app.hold_book_place();
    // 拖动的状态在取出 `layout` 之前推进：列表项的形状按当前排版计算。
    let dragging = drag_view::prepare(app);
    drag_view::draw_hover_highlight(app, frame, area);
    // `layout` 刚在上面放进去，取出时一定存在。
    let mut laid = app.preview.markdown.layout.take().expect("刚放进去");

    let max = (app.preview.markdown.height - area.h).max(0.0);
    let scroll = app.preview.markdown.scroll().min(max);
    let origin_y = area.y + pad - scroll;
    if let Some((before, slide, reordered)) = before {
        let muted = p.text_muted;
        let mut moves = before.motion(&laid, scroll, muted, slide, reordered);
        app.carry_drag_release(&before, &laid, scroll, &mut moves);
        let duration = match reordered {
            true => crate::app::animation::DROP_SLIDE,
            false => crate::app::animation::MARKDOWN_MOTION,
        };
        app.start_markdown_motion(moves, duration);
    }
    let motion = app.preview.markdown.motion.take();
    // 拖着选文字时不出复制按钮。
    let mouse = if !app.dragging() {
        app.mouse()
    } else {
        (f32::NAN, f32::NAN)
    };
    // 代码块的运行按钮把命令送到终端：终端模块关着时不出。
    let runnable = app.terminal_enabled();
    // 围栏代码块的语言按钮改写文档：只在可以直接编辑的预览中出现。
    let editable = app.markdown_live();
    // 分栏时编辑区光标在预览上的位置。
    let mirrored = (area != app.layout.editor)
        .then(|| app.markdown_caret_source())
        .flatten()
        .and_then(|source| laid.caret_point(source));
    // 标出编辑区光标所在的行，便于对照两侧的位置；键盘焦点在预览上时不标出。
    let caret = mirrored.filter(|_| !app.preview.markdown.focused);
    // 预览的文字中同样画出光标；在预览上点击后光标移到点中处，选中文字时不画。
    let picked = app.preview.markdown.selection.is_none_or(|(a, b)| a == b);
    let mirrored = mirrored.filter(|_| !app.preview.markdown.focused || picked);
    // 可编辑的预览：文字光标和选区（原文位置），画在预览上。在预览上点过、移过光标或者打过
    // 字之后才显示光标；刚打开、只是阅读时不显示，光标停在文首也不会落在居中的图片旁边。
    let editing = app.live_caret_shown();
    let resizable = app.markdown_live();
    let live_caret = resizable
        .then(|| app.live_caret_source())
        .flatten()
        .filter(|_| editing);
    if let Some(source) = live_caret {
        laid.follow_caret(source);
    }
    let live_marks = resizable
        .then(|| {
            let doc = app.editor.active()?;
            let rope = doc.text().rope()?;
            let byte = |c: usize| rope.char_to_byte(c.min(rope.len_chars()));
            let range = |s: winc_core::Selection| (byte(s.from()), byte(s.to()));
            Some([
                editing.then(|| range(doc.selection)),
                app.vim_yanked(doc.id).map(range),
            ])
        })
        .flatten()
        .unwrap_or_default();
    let focus = app.markdown_focus() && app.focus == crate::app::Focus::Editor;
    // 组字中输入法光标之前的字数和组字的字数，用于定位正文中的组字光标。
    let composing = {
        let preedit = app.preedit_at(Focus::Editor);
        let at = app.preedit_cursor(preedit);
        at.map(|at| (preedit[..at].chars().count(), preedit.chars().count()))
    };
    let copied_code = app
        .preview
        .markdown
        .copied
        .as_ref()
        .map(|(code, _)| code.clone());
    let pill_optical = crate::view::optical_center(app, 12.0);
    let wallpaper = app.has_wallpaper();
    let md = &mut app.preview.markdown;
    let selection = md
        .selection
        .map(|(a, b)| (a.min(b), a.max(b)))
        .filter(|(a, b)| a < b);
    // 查找条在查预览的文字时，标出匹配。
    let search = &app.bars.search;
    let matches = (app.layout.search.h > 0.0
        && md.find_doc.is_some()
        && search.document() == md.find_doc.as_ref().map(|d| d.id))
    .then(|| (search, search.current_match()));
    // 可编辑的预览中查找对着文档：匹配是原文中的位置（字符偏移），换算到每段文字里的字。
    let live_matches = (live_caret.is_some() && app.layout.search.h > 0.0)
        .then(|| app.editor.active())
        .flatten()
        .filter(|d| search.document() == Some(d.id))
        .and_then(|d| d.text().rope())
        .map(|rope| (rope, search.current_match()));
    let mut wanted = Vec::new();
    // 这一帧绘制范围内的图片。
    let mut images = Vec::new();
    let mut shown = Vec::new();
    let mut toolbar = None;
    let mut language = None;
    // 可横向滚动的表格的滚动条，各块绘制完成后再绘制：（块，表格，显示区域，滚动位置）。
    let mut bars = Vec::new();
    // 分栏时将正文裁剪到上边距以下，保留整个预览区域用于定位和绘制滚动条。
    let body = if area == app.layout.editor {
        area
    } else {
        Rect::new(area.x, area.y + pad, area.w, (area.h - pad).max(0.0))
    };
    let first = laid
        .tops
        .partition_point(|&t| origin_y + t <= body.y)
        .saturating_sub(1);
    // 专注模式：光标所在的块以外画得淡一些。
    let focused = live_caret.filter(|_| focus).and_then(|source| {
        let i = laid
            .ranges
            .partition_point(|r| r.start <= source)
            .checked_sub(1)?;
        (source <= laid.ranges[i].end).then_some(i)
    });
    for (i, entry) in laid.blocks.iter().enumerate().skip(first) {
        let block = &entry.block;
        // 被拖动的块由浮动卡片代替，原位置不绘制，让位的兄弟块滑入原位置。
        if dragging.as_ref().is_some_and(|drag| drag.hides(i)) {
            note_images(
                &block.items,
                frame.scale(),
                &md.images,
                &mut images,
                &mut wanted,
            );
            continue;
        }
        let opacity = match focused {
            Some(b) if b != i => winc_theme::FOCUS_DIM,
            _ => 1.0,
        };
        let offset = |i: usize| {
            let shift = dragging
                .as_ref()
                .map_or(0.0, |drag| drag.block_shift(md, i));
            motion.as_ref().map_or(0.0, |m| m.offset(i)) + shift
        };
        let area = body;
        let top = origin_y + laid.tops[i] + offset(i);
        if top > area.bottom() {
            break;
        }
        if top + block.height < area.y {
            continue;
        }
        let whole = area;
        // 滑动过程中每块只绘制到下一块（同样在滑动）的上边缘：变高的块逐渐显露，
        // 变矮的块不与下方滑上来的块重叠。
        let area = match &motion {
            Some(m) if m.moving() => {
                let next = laid
                    .tops
                    .get(i + 1)
                    .map_or(f32::INFINITY, |t| origin_y + t + offset(i + 1));
                let (y0, y1) = (top.max(area.y), next.min(area.bottom()));
                Rect::new(area.x, y0, area.w, (y1 - y0).max(0.0))
            }
            _ => area,
        };
        let fading = motion.as_ref().map_or(&[][..], |m| m.fading(i));
        let fade = motion.as_ref().map_or(1.0, |m| m.clock.progress());
        let fixed = |r: &Rect| Rect::new(left + r.x, top + r.y, r.w, r.h);
        // 刚显示原文的块：渲染结果另有偏移，原文裁剪到渲染结果的上边缘。
        let inner = motion.as_ref().and_then(|m| m.inner(i));
        let reach = inner.map_or(0.0, |(_, d)| d.abs());
        block.visible(
            area.y - top - reach,
            area.bottom() - top + reach,
            &mut shown,
        );
        if let Some(leaving) = motion.as_ref().and_then(|m| m.leaving(i)) {
            let at = origin_y + laid.tops[i] + leaving.offset * (1.0 - fade);
            let clip = Rect::new(whole.x, whole.y, whole.w, (top - whole.y).max(0.0));
            let alpha = 1.0 - motion.as_ref().map_or(1.0, |m| m.clock.linear());
            let source = &leaving.old.items[..leaving.items as usize];
            frame.with_opacity(alpha, |frame| draw_plain(frame, source, (left, at), clip));
        }
        frame.with_fade(p.editor_bg, opacity, |frame| {
            for (k, item) in shown
                .iter()
                .map(|&k| (k as usize, &block.items[k as usize]))
            {
                // 列表项拖动中和放下后按项平移；被拖动的项由浮动卡片代替，不绘制。
                let drag = dragging.as_ref();
                let Some(dy) = drag.map_or(Some(0.0), |d| d.item_offset(md, i, laid.tops[i], item))
                else {
                    continue;
                };
                let top = top + dy;
                let (top, area) = match inner {
                    Some((first, d)) if k >= first => (top + d, area),
                    Some((_, d)) => {
                        let edge =
                            (top + block.preview.map_or(0.0, |p| p.1) + d).min(area.bottom());
                        (
                            top,
                            Rect::new(area.x, area.y, area.w, (edge - area.y).max(0.0)),
                        )
                    }
                    None => (top, area),
                };
                // 可横向滚动的表格中的项：按滚动位置左移，裁剪到表格的显示区域内。
                let (off, strip) = laid.shift(i, k);
                let area = strip.map_or(area, |s| area.intersect(fixed(&s)));
                let left = left - off;
                let at = |r: &Rect| Rect::new(left + r.x, top + r.y, r.w, r.h);
                match item {
                    Item::Text {
                        x,
                        baseline,
                        text,
                        font,
                        color,
                        span,
                    } => {
                        if let Some(span) = span {
                            let from = laid.starts[i] + span.start;
                            let to = from + span.advances.len();
                            let mut mark = |a: usize, b: usize, color: Color, point: bool| {
                                let (a, b) = (a.max(from), b.min(to));
                                if a > b || (a == b && !point) {
                                    return;
                                }
                                let (a, b) = (a - from, b - from);
                                let x0: f32 = span.advances[..a].iter().sum();
                                let x1: f32 = x0 + span.advances[a..b].iter().sum::<f32>();
                                let (y0, h) = line_box(top + baseline, font.size);
                                let width = if point { 2.0 } else { x1 - x0 };
                                let r = Rect::new(left + x + x0, y0, width, h);
                                frame.rect_clipped(r, 2.0, color, area);
                            };
                            if let Some((a, b)) = selection {
                                mark(a, b, p.selection, false);
                            }
                            if let Some((search, current)) = matches {
                                for &(a, b) in search.matches_in(from, to) {
                                    let color = if current == Some((a, b)) {
                                        p.search_current
                                    } else {
                                        p.search_match
                                    };
                                    mark(a, b, color, a == b);
                                }
                            }
                            let start = laid.ranges.get(i).map_or(0, |r| r.start);
                            let local = |s: usize| span.chars_before(text, s.saturating_sub(start));
                            if span.source.is_some() {
                                for (a, b) in live_marks.into_iter().flatten() {
                                    if a < b {
                                        mark(from + local(a), from + local(b), p.selection, false);
                                    }
                                }
                            }
                            if let Some((rope, current)) = live_matches
                                && let Some(first) = span.source_of(text, 0)
                                && let Some(last) = span.source_of(text, span.advances.len())
                            {
                                let chars = |b: usize| rope.byte_to_char(b.min(rope.len_bytes()));
                                let byte = |c: usize| rope.char_to_byte(c.min(rope.len_chars()));
                                let (c0, c1) = (chars(start + first), chars(start + last));
                                for &(a, b) in search.matches_in(c0, c1) {
                                    let color = if current == Some((a, b)) {
                                        p.search_current
                                    } else {
                                        p.search_match
                                    };
                                    mark(
                                        from + local(byte(a)),
                                        from + local(byte(b)),
                                        color,
                                        a == b,
                                    );
                                }
                            }
                        }
                        let color = if fading.contains(&k) {
                            color.alpha(color.a * fade)
                        } else {
                            *color
                        };
                        text.draw(frame, *font, (left + x, top + baseline), color, area);
                    }
                    // 与页面同色的填充属于页面（连线文字的底色、收起的图下沿），背景图同样透出。
                    Item::Fill {
                        rect,
                        color,
                        radius,
                    } if *color == p.editor_bg => {
                        frame.surface_clipped(at(rect), *radius, *color, area);
                    }
                    Item::Fill {
                        rect,
                        color,
                        radius,
                    } => frame.rect_clipped(at(rect), *radius, *color, area),
                    Item::Corners { rect, color, radii } => {
                        frame.rect_clipped(at(rect), *radii, *color, area);
                    }
                    Item::Image {
                        rect,
                        path,
                        at: spot,
                        title,
                    } => {
                        let r = at(rect);
                        if let Some(title) = title {
                            let visible = r.intersect(area);
                            if visible.w > 0.0 && visible.h > 0.0 {
                                app.hits
                                    .markdown_image_titles
                                    .push((visible, title.clone()));
                            }
                        }
                        // 可编辑的预览中，原文可以改写的图片可调整大小。
                        if spot.is_some() && resizable {
                            let image = ImageAt {
                                rect: r,
                                block: i,
                                item: k,
                            };
                            app.hits.markdown_images.push(image);
                        }
                        let scale = frame.scale();
                        let size = ((r.w * scale).round() as u32, (r.h * scale).round() as u32);
                        let drawn = match md.images.get(path) {
                            Some(ImageSlot::Ready { pixels, .. }) => {
                                pixels.iter().find(|px| (px.width, px.height) == size)
                            }
                            _ => None,
                        };
                        match drawn {
                            Some(px) => {
                                frame.pixels((r.x, r.y), px.width, px.height, &px.rgba, area)
                            }
                            None => wanted.push((path.clone(), size)),
                        }
                        images.push(path.clone());
                        // 本地图片可从右键菜单在新标签中打开；网址和内联 data 图片除外。
                        if md.urls.get(path).is_none_or(|u| {
                            !u.contains("://") && !winc_preview::image::is_data_url(u)
                        }) {
                            app.hits.markdown_pictures.push((r, path.clone()));
                        }
                    }
                    Item::Link {
                        rect,
                        url,
                        text,
                        title,
                        ..
                    } => {
                        let r = at(rect).intersect(area);
                        if r.w > 0.0 && r.h > 0.0 {
                            let link = (r, url.to_string(), text.clone(), title.clone());
                            app.hits.markdown_links.push(link);
                        }
                    }
                    Item::Check {
                        rect,
                        checked,
                        source,
                    } => {
                        let r = at(rect);
                        draw_check(frame, p, r, *checked, area);
                        // 可点击范围比框向外扩展一圈，较小的框也易于点中。
                        let hit = r.inset(-3.0, -3.0).intersect(area);
                        if hit.w > 0.0 && hit.h > 0.0 {
                            let start = laid.ranges.get(i).map_or(0, |r| r.start);
                            let at = start.saturating_add(*source as usize);
                            app.hits
                                .markdown_links
                                .push((hit, format!("{TASK}{at}"), None, None));
                        }
                    }
                    Item::Path {
                        strokes,
                        width,
                        color,
                        ..
                    } => {
                        let moved: Vec<Stroke> = strokes
                            .iter()
                            .map(|&s| winc_typeset::shift(s, left, top))
                            .collect();
                        frame.stroke(&moved, *width, *color, area);
                    }
                    Item::Polygon { points, color, .. } => {
                        let moved: Vec<(f32, f32)> =
                            points.iter().map(|&(x, y)| (x + left, y + top)).collect();
                        frame.polygon(&moved, *color, area);
                    }
                    // 所有块绘制完成后再绘制，使其覆盖在上一块的文字之上。
                    // 工具栏贴着表格显示区域的左边，不随表格横向滚动。
                    Item::Table {
                        rect,
                        align: Some(align),
                        ..
                    } => toolbar = Some((fixed(rect), *align)),
                    Item::Table { .. } | Item::Spot { .. } => {}
                    Item::Code {
                        rect,
                        text,
                        diagram,
                        command,
                        source,
                        ..
                    } => {
                        let r = at(rect);
                        app.hits.markdown_codes.push(r);
                        // 代码块横向滚动的左右渐隐先于右上角按钮绘制，避免遮挡按钮。
                        for (s, scroller) in block.scrolls.iter().enumerate() {
                            if scroller.bg.is_some()
                                && scroller.rect.y >= rect.y
                                && scroller.rect.bottom() <= rect.bottom() + 0.5
                            {
                                draw_table_fades(
                                    wallpaper,
                                    frame,
                                    p,
                                    scroller,
                                    fixed(&scroller.rect),
                                    laid.hscroll_of(i, s),
                                    area,
                                );
                            }
                        }
                        let hovered =
                            r.contains(mouse.0, mouse.1) && area.contains(mouse.0, mouse.1);
                        let copied = (copied_code.as_ref())
                            .is_some_and(|copied| std::sync::Arc::ptr_eq(copied, text));
                        // 图可能超出预览区域：按钮排在露出部分的右上角，避开竖向滚动条。
                        let corner = if *diagram {
                            let right = (r.right())
                                .min(area.right())
                                .min(whole.right() - SCROLLBAR_HIT);
                            let y = r.y.max(area.y).min((r.bottom() - 40.0).max(r.y));
                            Rect::new(r.x, y, right - r.x, r.bottom() - y)
                        } else {
                            r
                        };
                        // 刚复制过的代码块，鼠标移开后「已复制」仍留在原处，直到到时收起。
                        if copied && !hovered {
                            copied_pill(frame, p, copy_button(corner), pill_optical, area);
                        }
                        if hovered {
                            let button = copy_button(corner);
                            // 复制按钮换成「已复制」，右边缘不变，其余按钮从它起向左依次排开。
                            let slot = if copied {
                                copied_pill(frame, p, button, pill_optical, area)
                            } else {
                                code_button(frame, p, button, area, icons::copy);
                                button
                            };
                            app.hits
                                .markdown_links
                                .push((slot, COPY.to_owned(), None, None));
                            app.hits.markdown_copy = Some(text.clone());
                            let mut left = slot.x;
                            // 代码块的复制按钮左侧有「自动换行」切换按钮，点击后记住状态。
                            if !*diagram {
                                let wrap = Rect {
                                    x: left - button.w - 4.0,
                                    ..button
                                };
                                code_toggle_button(
                                    frame,
                                    p,
                                    wrap,
                                    area,
                                    !app.state.markdown_code_nowrap,
                                    icons::code_wrap,
                                );
                                app.hits.markdown_links.push((
                                    wrap,
                                    CODE_WRAP.to_owned(),
                                    None,
                                    None,
                                ));
                                left = wrap.x;
                            }
                            // 图的复制按钮左侧另有全屏查看按钮。
                            if *diagram {
                                let expand = Rect {
                                    x: left - button.w - 4.0,
                                    ..button
                                };
                                code_button(frame, p, expand, area, icons::expand);
                                app.hits.markdown_links.push((
                                    expand,
                                    EXPAND.to_owned(),
                                    None,
                                    None,
                                ));
                                app.hits.markdown_expand = Some(text.clone());
                                left = expand.x;
                            }
                            // shell 等命令的复制按钮左侧另有「在终端中运行」按钮。
                            if *command && runnable {
                                let run = Rect {
                                    x: left - button.w - 4.0,
                                    ..button
                                };
                                code_button(frame, p, run, area, icons::play);
                                app.hits
                                    .markdown_links
                                    .push((run, RUN.to_owned(), None, None));
                                left = run.x;
                            }
                            // 围栏代码块在可以编辑时另有语言按钮，排在最左；各块绘制完成后再画。
                            if editable
                                && !*diagram
                                && let Some(source) = source
                            {
                                let start = laid.ranges.get(i).map_or(0, |r| r.start);
                                language = Some((r, button, left, start + *source as usize));
                            }
                        }
                    }
                }
            }
        });
        for (s, scroller) in block.scrolls.iter().enumerate() {
            bars.push((i, s, fixed(&scroller.rect), laid.hscroll_of(i, s)));
        }
    }
    if let Some((search, current)) = matches {
        let end = (laid.chars, laid.chars);
        if search.matches_in(end.0, end.1).contains(&end) && laid.has_trailing_empty_line() {
            let rect = Rect::new(left, origin_y + laid.height, 2.0, app.fonts.line_height);
            draw_match(frame, p, rect, 2.0, current == Some(end), body);
        }
    }
    // 显示滚动条的表格：鼠标所在的表格，其次是最近一次横向滚动的表格。
    let mut chosen = None;
    for &(i, s, strip, off) in &bars {
        let scroller = &laid.blocks[i].block.scrolls[s];
        if scroller.bg.is_none() {
            draw_table_fades(wallpaper, frame, p, scroller, strip, off, body);
        }
        let bar = TableBar {
            key: (i, s),
            track: strip.intersect(body),
            content: scroller.content,
        };
        if strip.contains(mouse.0, mouse.1) {
            chosen = Some((bar, off, true));
        } else if chosen.is_none() && md.last_table == Some((i, s)) {
            chosen = Some((bar, off, false));
        }
    }
    let small = app.fonts.ui_small;
    resize::draw_image_resize(md, &app.hits.markdown_images, p, small, frame, area);
    // 跳转到的标题、脚注或脚注引用铺一层强调色的底色，慢慢淡出（同标题列表点过的标题）。
    if let Some(((y, h), clock)) = md.anchor_flash {
        let alpha = 0.14 * (1.0 - clock.linear());
        let band = Rect::new(left, origin_y + y, key.width, h);
        frame.rect_clipped(
            band,
            TOC_FLASH_RADIUS,
            p.accent.alpha(p.accent.a * alpha),
            body,
        );
    }
    if let Some((table, align)) = toolbar {
        table_toolbar(
            frame,
            p,
            table,
            align,
            area,
            mouse,
            pill_optical,
            &mut app.hits.markdown_links,
        );
    }
    // 画在标题的折叠箭头之后（见 `draw_heading_folds`）。
    let caret_bar = caret.map(|(_, y, h)| caret_bar(&laid, (y, h), area.y - scroll));
    // 正文中的组字已排入所在的行：光标绘制在其中输入法的光标处，没有光标时不绘制。
    let inline = laid.blocks.iter().any(|entry| entry.block.preedit);
    let composing = composing.filter(|_| inline);
    // 光标的绘制位置：找不到时仅在空文档或光标位于第一块之前回退到内容左上角，
    // 避免落在渲染态公式块等无文字块中时误把光标画到文首。滑动过程中随所在的块移动。
    let live_point = live_caret.and_then(|source| {
        let in_preedit = composing.and_then(|(k, count)| preedit_point(&laid, source, k, count));
        let (x, y, h) = in_preedit
            .or_else(|| laid.caret_point(source))
            .or_else(|| {
                laid.ranges
                    .first()
                    .is_none_or(|r| source < r.start)
                    .then_some((0.0, pad, (key.base * 0.85 * 1.4).round()))
            })?;
        let block = laid
            .ranges
            .iter()
            .rposition(|r| r.start <= source && source <= r.end);
        let shift = motion.as_ref().zip(block).map_or(0.0, |(m, b)| {
            // 光标位于刚显示原文的块的渲染结果中时，加上渲染结果的偏移。
            let below = laid.blocks[b]
                .block
                .preview
                .map(|(_, top)| top + laid.tops[b] + pad);
            let inner = m
                .inner(b)
                .filter(|_| below.is_some_and(|top| y + h / 2.0 >= top));
            m.offset(b) + inner.map_or(0.0, |(_, d)| d)
        });
        let point = (x, y + shift, h);
        // 段落之后的空行上组字使用正文的字体，不沿用上方标题的字体。
        let body = Font::new(PROSE_FONT, key.base);
        let font = match blank {
            true => Some(body),
            false => font_at(&laid, source),
        };
        let shape = match inline {
            true => Composing::Inline(in_preedit.is_some()),
            false => Composing::Over(font),
        };
        Some((source, point, shape))
    });
    md.layout = Some(laid);
    md.motion = motion;
    if let Some((code, slot, left, at)) = language
        && let Some(lang) = app.code_language_at(at)
    {
        let name = match winc_syntax::fence(&lang) {
            Some(known) => known.name,
            None if lang.is_empty() => winc_syntax::detect("").name,
            None => &lang,
        };
        if let Some(chip) =
            language_button(frame, p, code, slot, left - 4.0, name, pill_optical, area)
        {
            app.hits
                .markdown_links
                .push((chip, format!("{CODE_LANGUAGE}{at}"), None, None));
        }
    }
    // 与源代码的光标相同，只在编辑区持有焦点时绘制；焦点在终端、查找条等处时不显示，
    // 也不占用输入法候选窗的位置。
    if let Some((source, (x, y, h), shape)) = live_point.filter(|_| app.focus == Focus::Editor) {
        let target = Rect::new(left + x, area.y - scroll + y, 2.0, h);
        let preedit = app.preedit_at(Focus::Editor);
        // Vim 模式的普通、可视模式（不在组字时）按模式绘制块状或横线光标。
        let modal = app.vim_caret().filter(|_| preedit.is_empty());
        let origin = (left, area.y - scroll);
        let drawn =
            modal.and_then(|(pos, modal)| vim_caret::draw(app, frame, origin, pos, modal, area));
        // 播放移动动画的条件同编辑区的光标；块过渡、按住或拖动块期间也直接画在目标处。前台以外
        // 的窗格没有光标，动画状态属于前台的文档。
        let sliding = (app.editor.active())
            .filter(|doc| {
                modal.is_none()
                    && !app.panes.drawing_background
                    && app.smooth_caret() != winc_config::SmoothCaret::Off
                    && app.animations_on()
                    && preedit.is_empty()
                    && selection.is_none()
                    && doc.selection.is_empty()
                    && doc.extra_selections().is_empty()
                    && app.preview.markdown.motion.is_none()
                    && app.preview.markdown.drag.session.is_none()
                    && app.preview.markdown.drag.press.is_none()
            })
            .map(|doc| CaretTarget::new(doc.id, source, target, app.markdown_caret_scrolls()));
        let bar = match sliding {
            Some(caret) => app.advance_caret(caret),
            None => {
                if !app.panes.drawing_background {
                    app.caret_hidden();
                }
                target
            }
        };
        let caret = match drawn {
            Some(rect) => rect,
            None => draw_live_caret(app, frame, (bar.x, bar.y, bar.h), shape, area),
        };
        // 输入法候选窗对齐目标，不随滑动中的位置移动。
        app.ime.cursor = Some(if sliding.is_some() { target } else { caret });
    } else if !app.panes.drawing_background {
        app.caret_hidden();
    }
    let missing: Vec<_> = wanted.iter().map(|(path, _)| path.clone()).collect();
    for (path, size) in wanted {
        app.request_markdown_pixels(&path, size);
    }
    app.release_markdown_images(&images, &missing);
    draw_table_scrollbar(app, frame, chosen, body);
    let (arrows, covered) = frame.within(body, |frame| {
        draw_heading_folds(app, frame, area, caret_bar)
    });
    if let Some(bar) = caret_bar.filter(|_| !covered) {
        frame.rect_clipped(bar, 1.0, p.accent.alpha(0.7), body);
    }
    // 分栏时在预览的文字中同一位置画出编辑区的光标，与编辑区的光标一同闪烁。
    if let Some((x, y, h)) = mirrored.filter(|_| app.blink.visible) {
        let bar = Rect::new(
            (left + x).round() - 1.0,
            area.y - scroll + y + 1.0,
            2.0,
            h - 2.0,
        );
        frame.rect_clipped(bar, 1.0, p.caret, body);
    }
    draw_source_numbers(app, frame, area, &arrows);
    draw_broken_links(app, frame, area);
    // 拖动把手和浮动卡片画在选区工具栏和展开的标题列表之下。
    drag_view::draw(app, frame, area);
    toolbar::draw_selection_toolbar(app, frame, area);
    draw_toc(app, frame, area, body, pad);

    // 和编辑区的滚动条一样：平时隐藏，滚动、悬停时显示，可以拖动。
    let owner = app.editor.active().map_or(0, |doc| doc.id.0);
    let content = app.preview.markdown.height;
    if let Some(rows) = app.markdown_find_marks() {
        use winc_layout::{MARK_LANE, Ruler};
        let ruler = Ruler::new(area, content.round() as usize);
        ruler.runs(frame, MARK_LANE, rows.iter().copied(), p.search_ruler);
    }
    crate::view::draw_scrollbar(
        app,
        frame,
        ScrollArea::Markdown,
        owner,
        area,
        scroll,
        content,
    );
}

/// 表格被裁掉的一侧渐隐的宽度（逻辑像素），与标签栏两端的渐隐（`TAB_FADE`）相同。
const TABLE_FADE: f32 = 24.0;

/// mermaid 图的高度上限占预览区高度的比例。
const TALL_SHARE: f32 = 0.66;
/// mermaid 图高度上限的最小值（逻辑像素）。
const TALL_MIN: f32 = 320.0;

/// 原文行号在正文左侧占用的宽度（逻辑像素）：最大行号的宽度加上与正文的间距；不写行号时为 0。
fn number_room(app: &App, frame: &mut Frame<'_>) -> f32 {
    if !app.markdown_line_numbers_on() || !app.markdown_live() {
        return 0.0;
    }
    let Some(rope) = app.editor.active().and_then(|d| d.text().rope()) else {
        return 0.0;
    };
    let cell = frame.measure(Font::mono(app.fonts.code), "0");
    rope.len_lines().to_string().len() as f32 * cell + drag::NUMBER_GAP
}

/// 标题指示条左边离预览区域左边至少的距离（逻辑像素）。
const TOC_X: f32 = 10.0;
/// 标题指示条右端（当前所在一节那一条的右端）离正文左边的距离（逻辑像素）：指示条靠着正文，
/// 随正文居中的位置移动。
const TOC_GAP: f32 = 36.0;
/// 指示条中一条的长度（逻辑像素）；当前所在的一节为 [`TOC_CURRENT`]。
const TOC_DASH: f32 = 10.0;
/// 指示条中当前所在一节那一条的长度（逻辑像素）：比其他各条长，一眼看出读到哪里。
const TOC_CURRENT: f32 = 14.0;
/// 画标题指示条所需的最小左侧留白（逻辑像素）：指示条右边与正文之间至少留 20，
/// 正文为指示条右移时两者也不显得相连。
const TOC_ROOM: f32 = TOC_X + TOC_CURRENT + 20.0;
/// 指示条中相邻两条的间距（逻辑像素）；标题过多时缩小，见 [`draw_toc`]。
const TOC_STEP: f32 = 8.0;
/// 指示条中一条的粗细（逻辑像素）；当前所在的一节再粗 1。
const TOC_BAR: f32 = 1.5;
/// 鼠标不在指示条上时，当前所在一节以外的各条的不透明度（0–1）。
///
/// 取自调参：指示条在正文旁不抢眼，仍看得出各节的位置；鼠标移入后过渡到 1。
const TOC_REST: f32 = 0.5;
/// 标题列表一行的高度（逻辑像素）：与菜单和文件树的行（`TREE_ROW`）同高，标题之间不显得拥挤。
const TOC_ROW: f32 = winc_theme::TREE_ROW;
/// 点过的标题在正文里铺的底色的圆角半径（逻辑像素）：底色与正文同宽，圆角取小，比列表行的
/// 圆角（`RADIUS_ROW`）小，整行看起来不像一个按钮。
const TOC_FLASH_RADIUS: f32 = 3.0;
/// 标题列表的内边距（逻辑像素）：行的底色离卡片边缘的距离。
const TOC_PAD: f32 = 4.0;
/// 标题列表里每深一级标题，文字缩进的宽度（逻辑像素）。
const TOC_INDENT: f32 = 12.0;
/// 标题列表右上角图钉按钮的宽度（逻辑像素）：与一行同高的方块，第一行的标题让出这一段。
const TOC_PIN: f32 = TOC_ROW;
/// 钉住的标题列表最窄的宽度（逻辑像素）：放得下横线、图钉和约六个汉字；左侧留白比它还窄时
/// 收成指示条。
pub(crate) const TOC_PINNED_MIN: f32 = 140.0;
/// 钉住的标题列表拖动调宽的上限（逻辑像素）。
pub(crate) const TOC_PINNED_MAX: f32 = 420.0;

/// 展开的标题列表的最小和最大宽度（逻辑像素）；超出最大宽度的标题文字被省略。
const TOC_WIDTHS: (f32, f32) = (180.0, 320.0);
/// 正文为钉住的标题列表让出的列宽（逻辑像素），等于列表的最小宽度。取固定值，
/// 使正文的位置不随标题长短变化；留白更宽时列表可以更宽，至多为 [`TOC_WIDTHS`] 的上限。
const TOC_PINNED_COLUMN: f32 = TOC_WIDTHS.0;
/// 钉住的标题列表距预览区域左边的留白（逻辑像素）。
const TOC_PINNED_LEFT: f32 = 4.0;
/// 钉住的标题列表右边缘（分隔线）与正文/行号之间的留白（逻辑像素）：为标题折叠箭头和正文留出呼吸空间。
const TOC_PINNED_GAP: f32 = 24.0;
/// 钉住的标题列表两侧间距之和（逻辑像素），与 [`draw_toc`] 的布局一致。
const TOC_PINNED_EDGE: f32 = TOC_PINNED_LEFT + TOC_PINNED_GAP;
/// 让出一列后正文的最小宽度（逻辑像素），等于区域宽 600 逻辑像素、使用窄留白时的正文宽度；
/// 不足时不让出，列表显示为指示条。
const TOC_PINNED_BODY: f32 = 600.0 - 2.0 * PAD_NARROW;

/// 文中是否有表格：有表格时才计算两侧留白；没有表格时排版不随留白变化，改变窗口宽度不必重排。
fn has_tables(parsed: &winc_preview::markdown::Markdown) -> bool {
    use winc_preview::markdown::Block;
    fn any_table(blocks: &[Block]) -> bool {
        blocks.iter().any(|block| match block {
            Block::Table(..) => true,
            Block::Quote(_, blocks)
            | Block::Footnote(_, blocks)
            | Block::Details { blocks, .. } => any_table(blocks),
            Block::List(_, items) => items.iter().any(|item| any_table(&item.blocks)),
            _ => false,
        })
    }
    any_table(&parsed.blocks)
}

/// 可编辑预览中光标处组字的绘制方式，见 [`draw_live_caret`]。
enum Composing {
    /// 正文中的组字已排入所在的行，只绘制光标；值为假时输入法要求隐藏光标，不绘制。
    Inline(bool),
    /// 代码块和表格中组字覆盖在光标处绘制，字体字号同光标处的文字（`None`：无文字时用等宽
    /// 字体，字号见 [`line_box`]）。
    Over(Option<Font>),
}

/// 绘制可编辑预览中的文字光标（左边缘 `x`、所在那一行的上边缘 `y` 和高度 `h`，窗口坐标），
/// 或输入法正在组字的文字及其中的光标；返回输入法候选框应对齐的矩形。
fn draw_live_caret(
    app: &App,
    frame: &mut Frame<'_>,
    (x, y, h): Point,
    shape: Composing,
    clip: Rect,
) -> Rect {
    let p = &*app.palette;
    let preedit = app.preedit_at(Focus::Editor);
    let bar = |frame: &mut Frame<'_>, x: f32| {
        if app.blink.visible {
            let bar = Rect::new(x.round() - 1.0, y + 1.0, 2.0, h - 2.0);
            frame.rect_clipped(bar, 1.0, p.caret, clip);
        }
    };
    let font = match shape {
        _ if preedit.is_empty() => {
            bar(frame, x);
            return Rect::new(x, y, 2.0, h);
        }
        Composing::Inline(caret) => {
            if caret {
                bar(frame, x);
            }
            return Rect::new(x, y, 2.0, h);
        }
        Composing::Over(font) => font,
    };
    let font = font.unwrap_or(Font::mono(h / 1.4));
    // 光标的高度和基线均按 [`line_box`] 由字号计算。
    let baseline = y + font.size * 1.05;
    let width = frame.measure(font, preedit);
    frame.surface_clipped(Rect::new(x, y, width, h), 0.0, p.editor_bg, clip);
    frame.text(font, (x, baseline), preedit, p.text, clip);
    frame.rect_clipped(
        Rect::new(x, baseline + 3.0, width, 1.0),
        0.0,
        p.accent,
        clip,
    );
    let Some(at) = app.preedit_cursor(preedit) else {
        return Rect::new(x + width, y, 2.0, h);
    };
    let at = x + frame.measure(font, &preedit[..at]);
    bar(frame, at);
    Rect::new(at, y, 2.0, h)
}
