//! 远端主机上的程序：用户登录 shell 的环境、用户的主目录，以及按名字查找程序。
//!
//! 服务进程由 `ssh` 直接启动，它的环境不经过用户的登录脚本，`PATH` 里通常没有用户自己安装的
//! 工具（`~/.cargo/bin`、版本管理器的目录），也没有登录脚本导出的变量。在远端运行用户的工具之前，
//! 先向登录 shell 问出它的环境，同时读取只有交互式 shell 才读的脚本。每个连接只问一次。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use winc_backend::Target;
use winc_backend::remote::{self, Connection, Exec};

use super::shell::environment;

/// 向远端查询环境或查找程序时最长等待的时间（5 秒，与本机查询工具链时的时限相同）：
/// 登录脚本正常在一秒内结束，超时按查不到处理。
const TIMEOUT: Duration = Duration::from_secs(5);

/// 让用户的交互式登录 shell 运行 `$0`（[`environment::print_script`]），`~/.zshrc` 这类只有交互式
/// shell 才读的脚本也会生效。由 `sh` 运行。标准错误丢弃，因为没有终端的交互式 shell 会报告无法
/// 控制作业。
const ASK_INTERACTIVE: &str = r#""${SHELL:-sh}" -i -l -c "$0" 2>/dev/null"#;

/// 让用户的登录 shell 运行 `$0`，不读只有交互式 shell 才读的脚本。由 `sh` 运行，写法同
/// [`ASK_INTERACTIVE`]。不接受 `-l` 与 `-c` 同用的 shell 改为不带 `-l` 再问一次。
const ASK: &str = r#""${SHELL:-sh}" -l -c "$0" 2>/dev/null || "${SHELL:-sh}" -c "$0""#;

/// 告知用户的启动脚本正在解析环境的变量，脚本可以据此跳过无关的工作。
const RESOLVING: &str = "WINC_RESOLVING_ENVIRONMENT";

/// 环境变量列表，元素为（名字，值）。
type Vars = Vec<(String, String)>;

/// 一个连接上问到的登录 shell 环境，问不出来的记为 `None`，不反复再问。
type LoginEnv = Arc<OnceLock<Option<Vars>>>;

/// 询问时的连接和问到的环境。
type Asked = (Weak<Connection>, LoginEnv);

/// 各台主机登录 shell 的环境，附带询问时的连接。重新连接后重新询问：环境中有只在一次连接内有效的
/// 值，例如转发的 `SSH_AUTH_SOCK`。
static LOGIN_ENVS: Mutex<Option<HashMap<Target, Asked>>> = Mutex::new(None);

/// 各台主机上用户的主目录（远端路径）。答复中没有可用的值时记为 `None`，不反复再问。没有得到
/// 答复时不记，下次再问。
static HOMES: Mutex<Option<HashMap<Target, Option<Vec<u8>>>>> = Mutex::new(None);

/// 各台 Windows 主机上服务进程的 `PATH`，记法同 [`HOMES`]。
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
/// `None`，这时命令沿用服务进程的环境。第一次调用要等远端应答，在后台线程上调用。
pub fn login_path(dir: &Path) -> Option<String> {
    let env = login_env(&winc_backend::locate(dir)?.target)?;
    path_of(env.get()?.as_ref()?)
}

/// 返回 `env` 中的 `PATH`。
fn path_of(env: &Vars) -> Option<String> {
    let (_, path) = env.iter().find(|(name, _)| name == "PATH")?;
    (!path.is_empty()).then(|| path.clone())
}

/// 返回远端主机 `target` 上用户登录 shell 的环境，主机是 Windows 或没有连接时返回 `None`。
///
/// 先以交互式登录 shell 询问，得不到环境（非零退出、超时或没有输出环境）时改以登录 shell 询问。
/// 每次询问各有自己的时限，同时到来的调用等待同一次询问。当前线程不允许等待远端时不询问，结果
/// 可能还是空的。
fn login_env(target: &Target) -> Option<LoginEnv> {
    // Windows 主机上服务进程经 `ssh` 在用户的登录会话中启动，环境中已是用户的变量。
    if on_windows(target) {
        return None;
    }
    let connection = remote::connection_to(target)?;
    let env = {
        let mut all = LOGIN_ENVS.lock().unwrap_or_else(PoisonError::into_inner);
        let entry = all.get_or_insert_default().entry(target.clone());
        let (asked, env) = entry.or_insert_with(|| (connection.clone(), LoginEnv::default()));
        if !asked.ptr_eq(&connection) {
            (*asked, *env) = (connection, LoginEnv::default());
        }
        Arc::clone(env)
    };
    if remote::may_block() {
        env.get_or_init(|| {
            let root = winc_backend::virtual_path(target, b"/");
            let query = |script| {
                let exec = Exec::new("sh").arg("-c").arg(script);
                let exec = exec.arg(environment::print_script()).env(RESOLVING, "1");
                environment::parse_text(ask(&root, &exec)?.as_bytes())
            };
            query(ASK_INTERACTIVE).or_else(|| query(ASK))
        });
    }
    Some(env)
}

/// 忘记记下的远端主机 `target` 的登录 shell 环境，下一次用到时重新询问。
pub fn forget_login_env(target: &Target) {
    let mut envs = LOGIN_ENVS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(all) = envs.as_mut() {
        all.remove(target);
    }
}

