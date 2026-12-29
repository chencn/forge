//! 命令行、宏与映射的手写测试：录制覆盖不到的行为（失败时中止、上限、逐处确认、交给宿主
//! 的命令、选项、映射的等待与超时）。

mod common;

use std::time::Duration;

use winc_core::Lines;
use winc_vim::Mode;
use winc_vim::{AppCommand, Host, Mapped, Mapping, Message};
use winc_vim::{Shared, Vim, notation};

use common::{TestHost, feed};

/// 一次测试的状态：宿主、窗口的状态与共用的状态。
struct Session {
    host: TestHost,
    vim: Vim,
    shared: Shared,
}

impl Session {
    /// 创建文本为 `text`（末尾另加换行符）、光标在开头的状态。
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

    /// 输入命令行 `line` 并回车。
    fn ex(&mut self, line: &str) -> &mut Self {
        self.keys(":");
        self.vim
            .prompt_submit(&mut self.shared, &mut self.host, line);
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

    /// 取出宿主收到的提示。
    fn messages(&mut self) -> Vec<Message> {
        std::mem::take(&mut self.host.messages)
    }

    /// 返回寄存器 `name` 的文本。
    fn register(&self, name: char) -> String {
        let content = self.shared.registers.get(Some(name));
        content
            .map(|content| content.text.clone())
            .unwrap_or_default()
    }
}

#[test]
fn errors_are_reported_and_leave_the_text_alone() {
    let mut s = Session::new("one\ntwo\nthree");
    for (line, message) in [
        ("zzz", Message::BadCommand),
        ("9d", Message::BadRange),
        ("3,1d", Message::BadRange),
        ("'q", Message::NoMark('q')),
        ("d 0", Message::BadArgument),
        ("&&", Message::NoSubstitute),
        ("s/zzz/x/", Message::NotFound),
        ("g/zzz/d", Message::NotFound),
        ("set nosuch", Message::UnknownOption("nosuch".into())),
        ("m 2,3 x", Message::BadArgument),
    ] {
        s.ex(line);
        assert_eq!(s.messages(), [message], "{line}");
        assert_eq!(s.text(), "one\ntwo\nthree", "{line}");
    }
    // 两个地址相同的合并不执行，最后一行上的合并失败；光标都移到该行。
    s.keys("gg").ex("2,2j");
    assert_eq!((s.caret(), s.messages()), ((1, 0), vec![]));
    s.keys("gg").ex("$j");
    assert_eq!((s.text().as_str(), s.caret()), ("one\ntwo\nthree", (2, 0)));

    s.host.read_only = true;
    s.ex("d");
    assert_eq!(s.messages(), [Message::ReadOnly]);
    s.ex("1,2y");
    assert_eq!(
        (s.register('0').as_str(), s.messages()),
        ("one\ntwo", vec![])
    );
}

#[test]
fn sort_unique_keeps_distinct_lines_with_equal_sort_keys() {
    let mut s = Session::new("2 b\n1 a\n1 b\n1 b");
    s.ex("sort nu");
    assert_eq!(s.text(), "1 a\n1 b\n2 b");
}

#[test]
fn edits_do_not_run_on_a_bad_pattern_or_after_a_command_left_to_the_host() {
    let mut s = Session::new("one\ntwo\nthree");
    for (line, message, apps) in [
        (r"v/\1/d", Message::BadArgument, 0),
        ("w copy.txt | %d", Message::Unsupported, 1),
        ("bn | %d", Message::Unsupported, 1),
    ] {
        s.ex(line);
        assert_eq!(s.messages(), [message], "{line}");
        assert_eq!(s.text(), "one\ntwo\nthree", "{line}");
        assert_eq!(std::mem::take(&mut s.host.apps).len(), apps, "{line}");
    }
    // 之后的按键不受影响。
    s.keys("x");
    assert_eq!(s.text(), "ne\ntwo\nthree");
}

#[test]
fn pending_writes_and_jumps_keep_the_source_text() {
    let mut s = Session::new("one\ntwo");
    s.keys("x");
    for line in ["w copy.txt | undo", "normal 'Add", "normal gtu"] {
        s.ex(line);
        assert_eq!(s.text(), "ne\ntwo", "{line}");
        assert_eq!(s.messages(), [Message::Unsupported], "{line}");
    }
    s.keys("u").ex("bn | redo");
    assert_eq!(s.text(), "one\ntwo");
    assert_eq!(s.messages(), [Message::Unsupported]);
}

#[test]
fn playback_stops_at_the_limits() {
    let mut s = Session::new("@a");
    s.vim.limit_playback(10_000, Duration::from_secs(60));
    // 寄存器的内容是执行自身：只有上限能结束回放。
    s.keys("\"ay$@a");
    assert_eq!(s.messages(), [Message::Interrupted]);
    assert_eq!(s.vim.mode(), Mode::Normal);
    // 之后的按键不受影响。
    s.keys("x");
    assert_eq!(s.text(), "a");

    // 时间的上限；已完成的部分是一个撤销单元。
    let mut s = Session::new("one\ntwo");
    s.vim.limit_playback(usize::MAX, Duration::ZERO);
    s.keys("qaA!<Esc>q");
    s.host.messages.clear();
    s.keys("1000@a");
    assert_eq!(s.messages(), [Message::Interrupted]);
    let done = s.text();
    assert!(done.starts_with("one!!") && done.len() < 1000, "{done}");
    s.keys("u");
    assert_eq!(s.text(), "one!\ntwo");

    // 次数使队列超过上限时不执行。
    let mut s = Session::new("one");
    s.keys("qaxq").keys("ix<Esc>");
    s.host.messages.clear();
    s.keys("999999999@a");
    assert_eq!(
        (s.text().as_str(), s.messages()),
        ("xne", vec![Message::TooLarge])
    );

    // 逐行执行的命令同样受限。
    let mut s = Session::new("a\na\na\na\na\na\na\na");
    s.vim.limit_playback(7, Duration::from_secs(60));
    s.ex("g/a/normal Ax");
    assert_eq!(s.messages(), [Message::Interrupted]);
    assert!(s.text().starts_with("ax\nax\n") && s.text().ends_with("\na"));
    s.keys("u");
    assert_eq!(s.text(), "a\na\na\na\na\na\na\na");
}

#[test]
fn substitutions_can_be_confirmed_one_by_one() {
    let mut s = Session::new("a b a\na a\nb a");
    s.ex("%s/a/X/gc");
    assert_eq!(s.vim.confirming(), Some("X"));
    // 当前询问的匹配显示为选区；撤销分组到确认结束为止。
    assert_eq!((s.host.selection.anchor, s.host.selection.head), (0, 1));
    assert_eq!(s.host.groups, 1);
    s.keys("y");
    assert_eq!(
        (s.text().as_str(), s.host.selection.anchor),
        ("X b a\na a\nb a", 4)
    );
    // 没有定义的按键不结束确认。
    s.keys("nzy");
    assert_eq!(s.text(), "X b a\nX a\nb a");
    s.keys("q");
    assert_eq!((s.vim.confirming(), s.host.groups), (None, 0));
    assert_eq!((s.vim.mode(), s.caret()), (Mode::Normal, (1, 2)));
    s.keys("u");
    assert_eq!(s.text(), "a b a\na a\nb a");

    // `a` 替换余下的全部，`l` 替换一处后结束，`Esc` 结束。
    s.ex("%s/a/XX/gc").keys("na");
    assert_eq!(
        (s.text().as_str(), s.vim.confirming()),
        ("a b XX\nXX XX\nb XX", None)
    );
    assert_eq!(s.messages(), [Message::Substituted { count: 4, lines: 0 }]);
    s.keys("u").ex("%s/a//gc").keys("l");
    assert_eq!(s.text(), " b a\na a\nb a");
    s.keys("u").ex("%s/a/-/c").keys("<Esc>");
    assert_eq!(
        (s.text().as_str(), s.vim.confirming()),
        ("a b a\na a\nb a", None)
    );

    // 选区被其他操作改动时确认结束。
    s.ex("%s/a/-/gc").keys("y");
    s.host.set_selection(winc_core::Selection::point(3));
    s.vim.sync(&mut s.host);
    assert_eq!((s.vim.confirming(), s.host.groups), (None, 0));
    assert_eq!(s.text(), "- b a\na a\nb a");
}

fn mapping(mode: Mode, keys: &str, to: &str) -> Mapping {
    Mapping {
        mode,
        keys: notation::parse(keys),
        to: Mapped::Keys(notation::parse(to)),
    }
}

#[test]
fn mappings_wait_for_more_keys_and_do_not_recurse() {
    let mut s = Session::new("one two\nthree");
    s.shared.set_mappings(vec![
        mapping(Mode::Insert, "jk", "<Esc>"),
        mapping(Mode::Normal, "Y", "y$"),
        mapping(Mode::Normal, "x", "dd"),
        mapping(Mode::Normal, "dd", "x"),
        mapping(Mode::Normal, ",w", "dw"),
        mapping(Mode::Normal, ",", "j"),
        mapping(Mode::OperatorPending, "L", "$"),
        mapping(Mode::Visual, "Q", "d"),
        Mapping {
            mode: Mode::Normal,
            keys: notation::parse("gs"),
            to: Mapped::Command("Save".into()),
        },
    ]);
    // 插入模式下等待中的字符先显示，匹配之后撤回。
    s.keys("ij");
    assert!(s.vim.awaits_mapping());
    assert_eq!(
        (s.text().as_str(), s.vim.mode()),
        ("jone two\nthree", Mode::Insert)
    );
    s.keys("k");
    assert!(!s.vim.awaits_mapping());
    assert_eq!(
        (s.text().as_str(), s.vim.mode()),
        ("one two\nthree", Mode::Normal)
    );
    // 没有匹配时已显示的字符留下，后面的按键按原样处理。
    s.keys("ijx<Esc>");
    assert_eq!(s.text(), "jxone two\nthree");
    // 等待超时：已显示的字符留下。
    s.keys("uij");
    s.vim.timeout(&mut s.shared, &mut s.host);
    assert!(!s.vim.awaits_mapping());
    s.keys("<Esc>");
    assert_eq!(s.text(), "jone two\nthree");

    // 右侧的按键不再经过映射：`x` 执行 `dd`，`dd` 执行 `x`。
    s.keys("uggx");
    assert_eq!(s.text(), "three");
    s.keys("udd");
    assert_eq!(s.text(), "ne two\nthree");
    s.keys("uY");
    assert_eq!(s.register('0'), "one two");
    // 等待动作时的映射，以及可视模式的映射。
    s.keys("wdL");
    assert_eq!(s.text(), "one \nthree");
    s.keys("uggvjQ");
    assert_eq!(s.text(), "hree");
    // 一条映射是另一条的前缀：超时执行较短的一条，后续的按键选出较长的一条。
    s.keys("ugg,");
    assert!(s.vim.awaits_mapping());
    s.vim.timeout(&mut s.shared, &mut s.host);
    assert_eq!(s.caret(), (1, 0));
    s.keys("gg,w");
    assert_eq!(s.text(), "two\nthree");
    s.keys("u,l");
    assert_eq!(s.caret(), (1, 1));
    // 多键命令的参数不经过映射；右侧可以是宿主的命令。
    s.keys("ggfx").keys("rx");
    assert_eq!(s.text(), "xne two\nthree");
    s.keys("gs");
    assert_eq!(s.host.apps, [AppCommand::Run("Save".into())]);
    // `:normal` 经过映射，`:normal!` 不经过。
    s.keys("gg").ex("normal Y");
    assert_eq!(s.register('0'), "xne two");
    s.keys("j").ex("normal! Y");
    assert_eq!(s.register('0'), "three");
    // 宏按键入的按键记录，回放时经过映射。
    s.keys("uqaYq").keys("j@a");
    assert_eq!(
        (s.register('a').as_str(), s.register('0').as_str()),
        ("Y", "three")
    );
}

#[test]
fn writing_and_closing_never_fall_back_to_the_current_document() {
    let mut s = Session::new("one\ntwo");
    for line in [
        "w !sudo tee %",
        "%w !cat",
        "up !cat",
        "w >> log.txt",
        "w! >>log.txt",
        "wq other.txt",
        "x other.txt",
        "bd! 2",
        "2bd",
        "bd main.rs",
        "tabc 2",
    ] {
        s.ex(line);
        assert_eq!(s.host.apps, [], "{line}");
        assert_eq!(s.messages(), [Message::Unsupported], "{line}");
    }
    s.ex("w other.txt").ex("wq").ex("bd!");
    assert_eq!(s.host.apps.len(), 3);
}
