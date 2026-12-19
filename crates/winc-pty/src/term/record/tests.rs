//! 保存最近输出的测试：样式和折行写进另一个终端后还原，等输入的提示符和全屏程序的画面不保存。

use super::*;

/// shell 集成上报命令开始时附带的随机数。
const NONCE: &str = "0123456789abcdef";

#[test]
fn waiting_prompts_and_full_screen_programs_are_left_out() {
    let mut t = Terminal::new(20, 4, 100);
    t.set_nonce(NONCE.into());
    let run = |cmd: &str| format!("\x1b]133;B\x07{cmd}\r\n\x1b]133;C;nonce={NONCE}\x07");
    let prompt = "\x1b]133;A\x07$ ";
    t.feed(format!("{prompt}{}a\r\n\x1b]133;D;0\x07{prompt}", run("ls")).as_bytes());
    assert_eq!(t.recent_output(), b"$ ls\r\na\r\n");
    // 命令还在运行：提示符和命令都保存；备用屏上的画面不保存。
    t.feed(format!("{}working\r\n\x1b[?1049hfull screen", run("top")).as_bytes());
    assert_eq!(t.recent_output(), b"$ ls\r\na\r\n$ top\r\nworking\r\n");
}
