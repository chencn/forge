//! Markdown 预览的滚动：滚轮、目录与锚点的跳转、表格的横向滚动，以及与源代码一侧的同步。

use super::*;
use crate::app::editor::navigation::FAR;
use winc_editor::Document;
use winc_layout::drawn_scroll_line;

/// 标题列表中列出的范围：标题超过可显示的行数时只列出连续的一段，可按行滚动。
#[derive(Debug, Clone, Copy, Default)]
pub struct TocList {
    /// 上一帧卡片的矩形；列表收起时为空。
    pub card: cpui_render::Rect,
    /// 上一帧各行所占的矩形，即滚动条的轨道。
    pub track: cpui_render::Rect,
    /// 列出的第一行、行数和标题的总数。
    pub first: usize,
    pub rows: usize,
    pub total: usize,
    /// 一行的高度（逻辑像素）。
    pub row: f32,
    /// 列出的第一行相对默认位置的偏移（行）；默认位置使当前所在的一节居中。
    pub shift: isize,
    /// 设置 `shift` 时当前所在的一节；该值变化时 `shift` 归零。
    pub at: Option<usize>,
    /// 滚轮位移中不足一行的部分（逻辑像素）。
    pub wheel: f32,
}

/// 分帧排版的状态，见 [`Later`](super::laid::Later)。
#[derive(Debug, Clone, Copy, Default)]
pub struct CatchUp {
    /// 一帧中排版视口之外的块的时限；`None` 时取
    /// [`LAYOUT_BUDGET`](super::laid::LAYOUT_BUDGET)，测试中不设时限。
    pub budget: Option<std::time::Duration>,
    /// 本帧绘制后是否仍有沿用旧结果的块；为真时逐帧重绘，直到全部排完。
    pub pending: bool,
}

impl CatchUp {
    /// 返回本帧排版视口之外的块的截止时刻。
    pub fn deadline(&self) -> std::time::Instant {
        let default = if cfg!(test) {
            std::time::Duration::from_secs(3600)
        } else {
            super::laid::LAYOUT_BUDGET
        };
        std::time::Instant::now() + self.budget.unwrap_or(default)
    }
}

impl TocList {
    /// 返回本帧列出的第一行：默认位置 `natural` 加上偏移，并使 `rows` 行不超出 `total`。
    pub fn start(
        &mut self,
        natural: usize,
        current: Option<usize>,
        (rows, total): (usize, usize),
    ) -> usize {
        if self.at != current {
            (self.at, self.shift, self.wheel) = (current, 0, 0.0);
        }
        let start = natural.saturating_add_signed(self.shift).min(total - rows);
        self.shift = start as isize - natural as isize;
        (self.first, self.rows, self.total) = (start, rows, total);
        start
    }
}

impl TocList {
    /// 返回滚动条的（滚动位置，内容高度），逻辑像素；全部标题都已列出时为 `None`。
    pub fn scrollbar(&self) -> Option<(f32, f32)> {
        (self.rows < self.total)
            .then_some((self.first as f32 * self.row, self.total as f32 * self.row))
    }
}

impl MarkdownPreview {
    /// 将原文字符位置映射到预览行顶和行高。批量定位时共用行号对应表。
    fn source_position(
        &self,
        doc: &winc_editor::Document,
        pos: usize,
        points: &mut Option<Vec<(f32, f32)>>,
    ) -> Option<(f32, f32)> {
        let laid = self.layout.as_ref()?;
        let text = doc.text();
        let pos = pos.min(text.end_pos());
        let current = self.checked == Some(doc.revision);
        let exact = (doc.preview_kind() == Some(PreviewKind::Markdown) && current)
            .then(|| text.rope())
            .flatten()
            .and_then(|rope| laid.caret_point(rope.char_to_byte(pos)))
            .map(|(_, y, h)| (y, h));
        // 块的排版结果已释放、或预览由转换得到时，按原文的行在两侧的对应位置估算。
        Some(exact.unwrap_or_else(|| {
            let row = doc.row_of(text.line_of(pos)) as f64;
            let (line, total) = preview_line(doc, self.lines.as_deref(), row);
            let points = points.get_or_insert_with(|| laid.sync_points(total));
            (laid::interpolate(points, line, false), 0.0)
        }))
    }
}

