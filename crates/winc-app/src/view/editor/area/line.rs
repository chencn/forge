//! 文本区的一行：行号栏中的部分（见 `gutter`）、缩进参考线、各类标注、文字、折叠标记和光标。

use cpui_render::Color;
use winc_config::{BracketGuides, RenderWhitespace, SmoothCaret};
use winc_editor::SWATCH_CELLS;
use winc_i18n::t;

use super::*;
use crate::app::animation::CaretTarget;
use crate::app::hits::{DiagnosticHit, InlayHit, InlaySpot};
use crate::app::vim::CaretShape;
use inline_diagnostics::Worst;
use winc_lsp::Severity;

/// 查找光标所在词的其他出现时，在可见列两侧额外检查的字符数（字符）。
///
/// 只需覆盖跨越屏幕边缘的一个词；更长的标识符在边缘处可能被当作不完整的词，
/// 仅影响边缘处的标记。
const OCCURRENCE_MARGIN: usize = 256;

/// 内联提示的字号与代码字号之比（取自调参）：小一号以区别于代码，文字仍在提示的宽度之内，
/// 两侧留出底色的边距。
const INLAY_SCALE: f32 = 0.86;

/// 内联提示底色的上下内缩（逻辑像素），与折叠行的小块相同。
const INLAY_INSET: f32 = 3.0;

/// 颜色色块的边长与行高之比（取自调参）：略小于字母的高度，不超出色块占用的两列。
const SWATCH_SCALE: f32 = 0.6;

/// 当前行追溯至少要有的宽度（逻辑像素，取自调参）：约能写下作者名的开头几个字；再窄时不写，
/// 不只剩一个「…」。
const INLINE_BLAME_MIN: f32 = 48.0;
/// 提交说明至少要能露出的宽度（逻辑像素）：不足时省去「 · 说明」，只保留「作者, 时间」，
/// 避免在窄窗格（如并排差异）里出现「 · feat:…」之类的无效残片。
const INLINE_BLAME_SUMMARY_MIN: f32 = 64.0;

/// 在行尾绘制当前行追溯标注（普通编辑器与差异视图共用），返回可悬停的命中矩形与行号。
///
/// 空间不足 [`INLINE_BLAME_MIN`] 或起点超出可视左边缘时不绘制；剩余空间能放下完整「作者, 时间」
/// 但放不下有效说明时自动退化为「作者, 时间」，悬停仍可查看完整提交详情。
pub(in crate::view) fn draw_inline_blame_tail(
    app: &App,
    frame: &mut Frame<'_>,
    clip: Rect,
    origin: (f32, f32),
    baseline: f32,
    line: usize,
    text: &str,
) -> Option<(Rect, usize)> {
    let (x, y) = origin;
    let avail = clip.right() - x;
    if x < clip.x || avail < INLINE_BLAME_MIN {
        return None;
    }
    let p = &*app.palette;
    let size = app.fonts.ui_small;
    let shown = if let Some((meta, _)) = text.split_once(" · ")
        && frame.measure(Font::ui(size), text) > avail
    {
        let sep = frame.measure(Font::ui(size), " · ");
        let meta_w = frame.measure(Font::ui(size), meta);
        if avail - meta_w - sep >= INLINE_BLAME_SUMMARY_MIN {
            crate::view::truncate_end(frame, text, size, avail)
        } else {
            crate::view::truncate_end(frame, meta, size, avail)
        }
    } else {
        crate::view::truncate_end(frame, text, size, avail)
    };
    let hovered = app.pointer.hover == Hover::InlineBlame(line);
    let color = match hovered {
        true if app.command_held() => p.accent,
        true => p.text_muted,
        false => p.text_dim,
    };
    let end = frame.text(Font::ui(size), (x, baseline), &shown, color, clip);
    let hit = Rect::new(x, y, (end - x).max(0.0), app.fonts.line_height).intersect(clip);
    (hit.w > 0.0 && hit.h > 0.0).then_some((hit, line))
}

