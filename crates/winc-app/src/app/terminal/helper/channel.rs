//! 经编辑器到远端主机的连接运行的终端：在辅助进程和连接之间传送输入和输出，不经过界面线程。
//!
//! 每个终端有两个线程：读线程打开终端，把输出交给辅助进程。写线程把输入和新尺寸写到连接，网络
//! 停滞时只有它等待。终端关闭、辅助进程退出时处理函数被丢弃，两个线程随之结束。

use std::io::{self, Read};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

use winc_backend::Target;
use winc_backend::remote::{Stopper, TerminalInput, open_terminal};
use winc_pty::client::{Client, RemoteHandler, Sender};
use winc_pty::protocol::{RemoteEvent, RemoteRequest, Size, ToHelper};

/// 已交给辅助进程、还没有处理完的输出的字节上限（256 KiB）：达到时不再读取，对端随之停止发送。
const OUTPUT_WINDOW: usize = 256 << 10;

/// 没有得到退出码（对端的进程被结束）时的退出码，与 `ssh` 相同。
const NO_CODE: i32 = 255;

/// 在 `target` 上新建的终端是否经编辑器的连接运行，不再启动 `ssh`。
///
/// Windows 上的 `ssh` 不能共用已有的连接，用密码登录时每个终端都要再输入一次。其他系统上的 `ssh`
/// 可以共用。还没有连接时、Windows 主机上、本机容器和本机 WSL 发行版中不适用。
pub(super) fn uses_connection(target: &Target) -> bool {
    cfg!(windows)
        && target.ssh_target().is_some()
        && winc_backend::remote::is_connected(target)
        && winc_backend::remote::host(target).is_some_and(|host| !host.is_windows())
}

/// 发出新建终端的消息 `spawn`。给出 `target` 时 `spawn` 的最后一个参数是在它上面运行的命令，经
/// 编辑器的连接运行（见 [`uses_connection`]）。
pub(super) fn start(client: &Client, target: Option<Target>, spawn: ToHelper) {
    let message = match (target, spawn) {
        (
            Some(target),
            ToHelper::Spawn {
                tab,
                mut args,
                scrollback,
                size,
                banner,
                replay,
                record,
                ..
            },
        ) => {
            let helper = Helper {
                sender: client.sender(),
                tab,
            };
            client.serve_remote(tab, handler(target, helper));
            ToHelper::SpawnRemote {
                tab,
                command: args.pop().unwrap_or_default(),
                scrollback,
                size,
                banner,
                replay,
                record,
            }
        }
        (_, spawn) => spawn,
    };
    client.send(&message);
}

/// 辅助进程中的终端 `tab`。
#[derive(Clone)]
struct Helper {
    sender: Sender,
    tab: u16,
}

impl Helper {
    fn send(&self, event: RemoteEvent) {
        let tab = self.tab;
        self.sender.send(&ToHelper::Remote { tab, event });
    }
}

/// 一个终端的各个线程共用的状态。
#[derive(Default)]
struct Channel {
    state: Mutex<State>,
    /// `state` 变化时通知。
    changed: Condvar,
}

#[derive(Default)]
struct State {
    /// 等待写到连接的输入，不超过辅助进程允许在途的字节数。
    input: Vec<u8>,
    /// 等待写到连接的新尺寸，只保留最后一个。
    size: Option<Size>,
    /// 已交给辅助进程、还没有处理完的输出字节数。
    unread: usize,
    /// 终端是否已经关闭或结束。
    closed: bool,
    /// 结束远端的命令，打开终端之后才有。
    stopper: Option<Stopper>,
}

impl Channel {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 等到 `ready` 成立，终端关闭时返回 [`io::ErrorKind::Interrupted`]。
    fn wait(&self, ready: impl Fn(&State) -> bool) -> io::Result<MutexGuard<'_, State>> {
        let state = (self.changed)
            .wait_while(self.lock(), |state| !state.closed && !ready(state))
            .unwrap_or_else(PoisonError::into_inner);
        match state.closed {
            true => Err(io::ErrorKind::Interrupted.into()),
            false => Ok(state),
        }
    }

    /// 关闭终端：结束远端的命令和两个线程。不等待网络。
    fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        if let Some(stopper) = state.stopper.take() {
            stopper.stop();
        }
        self.changed.notify_all();
    }
}

/// 由处理函数持有，随它丢弃时关闭终端。
struct CloseOnDrop(Arc<Channel>);

impl Drop for CloseOnDrop {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// 返回处理 `target` 上的终端的请求的函数，变化告诉 `helper`。
fn handler(target: Target, helper: Helper) -> RemoteHandler {
    let guard = CloseOnDrop(Arc::default());
    Box::new(move |request| {
        let channel = &guard.0;
        let mut state = channel.lock();
        match request {
            RemoteRequest::Start { command, size } => {
                let (target, to, channel) = (target.clone(), helper.clone(), Arc::clone(channel));
                let spawned =
                    thread::Builder::new()
                        .name("winc 远端终端读".into())
                        .spawn(move || {
                            let code = relay(&target, size, &command, &channel, &to);
                            channel.close();
                            to.send(RemoteEvent::End(code.ok()));
                        });
                if spawned.is_err() {
                    helper.send(RemoteEvent::End(None));
                }
            }
            RemoteRequest::Input(bytes) => state.input.extend(bytes),
            RemoteRequest::Resize(size) => state.size = Some(size),
            RemoteRequest::Read(count) => {
                state.unread = state.unread.saturating_sub(count as usize);
            }
            RemoteRequest::Close => {}
        }
        channel.changed.notify_all();
    })
}

/// 打开终端并把输出交给 `helper`，直到命令结束，返回退出码。连接断开或终端关闭时返回错误。
fn relay(
    target: &Target,
    size: Size,
    command: &[u8],
    channel: &Arc<Channel>,
    helper: &Helper,
) -> io::Result<i32> {
    let to = helper.clone();
    let written = move |count| to.send(RemoteEvent::Written(count as u32));
    let (mut output, input) = open_terminal(target, dimensions(size), command, written)?;
    // 打开期间终端可能已经关闭。
    channel.wait(|_| true)?.stopper = Some(output.stopper());
    let writer = Arc::clone(channel);
    thread::Builder::new()
        .name("winc 远端终端写".into())
        .spawn(move || write(input, &writer))?;

    let mut buf = vec![0; 32 << 10];
    loop {
        let count = output.read(&mut buf)?;
        if count == 0 {
            return Ok(output.code().flatten().unwrap_or(NO_CODE));
        }
        channel.wait(|state| state.unread < OUTPUT_WINDOW)?.unread += count;
        helper.send(RemoteEvent::Output(buf[..count].to_vec()));
    }
}

/// 把输入和新尺寸写到连接，直到终端关闭或连接断开。连接断开由读线程报告。
fn write(mut to: TerminalInput, channel: &Channel) {
    let changed = |state: &State| !state.input.is_empty() || state.size.is_some();
    while let Ok(mut state) = channel.wait(changed) {
        let (input, size) = (std::mem::take(&mut state.input), state.size.take());
        drop(state);
        let resized = size.map_or(Ok(()), |size| to.resize(dimensions(size)));
        if resized
            .and_then(|()| match input.is_empty() {
                true => Ok(()),
                false => to.write(&input),
            })
            .is_err()
        {
            return;
        }
    }
}

fn dimensions(size: Size) -> [u16; 4] {
    [size.cols, size.rows, size.width, size.height]
}