/// 按内容纵坐标缓存标记，滚动和改变视口高度时沿用。
pub(super) struct FindMarks {
    target: DocumentId,
    revision: (u64, usize),
    checked: Option<u64>,
    height: f32,
    rows: Vec<usize>,
}

impl App {
    /// 返回预览查找结果的纵坐标，单位为逻辑像素。
    pub(crate) fn markdown_find_marks(&mut self) -> Option<&[usize]> {
        if self.layout.search.h <= 0.0 && !self.vim_highlights() {
            return None;
        }
        let md = &self.preview.markdown;
        let live = self.markdown_live();
        let doc = if live {
            self.editor.active()?
        } else {
            md.find_doc.as_ref()?
        };
        let search = &self.bars.search;
        if !search.is_for(doc) {
            return None;
        }
        let (target, revision, checked, height) =
            (doc.id, search.matches_revision(), md.checked, md.height);
        let cached = md.find_marks.as_ref().is_some_and(|m| {
            m.target == target
                && m.revision == revision
                && m.checked == checked
                && m.height == height
        });
        if !cached {
            let mut points = None;
            let row = |&(pos, _)| {
                let y = if live {
                    md.source_position(doc, pos, &mut points)?.0
                } else {
                    laid::offset_top(self, pos)?
                };
                Some(y.round() as usize)
            };
            // 脚注等内容在预览中的顺序与原文不同，合并标记前按纵坐标排序。
            let mut rows: Vec<_> = search.matches().iter().filter_map(row).collect();
            rows.sort_unstable();
            rows.dedup();
            self.preview.markdown.find_marks = Some(FindMarks {
                target,
                revision,
                checked,
                height,
                rows,
            });
        }
        Some(&self.preview.markdown.find_marks.as_ref()?.rows)
    }

    /// 拖动标题列表的滚动条：鼠标的纵坐标为 `y`，按下处距滑块上边 `grab`（逻辑像素）。
    pub(crate) fn drag_toc_scrollbar(&mut self, y: f32, grab: f32) {
        let list = &mut self.preview.markdown.toc_list;
        let Some((_, content)) = list.scrollbar() else {
            return;
        };
        let track = list.track;
        if let Some(thumb) = winc_layout::scrollbar_thumb(track, 0.0, content) {
            let max = content - track.h;
            let to = winc_layout::scroll_for_thumb(track.y, track.h, thumb.h, y, grab, max);
            let first = (to / list.row).round() as isize;
            list.shift += first - list.first as isize;
            self.request_redraw();
        }
    }

    /// 按滚轮位移 `dy` 滚动标题列表，返回是否已处理。
    ///
    /// 鼠标 (`x`, `y`) 不在列表上，或全部标题都已列出时不处理。
    pub(crate) fn scroll_toc(&mut self, (x, y): (f32, f32), dy: f32) -> bool {
        let list = &mut self.preview.markdown.toc_list;
        if list.rows >= list.total || list.row <= 0.0 || !list.card.contains(x, y) {
            return false;
        }
        list.wheel -= dy;
        let steps = (list.wheel / list.row).trunc();
        list.wheel -= steps * list.row;
        list.shift += steps as isize;
        self.request_redraw();
        true
    }

