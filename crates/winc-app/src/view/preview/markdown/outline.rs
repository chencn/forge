//! Markdown 预览的标题目录、滚动位置和标题跳转。

use crate::app::preview::markdown::TocTarget;

use super::*;

/// 设置中是否打开了标题目录（`markdown.outline`）。
pub(super) fn shows_outline(app: &App) -> bool {
    app.config.markdown_outline != Some(false)
}

/// 文档是否有标题列表：至少两个文字不为空的标题，与 [`draw_toc`] 的条件相同。
pub(super) fn has_outline(parsed: &winc_preview::markdown::Markdown) -> bool {
    let titled = |block: &winc_preview::markdown::Block| match block {
        winc_preview::markdown::Block::Heading(_, inline) => {
            !heading_title(&inline.text).is_empty()
        }
        _ => false,
    };
    parsed
        .blocks
        .iter()
        .filter(|block| titled(block))
        .take(2)
        .count()
        == 2
}

/// 标题指示条和列表里一条横线的颜色与粗细：已经读过的各节用次要色，当前所在的一节用强调色并
/// 加粗，还没读到的用更淡的颜色，像阅读进度。
fn toc_dash(p: &Palette, i: usize, current: Option<usize>) -> (Color, f32) {
    match current {
        Some(c) if i == c => (p.accent, TOC_BAR + 1.0),
        Some(c) if i < c => (p.text_muted, TOC_BAR),
        _ => (p.text_dim, TOC_BAR),
    }
}

