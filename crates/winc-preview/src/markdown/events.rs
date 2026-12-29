//! 将 pulldown-cmark 的事件转换为块、行内样式和原文位置。

use pulldown_cmark::CodeBlockKind;

use super::*;

impl Builder<'_> {
    pub(super) fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Start(tag) => {
                let container = matches!(
                    tag,
                    Tag::BlockQuote(_) | Tag::List(_) | Tag::Item | Tag::FootnoteDefinition(_)
                );
                self.start(tag);
                if container {
                    self.marked.push(self.stack.len());
                }
            }
            Event::End(tag) => {
                // 其中没有写结束标签的 HTML 容器随它一起结束。
                if matches!(
                    tag,
                    TagEnd::BlockQuote(_)
                        | TagEnd::List(_)
                        | TagEnd::Item
                        | TagEnd::FootnoteDefinition
                ) && let Some(depth) = self.marked.pop()
                {
                    self.end_html(depth);
                }
                self.end(tag);
            }
            Event::Text(text) => self.text(&text, 0),
            Event::Code(text) => self.text(&text, Style::CODE),
            Event::InlineMath(text) => self.text(&text, Style::MATH),
            // `$$…$$` 单独成一块居中显示；写在表格里的、写成 `\(…\)` 的留在行内。
            Event::DisplayMath(text) => {
                let source = self.source.get(self.start..self.end).unwrap_or_default();
                let (inline, text) = delims::restore(source, &text);
                if inline || self.in_cell() {
                    self.text(&text, Style::MATH);
                } else {
                    self.finish_inline();
                    self.push_block(Block::Math(text.trim().to_owned(), self.start));
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => match &mut self.html {
                Some(block) => block.push_str(&html),
                None => self.html(&html, false),
            },
            Event::FootnoteReference(label) => {
                self.link_range(self.start..self.end);
                let n = match self.notes.iter().position(|l| *l == *label) {
                    Some(i) => i + 1,
                    None => {
                        self.notes.push(label.to_string());
                        self.notes.len()
                    }
                };
                // 编号是跳到脚注的链接；脚注末尾的 ↩ 跳回来（见 [`Builder::finish`]）。
                self.resolve_soft(Some('['));
                self.start_link(format!("#fn-{n}"), None);
                self.text(&format!("[{n}]"), Style::NOTE);
                self.styles.pop();
            }
            Event::SoftBreak if self.inline.is_some() && self.image.is_none() => {
                self.soft = true;
                self.soft_at = self.start;
            }
            Event::SoftBreak if self.image.is_some() => self.text(" ", 0),
            // 段落被单独成行的公式分开后，后半段不以空格开头。
            Event::SoftBreak => {}
            Event::HardBreak => self.text("\n", 0),
            Event::Rule => {
                self.finish_inline();
                self.push_block(Block::Rule(Some(self.start)));
            }
            Event::TaskListMarker(checked) => {
                if let Some(Container::Item(task, _)) = self.stack.last_mut() {
                    *task = Some((checked, self.start));
                }
                // 松散任务列表会先产生包含 `[ ]` 的段落事件，重置叶子范围，使其与紧凑列表一致
                // 从任务正文开始，避免实时编辑时重复显示 `[ ]`。
                self.leaf = None;
            }
        }
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            // HTML 的 `<td>` 里空一行写的 Markdown：接在单元格里，另起一行。
            Tag::Paragraph if self.in_cell() => self.cell_line(),
            Tag::Heading { .. } if self.in_cell() => self.start_cell_heading(),
            Tag::Paragraph => self.start_leaf(Leaf::Paragraph),
            Tag::Heading { .. } if self.empty_sublist().is_some() => {
                self.start_leaf(Leaf::Paragraph)
            }
            Tag::Heading { level, .. } => self.start_leaf(Leaf::Heading(heading_level(level))),
            // 空单元格没有可对照的文字，因此记录内容应在的位置（左侧 `|` 之后一个空格处，
            // 规则同 `cells::cells`），使可编辑的预览中可以点击进入。
            Tag::TableCell => {
                self.start_leaf(Leaf::Cell);
                self.inline().source = (self.start + 1).min(self.end);
            }
            Tag::BlockQuote(kind) => {
                self.finish_inline();
                self.stack
                    .push(Container::Quote(kind.map(alert), Vec::new()));
            }
            Tag::CodeBlock(kind) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => winc_core::text::fence::language_in_info(&info)
                        .map_or("", |range| &info[range])
                        .to_owned(),
                    CodeBlockKind::Indented => String::new(),
                };
                // 单元格里的代码是其中的文字；图单独成块，保持单元格开启以继续收集其后的文字。
                if self.in_cell() {
                    self.end_cell_heading();
                } else {
                    self.finish_inline();
                }
                self.code = Some((lang, String::new()));
                self.code_map = SourceMap::default();
            }
            Tag::MetadataBlock(_) => {
                self.finish_inline();
                self.code = Some(("yaml".to_owned(), String::new()));
                self.code_map = SourceMap::default();
                self.front = true;
            }
            Tag::HtmlBlock => {
                // HTML 表格的单元格可以跨几个 HTML 块（中间空一行写 Markdown），不在这里结束。
                if !self.in_cell() {
                    self.finish_inline();
                }
                self.html = Some(String::new());
                self.html_images = 0;
                self.in_html = true;
            }
            Tag::List(start) => {
                self.finish_inline();
                self.stack.push(Container::List(start, Vec::new()));
            }
            Tag::Item => {
                self.finish_inline();
                self.stack.push(Container::Item(None, Vec::new()));
            }
            Tag::FootnoteDefinition(label) => {
                self.finish_inline();
                self.stack
                    .push(Container::Footnote(label.to_string(), Vec::new()));
            }
            Tag::Table(aligns) => {
                self.finish_inline();
                let aligns = aligns.into_iter().map(align).collect();
                self.stack
                    .push(Container::Table(aligns, Vec::new(), Vec::new(), true));
            }
            Tag::TableHead | Tag::TableRow => {}
            Tag::Emphasis => self.push_style(Style::EMPHASIS, None),
            Tag::Strong => self.push_style(Style::STRONG, None),
            Tag::Strikethrough => self.push_style(Style::STRIKE, None),
            Tag::Link {
                link_type,
                dest_url,
                title,
                ..
            } => {
                let title = (!title.is_empty()).then(|| title.to_string());
                self.start_link(link_url(link_type, &dest_url), title);
            }
            Tag::Image {
                dest_url, title, ..
            } => {
                self.image = Some(Image {
                    url: dest_url.to_string(),
                    title: (!title.is_empty()).then(|| title.to_string()),
                    ..Image::default()
                });
            }
            // 没有打开的扩展。
            Tag::Superscript
            | Tag::Subscript
            | Tag::DefinitionList
            | Tag::DefinitionListTitle
            | Tag::DefinitionListDefinition => {}
        }
    }

    pub(super) fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph if self.in_cell() => {}
            TagEnd::Heading(_) if self.in_cell() => {
                self.end_cell_heading();
                self.cell_line();
            }
            TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::TableCell => {
                let sublist = matches!(tag, TagEnd::Heading(_)).then(|| self.empty_sublist());
                let Some(marker) = sublist.flatten() else {
                    return self.finish_inline();
                };
                // 段落到上一行的末尾为止，其后是只有一个空项的列表。
                if let Some(leaf) = &mut self.leaf {
                    let above = self.source[..marker].rfind('\n').unwrap_or(marker);
                    leaf.end = self.source[..above].trim_end_matches('\r').len();
                }
                self.finish_inline();
                self.start = marker;
                self.start(Tag::List(None));
                self.start(Tag::Item);
                self.end(TagEnd::Item);
                self.end(TagEnd::List(false));
            }
            TagEnd::BlockQuote(_) => {
                self.finish_inline();
                let bare = self.bare_marks(b'>');
                let empty = matches!(
                    self.stack.last(),
                    Some(Container::Quote(None, blocks)) if blocks.is_empty()
                );
                // 没有内容的引用（`> `）中放一个空段落，位于第一行的末尾，光标据此定位。
                if empty && bare.is_none() && !self.in_html {
                    let block = &self.source[self.start..self.end.max(self.start)];
                    let line = block.lines().next().unwrap_or_default();
                    self.anchor(self.start + line.len());
                }
                if let Some(Container::Quote(kind, blocks)) = self.stack.pop() {
                    // 只有 `>`、后面没有空格：按文字显示，输入空格后才成为引用。
                    match bare {
                        Some(range) if empty => self.literal(range),
                        _ => self.push_container(Block::Quote(kind, blocks)),
                    }
                }
            }
            TagEnd::CodeBlock | TagEnd::MetadataBlock(_) => {
                if let Some((lang, mut text)) = self.code.take() {
                    if text.ends_with('\n') {
                        text.pop();
                    }
                    if self.in_cell() && lang != "mermaid" {
                        self.leaves.push(LeafRange {
                            range: self.start..self.end,
                            prose: false,
                            table: false,
                        });
                        self.cursor = self.end;
                        let map = std::mem::take(&mut self.code_map);
                        return self.cell_code(&lang, &text, map);
                    }
                    // front matter 是简单的「键: 值」时显示成一张表。
                    let table = std::mem::take(&mut self.front)
                        .then(|| front::table(&text, self.options.front_vertical))
                        .flatten();
                    let block = match table {
                        Some(table) => table,
                        // 语言为 math 的围栏代码块是单独成行的公式。
                        None if lang.eq_ignore_ascii_case("math") => Block::Math(text, self.start),
                        None => {
                            let mut map = std::mem::take(&mut self.code_map);
                            // 空围栏代码块没有代码行，仍记下围栏起点以便定位其后的空行与光标。
                            if map.is_empty() && !self.in_html {
                                map.push(0, self.start, 0);
                            }
                            Block::Code { lang, text, map }
                        }
                    };
                    self.push_block(block);
                }
            }
            TagEnd::HtmlBlock => {
                if let Some(html) = self.html.take() {
                    self.html(&html, true);
                    if !self.in_cell() {
                        self.finish_inline();
                    }
                }
                self.in_html = false;
                self.leaves.push(LeafRange {
                    range: self.start..self.end,
                    prose: false,
                    table: false,
                });
            }
            TagEnd::List(_) => {
                self.finish_inline();
                if let Some(Container::List(start, items)) = self.stack.pop() {
                    self.push_container(Block::List(start, items));
                }
            }
            TagEnd::Item => {
                self.finish_inline();
                self.bare_task();
                let bare = self.empty_item();
                if let Some(Container::Item(task, blocks)) = self.stack.pop()
                    && let Some(Container::List(_, items)) = self.stack.last_mut()
                {
                    items.push(Item {
                        task: task.map(|(checked, _)| checked),
                        task_source: task.map_or(0, |(_, at)| at),
                        blocks,
                        bare,
                    });
                }
            }
            TagEnd::FootnoteDefinition => {
                self.finish_inline();
                if let Some(Container::Footnote(label, blocks)) = self.stack.pop() {
                    self.footnotes.push((label, blocks, self.start..self.end));
                }
            }
            TagEnd::Table => {
                self.finish_inline();
                if let Some(Container::Table(aligns, rows, _, head)) = self.stack.pop() {
                    self.push_block(Block::Table(aligns, rows, head));
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                self.finish_inline();
                if let Some(Container::Table(_, rows, row, _)) = self.stack.last_mut() {
                    rows.push(std::mem::take(row));
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link => {
                self.styles.pop();
            }
            TagEnd::Image => {
                if let Some(mut image) = self.image.take() {
                    resize::alt_size(&mut image);
                    self.push_image(image);
                }
            }
            TagEnd::Superscript
            | TagEnd::Subscript
            | TagEnd::DefinitionList
            | TagEnd::DefinitionListTitle
            | TagEnd::DefinitionListDefinition => {}
        }
    }
}
