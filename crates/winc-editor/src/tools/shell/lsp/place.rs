//! 语言服务器运行在项目所在的主机上：本机、WSL 发行版，或经连接的远端主机。
//!
//! 服务器只认得它所在主机上的路径，发给它的 URI 按那台主机的写法生成（[`lsp_uri`]），它给出的
//! URI 换算回本程序的路径（[`lsp_path`]）。发行版和远端的程序按用户登录 shell 的 `PATH` 查找，
//! 服务器在发行版内经 `wsl.exe` 运行，在远端经连接运行、标准输入保持打开（[`Shell::lsp_launch`]）。

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use winc_backend::host_path;
use winc_backend::remote::{self, Exec, Running, Stopper};
use winc_i18n::t;
use winc_lsp::{Control, Exit, Launch, Spawned};

use super::{
    Error, ErrorKind, LspCheck, Resolved, Shell, VersionCheck, names_a_path, split_command,
    typescript,
};
use crate::tools::{remote_env, wsl};

/// 语言服务器所在的主机。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspPlace {
    /// 本机。
    Local,
    /// WSL 发行版中的位置。
    Wsl(wsl::Location),
    /// 经连接的远端主机上的位置。
    Remote(winc_backend::Location),
}

impl LspPlace {
    /// 返回路径 `path` 所在的主机。
    pub fn of(path: &Path) -> Self {
        if let Some(at) = winc_backend::locate(path) {
            Self::Remote(at)
        } else if let Some(at) = wsl::locate_here(path) {
            Self::Wsl(at)
        } else {
            Self::Local
        }
    }

    /// 是否由客户端监视文件：只在本机。发行版和远端的文件经文件共享或连接访问，变化通知不一定
    /// 送达，由服务器在它所在的主机上自己监视。
    pub fn watches(&self) -> bool {
        matches!(self, Self::Local)
    }

    /// 把命令中的程序 `name` 换算为这台主机上的写法，以相对路径指定程序时返回 `None`。
    ///
    /// 本机按本机的路径规则判断。发行版和远端主机上以 `/` 开头的是那台主机上的绝对路径，以 `~/`
    /// 开头的是那里用户主目录下的路径，与客户端所在系统的路径规则无关。发行版中的程序也可以写成
    /// 它在 Windows 上的访问路径，换算为发行版内的路径。Windows 远端主机另外接受带盘符的绝对
    /// 路径，那里没有主目录可以展开。只看写法，不访问磁盘。
    pub(super) fn program_name(&self, name: String) -> Option<String> {
        let (path, absolute) = match self {
            Self::Local => (
                names_a_path(&name, cfg!(windows)),
                Path::new(&name).is_absolute(),
            ),
            Self::Wsl(at) => {
                let tool = wsl::locate_here(Path::new(&name));
                if let Some(tool) = tool.filter(|tool| tool.distro.eq_ignore_ascii_case(&at.distro))
                {
                    return Some(tool.path);
                }
                let absolute = name.starts_with('/') || name.starts_with("~/");
                (names_a_path(&name, cfg!(windows)), absolute)
            }
            Self::Remote(at) => {
                let windows = remote_env::on_windows(&at.target);
                let absolute = name.starts_with('/')
                    || if windows {
                        host_path::from_windows_text(&name).is_some()
                    } else {
                        name.starts_with("~/")
                    };
                (names_a_path(&name, windows), absolute)
            }
        };
        (!path || absolute).then_some(name)
    }

    /// 返回这台主机上用户的主目录（那台主机上的写法），无法查询时返回 `None`。发行版和远端主机
    /// 第一次查询要等待应答，在后台线程上调用。`root` 是位于这台主机上的项目根目录。
    fn home(&self, root: &Path) -> Option<PathBuf> {
        match self {
            Self::Local => super::local_home(),
            Self::Wsl(_) => {
                let home = wsl::home_dir(root)?;
                wsl::locate_here(&home).map(|at| PathBuf::from(at.path))
            }
            Self::Remote(_) => {
                let home = winc_backend::locate(&remote_env::home_dir(root)?)?;
                String::from_utf8(home.path).ok().map(PathBuf::from)
            }
        }
    }

    /// 返回该位置在所在主机上的写法：本机为路径本身，发行版和远端为以 `/` 开头的路径。
    fn native(&self, path: &Path) -> Vec<u8> {
        match self {
            Self::Local => path.as_os_str().as_encoded_bytes().to_vec(),
            Self::Wsl(at) => at.path.as_bytes().to_vec(),
            Self::Remote(at) => at.path.clone(),
        }
    }
}

