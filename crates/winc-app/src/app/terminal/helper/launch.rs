//! 终端启动参数、路径换算与环境变量构造。

use std::path::PathBuf;

use super::channel::uses_connection;
use super::host_env;
use crate::app::terminal::python::TermPython;

/// 辅助进程的路径：环境变量 `WINC_PTY` 指定的，否则是和主程序放在一起的 `winc-pty`（Windows 上
/// 是 `winc-pty.exe`；安装包中是 `Contents/MacOS/winc-pty`，开发时是 `target/debug/winc-pty`）。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：辅助进程与主程序在同一目录"
)]
pub(super) fn helper_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("WINC_PTY") {
        return Some(path.into());
    }
    let exe = std::env::current_exe().ok()?;
    let path = exe
        .parent()?
        .join(format!("winc-pty{}", std::env::consts::EXE_SUFFIX));
    path.exists().then_some(path)
}

/// 设置中的默认 shell 是否用于在目录 `dir` 新建的终端：目录在远端主机上，或在 Windows 上位于
/// WSL 发行版中时不用。菜单中明确选择的 shell 不受此限制。
pub(in crate::app::terminal) fn default_shell_applies(dir: &[u8], windows: bool) -> bool {
    let dir = bytes_path(dir);
    let in_distro = windows && winc_editor::wsl::locate(&dir).is_some();
    !winc_backend::is_remote(&dir) && !in_distro
}

/// 把 shell 报告的工作目录 `path` 转换为编辑器使用的路径（见 [`reported_path`]）；不采用时返回
/// `None`。重启标签和恢复现场都使用该目录。
pub(super) fn local_cwd(root: Option<&std::path::Path>, path: Vec<u8>) -> Option<Vec<u8>> {
    let reported = bytes_path(&path);
    if winc_backend::is_remote(&reported) || on_another_host(root, &reported) {
        return None;
    }
    Some(match root {
        Some(root) => os_bytes(terminal_path(root, reported).as_os_str()),
        None => path,
    })
}

/// 把终端输出给出的路径 `path`（工作目录、输出中的文件位置）转换为编辑器使用的路径，见
/// [`terminal_path`]。
///
/// 写成虚拟路径的不采用，返回 `None`：虚拟路径指定连接的主机，只由编辑器自己生成，终端的输出
/// 不能借此让标签、链接指向任意主机。指向其他主机的网络路径同样不采用（见 [`on_another_host`]）。
pub(in crate::app) fn reported_path(
    root: Option<&std::path::Path>,
    path: PathBuf,
) -> Option<PathBuf> {
    if winc_backend::is_remote(&path) || on_another_host(root, &path) {
        return None;
    }
    Some(match root {
        Some(root) => terminal_path(root, path),
        None => path,
    })
}

/// 终端输出的 `path` 是否为打开的目录 `root` 之外的网络路径或设备路径。
///
/// 这样的路径不访问：主机不可达时查看它是否存在会让界面长时间无响应。打开的目录本身在网络
/// 共享上时，其中的路径照常使用。须在 [`terminal_path`] 换算之前判断，换算出的发行版路径同样
/// 以两个分隔符开头。
fn on_another_host(root: Option<&std::path::Path>, path: &std::path::Path) -> bool {
    path.to_str().is_some_and(winc_backend::names_host)
        && !root.is_some_and(|root| path.starts_with(root))
}

