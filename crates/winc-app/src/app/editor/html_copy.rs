//! 带语法高亮格式的 HTML 剪贴板导出（用于粘贴到 MS Word、Pages、备忘录等富文本环境）。

use std::fmt::Write as _;
use std::ops::Range;

use winc_core::Lines;
use winc_syntax::{Token, TokenKind};

use super::*;

/// 生成富文本 HTML 副本的最大纯文本字节数（256 KiB）；超出时只写纯文本，避免复制大段内容卡顿。
const HTML_COPY_LIMIT: usize = 256 << 10;

/// 生成富文本 HTML 副本的最大行数。
const HTML_LINE_LIMIT: usize = 4_000;

/// 字体回退栈：优先使用用户的等宽字体配置，兜底常见系统等宽字体。
const FALLBACK_FONTS: &str = "Menlo, Monaco, Consolas, 'Courier New', monospace";

#[derive(Clone, Copy, PartialEq, Eq)]
struct RunStyle {
    rgb: u32,
    italic: bool,
    bold: bool,
}

struct HighlightedLine {
    line: usize,
    col_start: usize,
    col_end: usize,
    chars: Vec<char>,
    tokens: Vec<Token>,
}

impl App {
    /// 把当前活动文档中 `ranges` 对应的代码渲染为带内联语法高亮样式的 HTML 片段。
    ///
    /// 文档为无高亮纯文本、超大文件、或复制内容超过阈值时返回 `None`（调用方退回纯文本复制）。
    pub(super) fn build_copy_html(
        &mut self,
        ranges: &[Range<usize>],
        plain_len: usize,
    ) -> Option<String> {
        if plain_len == 0 || plain_len > HTML_COPY_LIMIT || ranges.is_empty() {
            return None;
        }
        let plain_id = winc_syntax::detect("").id;
        let doc_id = self.editor.active()?.id;
        let has_plugin_colors = self.has_plugin_colors(doc_id);
        let mut lines_out = Vec::new();
        {
            let doc = self.editor.active_mut()?;
            if !doc.shows_text() || doc.is_large() {
                return None;
            }
            if doc.highlighter.language().id == plain_id
                && doc.delimiter().is_none()
                && !doc.lsp_attached()
                && !has_plugin_colors
            {
                return None;
            }
            let rope = doc.text().rope()?.clone();
            let (mut min_line, mut max_line, mut total_lines) = (usize::MAX, 0usize, 0usize);
            for range in ranges {
                if let Some((first, last)) = line_bounds(&rope, range.clone()) {
                    min_line = min_line.min(first);
                    max_line = max_line.max(last);
                    total_lines += last - first + 1;
                } else {
                    total_lines += 1;
                }
                if total_lines > HTML_LINE_LIMIT {
                    return None;
                }
            }
            if min_line <= max_line {
                doc.highlighter
                    .prepare_exact_range(&rope, min_line..max_line.saturating_add(1));
            }
            let delimiter = doc.delimiter();
            lines_out.reserve(total_lines);
            for range in ranges {
                let Some((first_line, last_line)) = line_bounds(&rope, range.clone()) else {
                    lines_out.push(HighlightedLine {
                        line: 0,
                        col_start: 0,
                        col_end: 0,
                        chars: Vec::new(),
                        tokens: Vec::new(),
                    });
                    continue;
                };
                for line in first_line..=last_line {
                    let line_start = rope.line_start(line);
                    let line_end = rope.line_end(line);
                    let col_start = range
                        .start
                        .saturating_sub(line_start)
                        .min(line_end - line_start);
                    let col_end = range
                        .end
                        .saturating_sub(line_start)
                        .min(line_end - line_start);
                    if col_start >= col_end {
                        lines_out.push(HighlightedLine {
                            line,
                            col_start,
                            col_end,
                            chars: Vec::new(),
                            tokens: Vec::new(),
                        });
                        continue;
                    }
                    let chars: Vec<char> = rope.slice(line_start..line_end).chars().collect();
                    let mut tokens = Vec::new();
                    if let Some(separator) = delimiter {
                        let open = doc.open_field(line);
                        winc_syntax::columns::column_tokens(&chars, separator, open, &mut tokens);
                    } else {
                        doc.highlighter.tokens(&rope, line, &mut tokens);
                    }
                    let slice_len = col_end - col_start;
                    if col_start > 0 {
                        tokens.retain_mut(|token| {
                            token.start = token.start.saturating_sub(col_start);
                            token.end = token.end.saturating_sub(col_start);
                            token.end > 0
                        });
                    }
                    for token in &mut tokens {
                        token.end = token.end.min(slice_len);
                    }
                    tokens.retain(|token| token.start < token.end);
                    lines_out.push(HighlightedLine {
                        line,
                        col_start,
                        col_end,
                        chars,
                        tokens,
                    });
                }
            }
        }

        let doc = self.editor.active()?;
        let tab_width = doc.tab_width(self.editor.tab_width).max(1);
        let italic_comments = self.italic_comments();
        let fg_rgb = color_rgb(self.palette.syntax_text);
        let bg_rgb = color_rgb(self.palette.editor_bg);
        let default_style = RunStyle {
            rgb: fg_rgb,
            italic: false,
            bold: false,
        };
        let font_size = self.fonts.code.round().max(1.0) as u32;
        let line_height = self.fonts.line_height.round().max(1.0) as u32;

        let mut html = String::with_capacity(plain_len.saturating_mul(3) + 256);
        let _ = write!(
            html,
            "<meta charset=\"utf-8\"><div style=\"color: #{fg_rgb:06x}; background-color: #{bg_rgb:06x}; font-family: "
        );
        if let Some(family) = self.config.editor_font.as_deref().map(str::trim)
            && !family.is_empty()
        {
            html.push('\'');
            for ch in family.chars() {
                push_escaped_char(&mut html, ch);
            }
            html.push_str("', ");
        }
        let _ = write!(
            html,
            "{FALLBACK_FONTS}; font-size: {font_size}px; line-height: {line_height}px; white-space: pre;\">"
        );

        let mut merged_tokens = Vec::new();

        for mut row in lines_out {
            html.push_str("<div>");
            if row.col_start >= row.col_end {
                html.push_str("<br></div>");
                continue;
            }
            let slice_len = row.col_end - row.col_start;
            if doc.lsp_attached() {
                self.lsp_highlight_line(
                    doc,
                    row.line,
                    row.col_start,
                    slice_len,
                    &mut row.tokens,
                    &mut merged_tokens,
                );
            }
            self.plugin_highlight_line(
                doc,
                row.line,
                (row.col_start, slice_len),
                &mut row.tokens,
                &mut merged_tokens,
            );

            // 按视觉列展开制表符，避免 Word 按默认半英寸制表位破坏代码缩进。
            let mut visual_col = 0usize;
            for &ch in &row.chars[..row.col_start] {
                visual_col = advance_col(visual_col, ch, tab_width);
            }

            let mut token_idx = 0usize;
            let mut open_style: Option<RunStyle> = None;
            for (offset, &ch) in row.chars[row.col_start..row.col_end].iter().enumerate() {
                while row.tokens.get(token_idx).is_some_and(|t| t.end <= offset) {
                    token_idx += 1;
                }
                let kind = row
                    .tokens
                    .get(token_idx)
                    .filter(|t| t.start <= offset && offset < t.end)
                    .map_or(TokenKind::Text, |t| t.kind);
                let style = RunStyle {
                    rgb: color_rgb(self.palette.token(kind)),
                    italic: (italic_comments && kind == TokenKind::Comment)
                        || kind == TokenKind::Emphasis,
                    bold: kind == TokenKind::Strong,
                };
                if open_style != Some(style) {
                    if open_style.is_some_and(|s| s != default_style) {
                        html.push_str("</span>");
                    }
                    if style != default_style {
                        open_span(&mut html, style, default_style);
                    }
                    open_style = Some(style);
                }
                if ch == '\t' {
                    let spaces = tab_width - (visual_col % tab_width);
                    for _ in 0..spaces {
                        html.push(' ');
                    }
                    visual_col += spaces;
                } else {
                    push_escaped_char(&mut html, ch);
                    visual_col += 1;
                }
            }
            if open_style.is_some_and(|s| s != default_style) {
                html.push_str("</span>");
            }
            html.push_str("</div>");
        }

        html.push_str("</div>");
        Some(html)
    }
}