/// 返回 `path` 在其所在主机上的文件 URI；路径无法表示为 URI 时返回 `None`。
pub fn lsp_uri(path: &Path) -> Option<String> {
    match LspPlace::of(path) {
        LspPlace::Local => winc_lsp::file_uri(path),
        place => winc_lsp::path_uri(&place.native(path)),
    }
}

/// 把根目录为 `root` 的服务器给出的文件 URI 换算为本程序的路径；无法换算时返回 `None`。
pub fn lsp_path(root: &Path, uri: &str) -> Option<PathBuf> {
    match LspPlace::of(root) {
        LspPlace::Local => winc_lsp::file_path(uri),
        LspPlace::Wsl(at) => {
            let path = String::from_utf8(winc_lsp::uri_path(uri)?).ok()?;
            Some(wsl::from_distro(&at.distro, PathBuf::from(path)))
        }
        LspPlace::Remote(at) => {
            let path = winc_lsp::uri_path(uri)?;
            Some(winc_backend::virtual_path(&at.target, &path))
        }
    }
}

/// 把服务器所在主机上的路径 `native`（例如查找到的程序）换算为本程序可以访问的路径；`root` 是
/// 服务器的根目录。本机的路径原样返回。
pub fn lsp_local_path(root: &Path, native: &Path) -> PathBuf {
    match LspPlace::of(root) {
        LspPlace::Local => native.to_path_buf(),
        LspPlace::Wsl(at) => wsl::from_distro(&at.distro, native.to_path_buf()),
        LspPlace::Remote(at) => {
            let bytes = native.as_os_str().as_encoded_bytes();
            winc_backend::virtual_path(&at.target, bytes)
        }
    }
}

/// 返回本程序的路径 `path` 在其所在主机上的写法，例如交给服务器的初始化选项中的路径。
pub fn lsp_native_path(path: &Path) -> String {
    String::from_utf8_lossy(&LspPlace::of(path).native(path)).into_owned()
}

impl Shell {
    /// 解析项目根目录 `root` 所在主机上 `language` 的服务器命令：`configured` 为配置的命令，`None`
    /// 时按内置顺序查找参与自动选择的服务器。返回程序在那台主机上的路径和参数。
    ///
    /// 本机按格式化工具的登录环境查找（见 [`Shell::lsp_command`]）；发行版和远端按用户登录 shell
    /// 的 `PATH` 查找。未配置命令时三处的选取规则相同：typescript-language-server 找不到
    /// `tsserver.js` 时跳过，改用 TypeScript 7 的原生服务器。要等待查询，应在后台线程调用。
    ///
    /// # Errors
    ///
    /// 命令无法解析或找不到程序时返回错误，说明按当前界面语言写出。
    pub fn lsp_program(
        &self,
        language: &str,
        root: &Path,
        configured: Option<&str>,
        failed: &[PathBuf],
    ) -> io::Result<(PathBuf, Vec<String>)> {
        self.lsp_program_mode(language, root, configured, failed, false)
    }

    /// 在项目所在主机上解析插件的语言服务器命令。
    ///
    /// 插件给出 `bins` 时，先在服务器根目录 `root` 及其各级上级目录中按这些目录查找程序，找不到
    /// 再按 `PATH` 查找。返回程序、参数，以及程序是否在这些目录中找到、来自项目。
    ///
    /// # Errors
    ///
    /// 命令无法解析或找不到程序时返回错误。
    pub fn lsp_plugin_program(
        &self,
        language: &str,
        root: &Path,
        configured: &str,
        bins: Option<&[String]>,
    ) -> io::Result<(PathBuf, Vec<String>, bool)> {
        if let Some((program, args)) =
            bins.and_then(|bins| local_bin_program(root, configured, bins))
        {
            return Ok((program, args, true));
        }
        let (program, args) = self.lsp_program_mode(language, root, Some(configured), &[], true)?;
        Ok((program, args, false))
    }

