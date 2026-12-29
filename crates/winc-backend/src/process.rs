//! 进程退出观察，供本机命令和远端服务在回收组长前共同使用。

use std::io;

/// 观察调用者持有的子进程是否已退出，不回收它。`block` 为真时等待退出。
/// 调用者须在结束所有按进程号发信号的路径之后再回收子进程。
///
/// # Errors
///
/// 查询不到该子进程或系统调用失败时返回错误。
#[allow(unsafe_code, reason = "观察退出但不回收进程组长")]
pub fn exited_unreaped(pid: u32, block: bool) -> io::Result<bool> {
    let flags = libc::WEXITED | libc::WNOWAIT | if block { 0 } else { libc::WNOHANG };
    loop {
        let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
        // SAFETY: info 可写，WNOWAIT 不回收子进程。
        if unsafe { libc::waitid(libc::P_PID, pid, info.as_mut_ptr(), flags) } == 0 {
            // SAFETY: waitid 成功；未观察到退出时 si_pid 为零。
            return Ok(unsafe { info.assume_init_ref().si_pid() } != 0);
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}