/// 把终端中的路径 `path` 转换为编辑器使用的路径：打开的目录 `root` 在远端主机上时，`/` 开头的
/// 路径是那台主机上的路径，位于 WSL 发行版中时属于同一发行版。远端为 Windows 时还转换盘符路径
/// 和反斜杠分隔符。其余路径原样返回。
///
/// 已经是远端主机上的路径时原样返回：标签记下的目录、恢复的现场都是换算过的，Unix 上这种路径
/// 同样以 `/` 开头，再换算一次会指向错误的位置。来自终端输出的路径经 [`reported_path`] 换算。
pub(in crate::app) fn terminal_path(root: &std::path::Path, path: PathBuf) -> PathBuf {
    if winc_backend::is_remote(&path) {
        return path;
    }
    let Some(at) = winc_backend::locate(root) else {
        return path;
    };
    if path.as_os_str().as_encoded_bytes().starts_with(b"/") {
        return winc_backend::virtual_path(&at.target, &os_bytes(path.as_os_str()));
    }
    if let Some(text) = path.to_str()
        && (text.contains('\\') || text.as_bytes().get(1) == Some(&b':'))
        && winc_backend::remote::host(&at.target)
            .is_some_and(winc_backend::remote::Host::is_windows)
    {
        if let Some(wire) = winc_backend::host_path::from_windows_text(text) {
            return winc_backend::virtual_path(&at.target, &wire);
        }
        return PathBuf::from(text.replace('\\', "/"));
    }
    path
}

/// shell 集成脚本放在哪里（配置目录下的 `shell`）；`terminal.shellIntegration` 关了时不注入。
pub(super) fn integration_dir(config: &winc_config::Config) -> Option<Vec<u8>> {
    if config.terminal_shell_integration == Some(false) {
        return None;
    }
    let config = winc_config::config_path()?;
    Some(os_bytes(config.parent()?.join("shell").as_os_str()))
}

/// 远端主机上的 shell 是否注入集成脚本；本机的 shell 由辅助进程按脚本目录决定。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::app::terminal) enum Integration {
    /// 不注入：设置里关了，或要运行的是一条命令。
    Off,
    /// 注入；`prompt` 为假时不换上 winc 的提示符（`terminal.prompt`），`python` 决定加载哪个
    /// Python 环境。
    On { prompt: bool, python: TermPython },
}

/// 新终端的启动方式：程序、参数和工作目录。
#[derive(Debug, PartialEq, Eq)]
pub(in crate::app::terminal) struct Launch {
    /// 要运行的程序；`None` 表示用户的默认 shell。
    pub(in crate::app::terminal) program: Option<Vec<u8>>,
    pub(in crate::app::terminal) args: Vec<Vec<u8>>,
    pub(in crate::app::terminal) login: bool,
    pub(in crate::app::terminal) cwd: Vec<u8>,
    /// 不启动 `program`，经编辑器的连接在这台远端主机上运行 `args` 中唯一的一项，见
    /// [`uses_connection`]。
    pub(in crate::app::terminal) remote: Option<winc_backend::Target>,
}