    /// 排版完成后，若有属于该文档的待跳转标题（见 [`App::open_markdown_file`]），滚动到该标题。
    ///
    /// 标题收起时先展开，下一次排版后再滚动。仍有块沿用旧的排版结果时，等待全部排完。
    pub(crate) fn scroll_to_pending_anchor(&mut self) {
        let md = &mut self.preview.markdown;
        let Some((id, anchor, from)) = (md.pending_anchor).take_if(|(id, ..)| md.doc == Some(*id))
        else {
            return;
        };
        let Some((y, height)) = laid::anchor_box(self, &anchor) else {
            if self.preview.markdown.catch_up.pending || self.open_around_anchor(id, &anchor) {
                self.preview.markdown.pending_anchor = Some((id, anchor, from));
            } else {
                self.flash(t!("preview-markdown-heading-not-found"));
            }
            return;
        };
        let to = self.anchor_scroll(&anchor, y);
        self.jump_markdown_from(from, y, |app| app.land_markdown_at(to));
        self.flash_anchor(y, height);
        // 从其他文档打开：目标标题就是该文档在位置历史中的阅读位置。
        if from.is_none() {
            self.track_navigation();
            if let Some(line) = self.markdown_top_line() {
                self.jumps.navigation.set_view(id, line);
            }
        }
    }

    /// 排版完成后将预览滚动到 `y`，不使用过渡。此前待对齐的阅读位置作废。
    fn land_markdown_at(&mut self, y: f32) {
        self.hold_book_at(y);
        self.scroll_markdown_to(y);
    }

    /// 用 `scroll` 跳转到内容坐标 `top` 处的目标，并记入后退、前进的历史（见
    /// [`App::jump_markdown_from`]）。
    fn jump_markdown(&mut self, top: f32, scroll: impl FnOnce(&mut App)) {
        self.track_navigation();
        self.jump_markdown_from(self.markdown_top_line(), top, scroll);
    }

    /// 同 [`App::jump_markdown`]，跳转前的阅读位置为 `from`，为 `None` 时不记录。
    ///
    /// 与光标的跳转一致，滚动不超过 [`FAR`] 行时不记录。目标原本就在屏幕内时同样不记录。
    fn jump_markdown_from(&mut self, from: Option<f32>, top: f32, scroll: impl FnOnce(&mut App)) {
        let md = &self.preview.markdown;
        let before = md.scroll();
        let y = top + md.layout.as_ref().map_or(0.0, |laid| laid.pad);
        let seen = (before..before + md.area.h).contains(&y);
        scroll(self);
        let moved = (self.preview.markdown.scroll() - before).abs();
        if let Some(from) = from
            && !seen
            && moved > FAR as f32 * self.fonts.line_height
        {
            self.record_preview_jump(from);
        }
    }

    /// 返回预览顶部对应的原文行号（小数）。没有显示预览、尚未排版或有待恢复的阅读位置时为
    /// `None`。
    pub(in crate::app) fn markdown_top_line(&self) -> Option<f32> {
        shown_area(self)?;
        let doc = self.editor.active()?;
        let md = &self.preview.markdown;
        if md.doc != Some(doc.id) || md.reading.is_some_and(|(id, _)| id == doc.id) {
            return None;
        }
        let laid = md.layout.as_ref()?;
        Some(match &md.lines {
            Some(map) => map.source_of(f64::from(laid.line_of_y(md.scroll(), map.count))) as f32,
            None => laid.line_of_y(md.scroll(), doc.text().line_count()),
        })
    }

    /// 回到当前标签的阅读位置：显示预览时，预览在排版完成后滚动到原文第 `line` 行（小数），
    /// 否则滚动文字。
    pub(in crate::app) fn restore_reading(&mut self, line: f32) {
        self.scroll.glide = None;
        if shown_area(self).is_some() {
            self.preview.markdown.reading = self.editor.active().map(|d| (d.id, line));
        } else {
            self.scroll_text_to(line);
        }
        self.request_redraw();
    }

    /// 将预览滚动到待恢复的阅读位置（见 [`App::restore_reading`]），只执行一次。解析结果落后于
    /// 文字时等待。
    ///
    /// 排版完成之后、绘制之前调用。
    pub(crate) fn scroll_to_pending_reading(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let md = &mut self.preview.markdown;
        let current = md.doc == Some(doc.id) && md.checked == Some(doc.revision);
        let Some(laid) = md.layout.as_ref().filter(|_| current) else {
            return;
        };
        let Some((_, line)) = md.reading.take_if(|(id, _)| *id == doc.id) else {
            return;
        };
        let y = match &md.lines {
            Some(map) => laid.y_of_line(map.line_of(f64::from(line)) as f32, map.count),
            None => laid.y_of_line(line, doc.text().line_count()),
        };
        self.land_markdown_at(y);
    }

