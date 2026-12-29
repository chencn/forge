//! 插件的标注：行尾的文字写在行内诊断的说明之后、当前行追溯之前，图标画在行号栏中书签的位置。
//! 两者都不计入行宽，不改变断行和横向滚动的范围。

use super::*;
use crate::app::plugins::code::{Note, ShownNote};

/// 文字与行尾之间、各段文字之间的距离（单元格）。
const GAP: usize = 2;
/// 文字至少要有的宽度（单元格），再窄时不写。
const MIN: f32 = 4.0;
/// 表示一行有多个图标的圆点的半径，以及圆点到图标中心的水平、竖直距离（逻辑像素）。
const MORE_RADIUS: f32 = 2.0;
const MORE_OFFSET: f32 = 5.0;

impl Screen<'_> {
    /// 标注 `note` 的颜色，鼠标指着时没有颜色的加深。
    fn note_color(&self, note: &Note, lit: bool) -> Color {
        match note.color {
            Some(color) => color.of(&self.app.palette),
            None if lit => self.app.palette.text,
            None => self.app.palette.text_muted,
        }
    }

    /// 行 `row` 的行号栏中绘制的插件标注，多个标注有图标时取第一个。隐藏行号时没有，书签、断点、
    /// 快速修复灯泡和 `.http` 请求的发送按钮占用同一位置时也没有。
    pub(super) fn note_icon(&self, row: &Row<'_>) -> Option<ShownNote<'_>> {
        let line = row.line;
        if !self.app.line_numbers_shown()
            || self.marked(line)
            || self.lsp_action == Some(line)
            || (self.http_requests.as_ref()).is_some_and(|lines| lines.binary_search(&line).is_ok())
        {
            return None;
        }
        self.notes.on(line).find(ShownNote::has_icon)
    }

    /// 在书签的位置绘制标注 `first` 的图标，这一行还有其他图标时在右下角加一个圆点。其中有标注
    /// 带提示或可以点击时，把所在的一格记入 `hits`。
    pub(super) fn draw_note_icon(
        &self,
        frame: &mut Frame<'_>,
        row: &Row<'_>,
        first: ShownNote<'_>,
        hits: &mut NoteHits,
    ) {
        let button = Rect::new(
            self.gutter.x + self.blame_w,
            row.gutter_y,
            GUTTER_PADDING,
            self.lh,
        );
        let icons = || self.notes.on(row.line).filter(ShownNote::has_icon);
        let responds = icons().any(|shown| shown.note.responds());
        let key = first.gutter();
        let lit = responds && self.app.pointer.hover == Hover::PluginNote(key);
        if lit {
            let back = button.inset(1.0, 1.0);
            frame.rect_clipped(back, RADIUS_ROW, self.app.palette.hover, self.gutter);
        }
        let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
        let color = self.note_color(first.note, lit);
        first.draw_icon(self.app, frame, center, color, self.gutter);
        if icons().nth(1).is_some() {
            let (x, y) = (center.0 + MORE_OFFSET, center.1 + MORE_OFFSET);
            let dot = Rect::new(x, y, 0.0, 0.0).inset(-MORE_RADIUS, -MORE_RADIUS);
            let ring = dot.inset(-1.0, -1.0);
            let behind = self.app.palette.editor_bg;
            frame.rect_clipped(ring, MORE_RADIUS + 1.0, behind, self.gutter);
            frame.rect_clipped(dot, MORE_RADIUS, self.app.palette.accent, self.gutter);
        }
        if responds {
            hits.push((button, key));
        }
    }

    /// 在行 `row` 的最后一段之后依次写出各标注的文字，返回写到的右端，没有写时为 `message_end`。
    ///
    /// `units` 是最后一段的末尾定点位置，`message_end` 是行内诊断说明的右端。放不下时截短并以「…」
    /// 结尾，余下不足 [`MIN`] 个单元格时不写。截断、折叠的行行尾另有内容，不写。
    pub(super) fn draw_notes(
        &self,
        frame: &mut Frame<'_>,
        (row, units, message_end): (&Row<'_>, usize, Option<f32>),
        hits: &mut NoteHits,
    ) -> Option<f32> {
        if !row.ends || row.truncated || row.collapsed {
            return message_end;
        }
        let (app, text_rect) = (self.app, self.text_rect);
        let ending = usize::from(app.config.render_line_endings == Some(true));
        let start = (app.metrics.text_x(row.x0)).x(units + (ending + GAP) * text::SUB);
        let gap = GAP as f32 * self.cell;
        let right = self.tail_right();
        let tail = (row.breaks.rows() - 1) as f32 * self.lh;
        let (y, baseline) = (row.y + tail, row.baseline + tail);
        let clip = Rect::new(text_rect.x, text_rect.y, right - text_rect.x, text_rect.h);
        let size = app.fonts.ui_small;
        let mut end = message_end;
        for ShownNote { key, note, .. } in self.notes.on(row.line) {
            if note.text.is_empty() {
                continue;
            }
            let x = end.map_or(start, |end| start.max(end + gap));
            if x < text_rect.x || right - x < MIN * self.cell {
                break;
            }
            let shown = crate::view::truncate_end(frame, &note.text, size, right - x);
            let lit = note.responds() && app.pointer.hover == Hover::PluginNote(key);
            let color = self.note_color(note, lit);
            let to = frame.text(Font::ui(size), (x, baseline), &shown, color, clip);
            let hit = Rect::new(x, y, (to - x).max(0.0), self.lh).intersect(clip);
            if note.responds() && hit.w > 0.0 && hit.h > 0.0 {
                hits.push((hit, key));
            }
            end = Some(to);
        }
        end
    }
}
