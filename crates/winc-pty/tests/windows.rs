//! Windows 的端到端测试：启动真正的 `winc-pty` 在 ConPTY 中运行 `cmd.exe`，按帧还原屏幕。

#![allow(unsafe_code)] // 查询是否运行在 Wine 中
#![cfg(windows)]

mod common;

use std::time::{Duration, Instant};

use common::{Client, SIZE, WAIT};
use winc_pty::protocol::{FromHelper, ToHelper};

/// 是否运行在 Wine 中。
///
/// Wine 的伪终端不转发程序的输出，这些测试需要在真实的 Windows 上运行。
fn under_wine() -> bool {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    // SAFETY: 两个参数都是以 NUL 结尾的字符串常量，在整个调用期间有效；只查询模块句柄和
    // 函数地址，不调用找到的函数。
    unsafe {
        let ntdll = GetModuleHandleA(c"ntdll.dll".as_ptr().cast());
        !ntdll.is_null() && GetProcAddress(ntdll, c"wine_get_version".as_ptr().cast()).is_some()
    }
}

/// 运行在 Wine 中时输出提示并返回 `true`。
fn skip_under_wine() -> bool {
    let wine = under_wine();
    if wine {
        eprintln!("跳过：Wine 的伪终端不转发程序的输出，需要在 Windows 上运行");
    }
    wine
}

/// 在标签 1 里用测试进程的完整环境启动 `program`。
///
/// [`Client::spawn`] 只给最小的环境：`PATH` 查不到系统程序，`ping`、PowerShell 也无法初始化。
fn spawn_with_full_env(c: &mut Client, program: &str, args: &[&str]) {
    c.send(ToHelper::Spawn {
        tab: 1,
        program: Some(program.into()),
        args: args.iter().map(|arg| arg.as_bytes().to_vec()).collect(),
        login: false,
        cwd: b"/".to_vec(),
        env: std::env::vars()
            .map(|(k, v)| (k.into_bytes(), v.into_bytes()))
            .collect(),
        scrollback: 100,
        size: SIZE,
        integration: None,
        banner: Vec::new(),
        replay: Vec::new(),
        record: None,
    });
}

/// 系统 `cmd.exe` 的路径。
fn cmd() -> String {
    std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into())
}

/// 结束辅助进程 `helper` 自己建的伪终端进程，返回结束了几个。
///
/// 按父进程号和 `--headless` 筛选，不影响其他伪终端，也不影响辅助进程自己的控制台。
fn kill_pseudo_console(helper: u32) -> usize {
    let filter = format!("ParentProcessId={helper} AND CommandLine LIKE '%--headless%'");
    let script = format!(
        "$found = @(Get-CimInstance Win32_Process -Filter \"{filter}\"); \
         $found | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force }}; \
         $found.Count"
    );
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .expect("启动 PowerShell");
    let count = String::from_utf8_lossy(&output.stdout);
    count.trim().parse().expect("PowerShell 输出个数")
}

/// 等到辅助进程退出，返回退出状态。
fn until_helper_exits(c: &mut Client) -> std::process::ExitStatus {
    let deadline = Instant::now() + WAIT + Duration::from_secs(2);
    loop {
        if let Some(status) = c.child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "辅助进程没有退出");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// 伪终端的进程不在了而 shell 还在运行：报告断开，不当作退出；关闭标签时结束 shell。
#[test]
fn losing_the_pseudo_console_is_reported_while_the_shell_runs() {
    if skip_under_wine() {
        return;
    }
    let mut c = Client::start();
    // `ping` 不读写控制台，伪终端不在了也继续运行；它要用到完整的环境才能初始化网络。
    let args = ["/c", "echo ready& ping -n 60 127.0.0.1 >NUL"];
    spawn_with_full_env(&mut c, &cmd(), &args);
    c.until_text("ready");

    assert_eq!(kill_pseudo_console(c.child.id()), 1);
    let ended = c.until(|_, m| {
        matches!(
            m,
            FromHelper::Disconnected { .. } | FromHelper::Exited { .. }
        )
    });
    assert_eq!(ended, FromHelper::Disconnected { tab: 1 });

    // 伪终端的进程已经不在，关闭它不能阻塞：shell 被结束，辅助进程随后退出。
    c.send(ToHelper::Close { tab: 1 });
    assert!(until_helper_exits(&mut c).success());
}

/// 区分各测试启动的 `ping` 的次数（`-n`）的偏移：同时运行的测试进程各用一段。
fn salt() -> u32 {
    std::process::id() % 1000
}

/// 运行 PowerShell 脚本 `script`，返回标准输出。
fn powershell(script: &str) -> String {
    let output = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .output()
        .expect("启动 PowerShell");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// 命令行带 `-n count` 的 `ping` 的进程号，从小到大排列。
fn pings(count: u32) -> Vec<u32> {
    let filter = format!("Name = 'PING.EXE' AND CommandLine LIKE '%-n {count} %'");
    let script = format!(
        "Get-CimInstance Win32_Process -Filter \"{filter}\" | ForEach-Object {{ $_.ProcessId }}"
    );
    let mut ids: Vec<u32> = (powershell(&script).lines())
        .filter_map(|line| line.trim().parse().ok())
        .collect();
    ids.sort_unstable();
    ids
}

/// 等到 `done` 对 [`pings`] 的结果成立，返回最后一次的结果；过了 [`WAIT`] 仍不成立时也返回。
fn wait_for_pings(count: u32, done: impl Fn(&[u32]) -> bool) -> Vec<u32> {
    let deadline = Instant::now() + WAIT;
    loop {
        let ids = pings(count);
        if done(&ids) || Instant::now() >= deadline {
            return ids;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// 结束进程 `ids`，已经退出的忽略。
fn stop_processes(ids: &[u32]) {
    if !ids.is_empty() {
        let list = ids.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        powershell(&format!(
            "Stop-Process -Id {list} -Force -ErrorAction SilentlyContinue"
        ));
    }
}

/// 关闭标签：`start` 新开窗口的程序已经脱离控制台，继续运行；`start /b` 启动、仍连着控制台的
/// 程序一同结束。
#[test]
fn closing_a_tab_keeps_programs_that_left_the_console() {
    if skip_under_wine() {
        return;
    }
    let (detached, attached) = (2000 + salt(), 3000 + salt());
    let mut c = Client::start();
    // `ping` 要用到完整的环境才能初始化网络。
    spawn_with_full_env(&mut c, &cmd(), &["/q", "/k"]);
    let line = format!(
        "start \"\" /min ping -n {detached} 127.0.0.1& start /b ping -n {attached} 127.0.0.1 >NUL\r"
    );
    c.send(ToHelper::Input {
        tab: 1,
        bytes: line.into_bytes(),
        rest: 0,
    });
    let started = wait_for_pings(detached, |ids| !ids.is_empty());
    let attached_started = wait_for_pings(attached, |ids| !ids.is_empty());

    c.send(ToHelper::Close { tab: 1 });
    let exited = until_helper_exits(&mut c);
    let (left, still) = (pings(detached), pings(attached));
    stop_processes(&[left.as_slice(), still.as_slice()].concat());
    assert!(exited.success());
    assert!(!started.is_empty() && !attached_started.is_empty());
    assert_eq!(left, started);
    assert!(still.is_empty());
}
