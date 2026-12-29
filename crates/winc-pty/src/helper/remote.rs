//! 程序在远端主机上运行的终端：没有本机的伪终端，输入和输出由主程序经它到那台主机的连接传送。
//!
//! 两个方向的字节都等对方确认：输入最多有 [`INPUT_WINDOW`] 没有写进远端的伪终端，其余留在
//! [`Tab::input`]。输出处理完才确认，主程序据此限制在途的字节数。

use super::*;

/// 已交给主程序、还没有写进远端伪终端的输入的字节上限（64 KiB）：程序不读输入时，大段粘贴的其余
/// 部分留在辅助进程里。
const INPUT_WINDOW: usize = 64 << 10;

/// 用户停止程序时报告的退出码，与挂断的 `ssh` 相同。
const STOPPED: i32 = 255;

/// 一个远端终端的传送状态。
pub(super) struct Remote {
    /// 待发给主程序的请求。
    pub(super) requests: Vec<RemoteRequest>,
    /// 已交给主程序、还没有写进远端伪终端的输入字节数。
    sent: usize,
    /// 命令结束后为它的退出码，连接断开时为 `Some(None)`。
    end: Option<Option<i32>>,
}

impl Remote {
    /// 把 `input` 开头不超过上限的部分交给主程序。
    pub(super) fn write(&mut self, input: &mut PendingInput) {
        let count = input.len().min(INPUT_WINDOW - self.sent);
        if count > 0 {
            let bytes = input.bytes()[..count].to_vec();
            self.requests.push(RemoteRequest::Input(bytes));
            self.sent += count;
            input.advance(count);
        }
    }

    /// 停止程序：不再接收输出，处理完已有的输出后报告退出。
    pub(super) fn stop(&mut self) {
        self.end.get_or_insert(Some(STOPPED));
    }
}

impl Helper {
    /// 新建远端的终端并请主程序运行 `command`，见 [`ToHelper::SpawnRemote`]。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_remote(
        &mut self,
        id: u16,
        mut command: Vec<u8>,
        scrollback: u32,
        size: Size,
        banner: &[u8],
        replay: &[u8],
        record: Option<PathBuf>,
    ) {
        if self.refuse_duplicate(id) {
            return;
        }
        let nonce = integration::set_remote_nonce(&mut command);
        let term = self.terminal(size, scrollback, banner, (replay, false), nonce);
        let mut tab = Tab::new(term, None, !banner.is_empty(), record);
        tab.remote = Some(Remote {
            requests: vec![RemoteRequest::Start { command, size }],
            sent: 0,
            end: None,
        });
        self.tabs.insert(id, tab);
        self.spawned = true;
    }

    /// 处理主程序转告的变化。
    pub(super) fn remote_event(&mut self, id: u16, event: RemoteEvent) {
        let Some(tab) = self.tabs.get_mut(&id) else {
            return;
        };
        let Some(remote) = &mut tab.remote else {
            return;
        };
        match event {
            RemoteEvent::Output(bytes) if remote.end.is_none() => tab.unfed.extend(bytes),
            RemoteEvent::Output(_) => {}
            RemoteEvent::Written(count) => {
                remote.sent = remote.sent.saturating_sub(count as usize);
                remote.write(&mut tab.input);
            }
            RemoteEvent::End(code) => {
                remote.end.get_or_insert(code);
            }
        }
    }

    /// 处理各个远端终端收到的输出并确认，输出处理完而命令已经结束时报告。
    pub(super) fn update_remote(&mut self) {
        let mut messages = Vec::new();
        for (&id, tab) in &mut self.tabs {
            if tab.remote.is_none() {
                continue;
            }
            let waiting = tab.unfed.len();
            read_output(tab, &mut self.buf, READ_BUDGET);
            let read = waiting - tab.unfed.len();
            let Some(remote) = &mut tab.remote else {
                continue;
            };
            if read > 0 {
                remote.requests.push(RemoteRequest::Read(read as u32));
            }
            let Some(end) = remote.end.filter(|_| tab.unfed.is_empty()) else {
                continue;
            };
            tab.remote = None;
            messages.push(FromHelper::Remote {
                tab: id,
                request: RemoteRequest::Close,
            });
            messages.push(match end {
                Some(code) => {
                    tab.exited(code);
                    FromHelper::Exited {
                        tab: id,
                        code,
                        signal: None,
                    }
                }
                None => {
                    tab.input.clear();
                    FromHelper::Disconnected { tab: id }
                }
            });
        }
        for message in &messages {
            self.send(message);
        }
    }
}
