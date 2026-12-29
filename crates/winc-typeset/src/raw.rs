//! 原样显示的块：实时编辑时光标所在的块按源文字排版，可以带预览、分隔线或边框。

use super::*;

impl Cx<'_, '_> {
    /// 返回当前顶层块内解析之后的改动；不在光标所在的顶层块中时为 [`Drift::NONE`]。
    pub(super) fn drift(&self) -> Drift {
        self.raw.as_ref().map_or(Drift::NONE, |raw| raw.drift)
    }

    /// `block` 是否在光标所在的叶子块里（按块里第一处有原文对照的位置判断）。
    pub(super) fn raw_state(&mut self, block: &Block) -> RawState {
        let Some(raw) = &mut self.raw else {
            return RawState::Laid;
        };
        let start = match block {
            // 空段落（块之间多出的空行）没有对照，取段落的起点。
            Block::Paragraph(inline) | Block::Heading(_, inline) => {
                (!inline.map.is_empty() || inline.text.is_empty()).then_some(inline.source)
            }
            Block::Code { map, .. } => map.source(0),
            Block::Rule(at) => *at,
            // 光标在 HTML 表格单元格里写的 Markdown 中：整张表显示原文。
            Block::Table(..) if !raw.has_table() => None,
            Block::Table(_, rows, _) => rows
                .iter()
                .flatten()
                .find(|cell| !cell.map.is_empty())
                .map(|cell| cell.source),
            _ => None,
        };
        match start.map(|start| raw.drift.moved(start)) {
            Some(start) if raw.leaf.start <= start && start <= raw.parsed_end => {
                if std::mem::replace(&mut raw.done, true) {
                    // HTML 块生成的其余各块排在代码框下方，作为该块的渲染结果。
                    return match raw.kind {
                        RawKind::Html => RawState::Laid,
                        _ => RawState::Skip,
                    };
                }
                // 表格仍然排版，只有光标所在的那一格显示原文。
                if let Block::Table(_, rows, _) = block
                    && let Some(cell) = self.live_cell(rows)
                {
                    self.cell = Some(cell);
                    return RawState::Laid;
                }
                if matches!(block, Block::Paragraph(_) | Block::Heading(..))
                    && let Some(raw) = self.raw.as_ref().filter(|r| r.kind == RawKind::Prose)
                {
                    let (mut revealed, blanks, placed) = reveal(raw);
                    self.preedit |= placed;
                    // 外层 HTML 标签的对齐不在这一段原文里，取自解析结果。
                    if let Block::Paragraph(from) | Block::Heading(_, from) = block
                        && let Block::Paragraph(to) | Block::Heading(_, to) = &mut revealed
                        && to.align == Align::None
                    {
                        to.align = from.align;
                    }
                    return RawState::Reveal(Box::new(revealed), blanks);
                }
                if matches!(block, Block::Rule(_)) {
                    return RawState::Rule;
                }
                RawState::Show
            }
            _ => RawState::Laid,
        }
    }

    /// 列表项 `item` 的记号是否随正文显示为原文：光标在记号上时，光标所在的段落从记号所在行的
    /// 行首显示原文（见 [`Raw::leaf`]），记号就在其中。
    pub(super) fn shows_list_marker(&self, item: &ListItem) -> bool {
        let Some(raw) = (self.raw.as_ref()).filter(|r| !r.done && r.kind == RawKind::Prose) else {
            return false;
        };
        let Some(Block::Paragraph(body) | Block::Heading(_, body)) = item.blocks.first() else {
            return false;
        };
        let body = raw.drift.moved(body.source);
        body <= raw.parsed_end
            && raw.block.get(raw.leaf.start..body).is_some_and(|prefix| {
                !prefix.contains(['\n', '\r'])
                    && winc_preview::markdown::enter::has_list_marker(prefix)
            })
    }

