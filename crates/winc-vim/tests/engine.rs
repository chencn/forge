//! 状态机的手写测试：模式的切换、未完成的按键、撤销分组、只读文档、折叠、剪贴板、窗口与
//! 显示行的动作等录制覆盖不到的行为。

mod common;

use winc_core::{Lines, Selection};
use winc_vim::Host;
use winc_vim::{Clipboard, Message, Mode, Shared, Vim};

use common::{TestHost, feed};

/// 一次测试的状态：宿主、窗口的状态与共用的状态。
struct Session {
    host: TestHost,
    vim: Vim,
    shared: Shared,
}

impl Session {
    /// 创建文本为 `text`（各行以 `\n` 连接，末尾另加换行符）、光标在开头的状态。
    fn new(text: &str) -> Self {
        Self {
            host: TestHost::new(&format!("{text}\n")),
            vim: Vim::default(),
            shared: Shared::default(),
        }
    }

    /// 输入按键记法 `keys`。
    fn keys(&mut self, keys: &str) -> &mut Self {
        feed(&mut self.vim, &mut self.shared, &mut self.host, keys);
        self
    }

    /// 返回去掉末尾换行符的文本。
    fn text(&self) -> String {
        let text = self.host.text();
        text.strip_suffix('\n').unwrap_or(&text).to_owned()
    }

    /// 返回光标的行号与列号。
    fn caret(&self) -> (usize, usize) {
        self.host.rope.pos_to_line_col(self.vim.caret(&self.host))
    }
}

#[test]
fn moving_the_caret_while_inserting_starts_a_new_unit_and_a_new_record() {
    let mut s = Session::new("....");
    s.keys("iab");
    assert_eq!(s.host.groups, 1);
    // 宿主移动了光标（方向键、鼠标）。
    s.host.selection = Selection::point(4);
    s.vim.insert_moved(&mut s.host);
    s.keys("cd<Esc>");
    assert_eq!((s.text().as_str(), s.host.groups), ("ab..cd..", 0));
    // 点重复只重放移动之后的输入。
    s.keys("$.");
    assert_eq!(s.text(), "ab..cd.cd.");
    s.keys("u");
    s.keys("u");
    assert_eq!(s.text(), "ab....");
    s.keys("u");
    assert_eq!(s.text(), "....");
}

#[test]
fn folded_lines_move_and_operate_as_one() {
    let mut s = Session::new("a\nb\nc\nd\ne");
    s.host.folds = vec![(1, 3)];
    s.keys("Vj");
    assert_eq!(s.host.selection, Selection::new(0, 8));
    s.keys("<Esc>gg");
    s.keys("j");
    assert_eq!(s.caret(), (1, 0));
    s.keys("j");
    assert_eq!(s.caret(), (4, 0));
    s.keys("k");
    assert_eq!(s.caret(), (1, 0));
    s.keys("yy");
    assert_eq!(s.shared.registers.get(None).unwrap().text, "b\nc\nd");
    s.keys("ggjp");
    assert_eq!(s.text(), "a\nb\nc\nd\nb\nc\nd\ne");
    s.keys("u");
    s.keys("ggjdd");
    assert_eq!(s.text(), "a\ne");
}

#[test]
fn the_clipboard_follows_the_plus_register_and_the_sync_mode() {
    let mut s = Session::new("one\ntwo");
    s.keys("\"+yy");
    assert_eq!(s.host.clipboard.as_deref(), Some("one\n"));
    // 读回相同的文本时保留按行的类型；其他程序写入的文本按内容判断。
    s.keys("\"+p");
    assert_eq!(s.text(), "one\none\ntwo");
    s.host.clipboard = Some("xy".into());
    s.keys("\"*P");
    assert_eq!(s.text(), "one\nxyone\ntwo");
    s.host.clipboard = None;
    s.host.messages.clear();
    s.keys("\"+p");
    assert_eq!(s.host.messages, [Message::EmptyRegister('+')]);

    // 只同步复制：删除不覆盖剪贴板。
    s.shared.clipboard = Clipboard::Yank;
    s.keys("yl");
    assert_eq!(s.host.clipboard.as_deref(), Some("y"));
    s.keys("dd");
    assert_eq!(s.host.clipboard.as_deref(), Some("y"));
    s.keys("\"ayl");
    assert_eq!(s.host.clipboard.as_deref(), Some("y"));

    // 全部同步：删除写入剪贴板，粘贴读取剪贴板。
    s.shared.clipboard = Clipboard::Always;
    s.keys("x");
    assert_eq!(s.host.clipboard.as_deref(), Some("t"));
    s.host.clipboard = Some("from outside".into());
    s.keys("P");
    assert_eq!(s.text(), "one\nfrom outsidewo");
}

#[test]
fn counts_that_would_generate_too_much_text_are_refused() {
    let mut s = Session::new("one");
    s.keys("yy99999999p");
    assert_eq!(s.host.messages, [Message::TooLarge]);
    assert_eq!(s.text(), "one");
    s.host.messages.clear();
    s.keys("V999999999>");
    assert_eq!(s.host.messages, [Message::TooLarge]);
    // 重复输入超过上限时只执行一次；空的输入不重复。
    s.keys("<Esc>999999999ix<Esc>");
    assert_eq!(s.text(), "xone");
    s.keys("999999999i<Esc>");
    s.keys("999999999o<Esc>");
    assert_eq!(s.text(), "xone\n");
    // 次数极大的动作在有限的步数内结束。
    s.keys("999999999w999999999b999999999l999999999h999999999j999999999k");
    assert_eq!(s.caret(), (0, 0));
    s.keys("999999999x");
    assert_eq!(s.text(), "\n");
}