/// 返回在目录 `cwd` 新建终端时的启动方式。
///
/// `cwd` 在远端主机上时运行 `ssh` 登录那台主机并进入该目录，见 [`remote_launch`]。没有给出
/// `shell` 时用为那台主机设置的 shell（`remote.hosts`）。
///
/// 设置了 `shell` 时运行该命令（分词见 [`crate::app::terminal::shells::command_words`]）。在 Windows（`windows`）
/// 上且 `cwd` 位于 WSL 发行版中时，进入对应的发行版和目录：目录由 `wsl.exe` 的参数指定，进程本身
/// 从家目录启动。其余情况运行默认 shell。
pub(in crate::app::terminal) fn launch(
    shell: Option<&str>,
    cwd: Vec<u8>,
    windows: bool,
    integration: Integration,
) -> Launch {
    if let Some(at) = winc_backend::locate(&bytes_path(&cwd)) {
        use winc_backend::remote::{Host, Shell};
        // 用户为这台主机设置的 shell 在没有选定 shell 时使用。
        let own = crate::app::remote::hosts::shell(&at.target);
        // 登录 shell 是 cmd 或 PowerShell 的 Windows 主机：`shell` 是检测到的整条启动命令。
        let host = winc_backend::remote::host(&at.target);
        if let Some(Host::Windows(login @ (Shell::Cmd | Shell::PowerShell))) = host {
            return windows_launch(&at, login, shell.or(own.as_deref()));
        }
        let scripts = crate::app::remote::script_root(&at.target);
        // 只接受那台主机上的绝对路径（由调用方按检测到的 shell 确认）；本机的命令不适用。
        // 为这台主机设置的 shell 是用户写明的，也可以只写程序名，在那里的 `PATH` 中查找。
        let shell = (shell.and_then(crate::app::terminal::shells::program_path))
            .filter(|path| path.starts_with('/'))
            .or_else(|| {
                own.as_deref()
                    .and_then(crate::app::terminal::shells::program_path)
            });
        return remote_launch(&at, integration, scripts.as_deref(), shell.as_deref(), host);
    }
    // Windows 上 `/` 开头的目录来自 WSL 中的 shell，不是 Windows 程序可用的工作目录。
    let cwd = if windows && cwd.first() == Some(&b'/') {
        Vec::new()
    } else {
        cwd
    };
    let mut words = shell
        .map(crate::app::terminal::shells::command_words)
        .unwrap_or_default()
        .into_iter();
    if let Some(program) = words.next() {
        return Launch {
            program: Some(program.into_bytes()),
            args: words.map(String::into_bytes).collect(),
            login: !windows,
            cwd,
            remote: None,
        };
    }
    let dir = String::from_utf8_lossy(&cwd);
    let place = windows
        .then(|| winc_editor::wsl::locate(std::path::Path::new(dir.as_ref())))
        .flatten();
    let Some(place) = place else {
        return Launch {
            program: None,
            args: Vec::new(),
            login: true,
            cwd,
            remote: None,
        };
    };
    let args = ["-d", place.distro.as_str(), "--cd", place.path.as_str()];
    Launch {
        program: Some(b"wsl.exe".to_vec()),
        args: args.iter().map(|arg| arg.as_bytes().to_vec()).collect(),
        login: false,
        cwd: Vec::new(),
        remote: None,
    }
}

/// 返回在远端主机上的目录 `at` 新建终端时的启动方式：在本机的终端里运行 `ssh`，登录后进入该目录并换
/// 成那台主机上用户的登录 shell；启用了 shell 集成时一并注入。
/// 用户为那台主机设置的变量经 `env` 设置，见 [`host_env::with_posix_env`]。
///
/// 编辑器的连接可以复用时，`ssh` 经它开会话，不再登录；否则是另一条连接，为该主机指定了密钥文件时也
/// 用它。`RemoteCommand=none` 使配置中的登录命令不与这里的命令冲突。远端的命令先经用户的登录 shell
/// 解释，写法只用各种 shell 共有的部分，目录包在单引号内；设置中的 `shell` 是本机的命令，不适用。
pub(super) fn remote_launch(
    at: &winc_backend::Location,
    integration: Integration,
    scripts: Option<&str>,
    shell: Option<&str>,
    host: Option<winc_backend::remote::Host>,
) -> Launch {
    // 集成脚本已写到那台主机上（`scripts` 有值）时由其中的启动脚本启动 shell（见
    // `winc_pty::scripts`），否则直接启动登录 shell。`shell` 是那台主机上的路径，由调用方
    // 确认过在那台主机上存在。
    let start = match (integration, shell, scripts) {
        (Integration::On { prompt, python }, _, Some(dir)) => winc_pty::scripts::remote_command(
            prompt,
            python.remote_arg(),
            shell,
            host.is_some_and(|host| !host.is_windows()),
            dir,
        ),
        (_, Some(shell), _) => format!("exec {} -l", winc_pty::scripts::single_quoted(shell)),
        (_, None, _) if !at.target.is_ssh() => {
            r#"exec "${SHELL:-$(command -v bash || echo /bin/sh)}""#.to_owned()
        }
        (_, None, _) => "exec $SHELL -l".to_owned(),
    };
    let start = host_env::with_posix_env(start, &at.target);
    let dir = winc_pty::scripts::single_quoted(&posix_dir(at, host));
    remote_command_launch(at, format!("cd {dir} && {start}"), true)
}