    /// 返回光标所在的表格（`rows` 是解析出的各行）里光标所在的单元格。
    ///
    /// 按现在的原文切分（见 `winc_preview::markdown::cells`）；光标在表头下面那一行上、原文的
    /// 行数或列数与解析结果对不上（加了一行、一列还没解析）时为 `None`，整张表显示原文。
    pub(super) fn live_cell(&self, rows: &[Vec<Inline>]) -> Option<LiveCell> {
        use winc_preview::markdown::cells;
        let raw = self.raw.as_ref()?;
        let text = raw.block.get(raw.leaf.clone())?;
        let delimiter = text
            .split('\n')
            .nth(1)
            .filter(|line| cells::is_delimiter(line))?;
        let table_cols = cells::raw_count(delimiter);
        let mut start = raw.leaf.start;
        let mut row = 0;
        let mut found = None;
        for (i, line) in text.split('\n').enumerate() {
            let end = start + line.len();
            let here = (start..=end).contains(&raw.caret);
            if i == 1 {
                if here {
                    return None;
                }
            } else if !cells::is_blank(line) {
                if here {
                    let cells = cells::cells_for_cols(line, table_cols);
                    let col = cells
                        .iter()
                        .position(|c| raw.caret - start <= c.segment.end)?;
                    let segment = &cells[col].segment;
                    found = Some((row, col, start + segment.start..start + segment.end));
                }
                row += 1;
            }
            start = end + 1;
        }
        let (r, c, range) = found?;
        (row == rows.len() && c < rows[r].len()).then_some((r, c, range))
    }

    /// 排版光标所在叶子块的原文。
    ///
    /// 公式、mermaid 图和 HTML 的下方另外绘制渲染结果，编辑时可以直接查看效果。
    /// 渲染结果来自最近一次的解析结果，可能比原文滞后一个解析周期。
    pub fn raw_with_preview(
        &mut self,
        block: &Block,
        x: f32,
        y: f32,
        width: f32,
        env: Env,
        out: &mut Out,
    ) -> Flow {
        let flow = self.raw(x, y, width, out);
        let boxed = self
            .raw
            .as_ref()
            .is_some_and(|r| matches!(r.kind, RawKind::Fenced(_) | RawKind::Html));
        let gap = (self.base * 0.75).round();
        // 代码框自带底色，与下方的渲染结果之间不再绘制分隔线。
        let below = if boxed {
            y + flow.height + gap
        } else {
            y + flow.height + gap * 2.0 + 1.0
        };
        let html = self.raw.as_ref().is_some_and(|r| r.kind == RawKind::Html);
        let first = out.items.len() as u32;
        let preview = match block {
            Block::Math(..) => self.preview(block, x, below, width, env, out),
            Block::Code { lang, text, .. } if lang == "mermaid" => {
                self.diagram(text, x, below, width, env, &mut out.items)
            }
            _ if html => self.preview(block, x, below, width, env, out),
            _ => None,
        };
        let Some(preview) = preview.filter(|p| p.height > 0.0) else {
            return flow;
        };
        out.preview = Some((first, below));
        if !boxed {
            // 原文与渲染结果之间绘制一条细分隔线。
            out.items.push(Item::Fill {
                rect: Rect::new(x, y + flow.height + gap, width, 1.0),
                color: self.colors.border,
                radius: 0.0,
            });
        }
        Flow {
            height: below + preview.height - y,
            first_baseline: flow.first_baseline,
        }
    }

    /// 在 `(x, y)` 处按排版显示 `block`（不显示原文），作为原文下方的渲染结果。
    pub(super) fn preview(
        &mut self,
        block: &Block,
        x: f32,
        y: f32,
        width: f32,
        env: Env,
        out: &mut Out,
    ) -> Option<Flow> {
        let raw = self.raw.take();
        let flow = self.block(block, x, y, width, env, out);
        self.raw = raw;
        Some(flow)
    }