impl Screen<'_> {
    /// 绘制第 `line` 行。
    ///
    /// `line_start` 是行首的字符偏移，`content` 是本行的文字，`lexical` 是着色范围。
    pub(super) fn draw_line(
        &self,
        frame: &mut Frame<'_>,
        scratch: &mut Scratch,
        line: usize,
        line_start: usize,
        content: &str,
        lexical: &[Token],
    ) {
        let Scratch {
            chars,
            composing,
            cells: column_cells,
            fields: column_fields,
            tokens,
            merged_tokens,
            number,
            guide_indent,
            vertical_guides,
            horizontal_guides,
            folded_hits,
            long_hits,
            inline_blame_hit,
            http_hits,
            note_hits,
            lsp_hits,
            inlay_hits,
            faded,
            bracket_colors,
            lsp_actions,
            ime_cursor,
            caret,
        } = scratch;
        let (text_rect, lh) = (self.text_rect, self.lh);
        // 第一段的顶边和基线按 `f64` 计算（见 `Screen::line_y`），基线的算法同 `baseline_in`。
        let y = self.line_y(line);
        let rows = self.doc.rows_of(line);
        if self.app.frame.incremental.partial
            && !frame.damaged(Rect::new(
                self.editor.x,
                y as f32,
                self.editor.w,
                rows as f32 * lh,
            ))
        {
            return;
        }
        let metrics = self.app.metrics.mono;
        let lead = (lh - (metrics.ascent + metrics.descent)) / 2.0 + metrics.ascent;
        let baseline = (y + f64::from(lead)).round();
        // `head` 为行首最多 `MAX_LINE_CHARS` 个字符：着色只处理这一部分，多数行的内容全在其中。
        chars.clear();
        chars.extend(content.chars().take(MAX_LINE_CHARS + 1));
        // 未读到行尾的行同样视为超长：其后的内容未知。
        let long = chars.len() > MAX_LINE_CHARS || cut_by(content, self.read_cap);
        chars.truncate(MAX_LINE_CHARS);
        let head = &chars[..];
        // 按整行断开且该行超出 `head` 时改取可见的行内窗口，否则绘制 `head`；读到了行尾但超过
        // `MAX_LINE_CHARS` 个字符的行同样超出 `head`。
        let window = (rows > 1 && long)
            .then(|| {
                let parts = visible_parts(y, rows, text_rect, lh);
                self.doc.line_window(line, parts)
            })
            .flatten();
        // 不换行时显示整行的超长行只取屏幕上可见的列。
        let span = (long && !self.doc.is_wrapping() && self.columns.is_none())
            .then(|| {
                let axis = self.app.metrics.text_x(self.origin_x);
                let range = axis.units(text_rect.x)..axis.units(text_rect.right()) + text::SUB;
                self.doc.long_line_span_units(line, range, self.tab_width)
            })
            .flatten();
        let (chars, slice, breaks, truncated) = match (&window, &span) {
            (Some(w), _) => (&w.chars[..], &w.text[..], w.breaks.clone(), false),
            (None, Some(s)) => (&s.chars[..], &s.text[..], Default::default(), false),
            (None, None) => {
                let breaks = if rows > 1 {
                    fit_breaks(self.doc.line_breaks(line), head.len())
                } else {
                    Default::default()
                };
                (head, content, breaks, long)
            }
        };
        let (first_part, first_col, ends) = match (&window, &span) {
            (Some(w), _) => (w.part, w.col, w.ends),
            (None, Some(s)) => (0, s.col, s.ends),
            (None, None) => (0, 0, true),
        };
        let (x0, base) = match &span {
            Some(s) => {
                let base = s.units % (self.tab_width.max(1) * text::SUB);
                (
                    self.app.metrics.text_x(self.origin_x).x(s.units - base),
                    base,
                )
            }
            None => (self.origin_x, 0),
        };
        let slice = RopeSlice::from(slice);
        let down = first_part as f64 * f64::from(lh);
        let top = (y + down) as f32;
        let parts = visible_parts(f64::from(top), breaks.rows(), text_rect, lh);

        let start = line_start + first_col;
        let line_end = line_end(self.doc.text(), line, start, chars.len(), truncated);
        // 按列对齐时，每个字符所在的单元格位置和所属的列。
        let rule = self.doc.cell_rule(self.tab_width);
        let aligned = self.columns.map(|c| {
            let fields = Some(&mut *column_fields);
            c.layout(
                (slice, self.doc.open_field(line)),
                rule.with_advance(text::Advance::GRID),
                chars.len(),
                column_cells,
                fields,
            );
            (&column_cells[..], &column_fields[..], c.separator)
        });

        // 行号、书签、折叠箭头绘制在行号栏中该行的位置。断成多段的行滚动到只显示后续各段时，第一段
        // 已超出编辑区上沿，因此下移到顶部绘制，使行号仍对应本行。下移量最多到最后一段：只有一段的
        // 行仅上半部分滚出，最后一段只显示下半部分时同理，两种情况下行号都不得与下一行的行号重叠。
        let gutter_rows = rows.max(first_part + breaks.rows());
        let gutter_room = (gutter_rows - 1) as f64 * f64::from(lh);
        let gutter_shift = (f64::from(text_rect.y) - y).clamp(0.0, gutter_room);
        // 仅在选区相交时复用绘制缓冲。换行符在行内不绘制也不占宽度，保留原列号供着色和断行。
        let chars = if let Some(sel) = self.replacing
            && sel.from() < start + chars.len()
            && start < sel.to()
        {
            composing.clear();
            composing.extend_from_slice(chars);
            let from = sel.from().saturating_sub(start);
            let to = (sel.to() - start).min(chars.len());
            composing[from..to].fill('\n');
            &composing[..]
        } else {
            chars
        };
        // 组字文字所在的主光标在这一行时，在光标处为它预留虚拟宽度，其后的文字右移。
        let preedit = self.app.preedit_at(Focus::Editor);
        let gaps = match (&window, &span, truncated) {
            (None, None, false) => self.doc.inlay_gaps(line),
            _ => text::Gaps::NONE,
        };
        let reserve = (line == self.caret_line && !preedit.is_empty() && aligned.is_none())
            .then(|| self.caret_col.checked_sub(first_col))
            .flatten()
            .filter(|&col| col <= chars.len());
        // 幽灵文本的首行占用虚拟宽度，光标后的同行文字右移。同一文档的各窗格共用显示行，后台窗格
        // 同样绘制，不留空行。
        let ghost = match self.app.panes.drawing_background {
            true => self.doc.stored_ghost(),
            false => self.doc.ghost(),
        };
        let ghost = ghost.and_then(|ghost| {
            let shown = window.is_none() && span.is_none() && !truncated && aligned.is_none();
            let col = (ghost.at.checked_sub(start))
                .filter(|&col| shown && preedit.is_empty() && col <= chars.len());
            Some((col?, ghost))
        });
        let ghost_cells = ghost.map(|(col, ghost)| {
            (
                col,
                text::text_cells(ghost.first_line().chars(), 0, self.tab_width),
            )
        });
        let mut reserved = Vec::new();
        if ghost_cells.is_some() || reserve.is_some() {
            reserved.extend_from_slice(gaps.0);
            if let Some((col, cells)) = ghost_cells {
                match reserved.binary_search_by_key(&col, |&(at, _)| at) {
                    Ok(i) => reserved[i].1 += cells,
                    Err(i) => reserved.insert(i, (col, cells)),
                }
            }
        }
        let preedit = reserve.map(|col| {
            let layout = PreeditLayout::new(self.app, preedit, self.tab_width);
            let cells = layout.cells();
            let inlay = match reserved.binary_search_by_key(&col, |&(at, _)| at) {
                Ok(i) => {
                    let width = reserved[i].1;
                    reserved[i].1 += cells;
                    width
                }
                Err(i) => {
                    reserved.insert(i, (col, cells));
                    0
                }
            };
            (inlay, layout)
        });
        let row = Row {
            line,
            origin: line_start,
            line_start: start,
            line_end,
            first_part,
            ends,
            x0,
            base,
            y: top,
            baseline: (baseline + down) as f32,
            gutter_y: (y + gutter_shift) as f32,
            gutter_baseline: (baseline + gutter_shift) as f32,
            head: RopeSlice::from(content),
            chars,
            truncated,
            parts,
            following: (1..breaks.rows())
                .map(|_| std::cell::OnceCell::new())
                .collect(),
            breaks,
            aligned,
            gaps: if reserved.is_empty() {
                gaps
            } else {
                text::Gaps(&reserved)
            },
            preedit,
            collapsed: self.doc.folds().is_collapsed(line),
            prefix: std::cell::OnceCell::new(),
        };

        self.draw_gutter(frame, &row, number, (lsp_actions, http_hits, note_hits));
        self.draw_guides(
            frame,
            &row,
            guide_indent,
            (vertical_guides, horizontal_guides),
        );
        self.draw_marks(frame, &row);

        self.color_line(
            &row,
            (head, long, first_col, window.is_some()),
            lexical,
            (tokens, merged_tokens),
        );
        self.draw_whitespace(frame, &row);
        faded.clear();
        if self.doc.lsp_attached() {
            self.faded_columns(&row, faded);
        }
        bracket_colors.clear();
        if self.app.bracket_pair_colorization() && supports_bracket_colorization(self.doc) {
            collect_bracket_colors(
                self.doc,
                &self.app.palette,
                row.line,
                first_col,
                row.chars.len(),
                bracket_colors,
            );
        }
        let style = LineStyle {
            tokens,
            faded,
            brackets: bracket_colors,
        };
        let units = self.draw_content_units(frame, &row, style);
        if !gaps.is_empty() {
            self.draw_inlays(frame, &row, inlay_hits);
            self.draw_swatches(frame, &row, gaps);
        }
        if let Some((col, ghost)) = ghost {
            self.draw_ghost(frame, &row, (col, gaps.at(col), ghost));
        }
        self.draw_line_ending(frame, &row);
        let worst = (self.doc.has_diagnostics())
            .then(|| self.draw_diagnostics(frame, (&row, tokens), lsp_hits))
            .flatten();
        let message_end = worst
            .and_then(|worst| self.draw_inline_diagnostic(frame, (&row, units), worst, lsp_hits));
        let message_end = self.draw_notes(frame, (&row, units, message_end), note_hits);
        self.draw_tail(
            frame,
            (&row, units, message_end),
            (folded_hits, long_hits, inline_blame_hit),
        );
        self.draw_carets(frame, &row, ime_cursor, caret);
    }

    /// 在行号栏中绘制行 `row` 的行号、改动标记、作者、书签或快速修复灯泡或插件图标、HTTP 请求
    /// 按钮和折叠箭头，`number` 是复用的行号文字缓冲。
    fn draw_gutter(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        number: &mut String,
        (lsp_actions, http_hits, note_hits): (&mut Option<Rect>, &mut LineHits, &mut NoteHits),
    ) {
        let line_numbers = self.app.line_numbers_shown();
        if line_numbers {
            self.draw_number(frame, row, number);
        }
        self.draw_change_marks(frame, row);
        self.draw_blame(frame, row);
        if line_numbers {
            if self.doc.lsp_attached()
                && self.lsp_action == Some(row.line)
                && !self.has_breakpoint(row.line)
            {
                *lsp_actions = Some(self.draw_quick_fix(frame, row));
            } else if let Some(note) = self.note_icon(row) {
                self.draw_note_icon(frame, row, note, note_hits);
            } else {
                self.draw_bookmark(frame, row);
            }
            self.draw_http_run(frame, row, http_hits);
            self.draw_fold_arrow(frame, row);
        }
    }

    /// 为行 `row` 着色，结果写入 `tokens`，语言服务器的语义标记经 `merged_tokens` 合并进来。
    ///
    /// `head` 是行首最多 `MAX_LINE_CHARS` 个字符，`long` 表示超长行，`first_col` 是 `row.chars` 在
    /// 行中的起始列。
    fn color_line(
        &self,
        row: &Row<'_>,
        (head, long, first_col, windowed): (&[char], bool, usize, bool),
        lexical: &[Token],
        (tokens, merged_tokens): (&mut Vec<Token>, &mut Vec<Token>),
    ) {
        // 只为前 `MAX_LINE_CHARS` 个字符着色，其后按普通文本绘制。超长行不改变下一行的高亮状态，
        // 与高亮状态推算的规则相同（截断处可能位于字符串中间）；不换行时只需着色到编辑区右边缘。
        let mut colored = if windowed && self.doc.delimiter().is_none() {
            MAX_LINE_CHARS
        } else {
            head.len()
        };
        if long && row.breaks.rows() == 1 {
            let shown = ((self.text_rect.right() - self.origin_x) / self.cell)
                .ceil()
                .max(0.0);
            colored = colored.min(shown as usize + 1);
        }
        if first_col < colored {
            tokens.clear();
            if let Some(separator) = self.doc.delimiter() {
                let open = self.doc.open_field(row.line);
                winc_syntax::columns::column_tokens(&head[..colored], separator, open, tokens);
            } else {
                tokens.extend_from_slice(lexical);
            }
            // 词法单元的位置相对行首，换算为相对 `chars` 的开头。
            if first_col > 0 {
                tokens.retain_mut(|token| {
                    token.start = token.start.saturating_sub(first_col);
                    token.end = token.end.saturating_sub(first_col);
                    token.end > 0
                });
            }
        } else {
            tokens.clear();
        }
        if self.doc.lsp_attached() {
            self.app.lsp_highlight_line(
                self.doc,
                row.line,
                first_col,
                row.chars.len(),
                tokens,
                merged_tokens,
            );
        }
        let shown = (first_col, row.chars.len());
        (self.app).plugin_highlight_line(self.doc, row.line, shown, tokens, merged_tokens);
    }

    /// 绘制缩进参考线和括号对引导线。
    ///
    /// 同一列上两者都要画时只画括号对引导线。空行的缩进参考线沿用上一行的缩进 `guide_indent`。
    fn draw_guides(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        guide_indent: &mut usize,
        (vertical, horizontal): (&mut Vec<VerticalGuide>, &mut Vec<HorizontalGuide>),
    ) {
        let breaks = &row.breaks;
        if !text::is_blank(row.head) {
            *guide_indent = text::indent_cells(row.head, self.tab_width);
        }
        vertical.clear();
        horizontal.clear();
        self.bracket_guides(row, vertical, horizontal);

        let indent_mode = self.app.indent_guides();
        if indent_mode != winc_config::BracketGuides::Off {
            for level in (0..*guide_indent).step_by(self.indent_unit.max(1)) {
                if vertical.iter().any(|guide| guide.cells as usize == level) {
                    continue;
                }
                let active = self
                    .active_guide
                    .as_ref()
                    .is_some_and(|(at, lines)| *at == level && lines.contains(&row.line));
                if indent_mode == winc_config::BracketGuides::Active && !active {
                    continue;
                }
                let x = (self.origin_x + level as f32 * self.cell).round();
                // 折成多段且后续各段与第一段缩进相同时，参考线绘制到最后一段；后续各段不缩进时
                // 只绘制在整行的第一段上。
                let spanned = match (level < breaks.indent / text::SUB, row.first_part) {
                    (true, _) => breaks.rows(),
                    (false, 0) => 1,
                    (false, _) => 0,
                };
                let height = self.lh * spanned as f32;
                let guide = Rect::new(x, row.y, 1.0, height);
                let p = &*self.app.palette;
                let color = if active {
                    p.indent_guide_active
                } else {
                    p.indent_guide
                };
                frame.rect_clipped(guide, 0.0, color, self.text_rect);
            }
        }

        // 括号对竖线穿过本行显示的各段，软换行的后续各段也延续竖线。
        for guide in vertical.iter() {
            let x = self.guide_x(guide.cells);
            for part in row.parts.clone() {
                let y = row.y + part as f32 * self.lh;
                let line = Rect::new(x, y, 1.0, self.lh);
                frame.rect_clipped(line, 0.0, guide.color, self.text_rect);
            }
        }
        for guide in horizontal.iter() {
            let rect = Rect::new(guide.x0, guide.y, (guide.x1 - guide.x0).max(1.0), 1.0);
            frame.rect_clipped(rect, 0.0, guide.color, self.text_rect);
        }
    }

    /// 收集本行的括号对引导线。
    ///
    /// 竖线按逻辑行定位，覆盖本行显示的各段；横线只在括号所在的那一段上，把竖线与括号连
    /// 起来。缩进（而非开括号）决定竖线所在的列，见 [`winc_syntax::Brackets::guide`]。
    fn bracket_guides(
        &self,
        row: &Row<'_>,
        vertical: &mut Vec<VerticalGuide>,
        horizontal: &mut Vec<HorizontalGuide>,
    ) {
        let vertical_mode = self.app.bracket_pair_guides();
        if vertical_mode == BracketGuides::Off {
            return;
        }
        let Some(brackets) = self.doc.brackets() else {
            return;
        };
        let horizontal_mode = self.app.bracket_pair_guides_horizontal();
        let include_inactive = vertical_mode == BracketGuides::All;
        // 光标所在的括号对总是显示；其余括号对只在「全部显示」时绘制。
        // `highlightActiveBracketPair` 只决定激活对的颜色：关掉后仍显示激活对，只是改用普通色。
        let shown = |is_active: bool| is_active || include_inactive;
        // 激活括号对的横线在「只显示激活对」时也画，其余括号对的横线只在「全部显示」时画。
        let horizontal_shown = |is_active: bool| {
            if is_active {
                horizontal_mode != BracketGuides::Off
            } else {
                horizontal_mode == BracketGuides::All
            }
        };
        let color = |level: u32, is_active: bool| self.bracket_guide_color(level, is_active);

        // 本行开始的括号对：单行括号对从开括号之后连到闭括号；多行括号对在开括号下方补横线。
        for open in brackets.opening_on(row.line) {
            let Some(guide) = brackets.guide(open) else {
                continue;
            };
            let is_active = self.active_pairs.contains(&open);
            if !shown(is_active) || !horizontal_shown(is_active) {
                continue;
            }
            if guide.single_line {
                // 只在开、闭括号落在同一段时画：软换行把它们分到两段时无从连接。
                let Some((open_part, x0)) = self.bracket_at(row, guide.open.col + 1) else {
                    continue;
                };
                let Some((close_part, x1)) = self.bracket_at(row, guide.close.col) else {
                    continue;
                };
                if open_part != close_part {
                    continue;
                }
                let y = row.y + open_part as f32 * self.lh + self.lh - 1.0;
                horizontal.push(HorizontalGuide {
                    x0: x0.min(x1),
                    x1: x0.max(x1),
                    y,
                    color: color(guide.level, is_active),
                });
                continue;
            }
            if guide.open_aligned() {
                continue;
            }
            let Some((part, x)) = self.bracket_at(row, guide.open.col) else {
                continue;
            };
            let guide_x = self.guide_x(guide.cells);
            let y = row.y + part as f32 * self.lh + self.lh - 1.0;
            horizontal.push(HorizontalGuide {
                x0: guide_x.min(x),
                x1: guide_x.max(x),
                y,
                color: color(guide.level, is_active),
            });
        }

        // 行首已打开的括号对：竖线、闭括号所在的横线。按从最内层到最外层的顺序处理，同一列
        // 上只画最内层的那条，除非它是激活括号对。
        let mut last = u32::MAX;
        for open in brackets.enclosing(row.line) {
            let Some(guide) = brackets.guide(open) else {
                continue;
            };
            let is_active = self.active_pairs.contains(&open);
            let color = color(guide.level, is_active);
            if guide.close.line == row.line
                && shown(is_active)
                && horizontal_shown(is_active)
                && !guide.close_aligned()
                && let Some((part, x, bottom)) = self.close_position(brackets, row, &guide)
            {
                let guide_x = self.guide_x(guide.cells);
                let y = row.y + part as f32 * self.lh;
                let y = if bottom { y + self.lh - 1.0 } else { y };
                horizontal.push(HorizontalGuide {
                    x0: guide_x.min(x),
                    x1: guide_x.max(x),
                    y,
                    color,
                });
                // 横线在行的下边时，竖线要向下延伸到这一行，才能接上横线。
                if bottom {
                    vertical.push(VerticalGuide {
                        cells: guide.cells,
                        color,
                    });
                }
            }
            if !guide.single_line && guide.open.line < row.line && row.line < guide.close.line {
                if guide.cells >= last && !is_active {
                    continue;
                }
                last = guide.cells;
                if shown(is_active) {
                    vertical.push(VerticalGuide {
                        cells: guide.cells,
                        color,
                    });
                }
            }
        }
    }

    /// 返回括号在行内的段号和横坐标；括号不在绘制范围内时为 `None`。
    fn bracket_at(&self, row: &Row<'_>, col: usize) -> Option<(usize, f32)> {
        let pos = row.origin + col;
        if pos < row.line_start || pos >= row.line_end {
            return None;
        }
        let (part, x) = self.place(row, pos);
        row.parts.contains(&part).then_some((part, x))
    }

    /// 返回闭括号的段号、横坐标，以及横线是否画在行的下边。
    ///
    /// 闭括号前面还有其他非空白字符时，横线画在行的下边，并补一段竖线；闭括号是行首第一个
    /// 非空白字符时画在行的上边，与上方的竖线相连。
    fn close_position(
        &self,
        brackets: &winc_syntax::Brackets,
        row: &Row<'_>,
        guide: &winc_syntax::Guide,
    ) -> Option<(usize, f32, bool)> {
        let (part, x) = self.bracket_at(row, guide.close.col)?;
        let bottom = brackets
            .indent(row.line)
            .is_some_and(|indent| guide.close_cells > indent);
        Some((part, x, bottom))
    }

    /// 返回括号对引导线的颜色：按嵌套层级复用彩虹括号的 6 色循环。
    ///
    /// 引导线与彩虹括号共用主题已有的语法色，不单独定义颜色。不透明度取自调参：普通色低于文字、
    /// 高于缩进参考线（`indent_guide`），激活色接近文字。
    fn bracket_guide_color(&self, level: u32, active: bool) -> Color {
        let p = &*self.app.palette;
        let base = bracket_level_color(p, level);
        if active && self.app.highlight_active_bracket_pair() {
            base.alpha(0.9)
        } else {
            base.alpha(if p.dark { 0.4 } else { 0.45 })
        }
    }

    /// 返回显示列 `cells` 处的横坐标。
    ///
    /// 长行只显示可见的列时以行内窗口的起点计算，避免由数千万像素之外的行首算起的精度损失。
    fn guide_x(&self, cells: u32) -> f32 {
        (self.origin_x + cells as f32 * self.cell).round()
    }

    /// 绘制查找结果、光标所在词或重命名符号的其他出现和配对的括号。
    fn draw_marks(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        let (app, p, lh, text_rect) = (self.app, &*self.app.palette, self.lh, self.text_rect);
        let (line_start, line_end) = (row.line_start, row.line_end);
        let shown = row.shown_cols();
        if app.snippet.is_some() {
            for range in app.snippet_highlights(self.doc.id) {
                if range.end < line_start || range.start > line_end {
                    continue;
                }
                self.spans(
                    row,
                    range.start.max(line_start),
                    range.end.min(line_end),
                    &mut |top, x0, x1| {
                        let rect = Rect::new(x0, top + 1.0, (x1 - x0).max(2.0), lh - 2.0);
                        frame.rect_clipped(rect, 3.0, p.search_match, text_rect);
                    },
                );
            }
        }
        if self.show_matches {
            let current = app.bars.search.current_match();

            // 只取可见列内的结果；可见段延伸到行尾时取到行尾，包括截断后未显示的部分。
            let to = if shown.end == row.chars.len() {
                line_end
            } else {
                line_start + shown.end
            };
            for &(start, end) in app.bars.search.matches_in(line_start + shown.start, to) {
                if start == end && start > line_start + shown.end {
                    continue;
                }
                let current = current == Some((start, end));
                self.spans(
                    row,
                    start.max(line_start),
                    end.min(line_end),
                    &mut |top, x0, x1| {
                        let rect = Rect::new(x0, top + 1.0, (x1 - x0).max(2.0), lh - 2.0);
                        draw_match(frame, p, rect, 3.0, current, text_rect);
                    },
                );
            }
        }

        if let Some(occurrences) = &self.occurrences {
            // 前后各多检查 `OCCURRENCE_MARGIN` 个字符，使跨越屏幕边缘的词按完整的词判断。
            let from = shown.start.saturating_sub(OCCURRENCE_MARGIN);
            let to = (shown.end + OCCURRENCE_MARGIN).min(row.chars.len());
            for (start, end) in occurrences.find(&row.chars[from..to]) {
                let (start, end) = (from + start, from + end);
                if end < shown.start || start > shown.end {
                    continue;
                }
                let (start, end) = (line_start + start, line_start + end);
                if occurrences.skip == Some((start, end)) {
                    continue;
                }
                self.spans(row, start, end, &mut |top, x0, x1| {
                    let rect = Rect::new(x0, top + 1.0, x1 - x0, lh - 2.0);
                    frame.rect_clipped(rect, 3.0, p.occurrence, text_rect);
                });
            }
        }

        // 就地重命名的符号：正在编辑的一处描出选区颜色的细边，其余各处与选中文字的其他出现使用
        // 相同的底色。名称删空时细边保留 2 逻辑像素的宽度，仍能看出编辑的位置。
        if let Some(marks) = self.renamed {
            let ranges = &marks.ranges;
            let from = ranges.partition_point(|range| range.end < line_start);
            for (i, range) in ranges.iter().enumerate().skip(from) {
                if range.start > line_end {
                    break;
                }
                let (start, end) = (range.start.max(line_start), range.end.min(line_end));
                let primary = i == marks.primary;
                self.spans(row, start, end, &mut |top, x0, x1| {
                    let rect = Rect::new(x0, top + 1.0, (x1 - x0).max(2.0), lh - 2.0);
                    if primary {
                        let edge = rect.inset(0.5, 0.5);
                        let shape = Stroke::rounded_rect(edge, 2.5);
                        frame.stroke(&shape, 1.0, p.selection, text_rect);
                    } else if x1 > x0 {
                        frame.rect_clipped(rect, 3.0, p.occurrence, text_rect);
                    }
                });
            }
        }

        // 固定颜色放在光标词的临时底色上方，按下快捷键时不必先移走光标。
        for (a, b, color) in marked_occurrences(app, row.chars, shown) {
            self.spans(row, line_start + a, line_start + b, &mut |top, x0, x1| {
                let rect = Rect::new(x0, top + 1.0, x1 - x0, lh - 2.0);
                frame.rect_clipped(rect, 3.0, color, text_rect);
            });
        }

        for pos in self
            .brace
            .into_iter()
            .flat_map(|(a, b)| [a, b])
            .filter(|p| (line_start..line_end).contains(p))
        {
            let (part, x) = self.place(row, pos);
            let width = self.char_width(row, part, pos - line_start);
            let rect = Rect::new(x, row.y + part as f32 * lh + 1.0, width, lh - 2.0);
            frame.rect_clipped(rect, 3.0, p.match_brace, text_rect);
        }
    }

    /// 绘制可见段并返回最后一段的末尾定点位置。
    fn draw_content_units(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        style: LineStyle<'_>,
    ) -> usize {
        if let Some((positions, fields, separator)) = row.aligned {
            return draw_columns(
                self.app,
                frame,
                (row.chars, positions, fields, separator),
                row.x0,
                row.baseline,
                self.text_rect,
            ) * text::SUB;
        }
        let mut end = 0;
        for part in row.parts.clone() {
            let range = row.breaks.range(part, row.chars.len());
            let layout = self.row_x(row, part);
            let baseline = row.baseline + part as f32 * self.lh;
            draw_glyph_run(
                self.app,
                frame,
                (row.chars, range),
                style,
                (row.x0, baseline),
                (layout, row.gaps),
                self.text_rect,
            );
            end = layout.end();
        }
        end + row.gaps.at(row.chars.len()) * text::SUB
    }

    /// 在行内绘制幽灵文本：首行从锚点列（跳过该列已有的内联提示与色块）开始，续行作为虚拟行绘制在
    /// 锚点行下方。
    fn draw_ghost(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        (col, inlay, ghost): (usize, usize, &winc_editor::GhostText),
    ) {
        let (app, p, clip) = (self.app, &*self.app.palette, self.text_rect);
        let font = Font::mono(app.fonts.code);
        let color = p.text_muted;
        let real_rows = self
            .doc
            .rows_of(row.line)
            .saturating_sub(ghost.extra_rows());
        let (part, x) = self.place(row, row.line_start + col);
        let x = x + inlay as f32 * self.cell;
        let spaced = |line: &str| {
            line.chars().fold(String::new(), |mut out, c| {
                match c {
                    '\t' => {
                        let cells = text::text_cells(out.chars(), 0, self.tab_width);
                        let width = text::char_cells('\t', cells, self.tab_width);
                        out.extend(std::iter::repeat_n(' ', width));
                    }
                    c => out.push(c),
                }
                out
            })
        };
        let mut lines = ghost.lines();
        if let Some(first) = lines.next() {
            let baseline = row.baseline + part as f32 * self.lh;
            frame.text(font, (x, baseline), &spaced(first), color, clip);
        }
        let y0 = row.y + real_rows as f32 * self.lh;
        for (i, line) in lines.enumerate() {
            let y = y0 + i as f32 * self.lh;
            if y > clip.bottom() {
                break;
            }
            if y + self.lh < clip.y {
                continue;
            }
            let baseline = row.baseline + (real_rows + i) as f32 * self.lh;
            frame.text(font, (row.x0, baseline), &spaced(line), color, clip);
        }
    }

    /// 在内联提示的虚拟宽度内绘制本行的提示：浅底圆角小块，文字小一号、淡色，悬停时加深；记录
    /// 各提示每一部分文字的命中范围。同一位置的多条提示依次排开。
    fn draw_inlays(&self, frame: &mut Frame<'_>, row: &Row<'_>, hits: &mut Vec<InlayHit>) {
        let (app, p, clip) = (self.app, &*self.app.palette, self.text_rect);
        let font = Font::mono(app.fonts.code * INLAY_SCALE);
        let mut next: Option<(usize, f32)> = None;
        let inlays = self.doc.inlays(row.line..row.line + 1);
        for (nth, (inlay, (_, col))) in inlays.enumerate() {
            if col > row.chars.len() {
                continue;
            }
            let (part, x) = self.place(row, row.line_start + col);
            let x = match next {
                Some((at, after)) if at == col => after,
                _ => x,
            };
            let width = inlay.cells as f32 * self.cell;
            next = Some((col, x + width));
            let hint = &inlay.hint;
            let left = if hint.padding_left { self.cell } else { 0.0 };
            let right = if hint.padding_right { self.cell } else { 0.0 };
            let y = row.y + part as f32 * self.lh;
            let chip = Rect::new(
                x + left,
                y + INLAY_INSET,
                width - left - right,
                self.lh - 2.0 * INLAY_INSET,
            );
            if chip.right() < clip.x || chip.x > clip.right() || chip.w <= 0.0 {
                continue;
            }
            let hovered = matches!(app.pointer.hover, Hover::Inlay(spot)
                if spot.doc == self.doc.id && spot.line == row.line && spot.nth == nth);
            frame.rect_clipped(chip, 4.0, p.selected_inactive, clip);
            if hovered {
                frame.rect_clipped(chip, 4.0, p.hover, clip);
            }
            let color = if hovered { p.text } else { p.text_muted };
            // 缩小后的等宽字体每列宽为单元格的 `INLAY_SCALE` 倍：按标签的显示列居中，每帧不拼接
            // 文字，也不测量。
            let pads = usize::from(hint.padding_left) + usize::from(hint.padding_right);
            let measured = (inlay.cells - pads) as f32 * self.cell * INLAY_SCALE;
            let mut at = chip.x + ((chip.w - measured) / 2.0).max(0.0);
            let baseline = row.baseline + part as f32 * self.lh;
            for (index, label) in hint.label.iter().enumerate() {
                let end = frame.text(font, (at, baseline), &label.value, color, clip);
                let rect = match hint.label.len() {
                    1 => chip,
                    _ => Rect::new(at, chip.y, end - at, chip.h),
                };
                let spot = InlaySpot {
                    doc: self.doc.id,
                    line: row.line,
                    nth,
                    part: index,
                };
                let rect = rect.intersect(clip);
                hits.push(InlayHit { rect, spot });
                at = end;
            }
        }
    }

    /// 在颜色色块的虚拟宽度内绘制本行的色块：与其后的字面量相邻，居中于两列之内，带一圈细边，
    /// 浅色和透明的颜色在任何底色上都能分辨。
    fn draw_swatches(&self, frame: &mut Frame<'_>, row: &Row<'_>, gaps: text::Gaps<'_>) {
        let (p, clip, cell) = (&*self.app.palette, self.text_rect, self.cell);
        let room = SWATCH_CELLS as f32 * cell;
        let side = (self.lh * SWATCH_SCALE).min(room - 4.0).round().max(4.0);
        let gap = 4.0f32.min((room - side).max(2.0));
        for (col, [r, g, b, a]) in self.doc.swatches_on(row.line) {
            if col > row.chars.len() {
                continue;
            }
            let (part, x) = self.place(row, row.line_start + col);
            // 色块占用虚拟宽度的最后两列，与字面量之间保留清晰间距，垂直对齐字形视觉中线。
            let end = x + gaps.at(col) as f32 * cell;
            let base = row.baseline + part as f32 * self.lh;
            let y = (base - self.app.fonts.code * 0.36 - side / 2.0).round();
            let rect = Rect::new((end - side - gap).round(), y, side, side);
            if rect.right() < clip.x || rect.x > clip.right() {
                continue;
            }
            let rgb = u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b);
            let color = Color::hex(rgb).alpha(f32::from(a) / 255.0);
            frame.rect_clipped(rect, 2.5, p.text_muted.alpha(0.65), clip);
            let inner = Rect::new(rect.x + 1.0, rect.y + 1.0, side - 2.0, side - 2.0);
            frame.rect_clipped(inner, 1.5, p.editor_bg, clip);
            frame.rect_clipped(inner, 1.5, color, clip);
            if self.app.frame.incremental.partial {
                continue;
            }
            self.app.overlays.swatch_hits.borrow_mut().push(
                crate::app::editor::color_picker::SwatchHit {
                    doc: self.doc.id,
                    line: row.line,
                    col,
                    rect: rect.intersect(clip),
                },
            );
        }
    }

    /// 按设置（`renderWhitespace`）绘制本行的空格和制表符。
    ///
    /// 按列对齐的表格里空白的位置不代表文件内容，不绘制。
    fn draw_whitespace(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        let mode = self.app.config.render_whitespace.unwrap_or_default();
        if mode == RenderWhitespace::None || row.aligned.is_some() {
            return;
        }
        let line_end = row.line_start + row.chars.len();
        // 多光标时选区可能很多，先筛选出与本行相交的选区。
        let selected: Vec<(usize, usize)> = std::iter::once(&self.selection)
            .chain(self.extra)
            .filter(|s| !s.is_empty() && s.from() < line_end && s.to() > row.line_start)
            .map(|s| (s.from(), s.to()))
            .collect();
        if mode == RenderWhitespace::Selection && selected.is_empty() {
            return;
        }
        let boundary = match mode {
            RenderWhitespace::Leading if row.line_start != row.origin => {
                self.leading_in_window(row)
            }
            RenderWhitespace::Trailing if !row.ends => row.chars.len(),
            _ => whitespace_boundary(mode, row.chars),
        };
        let text = self.doc.text();
        let before = (row.line_start > row.origin).then(|| row.line_start - 1);
        let after = (!row.ends || row.truncated).then_some(line_end);
        let outside = [before, after].map(|pos| pos.and_then(|pos| text.char_at(pos)));
        // 断成多段时只处理可见段：按整行断开的长行可达数 MB。
        let shown = row.shown_cols();
        for (col, &c) in row
            .chars
            .iter()
            .enumerate()
            .take(shown.end)
            .skip(shown.start)
        {
            if !matches!(c, ' ' | '\t') {
                continue;
            }
            let pos = row.line_start + col;
            let in_selection = || selected.iter().any(|&(from, to)| (from..to).contains(&pos));
            if !whitespace_shown(mode, row.chars, col, boundary, outside, in_selection) {
                continue;
            }
            let (part, x) = self.place(row, pos);
            // 字符绘制在其前的内联提示之后。
            let x = x + row.gaps.at(col) as f32 * self.cell;
            if x > self.text_rect.right() && row.breaks.rows() == 1 {
                break;
            }
            let width = self.char_width(row, part, col);
            let y = row.y + part as f32 * self.lh;
            draw_whitespace_mark(self.app, frame, c, (x, y), width, self.text_rect);
        }
    }

    /// 返回窗口内行首空白的长度，先确认窗口之前的字符都属于缩进。
    fn leading_in_window(&self, row: &Row<'_>) -> usize {
        let leading = whitespace_boundary(RenderWhitespace::Leading, row.chars);
        let prefix = row.line_start - row.origin;
        let head = row.head.slice(..prefix.min(row.head.len_chars()));
        if leading == 0 || text::leading_whitespace(head) < head.len_chars() {
            return 0;
        }

        // 行首缓存很短时分段检查其余前缀，避免把超长行整条读入内存。
        let start = row.origin + head.len_chars();
        let text = self.doc.text();
        let blank = (start..row.line_start).step_by(MAX_LINE_CHARS).all(|from| {
            let to = (from + MAX_LINE_CHARS).min(row.line_start);
            text.substring(from, to)
                .bytes()
                .all(|c| matches!(c, b' ' | b'\t'))
        });
        if blank { leading } else { 0 }
    }

    /// 按 `editor.renderLineEndings` 在行尾绘制本行的换行符：↓ 为 LF，↵ 为 CRLF，← 为 CR。
    ///
    /// 最后一行没有换行符；截断、折叠的行和按列对齐的表格中行尾另有内容，不绘制。
    fn draw_line_ending(&self, frame: &mut Frame<'_>, row: &Row<'_>) {
        let shown = self.app.config.render_line_endings == Some(true);
        if !shown || !row.ends || row.truncated || row.collapsed || row.aligned.is_some() {
            return;
        }
        let text = self.doc.text();
        let end = text.line_span(row.line).end;
        let mark = match text.substring(row.line_end, end).as_str() {
            "\r\n" => "↵",
            "\n" => "↓",
            "\r" => "←",
            _ => return,
        };
        let (part, x) = self.place(row, row.line_end);
        // 换行符绘制在行尾的内联提示之后。
        let x = x + row.gaps.at(row.chars.len()) as f32 * self.cell;
        let baseline = row.baseline + part as f32 * self.lh;
        let color = self.app.palette.indent_guide_active;
        let size = self.app.fonts.code;
        frame.text(Font::mono(size), (x, baseline), mark, color, self.text_rect);
    }

    /// 在最后一段之后绘制截断说明和「显示整行」，以及折叠行的小块；两者的点击区域分别记录到
    /// `long_hits`、`folded_hits`。
    ///
    /// `units` 是最后一段的末尾定点位置，`message_end` 是行内诊断说明和插件标注的右端，没有写时为
    /// `None`。
    fn draw_tail(
        &self,
        frame: &mut Frame<'_>,
        (row, units, message_end): (&Row<'_>, usize, Option<f32>),
        (folded_hits, long_hits, inline_blame_hit): (
            &mut LineHits,
            &mut LineHits,
            &mut Option<(Rect, usize)>,
        ),
    ) {
        let (app, p, text_rect) = (self.app, &*self.app.palette, self.text_rect);
        let origin_x = row.x0;
        // 最后一段的 y 坐标和基线。
        let tail_y = row.y + (row.breaks.rows() - 1) as f32 * self.lh;
        let tail_baseline = row.baseline + (row.breaks.rows() - 1) as f32 * self.lh;

        if row.truncated {
            let x = app.metrics.text_x(origin_x).x(units) + 4.0;
            let size = app.fonts.ui_small;
            let note = t!("editor-line-truncated", count = MAX_LINE_CHARS);
            let x = frame.text(
                Font::ui(size),
                (x, tail_baseline),
                &note,
                p.text_dim,
                text_rect,
            );
            // 按列对齐的表格不支持显示整行。
            if self.columns.is_none() {
                let hovered = app.pointer.hover == Hover::LongLine(row.line);
                let color = if hovered { p.text } else { p.accent };
                let show = t!("editor-line-show-whole");
                let (from, clip) = (x + 8.0, text_rect);
                let to = frame.text(Font::ui(size), (from, tail_baseline), show, color, clip);
                let hit = Rect::new(from, tail_y, to - from, self.lh).intersect(clip);
                long_hits.push((hit, row.line));
            }
        }

        // 当前行追溯：行尾（有行内诊断的说明时为说明之后）隔开四个字符宽，用小号淡色字写最后修改
        // 这一行的提交，不伸到滚动条下面。放不下时截短并以「…」结尾，行尾不在可视区内或余下不足
        // `INLINE_BLAME_MIN` 时不写。截断、折叠的行行尾另有内容，不写。
        if let Some((line, text)) = &self.line_blame
            && *line == row.line
            && row.ends
            && !row.truncated
            && !row.collapsed
        {
            let x = app.metrics.text_x(origin_x).x(units + 4 * text::SUB);
            let x = message_end.map_or(x, |end| x.max(end + 4.0 * self.cell));
            let clip = Rect::new(
                text_rect.x,
                text_rect.y,
                (self.tail_right() - text_rect.x).max(0.0),
                text_rect.h,
            );
            if let Some(hit) =
                draw_inline_blame_tail(app, frame, clip, (x, tail_y), tail_baseline, row.line, text)
            {
                *inline_blame_hit = Some(hit);
            }
        }

        // 折叠行之后绘制一个含三个点的圆角小块，点击后展开。
        if row.collapsed && row.ends {
            let x = app.metrics.text_x(origin_x).x(units + text::SUB);
            let chip = Rect::new(x, tail_y + 3.0, 22.0, app.fonts.line_height - 6.0);
            frame.rect_clipped(chip, 4.0, p.selected_inactive, text_rect);
            if app.pointer.hover == Hover::Folded(row.line) {
                frame.rect_clipped(chip, 4.0, p.hover, text_rect);
            }
            let cy = (chip.y + chip.h / 2.0 - 1.0).round();
            for i in 0..3 {
                let dot = Rect::new(chip.x + 6.0 + i as f32 * 4.0, cy, 2.0, 2.0);
                frame.rect_clipped(dot, 1.0, p.text_muted, text_rect);
            }
            folded_hits.push((chip.intersect(text_rect), row.line));
        }
    }

    /// 编辑区有焦点时绘制本行的光标；主光标的位置记录到 `ImeState::cursor`。
    ///
    /// 播放移动动画时主光标不在这里画，而是把目标位置记入 `caret_motion`，由绘制文本区的
    /// 代码在所有行画完之后按动画位置绘制。
    fn draw_carets(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        ime_cursor: &mut Option<Rect>,
        caret: &mut CaretDraw,
    ) {
        let (app, lh, text_rect) = (self.app, self.lh, self.text_rect);
        // 超出 `chars` 末尾的光标绘制在末尾；所在段不在 `chars` 内时不绘制。
        let end = row.line_start + row.chars.len();
        let caret_pos = |col: usize| {
            let pos = row.origin + col;
            let pos = if row.ends { pos.min(end) } else { pos };
            (pos >= row.line_start && (pos < end || row.ends)).then_some(pos)
        };
        // 空心的块状光标在编辑区没有焦点时仍然绘制。
        let shown = self.focused || self.vim_caret == Some(CaretShape::Hollow);
        if let Some(shape) = self.vim_caret
            && let Some(pos) = caret_pos(self.caret_col).filter(|_| row.line == self.caret_line)
            && shown
        {
            *caret = CaretDraw::Static;
            self.draw_shaped_caret(frame, row, pos, shape);
            return;
        }
        // 方块与下划线光标不播放移动动画；组字时改画竖线光标，标出输入法的光标位置。
        let styled = (self.styled_caret).filter(|_| self.app.preedit_at(Focus::Editor).is_empty());
        if let Some(pos) =
            caret_pos(self.caret_col).filter(|_| row.line == self.caret_line && self.focused)
        {
            let (part, x) = self.place(row, pos);
            let shift = part as f32 * lh;
            let target = caret_rect(x, row.y + shift, lh);
            if let Some(shape) = styled {
                *caret = CaretDraw::Static;
                *ime_cursor = Some(target);
                self.draw_shaped_caret(frame, row, pos, shape);
            } else if self.caret_animates() {
                // 滑动中的光标可能位于其他行上，行都画完之后再画，不会被后面绘制的行遮住。
                *caret = CaretDraw::Sliding(CaretTarget::new(
                    self.doc.id,
                    pos,
                    target,
                    self.app.caret_scrolls(),
                ));
                *ime_cursor = Some(target);
            } else {
                *caret = CaretDraw::Static;
                let (x, layout) = match &row.preedit {
                    Some((cells, layout)) => (x + *cells as f32 * self.cell, Some(layout)),
                    None => (x, None),
                };
                *ime_cursor = Some(draw_caret(
                    app,
                    frame,
                    x,
                    layout,
                    row.y + shift,
                    row.baseline + shift,
                    text_rect,
                ));
            }
        }
        // 拖动文字时将放下的位置：一直显示，不随光标闪烁。
        if let Some((_, col)) = self.text_drop.filter(|&(line, _)| line == row.line)
            && let Some(pos) = caret_pos(col)
        {
            let (part, x) = self.place(row, pos);
            let bar = caret_rect(x, row.y + part as f32 * lh, lh);
            frame.rect_clipped(bar, 1.0, app.palette.caret, text_rect);
        }
        // 其余光标与主光标同步闪烁；输入法组字只显示在主光标处。
        if self.focused {
            let carets = self.extra_carets.iter().filter(|c| c.0 == row.line);
            for pos in carets.filter_map(|&(_, col)| caret_pos(col)) {
                if let Some(shape) = self.styled_caret {
                    self.draw_shaped_caret(frame, row, pos, shape);
                    continue;
                }
                let (part, x) = self.place(row, pos);
                caret_bar(app, frame, x, row.y + part as f32 * lh, text_rect);
            }
        }
    }

    /// 主光标是否播放移动动画。
    ///
    /// 开关打开、界面没有关闭动态效果时播放。有选区（拖动选择、Shift 单击、双击选词、行号栏
    /// 选行）、有多个光标、输入法正在组字或正在播放折叠动画时不播放，直接画在目标处。多个
    /// 光标一起移动时全部直接到位：只让主光标滑动会让其余光标显得不同步。单击留下的是点选区，
    /// 按下期间也会播放。
    fn caret_animates(&self) -> bool {
        self.focused
            && self.app.smooth_caret() != SmoothCaret::Off
            && self.app.animations_on()
            // 有选区时（拖动、Shift 单击、双击选词、行号栏选行）光标跟随指针；单击留下
            // 点选区，仍从旧位置滑过去。
            && self.doc.selection.is_empty()
            && self.doc.extra_selections().is_empty()
            && self.motion.is_none()
            && self.app.preedit_at(Focus::Editor).is_empty()
    }
}

