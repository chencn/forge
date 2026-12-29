//! 把其他格式的文档（docx、pptx、EPUB）转换成 Markdown 时共用的转义、样式、表格与判断。

/// 行内文字的样式：转换时写成 HTML 标签，不受 Markdown 强调标记左右两侧字符的限制。
///
/// `CommonMark` 的 `**` 前后紧挨中文标点和文字时可能不构成强调，而 `<b>` 等标签没有这一限制。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Format {
    /// 加粗。
    pub(crate) bold: bool,
    /// 倾斜。
    pub(crate) italic: bool,
    /// 下划线。
    pub(crate) underline: bool,
    /// 删除线（单线、双线）。
    pub(crate) strike: bool,
    /// 荧光高亮。
    pub(crate) highlight: bool,
    /// 等宽代码。
    pub(crate) code: bool,
    /// 上标。
    pub(crate) sup: bool,
    /// 下标。
    pub(crate) sub: bool,
    /// 显式强调文字颜色（过滤掉纯黑/纯白等默认色，保持深浅色主题可读性）。
    pub(crate) color: Option<[u8; 3]>,
}

impl Format {
    /// 写出开始标签，顺序与 [`Format::close`] 相反。
    pub(crate) fn open(self, out: &mut String) {
        if let Some([r, g, b]) = self.color {
            out.push_str(&format!("<span style=\"color: #{r:02x}{g:02x}{b:02x}\">"));
        }
        for (set, tag) in self.tags() {
            if set {
                out.push_str(&format!("<{tag}>"));
            }
        }
    }

    /// 写出结束标签。
    pub(crate) fn close(self, out: &mut String) {
        for (set, tag) in self.tags().into_iter().rev() {
            if set {
                out.push_str(&format!("</{tag}>"));
            }
        }
        if self.color.is_some() {
            out.push_str("</span>");
        }
    }

    /// 各样式是否打开及对应的 HTML 标签。
    fn tags(self) -> [(bool, &'static str); 8] {
        [
            (self.highlight, "mark"),
            (self.bold, "b"),
            (self.italic, "i"),
            (self.underline, "u"),
            (self.strike, "s"),
            (self.code, "code"),
            (self.sup, "sup"),
            (self.sub, "sub"),
        ]
    }
}

/// 将相邻且样式相同的文字片段合并后写出 HTML 样式标签并清空 `runs`。
pub(crate) fn flush_runs(runs: &mut Vec<(String, Format)>, out: &mut String) {
    let mut i = 0;
    while i < runs.len() {
        let style = runs[i].1;
        let mut text = String::new();
        while i < runs.len() && runs[i].1 == style {
            text.push_str(&runs[i].0);
            i += 1;
        }
        style.open(out);
        out.push_str(&text);
        style.close(out);
    }
    runs.clear();
}

/// 把二维单元格文本格式化成 Markdown 管道表格；单格表格转换为引用块。
pub(crate) fn format_table(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns == 0 {
        return String::new();
    }
    if rows.len() == 1 && columns == 1 {
        return rows[0][0]
            .split("<br>")
            .map(|line| format!("> {line}"))
            .collect::<Vec<_>>()
            .join("<br>\n");
    }
    let mut out = String::new();
    for (k, row) in rows.iter().enumerate() {
        out.push('|');
        for c in 0..columns {
            out.push(' ');
            out.push_str(row.get(c).map_or("", String::as_str));
            out.push_str(" |");
        }
        out.push('\n');
        if k == 0 {
            out.push('|');
            out.push_str(&" --- |".repeat(columns));
            out.push('\n');
        }
    }
    out.pop();
    out
}

/// 为 Markdown 块包裹居中或右对齐容器：用空行把 `<div align="...">` 与内容隔开，使内部保持
/// 完整的 Markdown 解析（反斜杠转义、标题、链接、脚注与公式均可正常生效）。
pub(crate) fn aligned_block(align: Option<&str>, block: String) -> String {
    match align {
        Some("center") => format!("<div align=\"center\">\n\n{block}\n\n</div>"),
        Some("right") => format!("<div align=\"right\">\n\n{block}\n\n</div>"),
        _ => block,
    }
}

/// 把 `text` 作为 Markdown 正文写进 `out`：对可能构成标记的 ASCII 标点加反斜杠，原样显示。
///
/// 不对 `(`、`)`、`[` 加反斜杠：Markdown 的 LaTeX 预处理会把 `\(...\)` 与 `\[...\]` 识别为行内或
/// 块级公式；保留 `]` 转义即可阻断 `[text](url)` 与脚注 `[^id]`，不会误触发公式或链接。
pub(crate) fn escape(text: &str, out: &mut String) {
    for c in text.chars() {
        if c.is_ascii_punctuation() && !matches!(c, '(' | ')' | '[') {
            out.push('\\');
        }
        out.push(c);
    }
}

/// 单元格横向合并的列数上限（列）。
///
/// 合并的单元格在转换出的表格中补成空单元格，列数取自文件；不限制时一个单元格即可要求分配
/// 任意数量的空单元格。取自调参：64 列的表格一行已超出预览的宽度。
pub(crate) const MAX_SPAN: usize = 64;

/// 返回单元格横向合并的列数：`value` 是文件中写的数值，缺失或无法解析时为 1，不超过
/// [`MAX_SPAN`]。
pub(crate) fn span(value: Option<&str>) -> usize {
    value
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, MAX_SPAN)
}

/// 返回可以放进 `<…>` 链接地址中的 `url`：去掉换行，`<`、`>` 和空格按百分号转义。
pub(crate) fn link_target(url: &str) -> String {
    url.chars()
        .filter(|c| *c != '\n' && *c != '\r')
        .map(|c| match c {
            '<' => "%3C".to_owned(),
            '>' => "%3E".to_owned(),
            ' ' => "%20".to_owned(),
            c => c.to_string(),
        })
        .collect()
}

/// 返回写在 Markdown 链接、图片 `(…)` 中的地址 `url`；含空白、括号或尖括号时用 `<…>` 包裹。
///
/// 反斜杠写成 `\\`：Markdown 把 `\` 加标点当作转义，地址以 `\` 结尾时 `\)` 会吞掉右括号。
pub(crate) fn destination(url: &str) -> String {
    let url = url.trim().replace('\\', "\\\\");
    if url.contains(|c: char| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>')) {
        format!("<{}>", link_target(&url))
    } else {
        url
    }
}

/// 返回可以放进 HTML 属性值（双引号）中的 `text`。
pub(crate) fn html_attr(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 扩展名为 `ext`（小写）的图片是否能在预览中显示。
pub(crate) fn previewable_image(ext: &str) -> bool {
    matches!(
        ext,
        "png" | "jpg" | "jpeg" | "jpe" | "gif" | "webp" | "tif" | "tiff" | "bmp" | "ico" | "svg"
    )
}

#[cfg(test)]
mod tests;