    /// 排版光标所在叶子块的原文（见 [`Raw`]）。
    ///
    /// 代码、公式、HTML 放入代码框（见 `Cx::raw_box`）；其余块使用等宽字体并按 Markdown 着色，
    /// 保留原有换行，过长时在字符之间折行。每段文字的原文位置即其在原文中的位置。
    pub fn raw(&mut self, x: f32, y: f32, width: f32, out: &mut Out) -> Flow {
        let Some(raw) = &self.raw else {
            return Flow {
                height: 0.0,
                first_baseline: None,
            };
        };
        match &raw.kind {
            RawKind::Fenced(lang) => {
                let lang = lang.clone();
                return self.raw_box(&lang, x, y, width, out);
            }
            RawKind::Html => return self.raw_box("html", x, y, width, out),
            RawKind::Prose | RawKind::Plain => {}
        }
        let (block, leaf) = (Arc::clone(&raw.block), raw.leaf.clone());
        let text = block.get(leaf.clone()).unwrap_or_default();
        let size = self.base * 0.85;
        let line_h = (size * 1.45).round();
        let m = self.frame.metrics(Font::mono(size));
        let row = Row {
            room: width.max(size),
            size,
            line_h,
            ascent: m.ascent,
            descent: m.descent,
        };
        let language = winc_syntax::find("markdown");
        let tokens = language.map_or_else(Vec::new, |l| winc_syntax::highlight_block(l, text));
        let (mut top, mut first_baseline) = (y, None);
        let mut start = leaf.start;
        for (i, line) in text.split('\n').enumerate() {
            let source = u32::try_from(start).unwrap_or(0);
            start += line.len() + 1;
            let piece = self.code_piece(line, source, super::code::line_tokens(&tokens, i), row);
            first_baseline.get_or_insert(top + piece.first_baseline.unwrap_or(0.0));
            self.paste(&piece, x, top, source, &mut out.items);
            top += piece.height;
        }
        Flow {
            height: top - y,
            first_baseline,
        }
    }

    /// 排版光标所在的分隔线：只显示原文（`---`），以次要色写出，不画分隔线；光标离开这一行后
    /// 按排版画成整条分隔线。
    ///
    /// 高度与排版后的分隔线相同，原文的一行在分隔线上下的外边距中垂直居中：光标移入、移出
    /// 分隔线时其下方的内容不移动。
    pub(super) fn raw_rule(&mut self, x: f32, y: f32, width: f32, out: &mut Out) -> Flow {
        let h = rule_height(self.base);
        let flow = Flow {
            height: h,
            first_baseline: None,
        };
        let Some(raw) = &self.raw else {
            return flow;
        };
        let (block, leaf) = (Arc::clone(&raw.block), raw.leaf.clone());
        let text = block.get(leaf.clone()).unwrap_or_default();
        let line = text.split('\n').next().unwrap_or_default();
        let line = line.trim_end_matches('\r');
        let size = self.base * 0.85;
        let m = self.frame.metrics(Font::mono(size));
        let row = Row {
            room: width.max(size),
            size,
            line_h: (size * 1.45).round(),
            ascent: m.ascent,
            descent: m.descent,
        };
        let language = winc_syntax::find("markdown");
        let tokens = language.map_or_else(Vec::new, |l| winc_syntax::highlight_block(l, line));
        let source = u32::try_from(leaf.start).unwrap_or(0);
        let piece = self.code_piece(line, source, super::code::line_tokens(&tokens, 0), row);
        let first = out.items.len();
        self.paste(
            &piece,
            x,
            y + (h - piece.height) / 2.0,
            source,
            &mut out.items,
        );
        for item in &mut out.items[first..] {
            if let Item::Text { color, .. } = item {
                *color = self.colors.muted;
            }
        }
        flow
    }