    /// 在预览上滚动 `dy`（逻辑像素，向上为正，方向约定同滚轮事件）。
    /// 可横向滚动的表格 `key`（见 [`TableBar::key`]）当前的横向滚动位置（逻辑像素）。
    pub(crate) fn markdown_table_scroll(&self, key: (usize, usize)) -> f32 {
        (self.preview.markdown.layout.as_ref()).map_or(0.0, |laid| laid.hscroll_of(key.0, key.1))
    }

    /// 拖动表格的水平滚动条：按鼠标横坐标 `x` 和按下时在滑块上的位置 `grab` 设置滚动位置。
    pub(in crate::app) fn drag_markdown_table_scrollbar(&mut self, x: f32, grab: f32) {
        let Some(bar) = self.hits.markdown_table_bar else {
            return;
        };
        let scroll = self.markdown_table_scroll(bar.key);
        let Some(thumb) = winc_layout::hscrollbar_thumb(bar.track, scroll, bar.content) else {
            return;
        };
        let max = bar.content - bar.track.w;
        let to = winc_layout::scroll_for_thumb(bar.track.x, bar.track.w, thumb.w, x, grab, max);
        if let Some(laid) = self.preview.markdown.layout.as_mut() {
            laid.hscroll.insert(bar.key, to.clamp(0.0, max));
        }
        self.preview.markdown.last_table = Some(bar.key);
        self.request_redraw();
    }

    pub(crate) fn scroll_markdown(&mut self, dy: f32) {
        let y = self.preview.markdown.scroll() - dy;
        self.scroll_markdown_to(y);
    }

    /// 处理标题指示条中第 `i` 个标题的点击：预览滚动到该标题。
    ///
    /// 滚动后将其记为当前所在的一节（见 `MarkdownPreview::toc_picked`），并在正文中为其添加
    /// 逐渐淡出的底色，标示跳转的目标。
    pub(in crate::app) fn press_toc(&mut self, target: TocTarget) {
        if target == TocTarget::Pin {
            self.update_state(move |state| state.markdown_toc_pinned = !state.markdown_toc_pinned);
            let pinned = self.state.markdown_toc_pinned;
            let clock = self.clock(crate::app::animation::TOC_PIN);
            self.preview.markdown.toc_pin = clock.map(|clock| (pinned, clock));
            // 钉住状态变化使正文左边缘移动时，从当前位置过渡到新位置。
            let left = self.preview.markdown.layout.as_ref().map(|laid| laid.left);
            self.preview.markdown.toc_slide = left.filter(|_| clock.is_some());
            self.request_redraw();
            return;
        }
        let TocTarget::Heading(i) = target else {
            return;
        };
        // 收起的一节中的标题：展开后跳到该标题。
        let key = (self.hits.markdown_toc_blocks.get(i))
            .zip(self.preview.markdown.parsed.as_ref())
            .and_then(|(&block, parsed)| parsed.heading_keys().into_iter().nth(block).flatten());
        if let Some(key) = key
            && self.unfold_to_anchor(&key)
        {
            return;
        }
        let Some(&top) = self.hits.markdown_toc_tops.get(i) else {
            return;
        };
        self.jump_markdown(top, |app| app.glide_pane_to(ScrollTarget::Markdown, top));
        self.preview.markdown.toc_picked = Some((i, self.preview.markdown.scroll()));
        let clock = self.clock(crate::app::animation::TOC_FLASH);
        self.preview.markdown.toc_flash = clock.map(|clock| (i, clock));
        self.preview.markdown.anchor_flash = None;
    }

    /// 当前是否正在拖动钉住 Markdown 目录的右边缘分隔线。
    pub(crate) fn dragging_markdown_toc(&self) -> bool {
        matches!(
            self.pointer.drag,
            crate::app::Drag::MarkdownTocDivider { .. }
        )
    }

