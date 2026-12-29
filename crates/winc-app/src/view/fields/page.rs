//! 页面多行输入框按字素缓存宽度。改动处从前一显示行重排，断行重合后接回旧坐标。

use super::*;
use crate::plugin_page::{FieldLines, FieldTail};

const BATCH: usize = 8192;

impl FieldLines {
    /// 尚未测量的输入框不持有文字或坐标。
    pub(in crate::view) fn empty(font: Font) -> Self {
        Self {
            font,
            preedit: None,
            widths: Default::default(),
            spans: None,
            needed: 0,
            tail: None,
            wrap: AreaWrap {
                display: String::new(),
                end: 0,
                row_starts: Default::default(),
                preedit: 0,
                preedit_span: Default::default(),
                caret: None,
            },
        }
    }

    /// 组字区内的字节不对应正文坐标，两端的公共文字只在组字区外比较。
    pub(in crate::view) fn change(
        &mut self,
        field: &mut TextField,
        preedit: Option<(usize, Option<usize>, &str)>,
        unchanged: bool,
    ) {
        let caret = field.caret();
        let composing = preedit.map_or("", |(_, _, text)| text);
        let old = &mut self.wrap;
        let old_len = old.display.len();
        let before = self.preedit.as_ref().map_or(old_len, |p| p.0);
        let (display, common, suffix) = if unchanged && (old.preedit == 0 || before == caret) {
            // 正文未变时只替换组字片段，不比较整段文字。
            let mut display = std::mem::take(&mut old.display);
            display.replace_range(caret..caret + old.preedit, composing);
            (display, caret.min(old.end), old_len - caret - old.preedit)
        } else {
            let text = tabs_as_spaces(field.text());
            let display = format!("{}{composing}{}", &text[..caret], &text[caret..]);
            let limit = before
                .min(preedit.map_or(display.len(), |p| p.0))
                .min(old.end);
            let common = old.display.as_bytes()[..limit]
                .iter()
                .zip(display.as_bytes())
                .take_while(|(a, b)| a == b)
                .count();
            let left = self.preedit.as_ref().map_or(common, |p| p.0 + old.preedit);
            let right = preedit.map_or(common, |p| p.0 + composing.len());
            let suffix = old.display.as_bytes()[left..]
                .iter()
                .rev()
                .zip(display.as_bytes()[right..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            (display, common, suffix)
        };
        let mut first = old
            .row_starts
            .partition_point(|p| p <= common)
            .saturating_sub(1);
        if first > 0 && !display[..old.row_starts.get(first).unwrap_or(0)].ends_with('\n') {
            first -= 1;
        }
        let start = old.row_starts.get(first).unwrap_or(0);
        let delta = display.len() as isize - old_len as isize;
        self.spans = None;
        let after = old_len - suffix;
        let past = old
            .row_starts
            .partition_point(|p| {
                p < after || p == after && (old.preedit > 0 || !composing.is_empty())
            })
            .max(first + 1);
        self.tail = if old.end == old_len && past < old.lines() {
            let starts = old.row_starts.split(past, delta);
            Some(Box::new(FieldTail { starts }))
        } else {
            None
        };
        old.row_starts.truncate(first);
        // 重新量取改动两侧相邻的文字，保留其余字素的字距。
        let keep = self
            .tail
            .as_ref()
            .map_or(suffix.saturating_sub(64), |tail| {
                display.len() - tail.starts.get(0).unwrap_or(display.len())
            });
        if self.widths.len() == old_len && keep > 0 {
            // 从距离较近的一端移动，首行组字时不搬移后续段落。
            let added = display.len() - keep - start;
            self.widths.rotate_left(start);
            self.widths.drain(..old_len - keep - start);
            self.widths.extend(std::iter::repeat_n(-1., added));
            self.widths.rotate_right(start + added);
        } else {
            self.widths.truncate(start);
        }
        old.display = display;
        old.end = start;
        old.preedit = composing.len();
        old.caret = None;
        old.preedit_span = Default::default();
        self.preedit = preedit.map(|(at, cursor, text)| (at, cursor, text.to_owned()));
    }

    /// 一次只量取有变化的段落片段，续排时从尚未确定的行首开始。
    pub(in crate::view) fn advance(&mut self, frame: &mut Frame<'_>, width: f32) {
        let wrap = &mut self.wrap;
        let start = wrap.end;
        let rest = &wrap.display[start..];
        let batch = self
            .tail
            .as_ref()
            .and_then(|tail| tail.starts.get(1))
            .filter(|&next| next > start)
            .map_or(BATCH, |next| (next - start + 128).clamp(512, BATCH));
        let batch = if self.needed != usize::MAX && start == 0 && rest.len() > BATCH {
            1024
        } else {
            batch
        };
        let len = if rest.len() <= batch {
            rest.len()
        } else {
            rest.grapheme_indices(true)
                .find(|&(i, _)| i >= batch)
                .map_or(rest.len(), |(i, _)| i)
        };
        let mut stable = None;
        let mut part;
        let mut local = FieldView::default();
        {
            let shown = &rest[..len];
            if self.widths.len() < start + len {
                self.widths.resize(start + len, -1.0);
            }
            measure(frame, self.font, shown, start, &mut self.widths);
            let widths = shown
                .grapheme_indices(true)
                .map(|(at, _)| self.widths[start + at]);
            let starts = self.tail.as_ref().map(|t| &t.starts);
            let mut at = starts.map_or(0, |s| s.partition_point(|p| p <= start));
            let mut remaining = self.needed.saturating_sub(wrap.lines());
            part = wrap_display(
                widths,
                width,
                self.preedit.is_some().then_some(&mut local),
                shown.to_owned(),
                (0, 0, None),
                |pos| {
                    while starts
                        .and_then(|s| s.get(at))
                        .is_some_and(|p| p < start + pos)
                    {
                        at += 1;
                    }
                    if starts.and_then(|s| s.get(at)) == Some(start + pos) {
                        stable = Some(at);
                    }
                    remaining = remaining.saturating_sub(1);
                    stable.is_some() || remaining == 0
                },
            );
            if len < rest.len() && part.lines() == 1 {
                // 单行超出批次时保留末尾字素，下一批从该边界继续。
                part.row_starts.push(len);
            }
        }
        let first = wrap.lines() as u32;
        let rows = part.lines() - usize::from(stable.is_some() || len < rest.len());
        let rows = if stable.is_none() && self.needed != usize::MAX {
            rows.min(self.needed.saturating_sub(wrap.lines()).max(1))
        } else {
            rows
        };
        let end = start + part.row_starts.get(rows).copied().unwrap_or(len);
        let rows = if end == wrap.display.len() && rows < part.lines() && stable.is_none() {
            part.lines()
        } else {
            rows
        };
        for &p in &part.row_starts[..rows] {
            wrap.row_starts.push(start + p);
        }
        let pl = wrap.preedit;
        if let Some((at, cursor, _)) = self.preedit.as_ref() {
            let place = |pos: usize| {
                if pos < start || pos > end || pos == end && end < wrap.display.len() {
                    return None;
                }
                local.row_and_x(pos - start).map(|(r, x)| (first + r, x))
            };
            if let Some(p) = place(*at) {
                wrap.preedit_span.0 = p;
            }
            if let Some(p) = place(*at + pl) {
                wrap.preedit_span.1 = p;
            }
            if let Some(p) = cursor.and_then(|offset| place(*at + offset)) {
                wrap.caret = Some(p);
            }
        }
        self.spans = None;
        wrap.end = end;
        if let Some(at) = stable
            && let Some(tail) = self.tail.take()
        {
            wrap.row_starts.join(tail.starts, at);
            wrap.end = wrap.display.len();
        }
        if wrap.end == wrap.display.len() {
            self.tail = None;
        }
    }

    /// 可见区用于命中，光标前后一屏用于上下移动和翻页。
    pub(in crate::view) fn materialise(&mut self, field: &mut TextField, rows: usize) {
        let wrap = &self.wrap;
        let caret = field.caret();
        let count = wrap.lines();
        let line = wrap
            .row_starts
            .partition_point(|p| p <= caret)
            .saturating_sub(1);
        let view = &mut field.view;
        let top = (view.scroll / AREA_LINE) as usize;
        let a = (
            top.saturating_sub(1).min(count),
            (top + rows + 2).min(count),
        );
        let b = (line.saturating_sub(rows + 1), (line + rows + 2).min(count));
        let spans = if a.0 <= b.0 { [a, b] } else { [b, a] };
        if self.spans == Some(spans) {
            return;
        }
        self.spans = Some(spans);
        view.laid_rows = count as u32;
        view.stops.clear();
        view.rows.clear();
        view.ends.clear();
        let pos = |at: usize| {
            if at <= caret {
                Some(at)
            } else if at <= caret + wrap.preedit {
                None
            } else {
                Some(at - wrap.preedit)
            }
        };
        let mut last = 0;
        for (from, to) in spans {
            for row in from.max(last)..to {
                let start = wrap.row_starts.get(row).unwrap_or(wrap.end);
                let end = wrap.row_starts.get(row + 1).unwrap_or(wrap.end);
                let text = &wrap.display[start..end];
                let mut x = 0.0;
                for (at, _) in text.grapheme_indices(true) {
                    if let Some(p) = pos(start + at) {
                        view.stops.push((p, x));
                        view.rows.push(row as u32);
                    }
                    x += self.widths[start + at];
                }
                if let Some(p) = pos(end) {
                    if row + 1 == count && end == wrap.display.len() {
                        view.rows.push(row as u32);
                        view.stops.push((p, x));
                    } else if !text.ends_with('\n') {
                        view.ends.push((row as u32, p, x));
                    }
                }
            }
            last = last.max(to);
        }
    }
}

fn measure(
    frame: &mut Frame<'_>,
    font: Font,
    text: &str,
    start: usize,
    cache: &mut std::collections::VecDeque<f32>,
) {
    let mut base = start;
    for paragraph in text.split('\n') {
        let end = base + paragraph.len();
        if end < start + text.len() {
            cache[end] = 0.0;
        }
        if let Some((from, _)) = paragraph
            .grapheme_indices(true)
            .find(|(at, _)| cache[base + at] < 0.0)
        {
            let to = paragraph
                .grapheme_indices(true)
                .rev()
                .find(|(at, _)| cache[base + at] < 0.0)
                .map_or(paragraph.len(), |(at, g)| at + g.len());
            let part = &paragraph[from..to];
            if part.len() == 1 {
                cache[base + from] = frame.measure(font, part);
            } else {
                let advances = frame.advances_in(font, paragraph, from..to);
                let mut i = 0;
                for (at, g) in part.grapheme_indices(true) {
                    let n = g.chars().count();
                    cache[base + from + at] = advances[i..i + n].iter().sum();
                    i += n;
                }
            }
        }
        base = end + 1;
    }
}
