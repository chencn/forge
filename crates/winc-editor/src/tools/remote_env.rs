//! 远端主机上的程序：用户登录 shell 的 `PATH`、用户的主目录，以及按名字查找程序。
//!
//! 服务进程由 `ssh` 直接启动，它的环境不经过用户的登录脚本，`PATH` 里通常没有用户自己安装的
//! 工具（`~/.cargo/bin`、版本管理器的目录）。在远端运行用户的工具之前，先向登录 shell 问出
//! 它的 `PATH`，同时读取只有交互式 shell 才读的脚本。每台主机只问一次。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use winc_backend::Target;
use winc_backend::remote::{self, Exec};

/// 向远端查询环境或查找程序时最长等待的时间（5 秒，与本机查询工具链时的时限相同）：
/// 登录脚本正常在一秒内结束，超时按查不到处理。
const TIMEOUT: Duration = Duration::from_secs(5);

/// 输出中标出 `PATH` 的一行的前缀：登录脚本可能先输出别的内容。
const MARK: &str = "winc-path:";

/// 让用户的交互式登录 shell 输出它的 `PATH`，`~/.zshrc` 这类只有交互式 shell 才读的脚本也会
/// 生效。由 `sh` 运行，内层的命令交给用户的 shell 解释，写法只用各种 shell 共有的部分。标准
/// 错误丢弃，因为没有终端的交互式 shell 会报告无法控制作业。
const ASK_INTERACTIVE: &str = r#"s=${SHELL:-sh}; c='printf "\nwinc-path:%s\n" "$PATH"'
"$s" -i -l -c "$c" 2>/dev/null"#;

/// 让用户的登录 shell 输出它的 `PATH`，不读只有交互式 shell 才读的脚本。由 `sh` 运行，写法同
/// [`ASK_INTERACTIVE`]。不接受 `-l` 与 `-c` 同用的 shell 改为不带 `-l` 再问一次。
const ASK: &str = r#"s=${SHELL:-sh}; c='printf "\nwinc-path:%s\n" "$PATH"'
"$s" -l -c "$c" 2>/dev/null || "$s" -c "$c""#;

/// 告知用户的启动脚本正在解析环境的变量，脚本可以据此跳过无关的工作。
const RESOLVING: &str = "WINC_RESOLVING_ENVIRONMENT";

/// 各台主机登录 shell 的 `PATH`；问不出来的记为 `None`，不反复再问。
static PATHS: Mutex<Option<HashMap<Target, Option<String>>>> = Mutex::new(None);

/// 各台主机上用户的主目录（远端路径）；问不出来的记为 `None`，不反复再问。
static HOMES: Mutex<Option<HashMap<Target, Option<Vec<u8>>>>> = Mutex::new(None);

/// 各台 Windows 主机上服务进程的 `PATH`，问不出来的记为 `None`，不反复再问。
static WINDOWS_PATHS: Mutex<Option<HashMap<Target, Option<String>>>> = Mutex::new(None);

/// 在 `dir` 所在的主机上运行 `exec`，返回它的退出状态和标准输出；失败或超时时返回 `None`。
fn run(dir: &Path, exec: &Exec) -> Option<(Option<i32>, String)> {
    let deadline = Instant::now() + TIMEOUT;
    let output = remote::exec(dir, exec, &|| Instant::now() >= deadline).ok()?;
    Some((
        output.code,
        String::from_utf8_lossy(&output.stdout).into_owned(),
    ))
}

/// 在 `dir` 所在的主机上运行 `exec`，返回它的标准输出；失败、超时或以非零状态退出时返回
/// `None`。
fn ask(dir: &Path, exec: &Exec) -> Option<String> {
    let (code, stdout) = run(dir, exec)?;
    (code == Some(0)).then_some(stdout)
}

/// 返回 `dir` 所在的远端主机上用户登录 shell 的 `PATH`；`dir` 不在远端或问不出来时返回
/// `None`，这时命令沿用服务进程的环境。
///
/// 先以交互式登录 shell 询问，得不到 `PATH`（非零退出、超时或没有输出标记行）时改以登录 shell
/// 询问。每次询问各有自己的时限。第一次调用要等远端应答，在后台线程上调用。
pub fn login_path(dir: &Path) -> Option<String> {
    let at = winc_backend::locate(dir)?;
    // Windows 主机上服务进程经 `ssh` 在用户的登录会话中启动，环境中已是用户的 `PATH`。
    if on_windows(&at.target) {
        return None;
    }
    let known = |paths: &Option<HashMap<Target, Option<String>>>| {
        paths.as_ref().and_then(|all| all.get(&at.target).cloned())
    };
    if let Some(path) = known(&PATHS.lock().unwrap_or_else(PoisonError::into_inner)) {
        return path;
    }
    let root = winc_backend::virtual_path(&at.target, b"/");
    let query = |script| Exec::new("sh").arg("-c").arg(script).env(RESOLVING, "1");
    let path =
        marked_path(&root, &query(ASK_INTERACTIVE)).or_else(|| marked_path(&root, &query(ASK)));
    let mut paths = PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    paths
        .get_or_insert_default()
        .insert(at.target, path.clone());
    path
}