/// 返回在 `dir` 所在的远端主机上启动用户的工具时要设置的环境变量，不在远端时为空。
///
/// 先放登录 shell 的环境，再放用户为那台主机设置的变量（见 `winc_backend::remote::env`），同名时
/// 后者生效。`PATH` 的值中的 `$PATH` 换成那台主机上原有的 `PATH`，查不到时不设置这一项。查询要等
/// 远端应答，在后台线程上调用。
pub fn tool_env(dir: &Path) -> Vec<(String, String)> {
    let Some(at) = winc_backend::locate(dir) else {
        return Vec::new();
    };
    let login = login_env(&at.target);
    let mut env = (login.as_ref().and_then(|env| env.get()?.clone())).unwrap_or_default();
    let login_path = path_of(&env);
    let windows = on_windows(&at.target);
    let mut base: Option<Option<String>> = None;
    for (name, value) in remote::env(&at.target) {
        let path = name == "PATH" || windows && name.eq_ignore_ascii_case("PATH");
        if !path || !value.contains(remote::PATH_REFERENCE) {
            env.push((name, value));
            continue;
        }
        let base = base.get_or_insert_with(|| match windows {
            true => remote::may_block().then(|| windows_path(&at.target))?,
            false => login_path.clone(),
        });
        if let Some(base) = base {
            env.push((name, value.replace(remote::PATH_REFERENCE, base)));
        }
    }
    env
}

/// 在指定连接上查询程序环境，查询与命令共用时限和取消信号。
///
/// # Errors
///
/// 目录不在远端或无法展开配置的搜索路径时返回错误。
pub(crate) fn session_env(
    dir: &Path,
    session: &remote::Session,
    deadline: Instant,
    cancelled: &dyn Fn() -> bool,
) -> std::io::Result<Vec<(String, String)>> {
    let at = winc_backend::locate(dir).ok_or(std::io::ErrorKind::InvalidInput)?;
    let windows = session.host().is_windows();
    let configured = remote::env(&at.target);
    let expands = |name: &str, value: &str| {
        (name == "PATH" || windows && name.eq_ignore_ascii_case("PATH"))
            && value.contains(remote::PATH_REFERENCE)
    };
    let needs_expand = configured.iter().any(|(name, value)| expands(name, value));
    let login = !windows;
    let cached = if login || needs_expand {
        session.login_env(|| {
            let run_query = |exec: Exec| {
                let root = winc_backend::virtual_path(&at.target, b"/");
                let cwd = if windows { dir } else { &root };
                let until = deadline.min(Instant::now() + TIMEOUT);
                let mut running = session
                    .spawn(cwd, exec.limit(1 << 20), until, cancelled)
                    .ok()?;
                let mut bytes = Vec::new();
                let mut buf = [0; 8192];
                loop {
                    let len = running.read_cancellable(&mut buf, cancelled).ok()?;
                    if len == 0 {
                        break;
                    }
                    bytes.extend_from_slice(&buf[..len]);
                }
                (running.code() == Some(Some(0))).then_some(bytes)
            };
            if windows {
                let bytes = run_query(Exec::this_server().arg("env"))?;
                let output = String::from_utf8_lossy(&bytes);
                let path = output
                    .lines()
                    .filter_map(|line| line.split_once('='))
                    .find(|(name, _)| name.eq_ignore_ascii_case("PATH"))?
                    .1
                    .to_owned();
                (!path.is_empty()).then(|| vec![("PATH".to_owned(), path)])
            } else {
                let query = |script| {
                    let exec = Exec::new("sh")
                        .arg("-c")
                        .arg(script)
                        .arg(environment::print_script())
                        .env(RESOLVING, "1");
                    environment::parse_text(&run_query(exec)?)
                };
                query(ASK_INTERACTIVE).or_else(|| query(ASK))
            }
        })
    } else {
        None
    };
    let mut env = if login {
        cached.map(<[_]>::to_vec).unwrap_or_default()
    } else {
        Vec::new()
    };
    let base = cached.and_then(|vars| {
        vars.iter()
            .find(|(name, _)| name == "PATH" || windows && name.eq_ignore_ascii_case("PATH"))
            .map(|(_, value)| value.clone())
            .filter(|value| !value.is_empty())
    });
    if needs_expand && base.is_none() {
        return Err(std::io::Error::other(winc_i18n::t!(
            "editor-remote-path-unavailable"
        )));
    }
    for (name, value) in configured {
        if expands(&name, &value) {
            if let Some(path) = &base {
                env.push((name, value.replace(remote::PATH_REFERENCE, path)));
            }
        } else {
            env.push((name, value));
        }
    }
    Ok(env)
}

/// 返回在 `dir` 所在的远端主机上查找用户的工具所用的 `PATH`，即 [`tool_env`] 最终设置的
/// `PATH`，不设置时返回 `None`，沿用服务进程的。
pub fn search_path(dir: &Path) -> Option<String> {
    (tool_env(dir).into_iter().rev())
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
    let env = ask(&root, &Exec::this_server().arg("env"))?;
    let mut pairs = env.lines().filter_map(|line| line.split_once('='));
    // Windows 的环境变量名不区分大小写。
    let path = (pairs.find(|(name, _)| name.eq_ignore_ascii_case("PATH")))
        .map(|(_, value)| value.to_owned());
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
            let home = Some(ask(&root, &exec)?)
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
