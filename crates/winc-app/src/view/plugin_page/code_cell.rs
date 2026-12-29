//! 代码框的折行和语法着色。折行随文字和尺寸更新，着色只在绘制时计算。

use super::*;
use crate::plugin_page::{CellTokens, FieldLines, FieldPaint};
use winc_syntax::TokenKind;

use crate::app::plugins::pages::{MAX_HIGHLIGHT, MAX_LINES};

impl FieldPaint {
    /// 用折行后的光标行定位，先校正输入框自身的滚动量。
    pub(super) fn reveal_caret(&self, input: &mut PageField) -> Option<(f32, f32)> {
        let wrap = &self.lines.as_ref()?.wrap;
        let field = &mut input.field;
        let row = if wrap.preedit == 0 {
            let line = wrap
                .row_starts
                .partition_point(|p| p <= field.caret())
                .saturating_sub(1);
            let previous =
                field.caret_upstream() && wrap.row_starts.get(line) == Some(field.caret());
            line.saturating_sub(usize::from(previous)) as u32
        } else {
            wrap.caret.unwrap_or(wrap.preedit_span.1).0
        };
        let min_rows = if input.language.is_some() {
            1
        } else {
            usize::from(input.min_lines)
        };
        let room = height(wrap, input.language.is_some(), min_rows) - 2.0 * FIELD_PAD;
        let top = row as f32 * AREA_LINE;
        let max = (wrap.lines() as f32 * AREA_LINE - room).max(0.0);
        let scroll = field
            .view
            .scroll
            .max(top + AREA_LINE - room)
            .min(top)
            .clamp(0.0, max);
        field.view.scroll = scroll;
        Some((FIELD_PAD + top - scroll, AREA_LINE))
    }

    /// 预留新增坐标、行首、字距、组字和着色的空间，量取后按实际容量结算。
    pub(super) fn reserve(&self, input: &PageField, preedit: &str, room: &mut usize) -> bool {
        let chars = input.chars + preedit.chars().count() + 1;
        let bytes = input.field.text().len() + preedit.len();
        let cost = if input.field.is_multiline() {
            // 每个字素最多一个坐标和一个行首，折行末端只保留光标和可见行附近的坐标。
            let measured = self.lines.as_ref().map_or(0, |lines| lines.wrap.end);
            let span = if self.lines.as_ref().is_some_and(|l| l.tail.is_some()) {
                chars
            } else {
                chars.min(measured + 8192)
            };
            8192 + span * 64 + bytes * 14
        } else {
            1024 + chars * 32 + bytes
        };
        let available = *room + self.bytes();
        if available < cost {
            return false;
        }
        *room = available;
        true
    }

    /// 绘制期间借用布局中的坐标，前台输入框保留滚动位置和坐标的弱引用。
    pub(super) fn with_view<T>(
        &mut self,
        input: &mut PageField,
        background: bool,
        action: impl FnOnce(&mut Self, &mut PageField) -> T,
    ) -> T {
        let mut geometry = self.geometry.take().unwrap_or_default();
        let mut saved = std::mem::take(&mut input.field.view);
        if !background {
            saved.cached = Default::default();
        }
        std::mem::swap(&mut input.field.view, Arc::make_mut(&mut geometry));
        if !background {
            input.field.view.scroll = saved.scroll;
            input.field.view.follow = saved.follow;
            input.field.view.wheeled = saved.wheeled;
        }
        let result = action(self, input);
        std::mem::swap(&mut input.field.view, Arc::make_mut(&mut geometry));
        input.field.view = if background {
            saved
        } else {
            FieldView::linked(&geometry)
        };
        self.geometry = Some(geometry);
        result
    }

