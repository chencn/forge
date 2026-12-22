//! 命令启动、取消和回收。等待期间保留组长的进程号，直到所有可能发送信号的操作结束。

#[cfg(unix)]
use std::io;
use std::process::{Child, Command, ExitStatus};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::{RunError, pipe};

/// 程序退出后，等待其遗留的子进程释放输出管道的时长（200 毫秒，取自调参）；超时后终止进程组。
const GRACE: Duration = Duration::from_millis(200);
/// 启动程序最多尝试的次数（次，取自调参）。
#[cfg(unix)]
const SPAWN_TRIES: u32 = 5;

/// 用于取消同一任务下所有运行中程序的句柄。
///
/// 取消在程序启动之前也有效：已经取消时不再启动程序，启动途中取消的立即被终止。
#[derive(Debug, Clone, Default)]
pub struct Cancel(Arc<Mutex<CancelState>>);

#[derive(Debug, Default)]
struct CancelState {
    cancelled: bool,
    groups: Vec<Arc<Group>>,
}

/// 取消、超时、输出超过上限时共用同一组进程。
#[derive(Debug)]
pub(super) struct Group {
    pub(super) pipes: pipe::PipeStop,
    pub(super) too_large: AtomicBool,
    #[cfg(unix)]
    pid: Mutex<Option<u32>>,
    #[cfg(windows)]
    job: winc_backend::local::ProcessJob,
}

impl Group {
    #[allow(unsafe_code)]
    pub(super) fn kill(&self) {
        #[cfg(unix)]
        if let Some(pid) = *self.pid.lock().unwrap_or_else(PoisonError::into_inner) {
            // SAFETY: 命令自成一组，持锁期间组长尚未回收，不会误用已复用的进程号。
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        }
        #[cfg(windows)]
        self.job.terminate();
    }
}

impl Cancel {
    /// 请求取消：标记为已取消，并终止正在运行的进程组。
    pub fn cancel(&self) {
        let mut state = self.lock();
        state.cancelled = true;
        for group in &state.groups {
            group.pipes.stop();
            group.kill();
        }
    }

    /// 是否已经请求取消。
    pub fn is_cancelled(&self) -> bool {
        self.lock().cancelled
    }

