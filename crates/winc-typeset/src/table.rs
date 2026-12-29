//! 表格的排版：列宽的分配、单元格的折行和对齐。

use super::*;

impl Cx<'_, '_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn table(
        &mut self,
        aligns: &[Align],
        rows: &[Vec<Inline>],
        head: bool,
        x: f32,
        y: f32,
        width: f32,
        env: Env,
        out: &mut Vec<Item>,
        scrolls: &mut Vec<Scroller>,
    ) -> Flow {
        // 表格的字号比正文小一级（正文 16 时为 14），表格内信息密度更高；内边距和行高随之缩放。
        let base = (self.base * TABLE_TEXT).round();
        let first_item = out.len();
        let (pad_x, pad_y) = ((base * 0.8125).round(), (base * 0.5).round());
        let cols = rows
            .iter()
            .map(Vec::len)
            .max()
            .unwrap_or(0)
            .max(aligns.len());
        if cols == 0 || rows.is_empty() {
            return Flow {
                height: 0.0,
                first_baseline: None,
            };
        }
        let para = |header: bool, col: usize| Para {
            size: base,
            bold: header,
            color: env.color,
            line: 1.5,
            align: aligns.get(col).copied().unwrap_or(Align::None),
        };
        let live = self.caret_cell();
        let drift = self.drift();
        let mono = base * 0.85;
        let raw_row = |room: f32, cx: &mut Self| {
            let m = cx.frame.metrics(Font::mono(mono));
            Row {
                room: room.max(mono),
                size: mono,
                line_h: (base * 1.5).round(),
                ascent: m.ascent,
                descent: m.descent,
            }
        };
        let (min, max) =
            self.column_bounds(rows, cols, &live, pad_x, |r, c| para(head && r == 0, c));
        let (left, right) = self.table_bleed(x);
        let widths = column_widths(&min, &max, width + left + right - 1.0);
        let total: f32 = widths.iter().sum::<f32>() + 1.0;
        let (x, view) = self.table_place(x, width, total);
        let mut top = y;
        let mut first_baseline = None;
        let mut lines = vec![top];
        for (r, row) in rows.iter().enumerate() {
            let start = out.len();
            let mut cell_x = x;
            let mut row_h: f32 = 0.0;
            for (c, w) in widths.iter().enumerate() {
                if let Some(cell) = row.get(c) {
                    let first = out.len();
                    let live_here = live
                        .as_ref()
                        .is_some_and(|(lr, lc, ..)| (*lr, *lc) == (r, c));
                    let cell = match &live {
                        Some((_, _, source, None)) if live_here => Err(*source),
                        Some((_, _, _, Some(live))) if live_here => Ok(live),
                        // 空单元格同样保留一段空的原文，使其可点击，光标也有绘制位置。
                        _ if cell.text.is_empty() => Err(cell.source),
                        _ => Ok(cell),
                    };
                    let flow = match cell {
                        Err(source) => {
                            let row = raw_row(w - pad_x * 2.0, self);
                            let source = u32::try_from(source).unwrap_or(0);
                            let piece = self.code_piece("", source, &[], row);
                            self.paste(&piece, cell_x + pad_x, top + pad_y, source, out);
                            Flow {
                                height: piece.height,
                                first_baseline: piece.first_baseline.map(|b| top + pad_y + b),
                            }
                        }
                        Ok(cell) => self.flow(
                            cell,
                            cell_x + pad_x,
                            top + pad_y,
                            w - pad_x * 2.0,
                            para(head && r == 0, c),
                            out,
                        ),
                    };
                    // 光标所在的单元格按当前文字排出；其余单元格按解析结果排出，原文位置需要换算。
                    if !live_here && drift != Drift::NONE {
                        for item in &mut out[first..] {
                            item.shift_source(drift);
                        }
                    }
                    row_h = row_h.max(flow.height);
                    if r == 0 {
                        first_baseline = first_baseline.or(flow.first_baseline);
                    }
                }
                cell_x += w;
            }
            let row_h = row_h.max(base * 1.5) + pad_y * 2.0;
            // 表头铺底色（上方两角与外框同为圆角），与正文各行区分；正文各行之间只有横线。
            if head && r == 0 {
                out.insert(
                    start,
                    Item::Corners {
                        rect: Rect::new(x, top, total, row_h),
                        color: self.colors.table_head,
                        radii: [TABLE_RADIUS, TABLE_RADIUS, 0.0, 0.0],
                    },
                );
            }
            top += row_h;
            lines.push(top);
        }
        // 边框：圆角的外框，行之间一道横线；列之间不画竖线，按单元格的内边距区分各列。
        for &line_y in &lines[1..lines.len() - 1] {
            out.push(Item::Fill {
                rect: Rect::new(x + 1.0, line_y, total - 2.0, 1.0),
                color: self.colors.table_line,
                radius: 0.0,
            });
        }
        out.push(Item::path(
            rounded_frame(Rect::new(x, y, total, top - y + 1.0), TABLE_RADIUS),
            1.0,
            self.colors.table_frame,
        ));
        out.push(Item::Table {
            rect: Rect::new(x, y, total, top - y + 1.0),
            align: live
                .as_ref()
                .map(|(_, c, ..)| aligns.get(*c).copied().unwrap_or_default()),
            caret_prefix: live.as_ref().and_then(|(_, _, start, _)| {
                let caret = self.raw.as_ref()?.caret;
                (caret < *start).then_some((caret, *start))
            }),
            cols: widths.into(),
            rows: lines.windows(2).map(|w| w[1] - w[0]).collect(),
        });
        let mut height = top - y + 1.0;
        // 比显示区域宽：记下表格的各项，绘制时横向平移；下方留出滚动条的位置。
        if let Some(view) = view {
            height += SCROLL_BAR_ROOM;
            scrolls.push(Scroller {
                items: u32::try_from(first_item).unwrap_or(u32::MAX)
                    ..u32::try_from(out.len()).unwrap_or(u32::MAX),
                rect: Rect::new(x, y, view, height),
                content: total,
                bg: None,
            });
        }
        Flow {
            height,
            first_baseline,
        }
    }

    /// 返回总宽 `total` 的表格的左边缘，以及需要横向滚动时的显示宽度；`x`、`width` 是所在
    /// 一栏的左边缘和宽度。
    ///
    /// 不比一栏宽时靠左摆放。更宽时占用两侧留白（[`Cx::bleed`]），以一栏为中心向两侧展开，一侧
    /// 不够时多出的部分移到另一侧；留白也放不下时占满留白，横向滚动。
    fn table_place(&self, x: f32, width: f32, total: f32) -> (f32, Option<f32>) {
        if total <= width + 0.5 {
            return (x, None);
        }
        let (left, right) = self.table_bleed(x);
        let extra = total - width;
        if extra <= left + right + 0.5 {
            // 右侧不够时左移得更多；超出不到半个像素的部分不计，下限不超过 `left`。
            let least = (extra - right).clamp(0.0, left);
            let shift = (extra / 2.0).clamp(least, left).round();
            return (x - shift, None);
        }
        (x - left, Some(width + left + right))
    }

    /// 缩进的表格左边缘不动，只向右占用留白。
    fn table_bleed(&self, x: f32) -> (f32, f32) {
        (if x <= 0.0 { self.bleed.0 } else { 0.0 }, self.bleed.1)
    }

    /// 取走并返回光标所在的单元格：（行，列，内容在原文中的起点，按排版显示的内容）。
    ///
    /// 可编辑的预览中该单元格只显示光标接触到的标记，规则同正文；空单元格的内容为 `None`，
    /// 排版时保留一段空的原文，使光标有绘制位置。光标不在这张表中时返回 `None`。
    fn caret_cell(&mut self) -> Option<CaretCell> {
        let (r, c, range) = self.cell.take()?;
        let raw = self.raw.as_ref()?;
        let segment = raw.block.get(range.clone())?;
        let caret = raw.caret.saturating_sub(range.start).min(segment.len());
        // 空单元格的原文位置与解析结果一致（左侧 `|` 之后一个空格处），光标进出时不跳动。
        let (start, content) = match cell_content(segment, caret) {
            Some(shown) => (range.start + shown.start, &segment[shown]),
            None => ((range.start + 1).min(range.end), ""),
        };
        let cell = (!content.is_empty()).then(|| {
            let caret = raw.caret.saturating_sub(start).min(content.len());
            let preedit = raw.preedit.as_deref();
            let mut block = winc_preview::markdown::reveal::reveal_with_defs(
                content,
                Some(caret),
                preedit,
                raw.link_defs.as_deref().unwrap_or(""),
            );
            let (Block::Paragraph(inline) | Block::Heading(_, inline)) = &mut block else {
                unreachable!("reveal 只排出段落、标题");
            };
            inline.source = start;
            std::mem::take(inline)
        });
        self.preedit |= cell.is_some() && raw.preedit.is_some();
        Some((r, c, start, cell))
    }

    /// 返回 `cols` 列各自最窄的宽度和不换行时的宽度（逻辑像素），都含左右各 `pad_x` 的内边距。
    ///
    /// `live` 所指的单元格按其显示的内容度量；`para` 给出第 `r` 行、第 `c` 列的段落样式。
    fn column_bounds(
        &mut self,
        rows: &[Vec<Inline>],
        cols: usize,
        live: &Option<CaretCell>,
        pad_x: f32,
        para: impl Fn(usize, usize) -> Para,
    ) -> (Vec<f32>, Vec<f32>) {
        let padding = pad_x * 2.0;
        let (mut min, mut max) = (vec![padding; cols], vec![padding; cols]);
        for (r, row) in rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate() {
                let cell = match live {
                    Some((lr, lc, _, live)) if (*lr, *lc) == (r, c) => live.as_ref(),
                    _ => Some(cell),
                };
                let style = para(r, c);
                let (_, line, atom) = match cell {
                    Some(cell) => self.measure(cell, style),
                    None => (0.0, 0.0, 0.0),
                };
                // 折行的列不窄于 `WRAP_MIN` 倍字号，更长的词在列内断开；不可拆分的字形或公式
                // 完整放下。一行放得下的内容不折行。
                let floor = (style.size * WRAP_MIN).max(atom).min(line);
                min[c] = min[c].max(floor + padding);
                max[c] = max[c].max(line + padding);
            }
        }
        (min, max)
    }
}