    fn lsp_program_mode(
        &self,
        language: &str,
        root: &Path,
        configured: Option<&str>,
        failed: &[PathBuf],
        plugin: bool,
    ) -> io::Result<(PathBuf, Vec<String>)> {
        let place = LspPlace::of(root);
        if place == LspPlace::Local {
            if plugin {
                let resolved = self.resolve_lsp(language, root, configured, failed, true)?;
                return Ok((resolved.program, resolved.args));
            }
            let command = self.lsp_command_skipping(language, root, configured, failed)?;
            let args = command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned());
            return Ok((PathBuf::from(command.get_program()), args.collect()));
        }
        let resolved = resolve_at(&place, root, language, configured, failed, plugin)?
            .ok_or_else(|| io::Error::other(t!("lsp-host-unavailable")))?;
        Ok((resolved.program, resolved.args))
    }

    /// 准备在项目根目录 `root` 所在主机上运行服务器 `program`（那台主机上的路径）及参数 `args`，
    /// 加上环境变量 `env`。
    ///
    /// 本机为以格式化工具的登录环境运行的命令；发行版内经 `wsl.exe` 运行；远端经连接运行，标准
    /// 输入保持打开，`PATH` 取用户登录 shell 的，再加上用户为那台主机设置的变量（见
    /// [`remote_env::tool_env`]）。`env` 在这些之后设置，同名时以它为准。要等待远端应答，应在
    /// 后台线程调用。
    ///
    /// # Errors
    ///
    /// 远端的命令无法启动（没有连接、连接中断）时返回错误。
    pub fn lsp_launch(
        &self,
        root: &Path,
        program: &Path,
        args: &[String],
        env: &[(String, String)],
    ) -> io::Result<Launch> {
        match LspPlace::of(root) {
            LspPlace::Local => {
                let mut command = self.command(program);
                command.args(args).envs(env.iter().map(|(k, v)| (k, v)));
                Ok(Launch::Command(command))
            }
            LspPlace::Wsl(at) => {
                let mut command = Command::new("wsl.exe");
                let path = wsl::login_path(&at.distro);
                wsl::enter_login(&mut command, &at.distro, &at.path, path.as_deref());
                // 发行版内的变量经 `env` 设置：本机进程的环境变量不会传进发行版。
                if !env.is_empty() {
                    command.arg("env");
                    command.args(env.iter().map(|(k, v)| format!("{k}={v}")));
                }
                command.arg(program).args(args);
                Ok(Launch::Command(command))
            }
            LspPlace::Remote(_) => {
                let bytes = program.as_os_str().as_encoded_bytes();
                let mut exec = args
                    .iter()
                    .fold(Exec::new(bytes), |exec, arg| exec.arg(arg));
                let host = remote_env::tool_env(root, true);
                exec = (host.iter().chain(env)).fold(exec, |exec, (k, v)| exec.env(k, v));
                remote_spawn(root, &exec.keep_stdin())
            }
        }
    }
}

/// 在服务器根目录 `root` 及其各级上级目录中按插件指定的目录 `bins` 查找命令 `configured` 的
/// 程序，返回程序在服务器所在主机上的路径和参数。命令无法解析、程序写成路径或没有找到时返回
/// `None`。
fn local_bin_program(
    root: &Path,
    configured: &str,
    bins: &[String],
) -> Option<(PathBuf, Vec<String>)> {
    let place = LspPlace::of(root);
    let windows = match &place {
        LspPlace::Local => cfg!(windows),
        LspPlace::Wsl(_) => false,
        LspPlace::Remote(at) => remote_env::on_windows(&at.target),
    };
    let home = configured.contains('~').then(|| place.home(root)).flatten();
    let (name, args) = split_command(configured, &place, home.as_deref()).ok()?;
    if names_a_path(&name, windows) {
        return None;
    }
    let name = match windows {
        true => winc_config::plugin::windows_program(&name).into_owned(),
        false => name,
    };
    let found = crate::tools::format::find_in_bins(&name, root, bins, windows)?;
    let program = match place {
        LspPlace::Local => found,
        LspPlace::Wsl(_) => PathBuf::from(wsl::locate_here(&found)?.path),
        LspPlace::Remote(_) => {
            let wire = winc_backend::locate(&found)?.path;
            match windows {
                true => PathBuf::from(winc_backend::host_path::windows_text(&wire)?),
                false => PathBuf::from(String::from_utf8(wire).ok()?),
            }
        }
    };
    Some((program, args))
}