#[test]
fn display_line_motions_follow_the_wrapping() {
    // 每 10 个字符一个显示行：第一行占三个显示行。
    let mut s = Session::new("0123456789abcdefghijABCDE\nxy\nlast line here");
    s.host.wrap = Some(10);
    s.keys("3l");
    s.keys("gj");
    assert_eq!(s.caret(), (0, 13));
    s.keys("gj");
    assert_eq!(s.caret(), (0, 23));
    s.keys("g0");
    assert_eq!(s.caret(), (0, 20));
    s.keys("g$");
    assert_eq!(s.caret(), (0, 24));
    s.keys("gk");
    s.keys("g$");
    assert_eq!(s.caret(), (0, 19));
    s.keys("gm");
    assert_eq!(s.caret(), (0, 15));
    s.keys("g0dg$");
    assert_eq!(s.text(), "0123456789ABCDE\nxy\nlast line here");
    // `j`、`k` 仍按文本行移动。
    s.keys("ggj");
    assert_eq!(s.caret(), (1, 0));
    s.keys("3gj");
    assert_eq!(s.caret(), (2, 10));
}

#[test]
fn every_cursor_runs_the_command_and_registers_keep_each_piece() {
    let mut s = Session::new("one two\nabc def\nxyz");
    let points = |at: &[usize]| at.iter().map(|pos| Selection::point(*pos)).collect();
    s.host.set_selections(points(&[0, 8, 16]), 0);
    // 移动与删除在每个光标上各执行一次。
    s.keys("w");
    assert_eq!(
        s.host.selections(),
        [
            Selection::point(4),
            Selection::point(12),
            Selection::point(18)
        ]
    );
    s.host.set_selections(points(&[0, 8, 16]), 0);
    s.keys("x");
    assert_eq!(s.text(), "ne two\nbc def\nyz");
    assert_eq!(s.host.selections().len(), 3);

    // 各光标删除的文本逐个对应地粘贴回去。
    let content = s.shared.registers.get(None).unwrap().clone();
    assert_eq!(content.text, "o\na\nx");
    s.keys("P");
    assert_eq!(s.text(), "one two\nabc def\nxyz");

    // 插入对全部光标生效；离开时各自左移，一次撤销还原。
    s.keys("iZ<Esc>");
    assert_eq!(s.text(), "Zone two\nZabc def\nZxyz");
    assert_eq!(s.host.selections().len(), 3);
    assert_eq!(s.vim.mode(), Mode::Normal);
    s.keys("u");
    assert_eq!(s.text(), "one two\nabc def\nxyz");

    // 光标数与寄存器的行数不同时，每个光标粘贴全部内容。
    s.host.set_selections(points(&[0, 8]), 0);
    s.keys("P");
    assert_eq!(s.text(), "o\na\nxone two\no\na\nxabc def\nxyz");

    // 按行的命令在同一行的几个光标上只执行一次，不波及下一行。
    let mut s = Session::new("one two\nabc\nxyz\nend");
    s.host.set_selections(points(&[0, 4, 9]), 0);
    s.keys("dd");
    assert_eq!(s.text(), "xyz\nend");
}

#[test]
fn replace_mode_restores_what_it_overwrote_and_ends_at_the_line_end() {
    let mut s = Session::new("abc\nxy");
    s.keys("R");
    assert!(s.vim.is_replace());
    assert_eq!(s.vim.mode(), Mode::Insert);
    s.keys("12345");
    assert_eq!(s.text(), "12345\nxy");
    // 退格依次还原：行尾之后键入的字符被删除，被覆盖的字符恢复。
    s.keys("<BS><BS><BS>");
    assert_eq!(s.text(), "12c\nxy");
    s.keys("<BS><BS><BS>");
    assert_eq!((s.text().as_str(), s.caret()), ("abc\nxy", (0, 0)));
    s.keys("<Esc>");
    assert!(!s.vim.is_replace());

    // 宿主送来的文字同样覆盖已有的字符。
    s.keys("R");
    s.vim.overtype(&mut s.host, "ZZ");
    s.keys("<Esc>");
    assert_eq!(s.text(), "ZZc\nxy");
    // 只读文档不进入替换模式。
    s.host.read_only = true;
    s.keys("R");
    assert_eq!(s.vim.mode(), Mode::Normal);
}

#[test]
fn pasting_a_block_over_a_block_undoes_in_one_step() {
    let original = "abcdefgh\nij\nklmnopqrst";
    let mut s = Session::new(original);
    s.keys("2l<C-v>jly<C-v>jj2lp");
    assert_eq!(s.text(), "abcfgh\nij\nklpqrst");
    assert_eq!(s.caret(), (0, 2));
    assert_eq!(s.host.groups, 0);

    // 一次撤销恢复被替换的原块与插入的内容，重做再恢复粘贴结果。
    s.keys("u");
    assert_eq!((s.text().as_str(), s.caret()), (original, (0, 2)));
    assert_eq!(s.host.groups, 0);
    s.keys("<C-r>");
    assert_eq!(s.text(), "abcfgh\nij\nklpqrst");
}