/// 返回字符范围 `range` 覆盖的首尾行号（闭区间）；`range` 恰好结束在下一行行首时不含该行。
fn line_bounds(rope: &ropey::Rope, range: Range<usize>) -> Option<(usize, usize)> {
    if range.start >= range.end {
        return None;
    }
    let first = rope.line_of(range.start);
    let mut last = rope.line_of(range.end);
    if last > first && rope.line_start(last) == range.end {
        last -= 1;
    }
    Some((first, last))
}

fn color_rgb(color: cpui_render::Color) -> u32 {
    let ch = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (ch(color.r) << 16) | (ch(color.g) << 8) | ch(color.b)
}

fn advance_col(col: usize, ch: char, tab_width: usize) -> usize {
    if ch == '\t' {
        col + (tab_width - (col % tab_width))
    } else {
        col + 1
    }
}

fn open_span(html: &mut String, style: RunStyle, default_style: RunStyle) {
    html.push_str("<span style=\"");
    if style.rgb != default_style.rgb {
        let _ = write!(html, "color: #{:06x};", style.rgb);
    }
    if style.italic {
        html.push_str("font-style: italic;");
    }
    if style.bold {
        html.push_str("font-weight: bold;");
    }
    html.push_str("\">");
}

fn push_escaped_char(html: &mut String, ch: char) {
    match ch {
        '&' => html.push_str("&amp;"),
        '<' => html.push_str("&lt;"),
        '>' => html.push_str("&gt;"),
        '"' => html.push_str("&quot;"),
        '\'' => html.push_str("&#39;"),
        _ => html.push(ch),
    }
}