impl Screen<'_> {
    /// 绘制 Vim 模式或 `editor.cursorStyle` 设定的光标：覆盖位置 `pos` 上字符的块、字符下方的
    /// 横线，或空心的块。
    ///
    /// 块覆盖当前字符，行尾与空行占一格。实心块上的字符用背景色重画。
    /// 实心块与横线随光标闪烁，空心块不闪烁。
    fn draw_shaped_caret(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        pos: usize,
        shape: CaretShape,
    ) {
        let (app, lh, clip) = (self.app, self.lh, self.text_rect);
        let (part, x) = self.place(row, pos);
        let y = row.y + part as f32 * lh;
        let col = pos - row.line_start;
        let x = x + row.gaps.at(col) as f32 * self.cell;
        let width = self.char_width(row, part, col);
        let baseline = row.baseline + part as f32 * lh;
        let under = Some((row.chars, pos - row.line_start));
        draw_modal_caret(app, frame, (x, y, width), under, baseline, shape, clip);
    }
}

/// 返回光标所在代码块的缩进参考线（所在的格与行范围），用于加深绘制以标示嵌套层级。
///
/// 光标位于块的开头一行（下一个非空行缩进更深，如 `if x {`）时取块内一层，否则取光标行
/// 所在的层；从光标向上、向下扩展，空行和缩进更深的行均属于该块。只在 `visible` 内查找：
/// 光标不在屏幕上时返回 `None`，块很长时只计算到屏幕边缘。
pub(in crate::view::editor) fn active_guide(
    text: &impl Lines,
    caret_line: usize,
    visible: &Range<usize>,
    tab_width: usize,
    unit: usize,
) -> Option<(usize, Range<usize>)> {
    if !visible.contains(&caret_line) || unit == 0 {
        return None;
    }
    let indent = |line: usize| {
        let content = text.line_prefix(line, MAX_LINE_BYTES);
        let slice = content.slice();
        (!text::is_blank(slice)).then(|| text::indent_cells(slice, tab_width))
    };
    // 空行按其下方第一个非空行计算缩进，与参考线在空行上连续绘制的规则一致。
    let own = (caret_line..visible.end).find_map(indent)?;
    let next = (caret_line + 1..visible.end).find_map(indent);
    let (level, first) = match next {
        Some(next) if next > own && indent(caret_line).is_some() => {
            (own / unit * unit, caret_line + 1)
        }
        _ if own == 0 => return None,
        _ => ((own - 1) / unit * unit, caret_line),
    };
    let inside = |line: usize| indent(line).is_none_or(|i| i > level);
    let start = (visible.start..first)
        .rev()
        .take_while(|&l| inside(l))
        .last()
        .unwrap_or(first);
    let end = (first..visible.end).take_while(|&l| inside(l)).last()? + 1;
    // 块尾的空行不属于该块：参考线只绘制到最后一个非空行。
    let end = (start..end).rev().find(|&l| indent(l).is_some())? + 1;
    Some((level, start..end))
}