/// 返回远端主机 `host` 上的目录 `at` 在 POSIX 写法的 shell 中的写法。Windows 主机上用 Git Bash
/// 等登录时写成 `C:/…`：那里的 `cd` 接受这种写法。
pub(in crate::app::terminal) fn posix_dir(
    at: &winc_backend::Location,
    host: Option<winc_backend::remote::Host>,
) -> String {
    let windows = host.is_some_and(winc_backend::remote::Host::is_windows);
    let dir = windows.then(|| winc_backend::host_path::windows_text(&at.path));
    dir.flatten()
        .unwrap_or_else(|| String::from_utf8_lossy(&at.path).into_owned())
}

/// 返回在登录 shell 为 `login` 的 Windows 主机上的目录 `at` 新建终端时的启动方式。
///
/// `command` 是检测到的 shell 的启动命令（见 `shells::remote_windows_shells`），没有时启动登录
/// shell 本身。远端的命令由登录 shell 解释：cmd 用 `cd /d` 进入目录、`&&` 连接，PowerShell 用
/// `Set-Location` 和调用运算符 `&`；含空格的程序路径在两者中加不同的引号。
/// 用户为那台主机设置的变量只在 PowerShell 中设置（见 [`host_env::powershell_env`]）。cmd 的
/// 命令行会展开值中的 `%`，无法按字面传递，不设置。
pub(super) fn windows_launch(
    at: &winc_backend::Location,
    login: winc_backend::remote::Shell,
    command: Option<&str>,
) -> Launch {
    use winc_backend::remote::Shell;

    let words = match command {
        Some(command) => crate::app::terminal::shells::command_words(command),
        None => vec!["cmd.exe".to_owned()],
    };
    let dir = winc_backend::host_path::windows_text(&at.path).map(|dir| dir.replace('/', "\\"));
    let line = if login == Shell::Cmd {
        let quote = |word: &str| match word.contains([' ', '&', '^', '(', ')']) {
            true => format!("\"{word}\""),
            false => word.to_owned(),
        };
        let run = words
            .iter()
            .map(|word| quote(word))
            .collect::<Vec<_>>()
            .join(" ");
        match dir {
            Some(dir) => format!("cd /d \"{dir}\" && {run}"),
            None => run,
        }
    } else {
        let quote = |word: &str| format!("'{}'", super::super::run::powershell_single(word));
        let run = match command {
            Some(_) => (words.iter())
                .map(|word| quote(word))
                .collect::<Vec<_>>()
                .join(" "),
            // 取登录 shell 自身的程序：它可能是 Windows PowerShell，也可能是 PowerShell。
            None => "(Get-Process -Id $PID).Path -NoLogo".to_owned(),
        };
        let env = host_env::powershell_env(&at.target, &[], true);
        match dir {
            Some(dir) => format!(
                "{env}Set-Location -ErrorAction Stop -LiteralPath {}; & {run}",
                quote(&dir)
            ),
            None => format!("{env}& {run}"),
        }
    };
    let mut args = terminal_ssh_args(at);
    args.push(line);
    Launch {
        program: Some(b"ssh".to_vec()),
        args: args.into_iter().map(String::into_bytes).collect(),
        login: false,
        cwd: Vec::new(),
        remote: None,
    }
}