/// 在发行版或远端主机 `place`（项目根目录 `root` 所在）上解析 `language` 的服务器命令，含义同
/// [`Shell::lsp_program`]。命令中开头的 `~/` 按那台主机上用户的主目录展开。
///
/// 那台主机无法查询（连接中断、超时，或取不到主目录）时返回 `Ok(None)`。要等待查询，应在后台
/// 线程调用。
///
/// 未配置命令时的选取规则同本机（见 [`Shell::lsp_program`]）：依次取第一个已安装、能够使用且
/// 不在 `failed` 中的候选，候选为参与自动选择的服务器，其后是 TypeScript 7 的原生服务器。
/// typescript-language-server 找不到 `tsserver.js` 时跳过，原生服务器只接受确认属于 TypeScript
/// 7 的程序，项目安装的优先于 `PATH` 中的。能否使用要逐个到那台主机上检查，按顺序检查到第一个
/// 可用的为止。
///
/// # Errors
///
/// 命令无法解析，或查询后确认找不到程序时返回错误，说明按当前界面语言写出。跳过了
/// typescript-language-server 且没有别的可用服务器时返回 [`ErrorKind::Unsupported`]。
fn resolve_at(
    place: &LspPlace,
    root: &Path,
    language: &str,
    configured: Option<&str>,
    failed: &[PathBuf],
    plugin: bool,
) -> io::Result<Option<Resolved>> {
    // 插件的程序在 Windows 远端主机上按写明的扩展名查找。
    let exact = match place {
        LspPlace::Remote(at) if plugin => Some(at).filter(|at| remote_env::on_windows(&at.target)),
        _ => None,
    };
    let candidates: Vec<Resolved> = match configured {
        Some(configured) => {
            // 只在命令中有 `~` 时查询主目录：远端第一次查询要等待应答。
            let home = configured.contains('~').then(|| place.home(root)).flatten();
            let (mut name, args) = split_command(configured, place, home.as_deref())?;
            if exact.is_some() {
                name = winc_config::plugin::windows_program(&name).into_owned();
            }
            vec![Resolved {
                program: PathBuf::from(name),
                args,
                server: winc_lsp::server_with_command(language, configured),
            }]
        }
        None => (winc_lsp::auto_servers(language))
            .chain(native_server(language))
            .map(|server| Resolved {
                program: PathBuf::from(server.name),
                args: server.args.iter().map(|&arg| arg.to_owned()).collect(),
                server: Some(server),
            })
            .collect(),
    };
    let names: Vec<String> = (candidates.iter())
        .map(|candidate| candidate.program.to_string_lossy().into_owned())
        .collect();
    // 以 `/` 开头的程序是那台主机上的绝对路径，不必查找。仍以 `~/` 开头说明取不到主目录。
    let found = if let Some(at) = exact {
        let absolute = |name: &str| {
            host_path::from_windows_text(name)
                .or_else(|| name.starts_with('/').then(|| name.as_bytes().to_vec()))
        };
        if let Some(wire) = names.first().and_then(|name| absolute(name)) {
            let path = winc_backend::virtual_path(&at.target, &wire);
            let native = host_path::windows_text(&wire);
            let file = winc_backend::fs::is_file(&path)
                .then(|| native.map(PathBuf::from))
                .flatten();
            Some(vec![file])
        } else {
            remote_env::find_programs_mode(&at.target, &names, true)
        }
    } else if names.iter().all(|name| name.starts_with('/')) {
        Some(names.iter().map(|name| Some(PathBuf::from(name))).collect())
    } else if names.iter().any(|name| name.starts_with("~/")) {
        None
    } else {
        match place {
            LspPlace::Wsl(at) => {
                let path = wsl::login_path(&at.distro);
                wsl::find_programs(&at.distro, path.as_deref(), &names)
            }
            LspPlace::Remote(at) => remote_env::find_programs(&at.target, &names),
            LspPlace::Local => None,
        }
    };
    let Some(found) = found else {
        return Ok(None);
    };
    if configured.is_none() {
        let candidates = found.into_iter().zip(candidates);
        return pick_auto(place, root, candidates, failed, &names).map(Some);
    }
    let installed: Vec<Resolved> = (found.into_iter().zip(candidates))
        .filter_map(|(program, candidate)| {
            Some(Resolved {
                program: program?,
                ..candidate
            })
        })
        .collect();
    // 此前启动失败的程序排在其他候选之后：没有别的候选时仍选它，让失败的原因保持可见。
    let at = (installed.iter())
        .position(|candidate| !failed.contains(&candidate.program))
        .unwrap_or(0);
    (installed.into_iter().nth(at))
        .map(Some)
        .ok_or_else(|| place.missing(&names.join(", ")))
}

