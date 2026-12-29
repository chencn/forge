//! 文件里写的 HTML：按 GFM 中 README 的常见用法识别一部分标签（见 [`crate::markdown`] 的说明），
//! 其余标签移除，只保留文字。

use pulldown_cmark::TagEnd;

use super::{Align, Block, Builder, Container, Image, Inline, Leaf, Length, SourceMap, Style};

impl Builder<'_> {
    /// 最里面未结束的容器。它是 Markdown 写的容器时为 `None`，HTML 的结束标签不结束它。
    fn html_container(&self) -> Option<&Container> {
        let marked = self.marked.last().copied().unwrap_or(0);
        self.stack.get(marked..)?.last()
    }

    /// `</details>`：最里面未关闭的容器是 `<details>` 时结束它，生成一块。
    pub(super) fn end_details(&mut self) {
        if !matches!(self.stack.last(), Some(Container::Details(..))) {
            return;
        }
        if let Some(Container::Details(open, summary, blocks)) = self.stack.pop() {
            let summary = summary.unwrap_or_else(|| {
                let mut inline = Inline::default();
                inline.push("Details", Style::default());
                inline
            });
            self.push_container(Block::Details {
                open,
                summary,
                blocks,
            });
        }
    }

    /// 处理一段 HTML：`block` 为真时是整个 HTML 块（包括其中的文字），否则是行内的一个标签。
    ///
    /// 注释被移除；文字中的连续空白合并成一个空格，并解码 HTML 字符实体。
    pub(super) fn html(&mut self, html: &str, block: bool) {
        let mut rest = html;
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix("<!--") {
                rest = after.find("-->").map_or("", |end| &after[end + 3..]);
                continue;
            }
            if block && let Some(after) = self.pre(rest) {
                rest = after;
                continue;
            }
            if let Some(after) = rest.strip_prefix('<')
                && opens_tag(after)
                && let Some(end) = tag_end(rest, 1)
            {
                self.tag(&rest[1..end - 1], block);
                rest = &rest[end..];
                continue;
            }
            // 文字到下一个 `<` 为止（行内 HTML 的文字不在这里，由 pulldown-cmark 当普通文字给出）。
            // 跳过开头的一个字（可能是 `<`，也可能是多字节的汉字）再查找。
            let first = rest.chars().next().map_or(1, char::len_utf8);
            let end = rest[first..].find('<').map_or(rest.len(), |i| i + first);
            let text = collapse(&decode_entities(&rest[..end]));
            let in_code = self.style().has(Style::CODE);
            // 单元格里行首的空白不显示（行内代码除外）。
            let text = match &self.inline {
                Some((Leaf::Cell, inline)) if inline.text.ends_with('\n') && !in_code => {
                    text.trim_start()
                }
                _ => &text,
            };
            if !text.trim().is_empty() || self.inline.is_some() || in_code {
                self.text(text, 0);
            }
            rest = &rest[end..];
        }
    }

    /// 返回当前 HTML 块中下一个 `<img` 在原文中的位置；找不到时为块的开头。
    fn html_image_at(&mut self) -> usize {
        let n = self.html_images;
        self.html_images += 1;
        let block = self.source.get(self.start..self.end).unwrap_or_default();
        let lower = block.to_ascii_lowercase();
        let found = lower.match_indices("<img").filter(|(i, _)| {
            lower[i + 4..].starts_with(|c: char| c.is_whitespace() || c == '/' || c == '>')
        });
        found
            .map(|(i, _)| i)
            .nth(n)
            .map_or(self.start, |i| self.start + i)
    }

    /// 为行内 HTML 开始标签压入样式；自闭合标签不压栈。
    fn push_html_style(&mut self, tag: &str, flags: u16, allow_color_attr: bool) {
        if tag.trim_end().ends_with('/') {
            return;
        }
        let (color, background) = tag_colors(tag, allow_color_attr);
        self.push_inline_style(flags, None, color, background);
    }

    /// 处理一个 HTML 标签，`tag` 是尖括号里的内容。
    fn tag(&mut self, tag: &str, block: bool) {
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match (name.as_str(), closing) {
            ("br", _) => self.text("\n", 0),
            ("img", false) => {
                let attr = |key: &str| attribute(tag, key);
                // 图片来自 picture 时：其中的 source 声明的浅色地址优先于 img 的地址。
                let (light, dark) = &mut self.sources;
                // `style` 中写明的宽高优先于属性。
                let style = attr("style").map(|s| css_size(&s)).unwrap_or_default();
                let image = Image {
                    url: light.take().or_else(|| attr("src")).unwrap_or_default(),
                    alt: attr("alt").unwrap_or_default(),
                    title: attr("title").filter(|t| !t.is_empty()),
                    width: style.0.or_else(|| attr("width").and_then(|v| length(&v))),
                    height: style.1.or_else(|| attr("height").and_then(|v| pixels(&v))),
                    zoom: style.2,
                    dark: dark.take(),
                };
                // HTML 块中的图片记录各自 `<img` 的位置。
                let at = match block {
                    true => self.html_image_at(),
                    false => self.start,
                };
                self.push_image_at(image, at);
            }
            ("a", false) => {
                // 没有地址、带 `id` 或 `name` 的是锚点；`<a id="…"/>` 没有结束标签，不压样式。
                if let Some(id) = attribute(tag, "id").or_else(|| attribute(tag, "name")) {
                    self.anchor_id(id.to_lowercase());
                }
                match attribute(tag, "href") {
                    Some(href) => self.start_link(href, attribute(tag, "title")),
                    None if tag.trim_end().ends_with('/') => {}
                    None => self.push_style(0, None),
                }
            }
            ("source", false) => {
                // `srcset` 可能写了多张（带宽度、倍数），取第一张。
                let url = attribute(tag, "srcset").and_then(|s| {
                    s.split([',', ' '])
                        .find(|u| !u.is_empty())
                        .map(str::to_owned)
                });
                let media = attribute(tag, "media").unwrap_or_default();
                if media.contains("dark") {
                    self.sources.1 = url;
                } else if media.contains("light") {
                    self.sources.0 = url;
                }
            }
            ("picture", true) => self.sources = (None, None),
            ("sup", false) => self.push_html_style(tag, Style::SUP, false),
            ("sub", false) => self.push_html_style(tag, Style::SUB, false),
            ("sup" | "sub", true) => {
                self.styles.pop();
            }
            ("b" | "strong", false) => self.push_html_style(tag, Style::STRONG, false),
            ("i" | "em", false) => self.push_html_style(tag, Style::EMPHASIS, false),
            ("s" | "del" | "strike", false) => self.push_html_style(tag, Style::STRIKE, false),
            ("code" | "kbd" | "tt" | "samp", false) => {
                self.push_html_style(tag, Style::CODE, false)
            }
            ("u" | "ins", false) => self.push_html_style(tag, Style::UNDERLINE, false),
            ("mark", false) => self.push_html_style(tag, Style::MARK, false),
            ("small", false) => self.push_html_style(tag, Style::SMALL, false),
            ("span", false) => self.push_html_style(tag, 0, false),
            ("font", false) => self.push_html_style(tag, 0, true),
            (
                "a" | "b" | "strong" | "i" | "em" | "s" | "del" | "strike" | "code" | "kbd" | "tt"
                | "samp" | "u" | "ins" | "mark" | "small" | "span" | "font",
                true,
            ) => {
                self.styles.pop();
            }
            (heading, false) if block && is_heading(heading) => {
                if self.in_cell() {
                    self.start_cell_heading();
                } else {
                    let level = heading.as_bytes()[1] - b'0';
                    self.start_leaf(Leaf::Heading(level));
                }
                self.push_align(tag, false);
            }
            (heading, true) if block && is_heading(heading) => {
                if self.in_cell() {
                    self.end_cell_heading();
                    self.cell_line();
                } else {
                    self.finish_html_leaf();
                }
                self.aligns.pop();
            }
            ("summary", false) if block => self.start_leaf(Leaf::Summary),
            ("summary", true) if block => self.finish_html_leaf(),
            ("details", false) if block => {
                self.finish_html_leaf();
                let open = attribute(tag, "open").is_some() || has_flag(tag, "open");
                self.stack.push(Container::Details(open, None, Vec::new()));
            }
            ("details", true) if block => {
                self.finish_html_leaf();
                self.end_details();
            }
            ("p" | "div" | "center", closing) if block => {
                // 单元格里分段：另起一行，单元格不结束。
                if self.in_cell() {
                    if !closing {
                        self.cell_line();
                    }
                } else {
                    self.finish_html_leaf();
                }
                if closing {
                    self.aligns.pop();
                } else {
                    self.push_align(tag, name == "center");
                }
            }
            ("table", false) if block => {
                self.finish_html_leaf();
                self.stack
                    .push(Container::Table(Vec::new(), Vec::new(), Vec::new(), false));
            }
            ("table", true) if block => {
                self.end_html_row();
                if matches!(self.stack.last(), Some(Container::Table(..))) {
                    self.end(TagEnd::Table);
                }
            }
            ("tr", _) if block => self.end_html_row(),
            ("td" | "th", false) if block => {
                self.end_html_cell();
                let header = name == "th";
                let Some(Container::Table(aligns, rows, row, head)) = self.stack.last_mut() else {
                    return;
                };
                // 第一行定下各列的对齐，第一格是 `<th>` 时第一行是表头。
                if rows.is_empty() {
                    if row.is_empty() {
                        *head = header;
                    }
                    let align = match attribute(tag, "align").as_deref() {
                        Some("center") => Align::Center,
                        Some("right") => Align::Right,
                        Some("left") => Align::Left,
                        _ => Align::None,
                    };
                    aligns.resize(row.len(), Align::None);
                    aligns.push(align);
                }
                self.start_leaf(Leaf::Cell);
                if header {
                    self.push_style(Style::STRONG, None);
                    self.cell_style = true;
                }
            }
            ("td" | "th", true) if block => self.end_html_cell(),
            ("ul" | "ol", false) if block => {
                self.finish_html_leaf();
                let start = (name == "ol").then(|| {
                    attribute(tag, "start")
                        .and_then(|s| s.trim().parse().ok())
                        .unwrap_or(1)
                });
                self.stack.push(Container::List(start, Vec::new()));
            }
            ("ul" | "ol", true) if block => {
                self.end_html_item();
                if matches!(self.html_container(), Some(Container::List(..))) {
                    self.end(TagEnd::List(false));
                }
            }
            ("li", false) if block => {
                self.end_html_item();
                if matches!(self.stack.last(), Some(Container::List(..))) {
                    self.stack.push(Container::Item(None, Vec::new()));
                }
            }
            ("li", true) if block => self.end_html_item(),
            ("blockquote", false) if block => {
                self.finish_html_leaf();
                self.stack.push(Container::Quote(None, Vec::new()));
            }
            ("blockquote", true) if block => {
                self.finish_html_leaf();
                if matches!(self.html_container(), Some(Container::Quote(..))) {
                    self.end(TagEnd::BlockQuote(None));
                }
            }
            ("hr", _) if block => {
                self.finish_html_leaf();
                self.push_block(Block::Rule(None));
            }
            // 定义列表：被定义的词加粗成一段，解释另起一段。
            ("dt", false) if block => {
                self.finish_html_leaf();
                self.start_leaf(Leaf::Paragraph);
                self.push_style(Style::STRONG, None);
                self.cell_style = true;
            }
            ("dt" | "dd" | "dl", _) if block => {
                self.finish_html_leaf();
                if std::mem::take(&mut self.cell_style) {
                    self.styles.pop();
                }
            }
            _ => {}
        }
    }

    /// 进入 HTML 标签 `tag` 后内容的对齐：取 `align` 属性，`center` 标签总是居中。
    ///
    /// 没有写 `align` 属性时沿用外层的对齐。
    fn push_align(&mut self, tag: &str, center: bool) {
        let outer = self.aligns.last().copied().unwrap_or_default();
        let align = match attribute(tag, "align")
            .map(|a| a.to_ascii_lowercase())
            .as_deref()
        {
            _ if center => Align::Center,
            Some("center") => Align::Center,
            Some("right") => Align::Right,
            Some("left") => Align::Left,
            _ => outer,
        };
        self.aligns.push(align);
    }

    /// 处理 `rest` 开头的 `pre` 元素（代码块），返回其后的文本；不是代码块时返回 `None`。
    ///
    /// 代码内容不合并空白，只移除其中的标签。语言取 `pre` 或其中 `code` 的 `class` 属性。
    fn pre<'a>(&mut self, rest: &'a str) -> Option<&'a str> {
        let name = rest.get(..4)?;
        let after = rest[4..].chars().next()?;
        if !name.eq_ignore_ascii_case("<pre") || !(after == '>' || after.is_whitespace()) {
            return None;
        }
        let open = tag_end(rest, 1)?;
        let close = rest[open..]
            .to_ascii_lowercase()
            .find("</pre>")
            .map_or(rest.len(), |at| open + at);
        let body = &rest[open..close];
        let mut lang = attribute(&rest[1..open - 1], "class");
        let mut code = String::new();
        let mut s = body;
        while let Some(i) = s.find('<') {
            code.push_str(&s[..i]);
            if !opens_tag(&s[i + 1..]) {
                code.push('<');
                s = &s[i + 1..];
                continue;
            }
            let Some(end) = tag_end(s, i + 1) else {
                s = "";
                break;
            };
            if lang.is_none() {
                lang = attribute(&s[i + 1..end - 1], "class");
            }
            s = &s[end..];
        }
        code.push_str(s);
        let code = decode_entities(&code);
        let code = code.strip_prefix('\n').unwrap_or(&code);
        let lang = lang
            .and_then(|c| {
                c.split_whitespace()
                    .find_map(|c| c.strip_prefix("language-").or(c.strip_prefix("lang-")))
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        let code = code.trim_end_matches('\n');
        if self.in_cell() {
            self.cell_code(&lang, code, SourceMap::default());
        } else {
            self.finish_html_leaf();
            self.push_block(Block::Code {
                lang,
                text: code.to_owned(),
                map: SourceMap::default(),
            });
        }
        Some(rest.get(close + "</pre>".len()..).unwrap_or_default())
    }

    /// HTML 表格的一格结束（`</td>`，或者没写 `</td>` 就开始了下一格、下一行）。
    fn end_html_cell(&mut self) {
        if self.in_cell() {
            self.finish_html_leaf();
        }
        if std::mem::take(&mut self.cell_style) {
            self.styles.pop();
        }
    }

    /// HTML 表格的一行结束（`</tr>`、下一个 `<tr>`、`</table>`）。
    pub(super) fn end_html_row(&mut self) {
        self.end_html_cell();
        self.finish_html_leaf();
        if let Some(Container::Table(_, rows, row, _)) = self.stack.last_mut()
            && !row.is_empty()
        {
            rows.push(std::mem::take(row));
        }
    }

    /// HTML 列表的一项结束（`</li>`，或者没写 `</li>` 就开始了下一项、列表结束）。
    fn end_html_item(&mut self) {
        self.finish_html_leaf();
        if matches!(self.html_container(), Some(Container::Item(..))) {
            self.end(TagEnd::Item);
        }
    }

    /// 记下锚点 `id`：正在收集的文字是段落或标题时记在上面，否则留给下一个段落或标题。
    fn anchor_id(&mut self, id: String) {
        if id.is_empty() {
            return;
        }
        match &mut self.inline {
            Some((Leaf::Paragraph | Leaf::Loose | Leaf::Heading(_), inline)) => inline.ids.push(id),
            _ => self.ids.push(id),
        }
    }

    /// HTML 块里一段（段落、标题）结束：去掉首尾空白再收下。
    fn finish_html_leaf(&mut self) {
        if let Some((leaf, inline)) = self.inline.take() {
            self.inline = Some((leaf, inline.trim()));
        }
        self.finish_inline();
    }
}

