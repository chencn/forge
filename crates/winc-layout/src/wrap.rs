//! 按宽度折行：对话框、提示、提交信息和设置说明共用。

use winc_core::wrap::{no_line_end, no_line_start};

/// 把一段文字按宽度 `width`（逻辑像素）折成几行，返回各行的文字。
///
/// 中英文都按字符折：连着的英文字母、数字和符号算一个词，行与行之间从词边界断开，一个词
/// 比一行还长时才按字拆开。结束标点（逗号、句号、结束括号等）不放在行首，开始括号和开始引号
/// 不留在行尾：在这些位置断开时，断开处前移，前面的字随标点一起换到下一行。
///
/// `measure` 返回一段文字的宽度（逻辑像素）。
pub fn wrap_text(text: &str, width: f32, mut measure: impl FnMut(&str) -> f32) -> Vec<&str> {
    wrap_ranges(
        text,
        width,
        |range| measure(&text[range]),
        |range| &text[range],
    )
}

/// 按原文字节范围量取文字，并将各行范围转换为所需的结果。
pub fn wrap_ranges<T>(
    text: &str,
    width: f32,
    mut measure: impl FnMut(std::ops::Range<usize>) -> f32,
    line: impl Fn(std::ops::Range<usize>) -> T,
) -> Vec<T> {
    // 先切成不能拆开的小段：连着的英文字母、数字和符号是一个词，空格单独一段，中文按字。
    // 一行放不下时在段与段之间换行，一个词比一行还长时才按字拆开。
    // 界面字体不做字距调整：一段文字的宽度就是各段宽度之和，每段只量一次，累加出当前行的宽度。
    let mut lines = Vec::new();
    // 当前行是 `text[start..end]`，宽 `w`。
    let (mut start, mut end, mut w) = (0, 0, 0.0);
    let mut pieces = text.char_indices().peekable();
    while let Some((from, c)) = pieces.next() {
        let mut to = from + c.len_utf8();
        if c.is_ascii_graphic() {
            while let Some(&(i, next)) = pieces.peek().filter(|(_, n)| n.is_ascii_graphic()) {
                to = i + next.len_utf8();
                pieces.next();
            }
        }
        let piece = &text[from..to];
        let piece_w = measure(from..to);
        if w + piece_w <= width || start == end {
            end = to;
            w += piece_w;
        } else if let Some((at, moved_w)) = earlier_break(text, start, from)
            .map(|at| (at, measure(at..from) + piece_w))
            .filter(|&(_, moved_w)| moved_w <= width)
        {
            // 断开处前移后，移到下一行的字连同本段须放得下，否则仍在本段之前断开。
            lines.push(line(start..start + text[start..at].trim_end().len()));
            (start, end, w) = (at, to, moved_w);
        } else {
            lines.push(line(start..start + text[start..end].trim_end().len()));
            let rest = piece.trim_start();
            (start, end) = (to - rest.len(), to);
            w = if rest.is_empty() { 0.0 } else { piece_w };
        }
        // 一个词本身就比一行长：按字拆，每行放下尽量多的字。
        while w > width && text[start..end].chars().nth(1).is_some() {
            let (mut head, mut head_w) = (start, 0.0);
            for (i, c) in text[start..end].char_indices() {
                let c_w = measure(start + i..start + i + c.len_utf8());
                if head_w + c_w > width {
                    break;
                }
                head = start + i + c.len_utf8();
                head_w += c_w;
            }
            if head == start {
                break;
            }
            lines.push(line(start..head));
            start = head;
            w -= head_w;
        }
    }
    lines.push(line(start..end));
    lines
}

/// 当前行是 `text[start..at]`，在 `at` 处断开会使下一行以结束标点开头或本行以开始括号结尾时，
/// 返回向前移过的断开处。
///
/// 前移时英文单词整个随标点换行，不从中间拆开。前移到 `start`（本行不剩字）或遇到空格时返回
/// `None`，仍在 `at` 处断开。
fn earlier_break(text: &str, start: usize, mut at: usize) -> Option<usize> {
    let mut moved = false;
    loop {
        let before = text[..at].chars().next_back()?;
        let after = text[at..].chars().next();
        if !after.is_some_and(no_line_start) && !no_line_end(before) {
            return moved.then_some(at);
        }
        if before.is_whitespace() {
            return None;
        }
        at -= before.len_utf8();
        if before.is_ascii_graphic() {
            at = start
                + text[start..at]
                    .trim_end_matches(|c: char| c.is_ascii_graphic())
                    .len();
        }
        if at <= start {
            return None;
        }
        moved = true;
    }
}
