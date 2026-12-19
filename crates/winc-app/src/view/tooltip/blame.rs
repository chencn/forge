//! 行尾追溯卡片在提交信息下面的部分：当前行当时的改动，以及「查看提交」。

use winc_editor::git::BlamePreview;

use super::*;

/// 排好的下半部分。
pub(super) struct Section {
    /// 改动预览的标题和代码行；差异还没读到时没有。
    preview: Option<(&'static str, Vec<String>)>,
    /// 「查看提交」一行右端的快捷操作写法。
    key: String,
    /// 内容宽度（逻辑像素）。
    pub(super) width: f32,
    /// 占用高度（逻辑像素）。
    pub(super) height: f32,
}

impl Section {
    /// 按宽度上限 `room` 排版。
    pub(super) fn new(
        app: &App,
        frame: &mut Frame<'_>,
        preview: Option<BlamePreview<'_>>,
        room: f32,
    ) -> Self {
        let font = Font::ui(app.fonts.ui_small);
        let mono = Font::mono(app.fonts.ui_small);
        let preview = preview.map(|preview| {
            let title = match preview.modified {
                true => t!("git-blame-preview-modified"),
                false => t!("git-blame-preview-added"),
            };
            let mut code: Vec<String> = (preview.lines.into_iter())
                .map(|line| code_line(frame, mono, line, room))
                .collect();
            if preview.truncated {
                code.push("…".to_owned());
            }
            (title, code)
        });
        let modifier = match cfg!(target_os = "macos") {
            true => "⌘",
            false => "Ctrl",
        };
        let key = t!("git-blame-open-hint", key = modifier);
        let mut width =
            frame.measure(font, t!("git-blame-open-commit")) + 16.0 + frame.measure(font, &key);
        let mut height = RULE_GAP + TIP_LINE;
        if let Some((title, code)) = &preview {
            width = width.max(frame.measure(font, title));
            width = (code.iter())
                .map(|line| frame.measure(mono, line))
                .fold(width, f32::max);
            height += RULE_GAP + TIP_LINE * (code.len() + 1) as f32;
        }
        Section {
            preview,
            key,
            width,
            height,
        }
    }

    /// 在卡片 `card` 中从 `top` 起绘制，返回「查看提交」的可点击范围。
    pub(super) fn draw(&self, app: &App, frame: &mut Frame<'_>, card: Rect, top: f32) -> Rect {
        let p = &*app.palette;
        let size = app.fonts.ui_small;
        let (x, w) = (card.x + 10.0, card.w - 20.0);
        let mut y = top;
        let rule = |frame: &mut Frame<'_>, y: f32| {
            let line = Rect::new(x, y + RULE_GAP / 2.0, w, 1.0);
            frame.rect_clipped(line, 0.0, p.separator, card);
        };
        if let Some((title, code)) = &self.preview {
            rule(frame, y);
            y += RULE_GAP;
            let row = Rect::new(x, y, w, TIP_LINE);
            ui_text_small(frame, app, x, row, title, p.text_dim, card);
            y += TIP_LINE;
            let mono = Font::mono(size);
            let metrics = frame.metrics(mono);
            for line in code {
                let row = Rect::new(x, y, w, TIP_LINE);
                let shade = match line.as_bytes().first() {
                    Some(b'+') => Some(p.diff_added),
                    Some(b'-') => Some(p.diff_deleted),
                    _ => None,
                };
                // 增删的底色铺到卡片两缘，行首的标记不贴着色块边。
                if let Some(shade) = shade {
                    let band = Rect::new(card.x + 1.0, y, card.w - 2.0, TIP_LINE);
                    frame.rect_clipped(band, 0.0, shade.line, card);
                }
                let baseline = baseline_in(row, metrics.ascent, metrics.descent);
                frame.text(mono, (x, baseline), line, p.text, row);
                y += TIP_LINE;
            }
        }
        rule(frame, y);
        y += RULE_GAP;
        let row = Rect::new(x, y, w, TIP_LINE);
        let label = t!("git-blame-open-commit");
        let width = frame.measure(Font::ui(size), label);
        let open = Rect::new(x - 4.0, y, width + 8.0, TIP_LINE);
        let (mx, my) = app.mouse();
        if open.contains(mx, my) {
            frame.rect_clipped(open, 4.0, p.hover, card);
        }
        ui_text_small(frame, app, x, row, label, p.accent, card);
        let key_x = card.right() - 10.0 - frame.measure(Font::ui(size), &self.key);
        ui_text_small(frame, app, key_x, row, &self.key, p.text_dim, card);
        open
    }
}

/// 截去超出提示宽度的代码，保留统一差异的标记和行首缩进。
fn code_line(frame: &mut Frame<'_>, font: Font, text: &str, room: f32) -> String {
    let ellipsis = frame.measure(font, "…");
    let mut out = String::new();
    let mut width = 0.0;
    let mut graphemes = text.graphemes(true).peekable();
    while let Some(grapheme) = graphemes.next() {
        let grapheme = if grapheme == "\t" { "    " } else { grapheme };
        let next = width + frame.measure(font, grapheme);
        let reserve = if graphemes.peek().is_some() {
            ellipsis
        } else {
            0.0
        };
        if next + reserve > room && !out.is_empty() {
            out.push('…');
            return out;
        }
        width = next;
        out.push_str(grapheme);
    }
    out
}