/// 返回在远端目标 `at`（SSH 主机、本机或远端的 Docker 容器、WSL 发行版）上执行 `command` 的启动
/// 方式。`tty` 为真时分配伪终端（`ssh -t`、`docker exec -it`），为假时按非交互管道运行（`ssh -T`、
/// `docker exec -i`）。
/// 分配伪终端时可能改为经编辑器的连接运行，见 [`uses_connection`]。
pub(in crate::app::terminal) fn remote_command_launch(
    at: &winc_backend::Location,
    command: String,
    tty: bool,
) -> Launch {
    if tty && uses_connection(&at.target) {
        // 到容器的连接的对端已在容器中，与 `docker exec` 一样由 `sh` 解释命令。
        let command = match at.target.is_container() {
            true => format!("exec sh -c {}", winc_pty::scripts::single_quoted(&command)),
            false => command,
        };
        return Launch {
            program: None,
            args: vec![command.into_bytes()],
            login: false,
            cwd: Vec::new(),
            remote: Some(at.target.clone()),
        };
    }
    let docker_flags = if tty { "-it" } else { "-i" };
    if let Some((container, host)) = at.target.container() {
        return match host {
            Some(host) => {
                let mut args = terminal_ssh_args_for(&host, tty);
                args.push(format!(
                    "docker exec {docker_flags} {} sh -c {}",
                    winc_pty::scripts::single_quoted(container),
                    winc_pty::scripts::single_quoted(&command),
                ));
                Launch {
                    program: Some(b"ssh".to_vec()),
                    args: args.into_iter().map(String::into_bytes).collect(),
                    login: false,
                    cwd: Vec::new(),
                    remote: None,
                }
            }
            None => Launch {
                program: Some(b"docker".to_vec()),
                args: ["exec", docker_flags, container, "sh", "-c", &command]
                    .into_iter()
                    .map(|arg| arg.as_bytes().to_vec())
                    .collect(),
                login: false,
                cwd: Vec::new(),
                remote: None,
            },
        };
    }
    if let Some(distro) = at.target.distro() {
        return Launch {
            program: Some(b"wsl.exe".to_vec()),
            args: ["~", "-d", distro, "--exec", "sh", "-c", &command]
                .into_iter()
                .map(|arg| arg.as_bytes().to_vec())
                .collect(),
            login: false,
            cwd: Vec::new(),
            remote: None,
        };
    }
    let mut args = terminal_ssh_args_for(&at.target, tty);
    args.push(command);
    Launch {
        program: Some(b"ssh".to_vec()),
        args: args.into_iter().map(String::into_bytes).collect(),
        login: false,
        cwd: Vec::new(),
        remote: None,
    }
}

/// 返回为远端主机上的终端运行 `ssh` 的参数，最后是主机名和 `--`，其后接远端的命令。
///
/// 编辑器的连接可以复用时经它开会话；为该主机指定了密钥文件时用同一个；`RemoteCommand=none` 使
/// 配置中的登录命令不与这里的命令冲突。
fn terminal_ssh_args(at: &winc_backend::Location) -> Vec<String> {
    terminal_ssh_args_for(&at.target, true)
}

/// 同 [`terminal_ssh_args`]，接受连接目标本身及是否分配伪终端 `tty`。
fn terminal_ssh_args_for(target: &winc_backend::Target, tty: bool) -> Vec<String> {
    let tty_flag = if tty { "-t" } else { "-T" };
    let mut args: Vec<String> = [tty_flag, "-o", "RemoteCommand=none"]
        .map(str::to_owned)
        .into();
    // 编辑器的连接可以复用时经它开会话，不再握手和认证；用不上时 `ssh` 自行单独登录。
    if let Some(options) = winc_backend::remote::shared(target) {
        args.extend(options);
    }
    // 与编辑器的连接用同一个密钥文件。
    if let Some(key) = winc_backend::remote::identity(target) {
        args.extend(["-i".to_owned(), key]);
    }
    if let Some(port) = target.port() {
        args.extend(["-p".to_owned(), port.to_string()]);
    }
    args.extend([target.host().into_owned(), "--".to_owned()]);
    args
}

/// 内置终端中指明开出它的应用的变量：值是该应用监听的地址，带着它运行的 `winc --wait` 在该
/// 应用里打开文件。
pub(crate) const TERMINAL_ENV: &str = "WINC_TERMINAL";

