//! 重新启动 Winc：按正常流程退出全部窗口，进程结束后再次启动程序。
//!
//! 启动时恢复上次的目录、标签和未保存的内容（设置中关掉「恢复上次的会话」时显示开始页），
//! 与退出后手动打开相同。新进程由一个等待本进程结束的子进程启动：本进程仍在运行时启动的
//! 实例会把自己交给本进程（单实例，见 `instance`），随即随本进程一起退出。

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

/// 是否要求过退出后重新启动。
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// 要求进程退出后重新启动；调用方随后发起退出。
pub fn request() {
    REQUESTED.store(true, Ordering::Relaxed);
}

/// 清除重新启动的要求：退出被取消（例如在保存确认中选了取消）时调用。
pub fn cancel() {
    REQUESTED.store(false, Ordering::Relaxed);
}

/// 事件循环结束、进程退出前调用：要求过重新启动时启动等待本进程结束的子进程，由它再次启动程序。
pub fn after_exit() {
    if !REQUESTED.load(Ordering::Relaxed) {
        return;
    }
    if let Err(e) = spawn_waiter() {
        eprintln!("winc: 无法重新启动：{e}");
    }
}

/// 要再次启动的程序：macOS 上为应用包（经 `open` 启动，系统按应用处理激活和权限），以 AppImage
/// 运行时为 AppImage 文件，其余为当前的可执行文件。
fn program() -> std::io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(bundle) = crate::macos::install::bundle_path() {
        return Ok(bundle);
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(appimage) = crate::shell_command::current_appimage() {
        return Ok(appimage);
    }
    crate::shell_command::current_program()
}

/// 启动等待本进程结束后运行 [`program`] 的子进程；参数经命令行或环境变量传递，不拼接进脚本。
#[cfg(unix)]
fn spawn_waiter() -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let program = program()?;
    // `$1` 为本进程号，`$2` 为要启动的程序；应用包经 `open` 启动。
    let launch = if program.extension().is_some_and(|e| e == "app") {
        r#"exec /usr/bin/open "$2""#
    } else {
        r#"exec "$2""#
    };
    let script = format!(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; {launch}"#);
    Command::new("/bin/sh")
        .args(["-c", &script, "sh"])
        .arg(std::process::id().to_string())
        .arg(program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(drop)
}

/// 启动等待本进程结束后运行 [`program`] 的子进程；参数经命令行或环境变量传递，不拼接进脚本。
#[cfg(windows)]
fn spawn_waiter() -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // 以 `-Command` 传入，不受执行策略限制，并移除 `PSModulePath`（同更新程序，见
    // `updates::installer`）。
    let script = "Wait-Process -Id $env:WINC_RESTART_PARENT -ErrorAction SilentlyContinue; \
                  Start-Process -FilePath $env:WINC_RESTART_PROGRAM";
    Command::new(crate::updates::system_powershell())
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("WINC_RESTART_PARENT", std::process::id().to_string())
        .env("WINC_RESTART_PROGRAM", program()?)
        .env_remove("PSModulePath")
        // `CREATE_NO_WINDOW`：不弹出控制台窗口。
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
}