impl Screen<'_> {
    /// 只查询本行的诊断，沿当前断行和显示列绘制波浪下划线，在行号栏绘制最严重一条的问题圆点，并
    /// 记录两者的命中区域。返回起点在本行、最严重的一条错误或警告，供行尾的说明使用。
    ///
    /// 范围为空的诊断至少绘制一笔波浪线（[`CURLY_STEP`]）。标为弃用的范围加删除线（见
    /// [`Self::draw_strike`]）；标为未使用或弃用、级别低于警告的诊断不绘制波浪线（未使用的文字由
    /// [`Self::faded_columns`] 变淡）。隐藏行号、本行有书签或插件图标时不绘制圆点。`tokens` 为
    /// 本行的词法标记（相对 `row.chars`）。
    fn draw_diagnostics(
        &self,
        frame: &mut Frame<'_>,
        (row, tokens): (&Row<'_>, &[Token]),
        hits: &mut Vec<DiagnosticHit>,
    ) -> Option<Worst<'_>> {
        let p = &*self.app.palette;
        let (doc, line) = (self.doc.id, row.line);
        let mut gutter: Option<(u8, Color, usize)> = None;
        let mut inline: Option<(u8, usize, &winc_lsp::Diagnostic)> = None;
        let mut count = 0;
        let diagnostics = self.doc.diagnostics(line..line + 1).enumerate();
        for (nth, (range, diagnostic)) in diagnostics {
            let priority = severity_rank(diagnostic.severity);
            let color = severity_color(p, diagnostic.severity);
            if gutter.is_none_or(|(old, ..)| priority > old) {
                gutter = Some((priority, color, nth));
            }
            // 行尾只写起点在本行的错误和警告（未标明级别的按警告）。
            if priority >= severity_rank(None) && range.start >= row.line_start {
                count += 1;
                if inline.is_none_or(|(old, ..)| priority > old) {
                    inline = Some((priority, nth, diagnostic));
                }
            }
            let start = range.start.max(row.line_start);
            let end = range.end.min(row.line_end);
            if start > end {
                continue;
            }
            let tags = diagnostic.tags;
            let severe = !matches!(
                diagnostic.severity,
                Some(Severity::Information | Severity::Hint)
            );
            let curly = severe || !(tags.unnecessary || tags.deprecated);
            if tags.deprecated {
                self.draw_strike(frame, (row, tokens), start..end);
            }
            self.spans(row, start, end, &mut |y, a, b| {
                let b = b.max(a + CURLY_STEP);
                let left = a.max(self.text_rect.x);
                let right = b.min(self.text_rect.right());
                if left >= right || y >= self.text_rect.bottom() || y + self.lh <= self.text_rect.y
                {
                    return;
                }
                if curly {
                    let line_y = underline_rect(a, b, y, self.lh).y;
                    draw_curly_underline(frame, (a, b), line_y, color, self.text_rect);
                }
                let top = y.max(self.text_rect.y);
                let bottom = (y + self.lh).min(self.text_rect.bottom());
                let rect = Rect::new(left, top, right - left, bottom - top);
                hits.push(DiagnosticHit {
                    rect,
                    doc,
                    line,
                    nth,
                    gutter: false,
                });
            });
        }
        // 灯泡占用同一位置，该行有可用操作时只显示灯泡，灯泡按圆点的颜色着色。插件图标同样
        // 占用该位置，问题仍由下划线标出。
        if let Some((_, color, nth)) = gutter
            && self.app.line_numbers_shown()
            && !self.marked(row.line)
            && self.lsp_action != Some(row.line)
            && self.note_icon(row).is_none()
        {
            let rect = self.draw_problem_dot(frame, row, color);
            hits.push(DiagnosticHit {
                rect,
                doc,
                line,
                nth,
                gutter: true,
            });
        }
        inline.map(|(_, nth, diagnostic)| Worst {
            nth,
            diagnostic,
            count,
        })
    }
}