    /// 指针 `(x, y)` 是否位于或正拖动 Markdown 目录区域（含钉住目录整列、分隔线热区及悬浮卡片）。
    pub(crate) fn over_markdown_toc(&self, x: f32, y: f32) -> bool {
        let md = &self.preview.markdown;
        let in_pinned_col = self.state.markdown_toc_pinned
            && md.toc_list.card.w > 0.0
            && x <= md.toc_list.card.right() + 6.0;
        self.dragging_markdown_toc()
            || matches!(self.pointer.hover, crate::app::Hover::MarkdownToc(_))
            || in_pinned_col
            || md.toc_list.card.contains(x, y)
            || md.toc_list.track.contains(x, y)
    }

    /// 返回当前生效的钉住 Markdown 目录自定义宽度（拖动期间用临时值，否则用持久化状态）。
    pub(crate) fn markdown_toc_width(&self) -> Option<f32> {
        self.dragging_markdown_toc()
            .then_some(self.preview.markdown.toc_drag_width)
            .flatten()
            .or(self.state.markdown_toc_width)
            .filter(|w| w.is_finite() && *w > 0.0)
    }

    /// 拖动 Markdown 钉住目录右边缘时按目标宽度更新临时宽度。
    pub(in crate::app) fn drag_markdown_toc(&mut self, wanted: f32) {
        let min = crate::view::preview::markdown::TOC_PINNED_MIN;
        let max = self
            .preview
            .markdown
            .toc_max_width
            .clamp(min, crate::view::preview::markdown::TOC_PINNED_MAX);
        self.preview.markdown.toc_drag_width = Some(wanted.clamp(min, max).round());
        self.request_redraw();
    }

    /// 拖动 Markdown 钉住目录结束：把最终宽度记进状态文件。
    pub(in crate::app) fn remember_markdown_toc_width(&mut self) {
        if let Some(width) = self.preview.markdown.toc_drag_width.take() {
            let width = width.round();
            self.update_state(move |state| state.markdown_toc_width = Some(width));
        }
    }

    /// 双击 Markdown 钉住目录右边缘：恢复自动适配宽度。
    pub(in crate::app) fn reset_markdown_toc_width(&mut self) {
        self.preview.markdown.toc_drag_width = None;
        if self.state.markdown_toc_width.is_some() {
            self.update_state(|state| state.markdown_toc_width = None);
        }
        self.request_redraw();
    }

    /// 跳转到预览中的锚点 `anchor`（标题、脚注、脚注引用）；找不到时提示。
    ///
    /// 标题滚动到预览顶部。脚注和脚注引用滚动到预览上部三分之一处，上方保留一段上下文。目标像
    /// 点击标题列表一样铺一层逐渐淡出的底色：文末的标题和脚注在滚动到底之后仅凭位置看不出是
    /// 哪一条。
    pub(in crate::app) fn jump_to_anchor(&mut self, anchor: &str) {
        let Some((top, height)) = crate::app::preview::markdown::laid::anchor_box(self, anchor)
        else {
            if !self.unfold_to_anchor(anchor) {
                self.flash(t!("preview-markdown-heading-not-found"));
            }
            return;
        };
        self.flash_anchor(top, height);
        if !is_footnote(anchor) {
            self.jump_markdown(top, |app| {
                // 书中不用过渡：过渡中的滚动会被当成用户滚动，不再对齐。
                if app.hold_book_at(top) {
                    app.settle_glide_of(ScrollTarget::Markdown);
                    app.scroll_markdown_to(top);
                    return;
                }
                app.glide_pane_to(ScrollTarget::Markdown, top);
            });
            return;
        }
        let to = self.anchor_scroll(anchor, top);
        self.jump_markdown(top, |app| app.glide_pane_to(ScrollTarget::Markdown, to));
    }

    /// 在跳转的目标上铺一层逐渐淡出的底色，`top`、`height` 是其上边缘（相对内容顶部）和高度。
    /// 标题列表点过的标题不再标示。
    fn flash_anchor(&mut self, top: f32, height: f32) {
        let clock = self.clock(crate::app::animation::TOC_FLASH);
        self.preview.markdown.anchor_flash = clock.map(|clock| ((top, height), clock));
        self.preview.markdown.toc_flash = None;
    }