/// 在 `base`（见 [`winc_backend::local::environment`]）的基础上返回给终端的环境变量。
///
/// `prompt` 为假时加上 `WINC_PROMPT=0`，`python` 不加载环境时加上
/// `WINC_PYTHON=0`，加载用户选择的环境时用 `WINC_PYTHON_ENV` 写明环境的目录；集成脚本据此决定
/// 是否替换默认提示符、加载哪个 Python 环境。`git_editor` 为真时 `GIT_EDITOR` 指向本应用。
pub(in crate::app::terminal) fn environment(
    base: Vec<(std::ffi::OsString, std::ffi::OsString)>,
    prompt: bool,
    python: &TermPython,
    git_editor: bool,
) -> Vec<(Vec<u8>, Vec<u8>)> {
    let ours = [
        "WINC_PROMPT",
        "WINC_PYTHON",
        "WINC_PYTHON_ENV",
        TERMINAL_ENV,
        // 辅助进程不去掉这个变量，从其他调试器的终端中启动时在这里去掉。
        "VSCODE_INSPECTOR_OPTIONS",
    ];
    // Windows 的环境变量名不分大小写。
    let same = |k: &std::ffi::OsStr, name: &str| match cfg!(windows) {
        true => k.eq_ignore_ascii_case(name),
        false => k == name,
    };
    let editor = git_editor.then(editor_command).flatten();
    let mut env: Vec<_> = (base.into_iter())
        .filter(|(k, _)| !ours.iter().any(|name| same(k, name)))
        .filter(|(k, _)| editor.is_none() || !same(k, "GIT_EDITOR"))
        .map(|(k, v)| (os_bytes(&k), os_bytes(&v)))
        .collect();
    if let Some(address) = crate::instance::own_address() {
        let address = os_bytes(address.as_os_str());
        env.push((TERMINAL_ENV.as_bytes().to_vec(), address));
    }
    if let Some(editor) = editor {
        env.push((b"GIT_EDITOR".to_vec(), editor.into_bytes()));
    }
    if !prompt {
        env.push((b"WINC_PROMPT".to_vec(), b"0".to_vec()));
    }
    match python {
        TermPython::Off => env.push((b"WINC_PYTHON".to_vec(), b"0".to_vec())),
        TermPython::Found => {}
        TermPython::Chosen(root) => {
            env.push((b"WINC_PYTHON_ENV".to_vec(), os_bytes(root.as_os_str())));
        }
    }
    // 从图形界面启动时没有区域设置：按系统的首选语言补上 `LANG`。系统没有对应的区域数据时
    // 不补，由辅助进程只声明字符编码。
    #[cfg(target_os = "macos")]
    if !env
        .iter()
        .any(|(k, _)| matches!(&k[..], b"LANG" | b"LC_ALL" | b"LC_CTYPE"))
        && let Some(name) = winc_i18n::Locale::system_posix()
        && winc_backend::fs::is_dir(
            std::path::Path::new("/usr/share/locale").join(format!("{name}.UTF-8")),
        )
    {
        env.push((b"LANG".to_vec(), format!("{name}.UTF-8").into_bytes()));
    }
    #[cfg(windows)]
    refresh_windows_path(&mut env);
    env
}

/// 合并进程当前 `PATH` 与 Windows 注册表中最新的系统/用户 `PATH`：保留进程原有顺序，把注册表中
/// 新增的条目按系统在前、用户在后的顺序去重追加到末尾（不区分大小写，忽略末尾反斜杠）。
#[cfg(any(windows, test))]
fn merge_windows_path(process: &str, system: Option<&str>, user: Option<&str>) -> String {
    let normalize = |entry: &str| {
        let trimmed = entry.trim();
        let trimmed = trimmed.trim_end_matches('\\');
        if trimmed.len() == 2 && trimmed.ends_with(':') {
            // 保留驱动器根目录的 `C:\`，避免与 `C:` 混淆。
            format!("{trimmed}\\").to_ascii_lowercase()
        } else {
            trimmed.to_ascii_lowercase()
        }
    };
    let mut seen = std::collections::HashSet::new();
    let mut merged = Vec::new();
    for source in [Some(process), system, user].into_iter().flatten() {
        for entry in source.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            if seen.insert(normalize(entry)) {
                merged.push(entry);
            }
        }
    }
    merged.join(";")
}