/// 返回 `language` 的 TypeScript 7 原生服务器，该语言没有时为 `None`。
fn native_server(language: &str) -> Option<&'static winc_lsp::Server> {
    winc_lsp::servers_for(language).find(|server| server.name == winc_lsp::TYPESCRIPT_NATIVE)
}

/// 从按优先顺序排列的候选 `candidates`（附查找到的程序）中选出自动选择的服务器，规则见
/// [`resolve_at`]。`names` 为各候选的程序名，用于说明找不到的程序。
///
/// 按顺序检查，取第一个可用且不在 `failed` 中的候选。可用的候选都在 `failed` 中时取其中的
/// 第一个。
fn pick_auto(
    place: &LspPlace,
    root: &Path,
    candidates: impl Iterator<Item = (Option<PathBuf>, Resolved)>,
    failed: &[PathBuf],
    names: &[String],
) -> io::Result<Resolved> {
    let (mut skipped, mut first_failed) = (false, None);
    for (program, candidate) in candidates {
        let name = candidate.server.map_or("", |server| server.name);
        let local = |program: &Path| lsp_local_path(root, program);
        let program = match name {
            winc_lsp::TYPESCRIPT_NATIVE => {
                let project = local_bin_program(
                    root,
                    winc_lsp::TYPESCRIPT_NATIVE,
                    &["node_modules/.bin".to_owned()],
                )
                .map(|(program, _)| program);
                let native = |program: &PathBuf| typescript::is_native(&local(program));
                project.filter(native).or_else(|| program.filter(native))
            }
            winc_lsp::TYPESCRIPT_SERVER => program.filter(|program| {
                let usable = typescript::tsserver_usable(root, &local(program));
                skipped |= !usable;
                usable
            }),
            _ => program,
        };
        let Some(program) = program else { continue };
        let candidate = Resolved {
            program,
            ..candidate
        };
        if !failed.contains(&candidate.program) {
            return Ok(candidate);
        }
        first_failed.get_or_insert(candidate);
    }
    first_failed.ok_or_else(|| match skipped {
        true => Error::new(ErrorKind::Unsupported, t!("lsp-typescript-no-tsserver")),
        false => place.missing(&names.join(", ")),
    })
}

/// 检查发行版或远端主机 `place`（项目根目录 `root` 所在）上 `language` 的服务器命令，见
/// [`Shell::check_lsp`]。
///
/// 程序在那台主机上查找。配置的命令写明绝对路径时，另外检查那里的程序存在并可以运行。那台主机
/// 无法查询时说明安装状态未知，不报告找不到。不在那台主机上运行版本参数。要等待远端应答，应在
/// 后台线程调用。
pub(super) fn check_at(
    place: &LspPlace,
    root: &Path,
    language: &str,
    configured: Option<&str>,
) -> LspCheck {
    let unknown = |server| LspCheck {
        missing: false,
        program: Err(t!("format-tool-status-unknown").to_owned()),
        server,
        version: VersionCheck::Skipped,
    };
    let resolved = match resolve_at(place, root, language, configured, &[], false) {
        Ok(Some(resolved)) => resolved,
        Ok(None) => {
            let server = configured.and_then(|c| winc_lsp::server_with_command(language, c));
            return unknown(server);
        }
        Err(error) => return LspCheck::failed(language, configured, &error),
    };
    // 经查找得到的程序已确认存在；以 `/` 开头的路径可能未经查找，另行检查。
    let unix = resolved
        .program
        .as_os_str()
        .as_encoded_bytes()
        .starts_with(b"/");
    if configured.is_some() && unix {
        match runnable(root, &resolved.program) {
            Some(true) => {}
            Some(false) => {
                let name = resolved.program.to_string_lossy();
                let error = place.missing(&name);
                return LspCheck::failed(language, configured, &error);
            }
            None => return unknown(resolved.server),
        }
    }
    LspCheck {
        missing: false,
        program: Ok(resolved.program),
        server: resolved.server,
        version: VersionCheck::Skipped,
    }
}