impl Screen<'_> {
    /// 为本行的字符偏移 `range` 绘制删除线：线宽 [`TEXT_LINE_WIDTH`]，中线位于小写字母高度的
    /// 一半，上下对齐物理像素；左右与字符的步进宽度对齐，每段使用该段文字的词法颜色。
    fn draw_strike(
        &self,
        frame: &mut Frame<'_>,
        (row, tokens): (&Row<'_>, &[Token]),
        range: Range<usize>,
    ) {
        let p = &*self.app.palette;
        let scale = frame.scale();
        let middle = row.baseline - row.y - self.app.metrics.mono.x_height / 2.0;
        let base = row.line_start;
        let (first, last) = (range.start - base, range.end - base);
        let mut at = first;
        let mut run = |a: usize, b: usize, kind: TokenKind| {
            if a >= b {
                return;
            }
            let color = p.token(kind);
            self.spans(row, base + a, base + b, &mut |y, x0, x1| {
                let top = ((y + middle - TEXT_LINE_WIDTH / 2.0) * scale).round() / scale;
                let line = Rect::new(x0, top, x1 - x0, TEXT_LINE_WIDTH);
                frame.rect_clipped(line, 0.0, color, self.text_rect);
            });
        };
        for token in tokens.iter().filter(|t| t.end > first && t.start < last) {
            run(at, token.start.max(at), TokenKind::Text);
            at = at.max(token.start);
            run(at, token.end.min(last), token.kind);
            at = token.end.min(last).max(at);
        }
        run(at, last, TokenKind::Text);
    }

    /// 按起点合并未启用代码和标为未使用的诊断，将本行需淡化的列写入 `out`。
    ///
    /// 错误和警告本身不引起淡化。列相对 `row.chars`，超长行截断后未显示的部分不计入。
    fn faded_columns(&self, row: &Row<'_>, out: &mut Vec<Range<usize>>) {
        let len = row.chars.len();
        let mut add = |range: Range<usize>| {
            let start = range.start.saturating_sub(row.line_start).min(len);
            let end = range.end.saturating_sub(row.line_start).min(len);
            if start >= end {
                return;
            }
            match out.last_mut() {
                Some(last) if start <= last.end => last.end = last.end.max(end),
                _ => out.push(start..end),
            }
        };
        let mut inactive = self
            .doc
            .inactive_regions(row.line_start..row.line_start + len)
            .peekable();
        let line = row.line;
        for (range, diagnostic) in self.doc.lsp_diagnostics(line..line + 1) {
            if !diagnostic.tags.unnecessary
                || !matches!(
                    diagnostic.severity,
                    Some(Severity::Information | Severity::Hint)
                )
            {
                continue;
            }
            while let Some(region) = inactive.next_if(|region| region.start <= range.start) {
                add(region);
            }
            add(range);
        }
        inactive.for_each(add);
    }
}