/// 光标所在的单元格：（行，列，内容在原文中的起点，按排版显示的内容）。
type CaretCell = (usize, usize, usize, Option<Inline>);

/// 需要折行的列的最窄宽度，为字号的倍数（10）：一行约放下十个汉字或一个短语。再窄时每行只剩
/// 一两个字，表格被拉得很高；放不下时宁可横向滚动。
const WRAP_MIN: f32 = 10.0;

/// 把宽度 `width` 分给各列，返回各列的宽度（逻辑像素）。
///
/// 先为各列保留最小宽度，再平分余量。达到自然宽度的列退出分配，剩余空间由其他列平分。
/// 最小宽度之和也放不下时，仍保留这些宽度，由表格横向滚动。
fn column_widths(min: &[f32], max: &[f32], width: f32) -> Vec<f32> {
    if max.iter().sum::<f32>() <= width {
        return max.to_vec();
    }
    let mut room = width - min.iter().sum::<f32>();
    if room <= 0.0 {
        return min.to_vec();
    }
    let mut grow: Vec<_> = min.iter().zip(max).map(|(lo, hi)| hi - lo).collect();
    grow.sort_unstable_by(f32::total_cmp);
    let mut share = 0.0;
    for (i, &extra) in grow.iter().enumerate() {
        share = room / (grow.len() - i) as f32;
        if share <= extra {
            break;
        }
        room -= extra;
    }
    min.iter()
        .zip(max)
        .map(|(lo, hi)| (lo + share).min(*hi))
        .collect()
}

/// 返回单元格原文 `segment`（两条 `|` 之间）中显示的范围，光标位于 `caret`；全为空白时为 `None`。
///
/// 紧贴 `|` 的各一个空格是边距，不显示。光标在开头的空白中时显示边距之后的空白，在末尾的空白
/// 中时显示到光标为止：输入的空格使光标前进，光标只在边距中移动时显示的内容不变。
pub(super) fn cell_content(segment: &str, caret: usize) -> Option<std::ops::Range<usize>> {
    let lead = segment.len() - segment.trim_start().len();
    let trail = segment.trim_end().len();
    if trail <= lead {
        return None;
    }
    let head = usize::from(segment.starts_with(' '));
    let tail = segment.len() - usize::from(segment.ends_with(' '));
    let at = caret.clamp(head, tail);
    let start = if at <= lead { head } else { lead };
    Some(start..trail.max(at))
}