/// 在 `dir` 所在的主机上运行 `exec`，返回输出中以 [`MARK`] 标出的 `PATH`。失败或没有标记行时
/// 返回 `None`。
fn marked_path(dir: &Path, exec: &Exec) -> Option<String> {
    let output = ask(dir, exec)?;
    let line = output.lines().rev().find_map(|l| l.strip_prefix(MARK))?;
    (!line.is_empty()).then(|| line.to_owned())
}

/// 忘记记下的远端主机 `target` 的登录 shell `PATH`，下一次 [`login_path`] 重新询问。
pub fn forget_login_path(target: &Target) {
    let mut paths = PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(all) = paths.as_mut() {
        all.remove(target);
    }
}

/// 返回在 `dir` 所在的远端主机上启动用户的工具时要设置的环境变量，不在远端时为空。
///
/// `login` 为真时先放登录 shell 的 `PATH`（见 [`login_path`]），再放用户为那台主机设置的变量
/// （见 `winc_backend::remote::env`），同名时后者生效。`PATH` 的值中的 `$PATH` 换成那台主机上
/// 原有的 `PATH`，查不到时不设置这一项。查询要等远端应答，在后台线程上调用。
pub fn tool_env(dir: &Path, login: bool) -> Vec<(String, String)> {
    let Some(at) = winc_backend::locate(dir) else {
        return Vec::new();
    };
    let query = remote::may_block();
    let mut env = Vec::new();
    if login
        && query
        && let Some(path) = login_path(dir)
    {
        env.push(("PATH".to_owned(), path));
    }
    let windows = on_windows(&at.target);
    let mut base: Option<Option<String>> = None;
    for (name, value) in remote::env(&at.target) {
        let path = name == "PATH" || windows && name.eq_ignore_ascii_case("PATH");
        if !path || !value.contains(remote::PATH_REFERENCE) {
            env.push((name, value));
            continue;
        }
        let base = base.get_or_insert_with(|| match (query, windows) {
            (false, _) => None,
            (true, true) => windows_path(&at.target),
            (true, false) => login_path(dir),
        });
        if let Some(base) = base {
            env.push((name, value.replace(remote::PATH_REFERENCE, base)));
        }
    }
    env
}

/// 返回在 `dir` 所在的远端主机上查找用户的工具所用的 `PATH`，即 [`tool_env`] 最终设置的
/// `PATH`，不设置时返回 `None`，沿用服务进程的。
pub fn search_path(dir: &Path) -> Option<String> {
    (tool_env(dir, true).into_iter().rev())
        .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| value)
}

/// 返回 Windows 主机 `target` 上服务进程的 `PATH`，问不出来时返回 `None`。要等远端应答，在
/// 后台线程上调用。
fn windows_path(target: &Target) -> Option<String> {
    let known = |paths: &Option<HashMap<Target, Option<String>>>| {
        paths.as_ref().and_then(|all| all.get(target).cloned())
    };
    if let Some(path) = known(&WINDOWS_PATHS.lock().unwrap_or_else(PoisonError::into_inner)) {
        return path;
    }
    let root = winc_backend::virtual_path(target, b"/");
    let output = ask(&root, &Exec::this_server().arg("env"));
    // Windows 的环境变量名不区分大小写。
    let path = output.and_then(|env| {
        let mut pairs = env.lines().filter_map(|line| line.split_once('='));
        let found = pairs.find(|(name, _)| name.eq_ignore_ascii_case("PATH"));
        found.map(|(_, value)| value.to_owned())
    });
    let mut paths = WINDOWS_PATHS.lock().unwrap_or_else(PoisonError::into_inner);
    paths
        .get_or_insert_default()
        .insert(target.clone(), path.clone());
    path
}