/// 在预览左侧的留白中绘制标题指示条：每个标题一条横线，颜色表示阅读进度（见 [`toc_dash`]）。
///
/// 鼠标停留满 `TOC_HOVER_DELAY` 后标题列表在指示条处展开，点击一项滚动到该标题；
/// 图钉使列表在正文左侧保持展开，放不下时仍显示为指示条（见 [`draw`]）。标题少于两个时不绘制。
/// 可点击的区域写入 `app.hits.markdown_toc`。
pub(super) fn draw_toc(app: &mut App, frame: &mut Frame<'_>, area: Rect, body: Rect, pad: f32) {
    app.preview.markdown.toc_current = None;
    if !shows_outline(app) {
        return;
    }
    // 为标题编号时列表中的标题文字前加上编号。
    let serial = app.preview.markdown.parse_serial;
    let labels = (app.markdown_numbers_on())
        .then(|| app.preview.markdown.parsed.clone())
        .flatten()
        .map(|parsed| app.heading_numbers(&parsed, serial));
    let (Some(parsed), Some(laid)) = (
        app.preview.markdown.parsed.clone(),
        app.preview.markdown.layout.as_ref(),
    ) else {
        return;
    };
    // 可编辑的预览在正文左侧显示原文行号，指示条位于行号左侧。
    let numbers = number_room(app, frame);
    if laid.left - numbers - area.x < TOC_ROOM {
        return;
    }
    // 各标题：（级别，文字，所在顶层块的上边缘，块高）。
    let headings: Vec<(u8, String, f32, f32, usize)> = parsed
        .blocks
        .iter()
        .zip(laid.tops.iter().zip(&laid.blocks))
        .enumerate()
        .filter_map(|(i, (block, (&top, entry)))| match block {
            winc_preview::markdown::Block::Heading(level, inline) => {
                let title = heading_title(&inline.text);
                let title = match labels.as_ref().and_then(|n| n.heading(i)) {
                    Some(number) if !title.is_empty() => format!("{number} {title}"),
                    _ => title,
                };
                Some((*level, title, top, entry.block.height, i))
            }
            _ => None,
        })
        .filter(|(_, title, ..)| !title.is_empty())
        .collect();
    if headings.len() < 2 {
        return;
    }
    let palette = std::sync::Arc::clone(&app.palette);
    let p = &*palette;
    let scroll = drawn_scroll(app.preview.markdown.scroll());
    let max = (app.preview.markdown.height - area.h).max(0.0);
    // 当前所在的一节：顶边已经滚到预览顶上（或以上）的最后一个标题。滚到底时，文末几个标题
    // 滚不到顶上，取屏幕里看得到的最后一个；在标题列表里点过、之后没有再滚动时，取点的那一个。
    let picked = app
        .preview
        .markdown
        .toc_picked
        .filter(|&(i, at)| i < headings.len() && (at - scroll).abs() < 0.5)
        .map(|(i, _)| i);
    if picked.is_none() {
        app.preview.markdown.toc_picked = None;
    }
    let current = picked.or_else(|| {
        if max > 0.0 && scroll >= max - 0.5 {
            headings
                .iter()
                .rposition(|h| h.2 < scroll + area.h - pad * 2.0)
        } else {
            headings.iter().rposition(|h| h.2 <= scroll + 1.0)
        }
    });
    let top_level = headings.iter().map(|h| h.0).min().unwrap_or(1);
    let depth = |level: u8| f32::from(level.saturating_sub(top_level).min(3));

    // 标题很多时缩小间距，放不下的部分不画。
    let room = (area.h - pad * 2.0).max(0.0);
    let step = (room / headings.len() as f32).clamp(TOC_BAR + 2.0, TOC_STEP);
    let shown = ((room / step).floor() as usize).min(headings.len());
    // 把手向左偏出预留槽位，指示条再向左让出把手左偏距离的 2 倍，窄窗口中不与把手、折叠箭头
    // 重叠。
    let handle_room = if drag::shows_handles(app) {
        2.0 * drag::HANDLE_LEFT_OFFSET
    } else {
        0.0
    };
    let x0 = (laid.left - numbers - TOC_GAP - TOC_CURRENT - handle_room).max(area.x + TOC_X);
    let y0 = area.y + pad;
    let left = laid.left;
    let width = laid.key.width;

    // 点过的标题在正文里铺一层强调色的底色，慢慢淡出。底色与正文同宽，左右与表格、代码块的
    // 边缘对齐。
    if let Some((i, clock)) = app.preview.markdown.toc_flash
        && let Some(&(_, _, top, height, _)) = headings.get(i)
    {
        let alpha = 0.14 * (1.0 - clock.linear());
        let band = Rect::new(left, y0 - scroll + top, width, height);
        frame.rect_clipped(
            band,
            TOC_FLASH_RADIUS,
            p.accent.alpha(p.accent.a * alpha),
            body,
        );
    }
    let size = app.fonts.ui;
    // 行里的横线离卡片左边的距离；鼠标停留展开时与指示条在同一列。
    let inner = TOC_PAD + 8.0;
    // 停留满 `TOC_HOVER_DELAY` 后展开；鼠标移过指示条时不展开。
    let rested = (app.preview.markdown.toc_rest)
        .is_some_and(|since| since.elapsed() >= winc_theme::TOC_HOVER_DELAY);
    let on_bar = app.scrollbar_active(winc_layout::Scrollbar::MarkdownToc);
    let hovered = rested && (on_bar || matches!(app.pointer.hover, Hover::MarkdownToc(_)));
    let pinned = app.state.markdown_toc_pinned;
    // 收起过渡中的列表仍然绘制，展开程度从 1 降到 0。
    let closing = (app.preview.markdown.toc_close).map(|clock| 1.0 - clock.progress());
    let widest = (hovered || pinned || closing.is_some()).then(|| {
        (headings.iter())
            .map(|(level, title, ..)| {
                depth(*level) * TOC_INDENT + frame.measure(Font::ui(size), title)
            })
            .fold(0.0_f32, f32::max)
    });
    let natural = widest
        .map(|w| (w + inner + TOC_DASH + 10.0 + 8.0 + TOC_PAD).clamp(TOC_WIDTHS.0, TOC_WIDTHS.1));
    // 钉住的列表靠着正文放在左侧留白里，右边与正文之间留 8，留白不够时变窄（标题省略）；窄于
    // [`TOC_PINNED_MIN`] 时收成指示条，不遮住正文。鼠标停留展开时卡片在指示条处展开、遮住指示条，
    // 不超出预览的左边。可编辑的预览在正文左侧写原文行号：钉住的列表放在行号左边，不遮住行号。
    let edge = left - numbers - 8.0;
    let room = (edge - (area.x + 4.0)).max(0.0);
    // 正文过渡期间按过渡结束后的位置判断能否容纳列表；取消钉住时按过渡开始前的位置。
    let fits_at = |left: f32| left - numbers - 8.0 - (area.x + 4.0) >= TOC_PINNED_MIN;
    let fits = fits_at(app.preview.markdown.toc_left);
    let fitted = app.preview.markdown.toc_slide.is_some_and(fits_at);
    let stays = pinned && fits;
    // 钉住的程度：0 是鼠标停留展开的样子（卡片盖在指示条上），1 是钉住常驻的样子（靠着正文、
    // 没有卡片的底色和边框）。钉住、取消钉住时在两者之间过渡。
    let pinning = match app.preview.markdown.toc_pin {
        Some((to, clock)) if fits || (!to && fitted) => {
            let t = clock.progress();
            if to { t } else { 1.0 - t }
        }
        _ => f32::from(u8::from(stays)),
    };
    let hover_x = (x0 - inner).max(area.x + 4.0);
    let x = hover_x + (edge - natural.unwrap_or(0.0).min(room) - hover_x) * pinning;
    let dash_x = (x0 - hover_x) + (inner - (x0 - hover_x)) * pinning;
    let text_x = dash_x + TOC_DASH + 10.0;
    let card_w = natural.map(|w| {
        let floating = w.min(area.right() - 16.0 - hover_x);
        floating + (w.min(room) - floating) * pinning
    });
    // 列表展开着时，指示条的各条由列表里的横线接替（从原位滑到各行），这里不再画。
    let open = hovered || stays || closing.is_some();
    if !open {
        app.preview.markdown.toc_top = None;
        app.preview.markdown.toc_list = Default::default();
    }
    let bar_y = |i: usize| y0 + i as f32 * step + TOC_BAR / 2.0;
    // 鼠标移入指示条时各条加深，提示可以展开标题列表；当前所在的一节始终用强调色。
    let lit = match app.preview.markdown.toc_glow {
        Some((true, clock)) => clock.progress(),
        Some((false, clock)) => 1.0 - clock.progress(),
        None => f32::from(u8::from(app.preview.markdown.toc_rest.is_some())),
    };
    let opacity = TOC_REST + (1.0 - TOC_REST) * lit;
    for i in (0..shown).filter(|_| !open) {
        let (color, thick) = toc_dash(p, i, current);
        let color = match current == Some(i) {
            true => color,
            false => color.alpha(color.a * opacity),
        };
        let len = if current == Some(i) {
            TOC_CURRENT
        } else {
            TOC_DASH
        };
        let y = y0 + i as f32 * step + (TOC_BAR - thick) / 2.0;
        frame.rect_clipped(Rect::new(x0, y, len, thick), thick / 2.0, color, area);
    }
    let bars_h = (shown.max(1) - 1) as f32 * step + TOC_BAR;
    let bars = Rect::new(x0 - 8.0, y0 - 8.0, TOC_CURRENT + 16.0, bars_h + 16.0);

    let mut hits = Vec::new();
    if let Some(w) = card_w.filter(|_| open) {
        let fit = ((area.h - 16.0 - TOC_PAD * 2.0) / TOC_ROW).floor().max(1.0) as usize;
        let rows = headings.len().min(fit);
        // 标题超过可显示的行数时，列出当前所在一节附近的一段，可按行滚动。
        let natural = current
            .unwrap_or(0)
            .saturating_sub(rows / 2)
            .min(headings.len() - rows);
        let list = &mut app.preview.markdown.toc_list;
        let start = list.start(natural, current, (rows, headings.len()));
        let h = rows as f32 * TOC_ROW + TOC_PAD * 2.0;
        // 列表展开时，当前所在一节那一行的横线落在指示条里同一条的位置上，其余各行向上下展开，
        // 横线看起来没有移动；没有当前所在的一节时以第一行对齐第一条。超出预览时再挪进来。
        let anchor = current
            .filter(|&c| c < shown && (start..start + rows).contains(&c))
            .unwrap_or(start);
        let bar_mid = bar_y(anchor.min(shown.saturating_sub(1)));
        let row_mid = TOC_PAD + (anchor - start) as f32 * TOC_ROW + TOC_ROW / 2.0;
        let fit_in = |y: f32| y.min(area.bottom() - 8.0 - h).max(area.y + 8.0);
        // 悬停展开的列表位置在展开时确定，滚动预览时不变；钉住的列表首行对齐指示条的第一条。
        // 二者之间按钉住的程度过渡。
        let floating = app.preview.markdown.toc_top;
        let floating = floating.map_or(bar_mid - row_mid, |top| area.y + top);
        if !stays {
            app.preview.markdown.toc_top = Some(fit_in(floating) - area.y);
        }
        let docked = bar_y(0) - (TOC_PAD + TOC_ROW / 2.0);
        let y = fit_in(floating + (docked - floating) * pinning);
        let card = Rect::new(x, y, w.max(0.0), h);
        app.preview.markdown.toc_list.card = card;
        app.preview.markdown.toc_list.row = TOC_ROW;
        // 展开时卡片从指示条处展开并淡入，各行的横线从指示条中对应的位置移到所在的行；收起时相反。
        // 钉住的列表始终显示，不参与悬停展开。
        let progress = match (stays, hovered, closing) {
            (true, ..) => 1.0,
            (false, false, Some(left)) => left,
            _ => app.preview.markdown.toc_fade.map_or(1.0, |c| c.progress()),
        };
        // 过渡期间按展开程度裁剪卡片：从指示条所在的位置扩展到整张卡片。
        let grow = |from: f32, to: f32| from + (to - from) * progress;
        let seed = bars.intersect(card);
        let reveal = Rect::new(
            grow(seed.x, card.x),
            grow(seed.y, card.y),
            grow(seed.w, card.w),
            grow(seed.h, card.h),
        );
        // 收起中的列表不再响应鼠标。
        let live = hovered || stays;
        let mut dashes = Vec::with_capacity(rows);
        frame.with_opacity(progress, |frame| {
            // 钉住后列表与预览融为一体：卡片的底色、边框和阴影随钉住的程度淡出。
            frame.with_opacity(1.0 - pinning, |frame| {
                crate::view::draw_card(frame, p, reveal, winc_theme::RADIUS_POPUP, p.popup_bg);
            });
            for (n, i) in (start..start + rows).enumerate() {
                let (level, title, ..) = &headings[i];
                let band = Rect::new(
                    card.x + TOC_PAD,
                    card.y + TOC_PAD + n as f32 * TOC_ROW,
                    card.w - TOC_PAD * 2.0,
                    TOC_ROW,
                );
                if app.pointer.hover == Hover::MarkdownToc(TocTarget::Heading(i)) {
                    frame.rect_clipped(band, winc_theme::RADIUS_ROW, p.hover, reveal);
                }
                let row_mid = band.y + band.h / 2.0;
                let from = if i < shown { bar_y(i) } else { row_mid };
                dashes.push((i, from + (row_mid - from) * progress));
                let tx = card.x + text_x + depth(*level) * TOC_INDENT;
                // 第一行的右端是图钉按钮。
                let pin_room = if n == 0 { TOC_PIN } else { 0.0 };
                let room = (band.right() - 8.0 - pin_room - tx).max(0.0);
                let title = crate::view::ellipsize(frame, title, size, room);
                // 当前所在一节的标题加粗显示。
                let font = if current == Some(i) {
                    Font::ui(size).bold()
                } else {
                    Font::ui(size)
                };
                let baseline = crate::view::ui_baseline(app, band, size);
                frame.text(font, (tx, baseline), &title, p.text, reveal);
                if live {
                    hits.push((band, TocTarget::Heading(i)));
                }
            }
            // 图钉按钮盖在第一行的右端：命中时取先记下的一项，按钮排在各行之前。
            let pin = Rect::new(
                card.right() - TOC_PAD - TOC_PIN,
                card.y + TOC_PAD,
                TOC_PIN,
                TOC_ROW,
            );
            let pin_hovered = app.pointer.hover == Hover::MarkdownToc(TocTarget::Pin);
            if pin_hovered {
                frame.rect_clipped(pin, winc_theme::RADIUS_ROW, p.hover, reveal);
            }
            let color = match (pinned, pin_hovered) {
                (true, _) => p.accent,
                (false, true) => p.text,
                (false, false) => p.text_dim,
            };
            let center = (pin.x + pin.w / 2.0, pin.y + pin.h / 2.0);
            crate::icons::pin(frame, center, color, reveal);
            if live {
                hits.insert(0, (pin, TocTarget::Pin));
            }
        });
        // 标题没有全部列出时带滚动条。
        let track = Rect::new(card.x, card.y + TOC_PAD, card.w, rows as f32 * TOC_ROW);
        app.preview.markdown.toc_list.track = track;
        if let Some((scroll, content)) = app.preview.markdown.toc_list.scrollbar().filter(|_| live)
        {
            let owner = app.editor.active().map_or(0, |doc| doc.id.0);
            let area = ScrollArea::MarkdownToc;
            crate::view::draw_scrollbar(app, frame, area, owner, track, scroll, content);
        }
        // 横线不随卡片淡入，始终不透明：展开的第一帧与指示条完全重合。
        for (i, mid) in dashes {
            let (color, thick) = toc_dash(p, i, current);
            let len = if current == Some(i) {
                TOC_CURRENT
            } else {
                TOC_DASH
            };
            let dash = Rect::new(card.x + dash_x, mid - thick / 2.0, len, thick);
            frame.rect_clipped(dash, thick / 2.0, color, area);
        }
        // 卡片的内边距也算在内：鼠标经过行与行之外的地方时列表不收起。
        if live {
            hits.push((card, TocTarget::Bars));
        }
    }
    hits.push((bars, TocTarget::Bars));
    app.hits.markdown_toc = hits;
    app.hits.markdown_toc_tops = headings.iter().map(|h| h.2).collect();
    app.hits.markdown_toc_blocks = headings.iter().map(|h| h.4).collect();
    app.preview.markdown.toc_current = current;
}

/// 标题列表里显示的标题文字：硬换行换成空格，去掉图片占位符和控制字符，首尾不留空白。
fn heading_title(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|&c| c != winc_preview::markdown::IMAGE_MARK)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