    /// 返回跳转到上边缘为 `top` 的锚点 `anchor` 时的滚动位置（见 [`App::jump_to_anchor`]）。
    fn anchor_scroll(&self, anchor: &str, top: f32) -> f32 {
        if is_footnote(anchor) {
            top - self.preview.markdown.area.h / 3.0
        } else {
            top
        }
    }

    /// 将预览滚动到 `y`，分栏时源代码随之滚动到对应位置。
    pub(crate) fn scroll_markdown_to(&mut self, y: f32) {
        let before = self.preview.markdown.scroll();
        self.preview.markdown.scroll_to(y);
        if (self.preview.markdown.scroll() - before).abs() > 0.0
            && self.pointer.cursor_inside
            && self.preview.markdown.drag.session.is_none()
        {
            self.preview.markdown.drag.dismissed_at = None;
            self.refresh_hover();
        }
        self.request_redraw();
        if shown_area(self).is_none_or(|a| a == self.layout.editor) {
            return;
        }
        let Some(map) = self.markdown_scroll_map() else {
            return;
        };
        let y = self.preview.markdown.scroll();
        let row = if y > 0.0 && y == self.preview.markdown.max_scroll() {
            map.max
        } else {
            map.row_at(y)
        };
        self.set_active_scroll(row);
        self.preview.markdown.synced = self.markdown_sync_position();
    }

    /// 滚动文字，使原文第 `line` 行（小数）位于顶部。
    pub(in crate::app) fn scroll_text_to(&mut self, line: f32) {
        let max = self.max_scroll_line();
        if let Some(doc) = self.editor.active_mut() {
            set_scroll_line(doc, text_row(doc, line).clamp(0.0, max.max(0.0)));
        }
    }

    /// 将预览滚动到文字顶端那一行对应的位置；仅在刚切换为只显示预览后执行一次。
    ///
    /// 位置的计算使用分栏同步滚动的映射。
    ///
    /// 排版完成之后、绘制之前调用。
    pub(crate) fn align_markdown_once(&mut self) {
        let (Some(laid), Some(doc)) = (self.preview.markdown.layout.as_ref(), self.editor.active())
        else {
            return;
        };
        if self.preview.markdown.align != Some(doc.id) {
            return;
        }
        self.preview.markdown.align = None;
        let lines = self.preview.markdown.lines.as_deref();
        let (line, total) = preview_line(doc, lines, doc.scroll_line);
        let y = laid.y_of_line(line, total);
        self.preview.markdown.scroll_to(y);
    }

    /// 当前标签只看预览时记下跳转到的位置 `pos`（字符偏移），排版完成后预览滚动到该处（见
    /// [`App::scroll_to_pending_target`]）。
    ///
    /// 只看预览时预览的滚动位置与文字的滚动位置各自独立，刚打开的文档尚未排版，跳转时滚动
    /// 文字不能使预览显示目标。不是只看预览时不记录。
    pub(in crate::app) fn reveal_in_preview(&mut self, pos: usize) {
        let alone = shown_area(self).is_some_and(|a| a == self.layout.editor);
        let id = self.editor.active().map(|d| d.id).filter(|_| alone);
        self.preview.markdown.target = id.map(|id| (id, pos));
    }

    /// 将预览滚动到待跳转的位置（见 [`App::reveal_in_preview`]），只执行一次：该处已在屏幕内
    /// 时不滚动，否则滚动使其位于预览中间。排版结果属于其他文档时保留，待目标文档排版后执行。
    ///
    /// 原文与预览按字对应的 Markdown 按字定位，由 LaTeX、Mermaid 转换得到的预览按行定位，
    /// 两者均与分栏同步滚动的映射一致。
    ///
    /// 排版完成之后、绘制之前调用。
    pub(crate) fn scroll_to_pending_target(&mut self) {
        let md = &mut self.preview.markdown;
        let Some((_, pos)) = md.target.take_if(|(id, _)| md.doc == Some(*id)) else {
            return;
        };
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some((y, h)) = md.source_position(doc, pos, &mut None) else {
            return;
        };
        let (scroll, view) = (md.scroll(), md.area.h);
        if y < scroll || y + h > scroll + view {
            md.scroll_to(y + h / 2.0 - view / 2.0);
            self.request_redraw();
        }
        // 此前待对齐的阅读位置作废，改为保持此刻的位置。
        self.hold_book_at(self.preview.markdown.scroll());
    }