fn is_heading(name: &str) -> bool {
    matches!(name.as_bytes(), [b'h', b'1'..=b'6'])
}

/// `<` 之后的文字 `after` 是否开始一个标签：与 HTML 相同，`<` 后紧跟字母（标签名）、`/`、`!`
/// 或 `?` 时才是标签，否则 `<` 是文字中的字符（如代码中的 `a < b`）。
fn opens_tag(after: &str) -> bool {
    after.starts_with(|c: char| c.is_ascii_alphabetic() || matches!(c, '/' | '!' | '?'))
}

/// 返回从 `from` 起结束标签的 `>` 之后的位置；属性值的引号之内的 `>` 不结束标签。
///
/// 与 HTML 相同，只有紧跟在 `=`（中间可有空白）之后的引号括起属性值；属性名和不加引号的属性值
/// 中的引号是普通字符（如 `alt=it's`）。
pub(super) fn tag_end(text: &str, from: usize) -> Option<usize> {
    let mut chars = text[from..].char_indices();
    let mut value = false;
    while let Some((i, c)) = chars.next() {
        match c {
            '>' => return Some(from + i + 1),
            '"' | '\'' if value => {
                chars.find(|&(_, q)| q == c)?;
            }
            '=' => {
                value = true;
                continue;
            }
            c if value && c.is_whitespace() => continue,
            _ => {}
        }
        value = false;
    }
    None
}