    /// 将光标所在的代码、公式或 HTML 块的原文放入代码框，内容按 `lang` 着色。
    ///
    /// 代码框的底色、边距、字号与排版后的代码块相同；框后光标所在的空行排在框外。围栏行只在
    /// 光标位于其上时显示，并以较淡的颜色绘制。因此点击进入代码块时外观不变、文字不移动；
    /// 用 ←→ 移出内容首尾时显示围栏，可以修改语言标识。
    pub(super) fn raw_box(
        &mut self,
        lang: &str,
        x: f32,
        y: f32,
        width: f32,
        out: &mut Out,
    ) -> Flow {
        let Some(raw) = &self.raw else {
            return Flow {
                height: 0.0,
                first_baseline: None,
            };
        };
        let (block, leaf) = (Arc::clone(&raw.block), raw.leaf.clone());
        let fenced = matches!(raw.kind, RawKind::Fenced(_));
        let nowrap = fenced && !self.code_wrap;
        let blanks = blanks(raw);
        let text = block.get(leaf.clone()).unwrap_or_default();
        let text = &text[..text.trim_end().len()];
        let pad = self.base;
        let size = self.base * 0.85;
        let m = self.frame.metrics(Font::mono(size));
        let room = (width - pad * 2.0).max(size);
        let code_x = x + pad;
        let row = Row {
            room: if nowrap { f32::INFINITY } else { room },
            size,
            line_h: (size * 1.45).round(),
            ascent: m.ascent,
            descent: m.descent,
        };
        // 与语言按钮的标签用同一套识别（`fence`）：别名、扩展名写法的代码块同样着色。
        let language = winc_syntax::fence(lang);
        let markdown = winc_syntax::find("markdown");
        let line_start = block[..leaf.start].rfind('\n').map_or(0, |at| at + 1);
        let depth = quote_depth(&block[line_start..leaf.start]);
        let body = if fenced {
            fenced_code_in(text, depth)
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        let tokens = language.map_or_else(Vec::new, |l| winc_syntax::highlight_block(l, &body));
        let bg_at = out.items.len();
        out.items.push(Item::Fill {
            rect: Rect::new(x, y, width, 0.0),
            color: self.colors.code_block,
            radius: 6.0,
        });
        let scroll_start = out.items.len();
        let (mut top, mut first_baseline) = (y + pad, None);
        let mut start = leaf.start;
        let count = text.split('\n').count();
        let caret = raw.caret;
        for (i, line) in text.split('\n').enumerate() {
            let skip = if i > 0 {
                winc_preview::markdown::cells::strip_quote_prefix(line, depth).0
            } else {
                0
            };
            let shown = &line[skip..];
            let source = u32::try_from(start + skip).unwrap_or(0);
            let here = (start..=start + line.len()).contains(&caret);
            start += line.len() + 1;
            // 第一行，以及（行数不少于两行且确为围栏时）最后一行是围栏，按 Markdown 着色。
            let fence = fenced && count > 1 && (i == 0 || (i + 1 == count && is_fence(shown)));
            if fence && !here {
                continue;
            }
            let piece = if fence {
                let tokens =
                    markdown.map_or_else(Vec::new, |l| winc_syntax::highlight_block(l, shown));
                self.code_piece(shown, source, super::code::line_tokens(&tokens, 0), row)
            } else {
                self.code_piece(
                    shown,
                    source,
                    super::code::line_tokens(&tokens, i.saturating_sub(usize::from(fenced))),
                    row,
                )
            };
            first_baseline.get_or_insert(top + piece.first_baseline.unwrap_or(0.0));
            let at = out.items.len();
            self.paste(&piece, code_x, top, source, &mut out.items);
            if fence {
                // 围栏只是标记，以较淡的颜色绘制。
                let muted = self.colors.muted;
                for item in &mut out.items[at..] {
                    if let Item::Text { color, .. } = item {
                        *color = muted;
                    }
                }
            }
            top += piece.height;
        }
        let scroll_end = out.items.len();
        let mut height = top + pad - y;
        if nowrap {
            height += super::code::push_code_scroller(
                &out.items,
                scroll_start..scroll_end,
                Rect::new(code_x, y, room, height),
                self.colors.code_block,
                &mut out.scrolls,
            );
        }
        let rect = Rect::new(x, y, width, height);
        if let Item::Fill { rect: bg, .. } = &mut out.items[bg_at] {
            *bg = rect;
        }
        // 代码块在编辑时同样显示复制按钮，复制围栏之间的纯代码。
        if fenced && !matches!(lang, "mermaid" | "latex") {
            out.items.push(Item::Code {
                rect,
                text: body.as_ref().into(),
                chars: 0..0,
                diagram: false,
                command: runs_in_terminal(lang),
                source: u32::try_from(leaf.start).ok(),
            });
        }
        let mut blank_out = Out::default();
        let extra = self.blank_lines(&blanks, x, y + height, width, &mut blank_out);
        out.items.append(&mut blank_out.items);
        Flow {
            height: height + extra,
            first_baseline,
        }
    }
}
