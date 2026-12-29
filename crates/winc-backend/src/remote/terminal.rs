//! 经连接运行的终端：对端的服务进程以 `terminal` 为参数再次运行自身，由它打开伪终端并在其中运行
//! 命令。
//!
//! 那个进程的标准输入是一串消息，第一条是 [`START`]，格式见 [`encode`]。标准输出是伪终端的输出，
//! 不作改动。标准错误报告写进伪终端的输入字节数，每次是一个小端 `u32`。标准输入结束（取消命令、
//! 连接断开）时挂断终端，到期仍未退出的程序强制结束。

#[cfg(unix)]
mod pty;

use std::io::{self, Write};

#[cfg(unix)]
pub use pty::serve_terminal;

use super::running::start;
use super::{Exec, Feed, Running};
use crate::Target;

/// 终端的尺寸：列数、行数、宽和高（像素）。
pub type TerminalSize = [u16; 4];

/// 运行命令：载荷是尺寸，其后是命令。
const START: u8 = 0;
/// 写进伪终端的字节。
const INPUT: u8 = 1;
/// 尺寸变化：载荷是新尺寸。
const RESIZE: u8 = 2;

/// 把一条消息写到 `out`：类型，载荷 `parts` 的总长度（小端 `u32`），载荷。
fn encode(out: &mut impl Write, kind: u8, parts: [&[u8]; 2]) -> io::Result<()> {
    let len = (parts[0].len() + parts[1].len()) as u32;
    let message = [&[kind][..], &len.to_le_bytes(), parts[0], parts[1]].concat();
    out.write_all(&message)
}

/// 尺寸的编码：四个小端 `u16`。
fn encode_size(size: TerminalSize) -> [u8; 8] {
    let mut bytes = [0; 8];
    for (to, value) in bytes.as_chunks_mut().0.iter_mut().zip(size) {
        *to = value.to_le_bytes();
    }
    bytes
}

/// 终端的输入端，见 [`open_terminal`]。丢弃时终端关闭。
pub struct TerminalInput(Feed);

impl TerminalInput {
    /// 写入按键和粘贴的内容。
    ///
    /// # Errors
    ///
    /// 连接已中断时返回 [`io::ErrorKind::BrokenPipe`]。
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        encode(&mut self.0, INPUT, [bytes, &[]])
    }

    /// 修改终端的尺寸。
    ///
    /// # Errors
    ///
    /// 同 [`TerminalInput::write`]。
    pub fn resize(&mut self, size: TerminalSize) -> io::Result<()> {
        encode(&mut self.0, RESIZE, [&encode_size(size), &[]])
    }
}

/// 在 Unix 主机 `target` 上打开终端，由用户的 shell 在其中运行 `command`，与 `ssh -t` 运行它时
/// 相同。返回读取终端输出的 [`Running`] 和输入端。
///
/// 读取输出期间，对端每写进伪终端一段输入就以字节数调用 `written`。对端打不开终端时错误说明在输出
/// 中，退出码不为 0。命令被信号结束时退出码与 `ssh` 一样是 255。
///
/// # Errors
///
/// 没有连接、当前线程不允许等待或连接中断时返回连接的错误。
pub fn open_terminal(
    target: &Target,
    size: TerminalSize,
    command: &[u8],
    mut written: impl FnMut(usize) + Send + 'static,
) -> io::Result<(Running, TerminalInput)> {
    let mut first = Vec::new();
    encode(&mut first, START, [&encode_size(size), command])?;
    // `ssh` 和 `docker exec` 分配终端时给出的 `TERM` 不同。
    let term = match target.is_container() {
        true => "xterm",
        false => "xterm-256color",
    };
    let mut exec = Exec::this_server().arg("terminal").env("TERM", term);
    if !super::env(target)
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("COLORTERM"))
    {
        exec = exec.env("COLORTERM", "truecolor");
    }
    let exec = exec.stdin(first).keep_stdin();
    let mut running = start(target, exec)?;
    let mut counts = Vec::new();
    running.forward_stderr(move |bytes| {
        counts.extend_from_slice(bytes);
        let (whole, rest) = counts.as_chunks::<4>();
        if !whole.is_empty() {
            written(whole.iter().map(|n| u32::from_le_bytes(*n) as usize).sum());
            counts = rest.to_vec();
        }
    });
    let input = TerminalInput(running.input());
    Ok((running, input))
}