/// 根目录为 `root` 的服务器所在主机上的程序 `native` 是否存在并可以运行，无法查询时返回 `None`。
fn runnable(root: &Path, native: &Path) -> Option<bool> {
    match winc_backend::fs::metadata(lsp_local_path(root, native)) {
        Ok(m) => Some(m.is_file() && m.unix.is_none_or(|u| u.mode & 0o111 != 0)),
        Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => Some(false),
        Err(_) => None,
    }
}

impl LspPlace {
    pub(super) fn missing(&self, servers: &str) -> Error {
        let reason = match self {
            Self::Local => t!("lsp-missing-local", servers = servers),
            Self::Wsl(at) => t!(
                "lsp-missing-wsl",
                servers = servers,
                distro = at.distro.as_str()
            ),
            Self::Remote(at) => t!(
                "lsp-missing-ssh",
                servers = servers,
                host = at.target.as_str()
            ),
        };
        Error::new(ErrorKind::NotFound, reason)
    }
}

/// 在 `root` 所在的远端主机上启动保持标准输入打开的 `exec`，作为语言服务器的进程。
fn remote_spawn(root: &Path, exec: &Exec) -> io::Result<Launch> {
    let (errors, sink) = io::pipe()?;
    let mut running = remote::spawn(root, exec)?;
    let mut sink = Some(sink);
    // 标准错误随到随写进管道；命令结束、`running` 丢弃时管道的写入端随之关闭。
    running.forward_stderr(move |data| {
        if sink
            .as_mut()
            .is_some_and(|pipe| pipe.write_all(data).is_err())
        {
            sink = None;
        }
    });
    let exited = Arc::new(Exited::default());
    let control = RemoteControl {
        exited: Arc::clone(&exited),
        stopper: running.stopper(),
    };
    Ok(Launch::Spawned(Spawned {
        stdin: Box::new(running.input()),
        stdout: Box::new(RemoteOutput { running, exited }),
        stderr: Box::new(errors),
        control: Box::new(control),
    }))
}

/// 远端命令的退出状态：读完标准输出时记下，供检查退出的一方等待。
#[derive(Default)]
struct Exited {
    /// 已结束时为退出码（被结束或连接中断时为 `None`）。
    code: Mutex<Option<Option<i32>>>,
    /// 记下退出状态时通知。
    done: Condvar,
}

impl Exited {
    /// 记下退出码 `code`；已记下时不变。
    fn set(&self, code: Option<i32>) {
        let mut slot = self.code.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.is_none() {
            *slot = Some(code);
            self.done.notify_all();
        }
    }
}

/// 转换为退出状态：退出码为 0 时正常；被结束或连接中断时没有退出码。
fn exit_of(code: Option<i32>) -> Exit {
    Exit {
        success: code == Some(0),
        code,
        text: match code {
            Some(code) => format!("exit status: {code}"),
            None => "no exit status".to_owned(),
        },
    }
}

/// 远端命令的标准输出：读到结束或出错时记下退出状态。
struct RemoteOutput {
    /// 运行中的命令。
    running: Running,
    /// 共用的退出状态。
    exited: Arc<Exited>,
}

impl Read for RemoteOutput {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = self.running.read(buf);
        match &result {
            Ok(0) if !buf.is_empty() => self.exited.set(self.running.code().flatten()),
            Err(_) => self.exited.set(None),
            Ok(_) => {}
        }
        result
    }
}

impl Drop for RemoteOutput {
    /// 读取的一方不再读取时，命令按已结束处理：丢弃 `running` 会结束仍在运行的命令。
    fn drop(&mut self) {
        self.exited.set(self.running.code().flatten());
    }
}

/// 远端命令的退出检查与终止。
struct RemoteControl {
    /// 共用的退出状态。
    exited: Arc<Exited>,
    /// 结束命令的句柄。
    stopper: Stopper,
}

impl Control for RemoteControl {
    fn id(&self) -> Option<u32> {
        None
    }

    fn try_wait(&mut self) -> io::Result<Option<Exit>> {
        let code = *self
            .exited
            .code
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Ok(code.map(exit_of))
    }

    fn wait(&mut self) -> io::Result<Exit> {
        let mut code = self
            .exited
            .code
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(code) = *code {
                return Ok(exit_of(code));
            }
            code = self
                .exited
                .done
                .wait(code)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// 通知对端结束命令，并立即按已结束处理：连接停滞时结束的应答可能一直不到，等待退出的一方
    /// 不能因此一直等下去。
    fn kill(&mut self) {
        self.stopper.stop();
        self.exited.set(None);
    }
}