/// 返回文档是否应启用彩虹括号着色：跳过正文类语言与分隔符表格，避免正文括号误着色。
pub(in crate::view::editor) fn supports_bracket_colorization(doc: &Document) -> bool {
    doc.delimiter().is_none() && !doc.highlighter.language().is_prose()
}

/// 收集第 `line` 行在 `[first_col, first_col + len)` 范围内的彩虹括号列（相对 `first_col`）与颜色。
pub(in crate::view::editor) fn collect_bracket_colors(
    doc: &Document,
    p: &Palette,
    line: usize,
    first_col: usize,
    len: usize,
    out: &mut Vec<(usize, Color)>,
) {
    let Some(brackets) = doc.brackets() else {
        return;
    };
    let end_col = first_col + len;
    for (col, level, matched) in brackets.line_brackets(line) {
        if col < first_col {
            continue;
        }
        if col >= end_col {
            break;
        }
        let color = if matched {
            bracket_level_color(p, level)
        } else {
            p.error
        };
        out.push((col - first_col, color));
    }
}

/// 返回嵌套深度 `level` 对应的括号颜色：在 6 种与错误色区分度高的主题色中循环取用，
/// 彩虹括号与括号对引导线共用。
fn bracket_level_color(p: &Palette, level: u32) -> Color {
    match level as usize % 6 {
        0 => p.warning,
        1 => p.syntax_number,
        2 => p.syntax_function,
        3 => p.syntax_builtin,
        4 => p.syntax_string,
        _ => p.syntax_property,
    }
}
