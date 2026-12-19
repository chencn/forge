//! `term` 模块的测试：喂进字节，检查屏幕、光标、回滚缓冲、命令块和事件。

use super::*;
use crate::protocol::CommandMark;

mod blocks;

/// shell 集成上报命令行时附带的随机数（16 个十六进制字符）。
const NONCE: &str = "0123456789abcdef";

/// 创建开启了 shell 集成的终端：命令行须带 [`NONCE`] 才可信。
fn term(cols: usize, rows: usize) -> Terminal {
    let mut t = Terminal::new(cols, rows, 1000);
    t.set_nonce(NONCE.into());
    t
}

fn feed(t: &mut Terminal, s: &str) {
    t.feed(s.as_bytes());
}

fn size(cols: u16, rows: u16) -> Size {
    Size {
        cols,
        rows,
        width: cols * 8,
        height: rows * 16,
    }
}

fn history_text(t: &Terminal) -> Vec<String> {
    t.history(0, u64::MAX)
        .1
        .iter()
        .map(|l| l.trimmed().to_string())
        .collect()
}

/// 只靠帧还原出来的屏幕，还原方式与主程序相同：先按 `scroll` 上移，再换上 `lines`。
#[derive(Default)]
struct Mirror {
    rows: Vec<Line>,
}

impl Mirror {
    fn apply(&mut self, frame: &Frame) {
        let rows = usize::from(frame.rows);
        if frame.full || self.rows.len() != rows {
            self.rows = vec![Line::default(); rows];
        }
        let scroll = usize::from(frame.scroll).min(rows);
        self.rows.rotate_left(scroll);
        for (row, line) in &frame.lines {
            self.rows[usize::from(*row)] = line.clone();
        }
    }

    /// 取一帧应用到镜像，再逐行核对镜像与终端中对应的行。
    fn check(&mut self, t: &mut Terminal) {
        if let Some(frame) = t.take_frame() {
            self.apply(&frame);
        }
        for r in 0..t.rows() {
            assert_eq!(self.rows[r], t.line(r), "第 {r} 行和帧还原的不一样");
        }
    }
}

/// 喂进一条完整的命令：提示符 `A`、命令 `B`、开始运行 `C`、结束 `D`。
fn command(t: &mut Terminal, cmd: &str, output: &str, exit: i32) {
    let url = cmd.replace(' ', "%20");
    feed(
        t,
        &format!(
            "\x1b]133;A\x07$ \x1b]133;B\x07{cmd}\r\n\x1b]133;C;nonce={NONCE};cmdline_url={url}\x07{output}\x1b]133;D;{exit}\x07"
        ),
    );
}

#[test]
fn conpty_repaint_cannot_overwrite_scrollback_after_resize() {
    for cols in [10, 8] {
        let mut t = term(10, 3);
        feed(&mut t, "1\r\n2\r\n3\r\n4\r\n$ ");

        t.resize_keeping_history(size(cols, 6));
        assert_eq!(history_text(&t), ["1", "2"]);
        feed(&mut t, "\x1b[H3\x1b[K\r\n4\x1b[K\r\n$ \x1b[K");
        t.resize_keeping_history(size(10, 3));

        assert_eq!(history_text(&t), ["1", "2"]);
        assert_eq!(t.screen_text(), "3\n4\n$");
    }
}

/// 核对宽字符的两半成对：前半之后紧跟后半，后半之前紧挨前半，且格宽与字符宽度一致。
fn consistent(t: &Terminal, context: &str) {
    for screen in [&t.emu.primary, &t.emu.alternate] {
        for (r, line) in screen.rows.iter().enumerate() {
            assert_eq!(line.cells.len(), t.cols(), "{context}：第 {r} 行格数不对");
            for (c, cell) in line.cells.iter().enumerate() {
                let wide = cell.attrs.has(row::WIDE);
                if !cell.attrs.has(row::SPACER) {
                    assert_eq!(
                        wide,
                        crate::term::width::char_width(cell.ch) == 2,
                        "{context}：第 {r} 行第 {c} 格的宽度标记不对"
                    );
                }
                let next_spacer = line
                    .cells
                    .get(c + 1)
                    .is_some_and(|n| n.attrs.has(row::SPACER));
                assert_eq!(
                    wide, next_spacer,
                    "{context}：第 {r} 行第 {c} 格的宽字符不成对"
                );
                if cell.attrs.has(row::SPACER) {
                    assert!(
                        c > 0 && line.cells[c - 1].attrs.has(row::WIDE),
                        "{context}：第 {r} 行第 {c} 格"
                    );
                }
            }
        }
    }
}

/// 简单的伪随机数（xorshift），给定种子时序列固定，测试可重复。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// 随机拼接的输入（大量转义序列片段、宽字符、组合字符、控制字符）与随机改尺寸、清屏混合：
/// 要求不 panic，光标不出界，每一帧还原出的屏幕与终端一致。
#[test]
fn random_input_never_breaks_the_grid() {
    const PIECES: &[&str] = &[
        "a",
        "Z",
        " ",
        "中",
        "😀",
        "\u{301}",
        "\r",
        "\n",
        "\t",
        "\x08",
        "\x1b",
        "\x1b[",
        "\x1b[?",
        "1",
        "3",
        "9",
        ";",
        ":",
        "2",
        "5",
        "m",
        "H",
        "J",
        "K",
        "L",
        "M",
        "P",
        "@",
        "X",
        "r",
        "S",
        "T",
        "h",
        "l",
        "A",
        "B",
        "C",
        "D",
        "G",
        "d",
        "b",
        "u",
        "\x1b[?1049h",
        "\x1b[?1049l",
        "\x1b[?7l",
        "\x1b[?7h",
        "\x1b[?6h",
        "\x1b[4h",
        "\x1b7",
        "\x1b8",
        "\x1bM",
        "\x1bD",
        "\x1b(0",
        "\x1b(B",
        "\x1b]8;;x\x07",
        "\x1b]8;;\x07",
        "\x1b]133;A\x07",
        "\x1b]133;D;2\x07",
        "\x1b[38:2::1:2:3m",
        "\x1b[58;5;3m",
        "\x1b[3J",
        "\x1bc",
        "\x1b#8",
        "\x1bP$qm\x1b\\",
    ];

    for seed in 1..=150u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let mut t = Terminal::new(1 + rng.below(30), 1 + rng.below(12), 50);
        let mut mirror = Mirror::default();

        for step in 0..60 {
            let mut chunk = String::new();
            for _ in 0..rng.below(80) {
                let piece = PIECES[rng.below(PIECES.len())];
                chunk.push_str(piece);
                t.feed(piece.as_bytes());
                consistent(&t, &format!("种子 {seed}：{chunk:?}"));
            }
            if step % 7 == 6 {
                let before = t.screen_text();
                let new = size(1 + rng.below(30) as u16, 1 + rng.below(12) as u16);
                t.resize(new);
                consistent(&t, &format!("种子 {seed}：{before:?} 改成 {new:?}"));
            }
            if rng.below(4) == 0 {
                t.clear();
                consistent(&t, &format!("种子 {seed}：清屏"));
            }

            let (row, col) = t.cursor();
            assert!(row < t.rows() && col < t.cols(), "种子 {seed}：光标出界");
            for r in 0..t.rows() {
                let line = t.line(r);
                assert!(
                    row::line_cells(&line) <= t.cols(),
                    "种子 {seed}：第 {r} 行超宽"
                );
            }
            mirror.check(&mut t);
            let _ = t.take_events();
            let _ = t.take_responses();
        }
    }
}