/// 在 Windows 上从注册表读取最新的系统与用户 `PATH`，把进程启动后新增的条目补进终端环境。
#[cfg(windows)]
fn refresh_windows_path(env: &mut Vec<(Vec<u8>, Vec<u8>)>) {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let system = read_registry_env_string(
        HKEY_LOCAL_MACHINE,
        r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        "Path",
    );
    let user = read_registry_env_string(HKEY_CURRENT_USER, "Environment", "Path");
    if system.is_none() && user.is_none() {
        return;
    }
    let existing = env
        .iter()
        .position(|(k, _)| k.eq_ignore_ascii_case(b"PATH"));
    let current = existing
        .map(|i| String::from_utf8_lossy(&env[i].1).into_owned())
        .unwrap_or_default();
    let merged = merge_windows_path(&current, system.as_deref(), user.as_deref());
    if let Some(i) = existing {
        env[i].1 = merged.into_bytes();
    } else if !merged.is_empty() {
        env.push((b"PATH".to_vec(), merged.into_bytes()));
    }
}

/// 使用 `RegGetValueW` 读取注册表中的环境变量字符串（自动展开 `REG_EXPAND_SZ` 中的 `%VAR%`）。
#[cfg(windows)]
#[allow(unsafe_code)] // 读取注册表只能调用系统接口
fn read_registry_env_string(
    root: windows_sys::Win32::System::Registry::HKEY,
    subkey: &str,
    value: &str,
) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegGetValueW};

    let wide = |text: &str| -> Vec<u16> {
        std::ffi::OsStr::new(text)
            .encode_wide()
            .chain([0])
            .collect()
    };
    let subkey = wide(subkey);
    let value = wide(value);
    let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
    let mut bytes: u32 = 0;
    // SAFETY: `subkey` 与 `value` 均以 NUL 结尾，传入空指针仅查询所需字节数。
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS || bytes == 0 {
        return None;
    }
    let mut buf = vec![0u16; (bytes as usize).div_ceil(2)];
    // SAFETY: `buf` 长度足够容纳 `bytes` 字节，`subkey` 与 `value` 均以 NUL 结尾。
    let status = unsafe {
        RegGetValueW(
            root,
            subkey.as_ptr(),
            value.as_ptr(),
            flags,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    // 注册表中的值可以带有多个结尾的 NUL，`bytes` 把它们都计入。
    let text = &buf[..(bytes as usize / 2).min(buf.len())];
    let len = text.iter().position(|&unit| unit == 0);
    Some(String::from_utf16_lossy(&text[..len.unwrap_or(text.len())]))
}

/// 运行配置可能在登录环境就绪前就已排队，向辅助进程发送时才补上套接字。
pub(super) fn apply_agent(env: &mut Vec<(Vec<u8>, Vec<u8>)>) {
    if let Some(socket) = winc_backend::remote::agent_socket() {
        env.retain(|(k, _)| k != b"SSH_AUTH_SOCK");
        env.push((b"SSH_AUTH_SOCK".to_vec(), os_bytes(&socket)));
    }
}

/// `host` 是本机的容器时，从登录 shell 的环境 `vars` 补上启动 `docker` 所需的变量：查找程序的
/// `PATH`，以及以 `DOCKER_` 开头的设置。
///
/// Windows 上终端的环境已是系统当前记录的环境，不需要补。
pub(super) fn apply_docker(
    env: &mut Vec<(Vec<u8>, Vec<u8>)>,
    host: Option<&winc_backend::Target>,
    vars: Option<&[(std::ffi::OsString, std::ffi::OsString)]>,
) {
    let container = host.and_then(winc_backend::Target::container);
    if cfg!(windows) || !matches!(container, Some((_, None))) {
        return;
    }
    for (key, value) in vars.into_iter().flatten() {
        let key = os_bytes(key);
        if key == b"PATH" || key.starts_with(b"DOCKER_") {
            env.retain(|(k, _)| *k != key);
            env.push((key, os_bytes(value)));
        }
    }
}

/// 返回让 `git` 在本应用中编辑文件的命令；取不到本程序的路径时返回 `None`。
fn editor_command() -> Option<String> {
    let program = crate::shell_command::current_program().ok()?;
    // `git` 经 shell 运行编辑器：Windows 上改用正斜杠，再按 shell 的写法引用。
    let program = match cfg!(windows) {
        true => PathBuf::from(program.to_str()?.replace('\\', "/")),
        false => program,
    };
    Some(format!(
        "{} --wait",
        crate::app::terminal::editor::shell_quote(&program)
    ))
}

/// 路径、环境变量按原样的字节传给辅助进程（它们不一定是 UTF-8）。
#[cfg(unix)]
pub(in crate::app::terminal) fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    s.as_bytes().to_vec()
}

