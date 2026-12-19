//! 远端主机上的 shell 准备：连接后把集成脚本写到主机上并列出其上的 shell，终端据此启动。

use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use winc_backend::Target;
use winc_backend::remote::{self, Connection, Exec};

use crate::app::terminal::shells::{self, ShellChoice};

/// 每次连接独立保存检测结果，重连时整体替换。旧任务即使晚到，也只能更新原来的记录。
struct HostShells {
    connection: Weak<Connection>,
    choices: OnceLock<Vec<ShellChoice>>,
    /// 连接时关闭集成的主机，首次启用时取走部署目录。
    deferred: Mutex<Option<String>>,
    installed: OnceLock<Arc<str>>,
}

static HOSTS: Mutex<Vec<(Target, Arc<HostShells>)>> = Mutex::new(Vec::new());

fn host_shells(target: &Target) -> Option<Arc<HostShells>> {
    let hosts = HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    hosts
        .iter()
        .find(|(host, state)| host == target && state.connection.strong_count() > 0)
        .map(|(_, state)| state.clone())
}

/// 写集成脚本、列出主机上的 shell 各自最长等待的时间：5 秒，与查询远端环境的时限相同，超时按
/// 没有写好、没有检测到处理。
const SHELLS_TIMEOUT: Duration = Duration::from_secs(5);

/// 同一次探测的多条命令共用截止时间，只读取成功退出的命令的标准输出。
fn run(connection: &Connection, exec: Exec, deadline: Instant) -> Option<Vec<u8>> {
    let output = connection
        .exec_at_root(exec, &|| Instant::now() >= deadline)
        .ok()?;
    (output.code == Some(0)).then_some(output.stdout)
}

/// 正在写集成脚本、列出 shell 的主机，每个 [`Setup`] 一项；这些主机上的终端等完成后再启动。
static SHELL_SETUP: Mutex<Vec<Target>> = Mutex::new(Vec::new());

/// 为一台主机进行中的一次准备；析构时结束并调用 `done`，线程中途退出时同样执行。
pub(crate) struct Setup {
    target: Target,
    done: Option<Box<dyn Fn() + Send>>,
}

impl Setup {
    /// 记下开始为 `target` 准备；结束后调用 `done`。
    pub(crate) fn begin(target: &Target, done: Option<Box<dyn Fn() + Send>>) -> Self {
        let mut setup = SHELL_SETUP.lock().unwrap_or_else(PoisonError::into_inner);
        setup.push(target.clone());
        Self {
            target: target.clone(),
            done,
        }
    }

    /// 登记连接和部署目录，再在后台列出 shell、按需写脚本。
    /// 登录 shell 是 cmd 或 PowerShell 时没有可用的集成脚本。
    pub(in crate::app) fn start(self, connection: Connection, root: String, integrate: bool) {
        let posix = connection.host().posix_shell();
        let connection = remote::register(self.target.clone(), connection);
        let state = Arc::new(HostShells {
            connection,
            choices: OnceLock::new(),
            deferred: Mutex::new(posix.then_some(root)),
            installed: OnceLock::new(),
        });
        let mut hosts = HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
        hosts.retain(|(host, state)| host != &self.target && state.connection.strong_count() > 0);
        hosts.push((self.target.clone(), state.clone()));
        drop(hosts);
        std::thread::spawn(move || {
            let _setup = self;
            let Some(connection) = state.connection.upgrade() else {
                return;
            };
            let choices = if posix {
                std::thread::scope(|scope| {
                    if integrate && let Some(root) = state.take_root() {
                        scope.spawn(|| state.install(&connection, root));
                    }
                    detect_shells(&connection)
                })
            } else {
                detect_windows_shells(&connection)
            };
            let _ = state.choices.set(choices);
        });
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        let mut setup = SHELL_SETUP.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(at) = setup.iter().position(|host| *host == self.target) {
            setup.swap_remove(at);
        }
        drop(setup);
        if let Some(done) = &self.done {
            done();
        }
    }
}

