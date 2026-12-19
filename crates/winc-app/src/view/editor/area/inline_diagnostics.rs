//! 行内诊断（`editor.inlineDiagnostics`）：错误和警告起点所在的行铺一层最严重级别的浅色，行尾写出
//! 其中最严重一条的说明。信息和提示级的诊断不在行内显示；跨行的诊断只标在起始行。
//!
//! 诊断经 `Document::diagnostics` 读取，与下划线相同，不区分来源。浅色在当前行底色和选区之前绘制，
//! 位于两者和文字之下。说明写在行的最后一段之后，不计入行宽，不改变断行和横向滚动的范围。

use winc_lsp::Diagnostic;

use super::*;
use crate::app::hits::DiagnosticHit;

/// 整行浅色的不透明度（取自调参）：浅色和深色主题中都只是一层底色，不妨碍辨认文字、选区和当前行。
const TINT_ALPHA: f32 = 0.1;
/// 说明文字的不透明度（取自调参）：比代码淡，仍能看出级别的颜色。
const MESSAGE_ALPHA: f32 = 0.75;
/// 说明与行尾之间的距离（单元格）。
const MESSAGE_GAP: usize = 2;
/// 说明至少要有的宽度（单元格）：再窄时只能写下一两个字，不写。
const MESSAGE_MIN: f32 = 4.0;
/// 行尾的说明与右侧滚动条（显示缩略图时为缩略图）之间的距离（逻辑像素），同查找条、提示卡片。
const TAIL_GAP: f32 = 8.0;

/// 一行中起点在本行、最严重的一条错误或警告，级别相同时取起点在前的一条。
pub(super) struct Worst<'d> {
    /// 在 `Document::diagnostics` 给出的该行诊断中的序号（从 0 起）。
    pub(super) nth: usize,
    /// 诊断内容。
    pub(super) diagnostic: &'d Diagnostic,
    /// 起点在本行的错误和警告数。
    pub(super) count: usize,
}

impl Screen<'_> {
    /// 是否显示行内诊断（`editor.inlineDiagnostics`，默认为否）。
    fn inline_diagnostics(&self) -> bool {
        self.app.config.inline_diagnostics == Some(true)
    }

    /// 行尾的说明（行内诊断、当前行追溯）可以写到的右端。
    pub(super) fn tail_right(&self) -> f32 {
        let bar = if self.app.layout.minimap.w > 0.0 {
            0.0
        } else {
            SCROLLBAR_HIT
        };
        self.text_rect.right() - bar - TAIL_GAP
    }

    /// 为可见的、有错误或警告起点的行铺一层最严重级别的浅色，覆盖整个文字区宽度和该行的每一段。
    pub(super) fn draw_diagnostic_tints(&self, frame: &mut Frame<'_>) {
        if !self.inline_diagnostics() || !self.doc.has_diagnostics() {
            return;
        }
        let (p, text_rect, lh) = (&*self.app.palette, self.text_rect, f64::from(self.lh));
        for range in self.segments {
            let problems = self.doc.problems_starting(range.clone());
            let warnings = (problems.warnings.iter()).map(|&line| (line, p.warning));
            let errors = (problems.errors.iter()).map(|&line| (line, p.error));
            for (line, color) in warnings.chain(errors) {
                let top = self.line_y(line);
                let bottom = top + self.doc.rows_of(line) as f64 * lh;
                // 断成很多段的行可从屏幕之外很远处开始，先截到文字区附近再转为 `f32`。
                let top = top.max(f64::from(text_rect.y) - lh);
                let bottom = bottom.min(f64::from(text_rect.bottom()) + lh);
                if bottom <= top {
                    continue;
                }
                let h = (bottom - top) as f32;
                let band = Rect::new(text_rect.x, top as f32, text_rect.w, h);
                frame.rect_clipped(band, 0.0, color.alpha(color.a * TINT_ALPHA), text_rect);
            }
        }
    }

    /// 在行 `row` 的最后一段之后写出 `worst` 的说明（第一个非空行），该行另有诊断时其后注明其余
    /// 的条数，并把写出的范围作为该条诊断的命中区域记入 `hits`，返回写到的右端。
    ///
    /// 说明在内联提示和换行符之后，隔开 [`MESSAGE_GAP`] 个单元格。放不下时截短并以「…」结尾，余下
    /// 不足 [`MESSAGE_MIN`] 个单元格时不写。截断、折叠或只取了一部分的行，行尾另有内容或不在屏幕
    /// 上，不写。`units` 是最后一段的末尾定点位置。
    pub(super) fn draw_inline_diagnostic(
        &self,
        frame: &mut Frame<'_>,
        (row, units): (&Row<'_>, usize),
        worst: Worst<'_>,
        hits: &mut Vec<DiagnosticHit>,
    ) -> Option<f32> {
        if !self.inline_diagnostics() || !row.ends || row.truncated || row.collapsed {
            return None;
        }
        let (app, text_rect, cell) = (self.app, self.text_rect, self.cell);
        let message = (worst.diagnostic.message.lines())
            .map(str::trim)
            .find(|line| !line.is_empty())?;
        let ending = app.config.render_line_endings == Some(true)
            && row.aligned.is_none()
            && self.doc.text().line_span(row.line).end > row.line_end;
        let x = app
            .metrics
            .text_x(row.x0)
            .x(units + (usize::from(ending) + MESSAGE_GAP) * text::SUB);
        let right = self.tail_right();
        let tail = (row.breaks.rows() - 1) as f32 * self.lh;
        let (y, baseline) = (row.y + tail, row.baseline + tail);
        if x < text_rect.x
            || right - x < MESSAGE_MIN * cell
            || y >= text_rect.bottom()
            || y + self.lh <= text_rect.y
        {
            return None;
        }
        let size = app.fonts.ui_small;
        let font = Font::ui(size);
        let more = match worst.count {
            0 | 1 => String::new(),
            n => format!(" +{}", n - 1),
        };
        let more_w = frame.measure(font, &more);
        let shown = crate::view::truncate_end(frame, message, size, right - x - more_w);
        let color = severity_color(&app.palette, worst.diagnostic.severity);
        let color = color.alpha(color.a * MESSAGE_ALPHA);
        let clip = Rect::new(text_rect.x, text_rect.y, right - text_rect.x, text_rect.h);
        let end = frame.text(font, (x, baseline), &shown, color, clip);
        let end = frame.text(font, (end, baseline), &more, color, clip);
        let hit = Rect::new(x, y, (end - x).max(0.0), self.lh).intersect(clip);
        if hit.w > 0.0 && hit.h > 0.0 {
            hits.push(DiagnosticHit {
                rect: hit,
                doc: self.doc.id,
                line: row.line,
                nth: worst.nth,
                gutter: false,
            });
        }
        Some(end)
    }
}