    /// 源代码行按绘制时的精度记录，避免像素取整触发反向同步。
    pub(super) fn markdown_sync_position(&self) -> Option<(DocumentId, f64, f32)> {
        let doc = self.editor.active()?;
        let md = &self.preview.markdown;
        let row = drawn_scroll_line(doc.scroll_line, self.fonts.line_height);
        Some((doc.id, row, md.layout.as_ref()?.height() - md.area.h))
    }

    fn markdown_scroll_map(&self) -> Option<SplitScroll<'_>> {
        let doc = self.editor.active()?;
        let md = &self.preview.markdown;
        let lines = md.lines.as_deref();
        let max = self.max_scroll_line();
        let screen = f64::from(self.scroll_track().h / self.fonts.line_height).min(max);
        let (end, total) = preview_line(doc, lines, max);
        let points = md.layout.as_ref()?.sync_points(total);
        // 将预览多出的距离按比例分摊到源代码的最后一屏，使两侧同时到底。
        let rest = (md.max_scroll() - laid::interpolate(&points, end, false)).max(0.0);
        Some(SplitScroll {
            doc,
            lines,
            points,
            max,
            screen,
            rest,
        })
    }

    /// 分栏时源代码滚动或预览重排后，将预览滚动到对应位置。
    ///
    /// 绘制预览之前调用。
    pub(crate) fn sync_markdown_scroll(&mut self) {
        let Some(now @ (_, row, _)) = self.markdown_sync_position() else {
            return;
        };
        if self.preview.markdown.synced == Some(now) {
            return;
        }
        let Some(map) = self.markdown_scroll_map() else {
            return;
        };
        let y = if map.max > 0.0 && row >= drawn_scroll_line(map.max, self.fonts.line_height) {
            self.preview.markdown.max_scroll()
        } else {
            map.y_at(row)
        };
        self.preview.markdown.scroll_to(y);
        self.preview.markdown.synced = Some(now);
    }
}

/// 锚点 `anchor` 是否指向脚注或脚注引用。
fn is_footnote(anchor: &str) -> bool {
    let lower = anchor.to_lowercase();
    lower.starts_with("fn-") || lower.starts_with("fnref-")
}

/// 分栏滚动的双向映射，两侧共用同一组块位置和末屏补偿。
struct SplitScroll<'a> {
    doc: &'a Document,
    lines: Option<&'a LineMap>,
    points: Vec<(f32, f32)>,
    max: f64,
    screen: f64,
    rest: f32,
}

impl SplitScroll<'_> {
    fn y_at(&self, row: f64) -> f32 {
        let (line, _) = preview_line(self.doc, self.lines, row);
        let share = if self.screen > 0.0 {
            ((row - (self.max - self.screen)) / self.screen).clamp(0.0, 1.0)
        } else {
            0.0
        };
        laid::interpolate(&self.points, line, false) + self.rest * share as f32
    }

    fn row_at(&self, y: f32) -> f64 {
        let line = laid::interpolate(&self.points, y, true);
        let line = self
            .lines
            .map_or(line, |map| map.source_of(f64::from(line)) as f32);
        let row = text_row(self.doc, line).clamp(0.0, self.max);
        let start = self.max - self.screen;
        if self.rest == 0.0 || row <= start {
            return row;
        }
        // 末屏内不同块的高度和折行数不同，按正向映射二分查找对应的显示行。
        let (mut lo, mut hi) = (start, row);
        for _ in 0..f32::MANTISSA_DIGITS {
            let mid = (lo + hi) / 2.0;
            if self.y_at(mid) < y {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        hi
    }
}