/// 是否还在为 `target` 写集成脚本、列出 shell。
pub(crate) fn shell_pending(target: &Target) -> bool {
    let setup = SHELL_SETUP.lock().unwrap_or_else(PoisonError::into_inner);
    setup.contains(target)
}

/// 返回当前连接上检测到的 shell，登录 shell 排在最前。
pub(crate) fn shells(target: &Target) -> Vec<ShellChoice> {
    host_shells(target)
        .and_then(|state| state.choices.get().cloned())
        .unwrap_or_default()
}

/// 列出 POSIX 主机上的 shell，一次往返。
fn detect_shells(connection: &Connection) -> Vec<ShellChoice> {
    let mut exec = Exec::new("sh")
        .arg("-c")
        .arg(shells::REMOTE_DETECT)
        .arg("winc");
    for path in shells::remote_candidates() {
        exec = exec.arg(path);
    }
    run(connection, exec, Instant::now() + SHELLS_TIMEOUT).map_or_else(Vec::new, |output| {
        shells::remote_shells(&String::from_utf8_lossy(&output))
    })
}

/// 列出 Windows 主机上的 shell：先取得服务进程的环境变量，再请它判断
/// 可能的程序是否存在，两次往返。
fn detect_windows_shells(connection: &Connection) -> Vec<ShellChoice> {
    use std::collections::{HashMap, HashSet};

    let deadline = Instant::now() + SHELLS_TIMEOUT;
    let ask = |exec| {
        run(connection, exec, deadline).map(|out| String::from_utf8_lossy(&out).into_owned())
    };
    ask(Exec::this_server().arg("env")).map_or_else(Vec::new, |env| {
        // Windows 的环境变量名不区分大小写。
        let env: HashMap<String, String> = (env.lines())
            .filter_map(|line| line.split_once('='))
            .map(|(key, value)| (key.to_ascii_uppercase(), value.to_owned()))
            .collect();
        let var = |key: &str| env.get(&key.to_ascii_uppercase()).cloned();
        let candidates = shells::remote_windows_candidates(var);
        let exists = Exec::this_server().arg("exists");
        let exists = candidates.iter().fold(exists, |exec, path| exec.arg(path));
        let existing: HashSet<String> = ask(exists)
            .map(|out| out.lines().map(str::to_owned).collect())
            .unwrap_or_default();
        shells::remote_windows_shells(var, |path| existing.contains(path))
    })
}

/// 只返回安装成功时远端报告的脚本目录。
pub(crate) fn script_root(target: &Target) -> Option<Arc<str>> {
    host_shells(target)?.installed.get().cloned()
}

/// 连接时关着集成，之后又打开：等到新建终端才补写脚本。各窗口共用同一次准备。
pub(crate) fn prepare_scripts(target: &Target, done: impl Fn() + Send + 'static) {
    let Some(state) = host_shells(target) else {
        return;
    };
    let Some(root) = state.take_root() else {
        return;
    };
    let setup = Setup::begin(target, Some(Box::new(done)));
    std::thread::spawn(move || {
        let _setup = setup;
        if let Some(connection) = state.connection.upgrade() {
            state.install(&connection, root);
        }
    });
}

impl HostShells {
    fn take_root(&self) -> Option<String> {
        self.deferred
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// 一次往返写完全部脚本。目录只读或请求失败时，本次连接上的终端使用普通登录。
    fn install(&self, connection: &Connection, root: String) {
        let mut exec = Exec::new("sh")
            .arg("-c")
            .arg(winc_pty::scripts::REMOTE_INSTALL)
            .arg("winc")
            .arg(root);
        for (name, content) in winc_pty::scripts::remote() {
            exec = exec.arg(name).arg(content.as_ref());
        }
        let written = run(connection, exec, Instant::now() + SHELLS_TIMEOUT)
            .and_then(|output| String::from_utf8(output).ok())
            .filter(|dir| !dir.is_empty() && !dir.chars().any(char::is_control));
        if let Some(dir) = written {
            let _ = self.installed.set(dir.into());
        }
    }
}

#[cfg(test)]
mod tests;