/// 取 HTML 标签 `tag`（尖括号里的内容）中属性 `key` 的值；引号可有可无。
pub(super) fn attribute(tag: &str, key: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(key) {
        let at = from + i;
        from = at + key.len();
        // 属性名前面必须是空白，后面（跳过空白）必须是 `=`。
        if !lower[..at].ends_with(|c: char| c.is_whitespace()) {
            continue;
        }
        let Some(value) = tag[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim_start();
        let value = match value.chars().next() {
            Some(quote @ ('"' | '\'')) => value[1..].split(quote).next().unwrap_or_default(),
            // 不加引号的值到空白为止，紧接在标签末尾的 `/` 是自闭合的记号。
            _ => match value.split_once(char::is_whitespace) {
                Some((value, _)) => value,
                None => value.strip_suffix('/').unwrap_or(value),
            },
        };
        return Some(decode_entities(value));
    }
    None
}

/// 把 HTML 里的连续空白（包括换行）合成一个空格。
fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            space = true;
        } else {
            if space {
                out.push(' ');
                space = false;
            }
            out.push(c);
        }
    }
    if space {
        out.push(' ');
    }
    out
}

/// 常见的 HTML 命名字符实体 `&name;` 表示的字符；不认识的名字返回 `None`。
///
/// 只收常用于正文排版的一部分（引号、破折号、空格、常用符号），名字依据 HTML 标准的命名
/// 字符引用表。
pub(crate) fn named_entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "ensp" => '\u{2002}',
        "emsp" => '\u{2003}',
        "thinsp" => '\u{2009}',
        "shy" => '\u{ad}',
        "zwnj" => '\u{200c}',
        "zwj" => '\u{200d}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "sbquo" => '‚',
        "ldquo" => '“',
        "rdquo" => '”',
        "bdquo" => '„',
        "laquo" => '«',
        "raquo" => '»',
        "lsaquo" => '‹',
        "rsaquo" => '›',
        "middot" => '·',
        "bull" => '•',
        "deg" => '°',
        "times" => '×',
        "divide" => '÷',
        "plusmn" => '±',
        "sect" => '§',
        "para" => '¶',
        "dagger" => '†',
        "Dagger" => '‡',
        "prime" => '′',
        "Prime" => '″',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "iexcl" => '¡',
        "iquest" => '¿',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        _ => return None,
    })
}