/// 返回 `dir` 所在的远端主机上用户的主目录（虚拟路径）；`dir` 不在远端、主机是 Windows 或问不
/// 出来时返回 `None`。第一次调用要等远端应答，在后台线程上调用。
pub fn home_dir(dir: &Path) -> Option<PathBuf> {
    let at = winc_backend::locate(dir)?;
    if on_windows(&at.target) {
        return None;
    }
    let known = |homes: &Option<HashMap<Target, Option<Vec<u8>>>>| {
        homes.as_ref().and_then(|all| all.get(&at.target).cloned())
    };
    let cached = known(&HOMES.lock().unwrap_or_else(PoisonError::into_inner));
    let home = match cached {
        Some(home) => home,
        None => {
            let root = winc_backend::virtual_path(&at.target, b"/");
            let exec = Exec::new("sh").arg("-c").arg(r#"printf '%s' "$HOME""#);
            let home = ask(&root, &exec)
                .filter(|home| home.starts_with('/'))
                .map(String::into_bytes);
            let mut homes = HOMES.lock().unwrap_or_else(PoisonError::into_inner);
            homes
                .get_or_insert_default()
                .insert(at.target.clone(), home.clone());
            home
        }
    };
    Some(winc_backend::virtual_path(&at.target, &home?))
}

/// 返回虚拟路径 `path` 在其所在的远端主机上解析符号链接后的路径（虚拟路径）。`path` 不在远端、
/// 主机是 Windows 或解析失败时返回 `None`。要等远端应答，在后台线程上调用。
pub fn real_path(path: &Path) -> Option<PathBuf> {
    let at = winc_backend::locate(path)?;
    if on_windows(&at.target) {
        return None;
    }
    let root = winc_backend::virtual_path(&at.target, b"/");
    let output = ask(
        &root,
        &Exec::new("readlink").arg("-f").arg("--").arg(&at.path),
    )?;
    let real = output.trim_end_matches(['\r', '\n']);
    real.starts_with('/')
        .then(|| winc_backend::virtual_path(&at.target, real.as_bytes()))
}

/// 返回 `dir` 所在的 Windows 远端主机上服务进程的环境变量，名字换成大写；`dir` 不在远端或
/// 问不出来时返回 `None`。要等远端应答，在后台线程上调用。
pub fn windows_env(dir: &Path) -> Option<HashMap<String, String>> {
    let at = winc_backend::locate(dir)?;
    let root = winc_backend::virtual_path(&at.target, b"/");
    let output = ask(&root, &Exec::this_server().arg("env"))?;
    let pairs = output.lines().filter_map(|line| line.split_once('='));
    Some(
        pairs
            .map(|(key, value)| (key.to_ascii_uppercase(), value.to_owned()))
            .collect(),
    )
}

/// 在远端主机 `target` 上按登录 shell 的 `PATH` 依次查找程序 `names`，返回各自在那台主机上
/// 的路径，找不到的为 `None`；无法查询时返回 `None`。要等远端应答，在后台线程上调用。
pub fn find_programs(target: &Target, names: &[String]) -> Option<Vec<Option<PathBuf>>> {
    find_programs_mode(target, names, false)
}

pub(crate) fn find_programs_mode(
    target: &Target,
    names: &[String],
    exact: bool,
) -> Option<Vec<Option<PathBuf>>> {
    let root = winc_backend::virtual_path(target, b"/");
    // Windows 主机上没有 `sh`：由服务进程按 `PATH` 和 `PATHEXT` 逐个查找，没找到时以 1 退出。
    let path = search_path(&root);
    if on_windows(target) {
        let helper = if exact { "which-exact" } else { "which" };
        let exec = |name: &String| {
            let exec = Exec::this_server().arg(helper).arg(name);
            path.iter().fold(exec, |exec, path| exec.env("PATH", path))
        };
        let which = |name: &String| match run(&root, &exec(name))? {
            (Some(0), found) => {
                let wire = found.lines().next()?.trim();
                Some(winc_backend::host_path::windows_text(wire.as_bytes()).map(PathBuf::from))
            }
            (Some(1), _) => Some(None),
            _ => None,
        };
        return names.iter().map(which).collect();
    }
    let script = Exec::new("sh")
        .arg("-c")
        .arg(crate::host::FIND_PROGRAMS)
        .arg("sh");
    let mut exec = names.iter().fold(script, |exec, name| exec.arg(name));
    if let Some(path) = path {
        exec = exec.env("PATH", path);
    }
    let found = ask(&root, &exec)?;
    crate::host::found_programs(found.as_bytes(), names.len(), |path| path.starts_with('/'))
}

/// 是否 `target` 是 Windows 主机。
pub(crate) fn on_windows(target: &Target) -> bool {
    remote::host(target).is_some_and(remote::Host::is_windows)
}