/// 路径、环境变量按原样的字节传给辅助进程；非 Unix 平台只能先按 UTF-8 有损转换。
#[cfg(not(unix))]
pub(in crate::app::terminal) fn os_bytes(s: &std::ffi::OsStr) -> Vec<u8> {
    s.to_string_lossy().into_owned().into_bytes()
}

/// [`os_bytes`] 反过来：辅助进程报的目录换成路径。
#[cfg(unix)]
pub(in crate::app::terminal) fn bytes_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

/// [`os_bytes`] 反过来：辅助进程报的目录换成路径；非 Unix 平台按 UTF-8 有损转换。
#[cfg(not(unix))]
pub(in crate::app::terminal) fn bytes_path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::merge_windows_path;

    #[test]
    fn merge_windows_path_appends_new_registry_entries_deduplicated() {
        let merged = merge_windows_path(
            r"C:\Custom\bin;C:\Windows\System32\",
            Some(r"c:\windows\system32;C:\Program Files\Git\cmd"),
            Some(r"C:\Users\me\.cargo\bin;C:\Custom\bin\"),
        );
        assert_eq!(
            merged,
            r"C:\Custom\bin;C:\Windows\System32\;C:\Program Files\Git\cmd;C:\Users\me\.cargo\bin"
        );
    }

    #[cfg(unix)]
    #[test]
    fn apply_docker_only_updates_local_container_env() {
        use std::ffi::OsString;

        let vars = vec![
            (
                OsString::from("PATH"),
                OsString::from("/Users/me/.kiri/bin:/usr/bin"),
            ),
            (OsString::from("DOCKER_CONTEXT"), OsString::from("kiri")),
            (OsString::from("OTHER"), OsString::from("ignored")),
        ];
        let local = winc_backend::Target::docker("my-dev", None).unwrap();
        let ssh = winc_backend::Target::new("devbox").unwrap();
        let remote = winc_backend::Target::docker("my-dev", Some(&ssh)).unwrap();

        let base = || {
            vec![
                (b"PATH".to_vec(), b"/usr/bin".to_vec()),
                (b"DOCKER_CONTEXT".to_vec(), b"default".to_vec()),
            ]
        };

        let mut env = base();
        super::apply_docker(&mut env, Some(&local), Some(&vars));
        assert_eq!(
            env,
            vec![
                (b"PATH".to_vec(), b"/Users/me/.kiri/bin:/usr/bin".to_vec()),
                (b"DOCKER_CONTEXT".to_vec(), b"kiri".to_vec()),
            ]
        );

        for other in [None, Some(&ssh), Some(&remote)] {
            let mut env = base();
            super::apply_docker(&mut env, other, Some(&vars));
            assert_eq!(env, base());
        }
    }
}
