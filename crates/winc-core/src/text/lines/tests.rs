//! `lines` 模块的测试：行与位置的换算、默认方法与 `Rope` 实现的结果一致、行尾风格识别，
//! 以及列布局与显示列换算。

use super::*;

/// 只实现必需方法的最简文本，用于检查默认方法与 `Rope` 的专门实现结果一致。
struct Plain(Rope);

impl Lines for Plain {
    fn line_count(&self) -> usize {
        self.0.line_count()
    }

    fn line_start(&self, line: usize) -> usize {
        self.0.line_start(line)
    }

    fn line_of(&self, pos: usize) -> usize {
        self.0.line_of(pos)
    }

    fn line_content(&self, line: usize) -> Line<'_> {
        Line::Owned(line_slice(&self.0, line).to_string())
    }

    fn substring(&self, from: usize, to: usize) -> String {
        self.0.substring(from, to)
    }

    fn end_pos(&self) -> usize {
        self.0.end_pos()
    }
}

#[test]
fn default_methods_match_rope() {
    let rope = Rope::from_str("中文\r\nab\n\nend");
    let plain = Plain(rope.clone());

    for line in 0..rope.line_count() {
        assert_eq!(plain.line_len(line), rope.line_len(line));
        assert_eq!(plain.line_span(line), rope.line_span(line));
    }

    for pos in 0..=rope.end_pos() {
        assert_eq!(plain.pos_to_line_col(pos), rope.pos_to_line_col(pos));
        assert_eq!(plain.char_at(pos).is_some(), rope.char_at(pos).is_some());
    }

    fn collect(text: &impl Lines) -> Vec<(usize, usize, String)> {
        let mut out = Vec::new();
        text.visit_lines(1, usize::MAX, |l, s, t| {
            out.push((l, s, t.to_owned()));
            ControlFlow::Continue(())
        });
        out
    }

    let (from_rope, from_plain) = (collect(&rope), collect(&plain));
    assert_eq!(from_rope, from_plain);
    assert_eq!(from_rope[0], (1, 4, "ab".to_owned()));

    // 截断到 4 字节时不切开字符：“中文”只保留“中”（3 字节）。
    let mut prefixes = Vec::new();
    rope.visit_lines(0, 4, |_, _, t| {
        prefixes.push(t.to_owned());
        ControlFlow::Continue(())
    });
    assert_eq!(prefixes, ["中", "ab", "", "end"]);
    assert_eq!(
        rope.visit_lines(0, usize::MAX, |l, _, _| if l == 2 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }),
        Some(2)
    );
}

#[test]
fn detect_str_matches_detect() {
    let long = format!("{}{}", "a\r\n".repeat(1000), "b\n".repeat(2000));
    for sample in [
        "",
        "single line",
        "a\nb\nc\n",
        "a\r\nb\r\nc\r\n",
        "a\rb\rc\r",
        "a\r\nb\nc\r\n",
        "a\r\nb\rc\r",
        "a\nb\r\nc",
        long.as_str(),
    ] {
        assert_eq!(
            LineEnding::detect_str(sample),
            LineEnding::detect(&Rope::from_str(sample)),
        );
    }
}