/// 换掉常见的 HTML 字符实体和数字实体。
pub(super) fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name.strip_prefix('#') {
                None => named_entity(name)?,
                Some(number) => {
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, e))
        });
        match decoded {
            Some((c, e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// HTML 标签 `tag` 里是否写了不带值的属性 `name`（如 `<details open>`）。
fn has_flag(tag: &str, name: &str) -> bool {
    tag.split(|c: char| c.is_whitespace() || c == '/')
        .skip(1)
        .any(|word| word.eq_ignore_ascii_case(name))
}

/// 从 HTML 标签中提取行内文字前景色与背景色；`style` 属性优先于 `<font color="...">`。
fn tag_colors(tag: &str, allow_color_attr: bool) -> (Option<[u8; 4]>, Option<[u8; 4]>) {
    let (mut fg, mut bg) = (None, None);
    if let Some(style) = attribute(tag, "style") {
        for decl in style.split(';') {
            let Some((key, value)) = decl.split_once(':') else {
                continue;
            };
            let value = value.trim();
            let value = value
                .len()
                .checked_sub("!important".len())
                .filter(|&i| {
                    value.is_char_boundary(i) && value[i..].eq_ignore_ascii_case("!important")
                })
                .map_or(value, |i| value[..i].trim_end());
            match key.trim().to_ascii_lowercase().as_str() {
                "color" => fg = crate::svg::syntax::color(value).or(fg),
                "background-color" | "background" => bg = crate::svg::syntax::color(value).or(bg),
                _ => {}
            }
        }
    }
    if allow_color_attr
        && fg.is_none()
        && let Some(raw) = attribute(tag, "color")
    {
        let value = raw.trim();
        fg = crate::svg::syntax::color(value).or_else(|| {
            (value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| crate::svg::syntax::color(&format!("#{value}")))
                .flatten()
        });
    }
    (fg, bg)
}

/// 返回 `style` 中写明的宽度、高度（像素）和缩放比例（百分数）。
fn css_size(style: &str) -> (Option<Length>, Option<u32>, Option<u32>) {
    let mut out = (None, None, None);
    for decl in style.split(';') {
        let Some((key, value)) = decl.split_once(':') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "width" => out.0 = length(value),
            "height" => {
                out.1 = pixels(value);
            }
            "zoom" => {
                let percent = match value.strip_suffix('%') {
                    Some(p) => p.trim().parse::<f32>().ok(),
                    None => value.parse::<f32>().ok().map(|z| z * 100.0),
                };
                out.2 = percent.filter(|p| *p > 0.0).map(|p| p.round() as u32);
            }
            _ => {}
        }
    }
    out
}

/// HTML 的宽度属性：像素或百分比。
fn length(value: &str) -> Option<Length> {
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        let percent: f32 = percent.trim().parse().ok()?;
        return (percent > 0.0)
            .then(|| Length::Percent((percent.min(100.0) * 100.0).round() as u32));
    }
    pixels(value).map(Length::Px)
}

/// HTML 中写明的宽度、高度的上限（逻辑像素）。
///
/// 数值取自文档，显示时按它分配像素。取自调参：16384 远大于窗口的尺寸，更大的值只会是
/// 笔误或有意构造。
pub(super) const MAX_PIXELS: f32 = 16_384.0;

/// 以像素写的长度 `value`（可以带 `px`）：不足 1 像素或不是数时返回 `None`，不超过
/// [`MAX_PIXELS`]。
pub(super) fn pixels(value: &str) -> Option<u32> {
    let px: f32 = value.trim().trim_end_matches("px").trim().parse().ok()?;
    (px >= 1.0).then(|| px.min(MAX_PIXELS).round() as u32)
}