    /// 不可见的输入框只保留限高所需的行数，组字时仅更新受影响的行。
    pub(super) fn measure(
        &mut self,
        app: &App,
        frame: &mut Frame<'_>,
        width: f32,
        input: &mut PageField,
        focused: bool,
        detail: Option<bool>,
    ) -> f32 {
        let code = input.language.is_some();
        let font = if code {
            Font::mono(code_size(app.fonts.ui))
        } else {
            Font::ui(app.fonts.ui)
        };
        let scale = frame.scale();
        let cell = app.metrics.cell;
        let field = &mut input.field;
        let text = if focused {
            app.ime.field_preedit.as_str()
        } else {
            ""
        };
        let preedit =
            (!code && !text.is_empty()).then(|| (field.caret(), app.preedit_cursor(text), text));
        let compatible = self
            .measured
            .is_some_and(|(_, w, f, s, c, _)| (w, f, s, c) == (width, font, scale, cell));
        let stable = compatible && self.measured.is_some_and(|(rev, ..)| rev == input.revision);
        let h = if let Some(complete) = detail {
            if !compatible {
                self.lines = None;
            }
            let lines = self
                .lines
                .get_or_insert_with(|| Box::new(FieldLines::empty(font)));
            let previous = lines
                .preedit
                .as_ref()
                .map(|(at, cursor, s)| (*at, *cursor, s.as_str()));
            let changed = !stable || previous != preedit || lines.wrap.lines() == 0;
            if changed {
                lines.change(field, preedit, stable && lines.wrap.lines() != 0);
                self.follow = None;
            }
            let limit = if code { MAX_LINES } else { FIELD_LINES.1 };
            if !self.used || changed {
                lines.needed = if complete || field.caret() > lines.wrap.end {
                    usize::MAX
                } else {
                    (field.view.scroll / AREA_LINE) as usize + 2 * limit + 2
                };
                if changed
                    || lines.wrap.end < lines.wrap.display.len()
                        && lines.wrap.lines() < lines.needed
                {
                    lines.advance(frame, width);
                }
            }
            self.used = true;
            lines.materialise(field, limit);
            let min_rows = if code {
                1
            } else {
                usize::from(input.min_lines)
            };
            if lines.wrap.end < lines.wrap.display.len() && lines.wrap.lines() < limit {
                let rows = area_rows(frame, font, width, &lines.wrap.display, limit);
                rows.max(min_rows) as f32 * AREA_LINE + 2.0 * FIELD_PAD
            } else {
                height(&lines.wrap, code, min_rows)
            }
        } else {
            if stable
                && self.lines.as_ref().is_none_or(|l| l.preedit.is_none())
                && let Some((.., h)) = self.measured
            {
                return h;
            }
            self.lines = None;
            self.follow = None;
            let limit = if code { MAX_LINES } else { FIELD_LINES.1 };
            let min_rows = if code {
                1
            } else {
                usize::from(input.min_lines)
            };
            let rows = area_rows(frame, font, width, field.text(), limit);
            rows.max(min_rows) as f32 * AREA_LINE + 2.0 * FIELD_PAD
        };
        self.measured = Some((input.revision, width, font, scale, cell, h));
        h
    }

    /// 按当前主题取色，切换主题时保留词法类别。
    pub(super) fn draw(
        &mut self,
        app: &App,
        frame: &mut Frame<'_>,
        area: Rect,
        input: &mut PageField,
        placeholder: &str,
        focused: bool,
    ) -> Option<Rect> {
        let field = &mut input.field;
        let layout = self.lines.as_ref()?;
        let Some(language) = &input.language else {
            return draw_area_field(
                app,
                frame,
                area,
                field,
                &layout.wrap,
                focused,
                (layout.font, placeholder, None),
            );
        };
        if self
            .tokens
            .as_ref()
            .is_none_or(|tokens| tokens.revision != input.revision || tokens.language != *language)
        {
            let old = (self.tokens.take()).filter(|tokens| tokens.language == *language);
            let short = input.chars <= MAX_HIGHLIGHT;
            let text = if short {
                field.snapshot()
            } else {
                Arc::default()
            };
            let tokens = CellTokens {
                revision: input.revision,
                language: language.clone(),
                started: !short,
                result: Arc::default(),
                interim: old.map_or_else(Vec::new, |old| shifted(old.kinds(), &old.text, &text)),
                text,
            };
            self.tokens = Some(tokens);
        }
        if let Some(tokens) = &mut self.tokens {
            if !tokens.started
                && let Some(tasks) = app.page_painting()
                && tasks.available()
            {
                let target = Arc::downgrade(&tokens.result);
                let (lang, text) = (language.clone(), Arc::clone(&tokens.text));
                tokens.started = tasks.start(move || {
                    if let Some(target) = target.upgrade() {
                        let _ = target.set(highlight(&lang, &text));
                    }
                });
            }
            if !tokens.interim.is_empty() && tokens.result.get().is_some() {
                tokens.interim = Vec::new();
            }
        }
        let kinds = self.tokens.as_ref().map_or(&[][..], CellTokens::kinds);
        let text = if focused {
            app.ime.field_preedit.as_str()
        } else {
            ""
        };
        let composing = !text.is_empty();
        let colour = |at| {
            app.palette
                .token(kinds.get(at).copied().unwrap_or(TokenKind::Text))
        };
        let plain = |_| app.palette.text;
        let token_colour: Option<&dyn Fn(usize) -> Color> = if !kinds.is_empty() {
            Some(&colour)
        } else if composing {
            Some(&plain)
        } else {
            None
        };
        let style: AreaStyle<'_> = (layout.font, "", token_colour);
        if !composing {
            return draw_area_field(app, frame, area, field, &layout.wrap, focused, style);
        }
        let (from, to) = field.selection();
        field.with_selection_start(|field| {
            let _ = draw_area_field(app, frame, area, field, &layout.wrap, from != to, style);
        });
        let (row, rel_x) = if layout.wrap.display.is_empty() {
            (0, 0.0)
        } else if from == to {
            field.caret_place().unwrap_or_default()
        } else {
            field.view.row_and_x(from).unwrap_or_default()
        };
        let row_h = AREA_LINE.min(area.h.max(0.0));
        let band_y = (field.view.top + row as f32 * AREA_LINE)
            .clamp(area.y, (area.bottom() - row_h).max(area.y));
        let anchor_x = (area.x + rel_x).clamp(area.x, area.right());
        let full_width = frame.measure(layout.font, text);
        let box_w = full_width.min(area.w.max(0.0));
        let box_x = anchor_x.min((area.right() - box_w).max(area.x)).max(area.x);
        let box_rect = Rect::new(box_x, band_y, box_w, row_h);
        let clip = box_rect.intersect(area);
        let cursor = app
            .preedit_cursor(text)
            .map(|at| frame.measure(layout.font, &text[..at]));
        let caret_w = 1.5_f32.min(area.w.max(0.0));
        let focus_offset = cursor.unwrap_or(full_width);
        let scroll_x = if full_width > box_w {
            (focus_offset - box_w + caret_w).clamp(0.0, full_width - box_w)
        } else {
            0.0
        };
        let text_x = box_x - scroll_x;
        frame.rect_clipped(box_rect, 0., app.palette.editor_bg, area);
        let metrics = frame.metrics(layout.font);
        let baseline = super::super::baseline_in(box_rect, metrics.ascent, metrics.descent);
        frame.text(
            layout.font,
            (text_x, baseline),
            text,
            app.palette.text,
            clip,
        );
        frame.rect_clipped(
            Rect::new(box_x, (box_rect.bottom() - 1.).max(area.y), box_w, 1.),
            0.,
            app.palette.accent,
            area,
        );
        if let Some(offset) = cursor {
            let caret_x = (text_x + offset).clamp(area.x, (area.right() - caret_w).max(area.x));
            let caret_h = 16.0_f32.min(row_h);
            let caret_rect = Rect::new(
                caret_x,
                box_rect.y + (row_h - caret_h) / 2.0,
                caret_w,
                caret_h,
            );
            frame.rect_clipped(caret_rect, 0., app.palette.caret, area);
        }
        let ime_w = 2.0_f32.min(area.w.max(0.0));
        let ime_h = 16.0_f32.min(row_h);
        let ime_x = (text_x + focus_offset).clamp(area.x, (area.right() - ime_w).max(area.x));
        let ime_y = (box_rect.y + 2.0).clamp(area.y, (area.bottom() - ime_h).max(area.y));
        Some(Rect::new(ime_x, ime_y, ime_w, ime_h))
    }
}