    #[cfg(all(test, unix))]
    pub(super) fn is_idle(&self) -> bool {
        self.lock().groups.is_empty()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, CancelState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// 运行结束时只注销当前命令，同一任务的其他命令仍可取消。
pub(super) struct Registration {
    pub(super) cancel: Cancel,
    pub(super) group: Arc<Group>,
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.group.pipes.stop();
        self.cancel
            .lock()
            .groups
            .retain(|group| !Arc::ptr_eq(group, &self.group));
        // 管道线程可能晚于命令返回，回收组长前先禁止它们再向进程组发信号。
        #[cfg(unix)]
        self.group
            .pid
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

/// 启动后立即登记，避免在设置管道和启动读取线程期间遗漏取消请求。
pub(super) fn spawn(
    command: &mut Command,
    cancel: &Cancel,
) -> Result<(Child, Registration), RunError> {
    // 已取消的任务不启动命令；启动期间的取消由登记时的检查处理。
    if cancel.is_cancelled() {
        return Err(RunError::Cancelled);
    }
    let pipes = pipe::PipeStop::new().map_err(RunError::Spawn)?;
    crate::wsl::drop_unset(command);
    #[cfg(unix)]
    let mut child = {
        const TEXT_BUSY: i32 = 26;
        std::os::unix::process::CommandExt::process_group(command, 0);
        let mut tries = 1;
        loop {
            match command.spawn() {
                Err(e) if e.raw_os_error() == Some(TEXT_BUSY) && tries < SPAWN_TRIES => {
                    thread::sleep(Duration::from_millis(10 * u64::from(tries)));
                    tries += 1;
                }
                result => break result.map_err(RunError::Spawn)?,
            }
        }
    };
    #[cfg(windows)]
    let (mut child, job) =
        winc_backend::local::ProcessJob::spawn(command).map_err(RunError::Spawn)?;
    let group = Arc::new(Group {
        #[cfg(unix)]
        pid: Mutex::new(Some(child.id())),
        #[cfg(windows)]
        job,
        pipes,
        too_large: AtomicBool::new(false),
    });
    let mut state = cancel.lock();
    if state.cancelled {
        drop(state);
        group.kill();
        let _ = child.wait();
        return Err(RunError::Cancelled);
    }
    state.groups.push(group.clone());
    Ok((
        child,
        Registration {
            cancel: cancel.clone(),
            group,
        },
    ))
}

/// 等待退出但不回收，避免在超时或取消期间复用进程组号。
#[cfg(unix)]
#[allow(unsafe_code)]
pub(super) fn wait_for_exit(pid: u32) -> io::Result<()> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
    loop {
        // SAFETY: 只等待本命令。info 指向可写的 siginfo_t，调用后不读取其中的字段。
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        };
        if result == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

impl Registration {
    /// 先等组长退出并收完两路输出，再注销并回收。超时时由等待线程负责回收。
    pub(super) fn finish<T>(
        self,
        child: Child,
        deadline: Instant,
        stdout: Option<mpsc::Receiver<T>>,
        stderr: mpsc::Receiver<Vec<u8>>,
    ) -> (Result<ExitStatus, RunError>, Option<T>, Vec<u8>) {
        let (sender, exited) = mpsc::sync_channel(0);
        thread::spawn(move || {
            #[cfg(unix)]
            let result = wait_for_exit(child.id());
            #[cfg(windows)]
            let mut child = child;
            #[cfg(windows)]
            let result = child.wait().map(|_| ());
            if let Err(error) = sender.send((child, result)) {
                let (mut child, _) = error.0;
                let _ = child.wait();
            }
        });
        let wait = deadline.saturating_duration_since(Instant::now());
        let (child, mut status, deadline) = match exited.recv_timeout(wait) {
            Ok((child, result)) => (Some(child), result.map_err(RunError::Spawn), deadline),
            Err(_) => {
                self.group.kill();
                // 普通命令超时仍要收取管道里已有的内容，例如插件已经列出的候选项。
                (None, Err(RunError::Timeout), Instant::now() + GRACE)
            }
        };
        // 输出回调可能还在处理最后一批数据。终止持有管道的子进程后，仍允许回调用完剩余时间。
        let stdout = stdout.and_then(|rx| {
            let value = self.group.collect(&rx, deadline);
            if value.is_none() {
                status = Err(RunError::Timeout);
            }
            value
        });
        // 标准错误仅用于诊断，持有写端的进程不应覆盖已经取得的退出状态。
        let diagnostics = deadline.min(Instant::now() + GRACE * 2);
        let stderr = self.group.collect(&stderr, diagnostics).unwrap_or_else(|| {
            self.group.pipes.stop();
            stderr.recv_timeout(GRACE).unwrap_or_default()
        });
        // 先注销，再回收或断开与等待线程的通道，保证它也不会提前回收组长。
        let cancel = self.cancel.clone();
        let too_large = self.group.too_large.load(Ordering::Relaxed);
        drop(self);
        let result = match child {
            Some(mut child) => status.and(child.wait().map_err(RunError::Spawn)),
            None => Err(RunError::Timeout),
        };
        let result = if cancel.is_cancelled() {
            Err(RunError::Cancelled)
        } else if too_large {
            Err(RunError::TooLarge)
        } else {
            result
        };
        (result, stdout, stderr)
    }
}

impl Group {
    /// 命令已经退出，持有管道的子进程在宽限期结束后仍未退出时终止整组。
    fn collect<T>(&self, receiver: &mpsc::Receiver<T>, deadline: Instant) -> Option<T> {
        let left = || deadline.saturating_duration_since(Instant::now());
        if let Ok(value) = receiver.recv_timeout(left().min(GRACE)) {
            return Some(value);
        }
        self.kill();
        receiver.recv_timeout(left()).ok()
    }
}
