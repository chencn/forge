//! 命令连同它启动的进程：取消时一起结束，不留下继续占着输出管道的子进程。
//!
//! Unix 上命令自成一个进程组，结束时向整组发信号。Windows 上把命令放进一个作业对象，结束作业
//! 即结束其中的全部进程；作业对象关闭时其中的进程同样随之结束。

use std::process::{Child, Command};

/// 命令连同它启动的进程。
pub(super) struct Tree {
    /// 进程组（组长即命令的进程号）。
    #[cfg(unix)]
    group: i32,
    /// 命令所在的作业对象。
    #[cfg(windows)]
    job: crate::local::ProcessJob,
}

impl Tree {
    /// 设置 `command`，使它启动后可以连同子进程一起结束；在启动之前调用。
    ///
    /// Windows 上同时不为命令新建控制台窗口：服务进程在后台运行，没有用户看得到的窗口。
    pub(super) fn prepare(command: &mut Command) {
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(command, 0);
        #[cfg(windows)]
        {
            /// `CREATE_NEW_PROCESS_GROUP`：命令不接收发给服务进程的 Ctrl+C。
            const NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            /// `CREATE_NO_WINDOW`。
            const NO_WINDOW: u32 = 0x0800_0000;
            std::os::windows::process::CommandExt::creation_flags(
                command,
                NEW_PROCESS_GROUP | NO_WINDOW,
            );
        }
    }

    /// 返回已启动的命令 `child` 所在的一组进程；无法建立时返回 `None`，取消时只能结束命令本身。
    ///
    /// Windows 上命令启动后才放进作业对象：在此之前启动的子进程不在其中。命令通常要先完成
    /// 初始化才会启动别的进程，这段时间极短。
    pub(super) fn of(child: &Child) -> Option<Self> {
        #[cfg(unix)]
        return i32::try_from(child.id()).ok().map(|group| Self { group });
        #[cfg(windows)]
        return crate::local::ProcessJob::for_server(child).map(|job| Self { job });
    }

    /// 强制结束这一组进程；`reaped` 是命令本身是否已被回收。组内已没有进程时没有效果。
    ///
    /// Unix 上组长被回收后，组内还有进程时它的号码不会再分配；组散了以后号码可以给新的进程。
    /// 这时又有进程用着这个号码，就是别的程序，不发信号。
    // Unix 上只有对 `libc` 的两次调用需要 `unsafe`。
    #[allow(unsafe_code)]
    pub(super) fn kill(&self, reaped: bool) {
        #[cfg(unix)]
        {
            // SAFETY: `getsid` 只查询，没有这个进程时返回 -1。
            if reaped && unsafe { libc::getsid(self.group) } > 0 {
                return;
            }
            // SAFETY: 负的进程号表示进程组。`kill` 只发送信号，不访问内存，失败时返回 -1。
            unsafe { libc::kill(-self.group, libc::SIGKILL) };
        }
        #[cfg(windows)]
        {
            let _ = reaped;
            self.job.terminate();
        }
    }
}

/// 返回 Windows 主机上现有的各个盘符（大写字母），按字母顺序。
#[cfg(windows)]
#[allow(unsafe_code)]
pub(super) fn drive_letters() -> impl Iterator<Item = char> {
    // SAFETY: 只查询，返回各盘是否存在的位图。
    let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    (b'A'..=b'Z')
        .enumerate()
        .filter(move |&(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, letter)| char::from(letter))
}