impl CellTokens {
    /// 当前可用的逐字节词法类别。
    fn kinds(&self) -> &[TokenKind] {
        self.result.get().unwrap_or(&self.interim)
    }
}

/// 把 `old` 的逐字节词法类别 `kinds` 移到 `new` 上：两端未变的文字保留类别，中间的文字沿用前一个
/// 字节的类别。`kinds` 与 `old` 的长度不同时没有可用的类别。
fn shifted(kinds: &[TokenKind], old: &str, new: &str) -> Vec<TokenKind> {
    if kinds.len() != old.len() || new.is_empty() {
        return Vec::new();
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let head = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let room = a.len().min(b.len()) - head;
    let tail = (a.iter().rev().zip(b.iter().rev()).take(room))
        .take_while(|(a, b)| a == b)
        .count();
    let fill = head.checked_sub(1).map_or(TokenKind::Text, |at| kinds[at]);
    let mut moved = Vec::with_capacity(new.len());
    moved.extend_from_slice(&kinds[..head]);
    moved.resize(new.len() - tail, fill);
    moved.extend_from_slice(&kinds[old.len() - tail..]);
    moved
}

fn height(wrap: &AreaWrap<crate::field::Rows>, code: bool, min_rows: usize) -> f32 {
    let lines = if code {
        wrap.lines().min(MAX_LINES)
    } else {
        wrap.lines().clamp(min_rows, FIELD_LINES.1)
    };
    lines as f32 * AREA_LINE + 2.0 * FIELD_PAD
}

/// 将行内字符范围换算为全文的字节范围，换行符和未覆盖的字符保留普通文字颜色。
fn highlight(language: &str, text: &str) -> Vec<TokenKind> {
    let Some(language) = winc_syntax::fence(language) else {
        return Vec::new();
    };
    if text.chars().nth(MAX_HIGHLIGHT).is_some() {
        return Vec::new();
    }
    let rows = winc_syntax::highlight_block(language, text);
    let mut kinds = vec![TokenKind::Text; text.len()];
    let mut offset = 0;
    let mut bytes = Vec::new();
    for (line, tokens) in text.split('\n').zip(rows) {
        bytes.clear();
        bytes.extend(line.char_indices().map(|(at, _)| offset + at));
        offset += line.len();
        for token in tokens {
            let start = bytes.get(token.start).copied().unwrap_or(offset);
            let end = bytes.get(token.end).copied().unwrap_or(offset);
            if start < end {
                kinds[start..end].fill(token.kind);
            }
        }
        offset += 1;
    }
    kinds
}
