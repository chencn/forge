//! 语言服务器的命令：解析配置的命令或按语言选取插件声明的服务器，以及设置页检查命令能否运行。
//!
//! 启动服务器（[`Shell::lsp_command`]）与设置页的检查（[`Shell::check_lsp`]）共用同一次解析，
//! 设置页显示的服务器即为启动时使用的服务器。

use std::ffi::OsStr;
use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use winc_config::plugin::{Server, Servers};
use winc_i18n::t;

mod npm;
mod place;
mod remote_files;

pub(in crate::tools) use npm::project_provides;
pub use npm::real_path as lsp_real_path;
pub use place::{LspPlace, lsp_local_path, lsp_native_path, lsp_path, lsp_uri};

use super::process::{self, Cancel};
use super::{Shell, is_executable, names_a_path};

/// 查询版本的最长等待时间（10 秒）。
///
/// 经 xcrun 转发的程序首次运行要先定位工具链，Node、Python 实现的服务器要先加载解释器和依赖，
/// 都比普通命令行工具慢。取值留出冷启动的余量，避免把启动慢误判为无法运行；超时后按无法运行处理。
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// 设置页中一条语言服务器命令的检查结果。
#[derive(Debug, Clone, PartialEq)]
pub struct LspCheck {
    /// 解析出的可执行文件；命令无效或找不到程序时为原因，按当前界面语言写出。
    pub program: Result<PathBuf, String>,
    /// 命令对应的服务器：未配置命令时为按顺序选中的服务器，配置的命令与插件声明的命令行相同时为
    /// 该服务器，其余为 `None`。
    pub server: Option<Arc<Server>>,
    /// 查询版本的结果。
    pub version: VersionCheck,
    /// 已确认程序或其工具链组件不存在，区别于命令无效或主机无法查询。
    pub missing: bool,
}

impl LspCheck {
    /// 解析命令失败时的检查结果，`error` 为失败的原因。
    fn failed(servers: &Servers, language: &str, configured: Option<&str>, error: &Error) -> Self {
        let server = configured.and_then(|command| servers.with_command(language, command));
        // 设置页的说明行已写出配置的命令，找不到程序时不在提醒中再写一遍。
        let reason = match (error.kind(), configured) {
            (ErrorKind::NotFound, Some(_)) => t!("lsp-command-missing").to_owned(),
            _ => error.to_string(),
        };
        Self {
            missing: error.kind() == ErrorKind::NotFound,
            program: Err(reason),
            server: server.cloned(),
            version: VersionCheck::Skipped,
        }
    }
}

/// 运行服务器的版本参数（[`Server::version`]）的结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionCheck {
    /// 未运行：自定义命令、服务器没有版本参数，或找不到程序。
    Skipped,
    /// 以状态 0 退出；附输出中的第一个非空行。
    Passed(Option<String>),
    /// 以非零状态退出、超时或无法启动；附错误输出中的第一个非空行，或失败的原因。
    Failed(String),
}

/// 解析出的服务器命令。
struct Resolved {
    /// 可执行文件。
    program: PathBuf,
    /// 启动参数。
    args: Vec<String>,
    /// 对应的服务器，含义同 [`LspCheck::server`]。
    server: Option<Arc<Server>>,
}

/// 检查配置的服务器命令能否在项目根目录 `root` 所在的主机上解析，不访问磁盘，可以在界面线程上
/// 调用。程序的路径按那台主机的写法判断（见 [`LspPlace`]）。
///
/// # Errors
///
/// 命令无法拆分、为空，或以相对路径指定程序时返回原因，按当前界面语言写出。
pub fn validate_lsp_command(configured: &str, root: &Path) -> Result<(), String> {
    let place = LspPlace::of(root);
    // 发行版和远端主机的主目录要等待查询，检查写法时保留 `~/`，按那台主机上的绝对路径接受。
    let home = match place {
        LspPlace::Local => local_home(),
        _ => None,
    };
    split_command(configured, &place, home.as_deref())
        .map(drop)
        .map_err(|error| error.to_string())
}

/// 返回本机用户的主目录，用于展开本机命令中的 `~/`。
fn local_home() -> Option<PathBuf> {
    (std::env::var_os("HOME").map(PathBuf::from)).or_else(std::env::home_dir)
}

/// 将配置的命令拆分为程序名和参数，参数开头的 `~/` 替换为 `home`（为 `None` 时保留）。
///
/// 程序按服务器所在的主机 `place` 的写法换算（见 [`LspPlace::program_name`]），并拒绝相对路径：
/// 相对路径会解析到各个项目自带的程序。
fn split_command(
    configured: &str,
    place: &LspPlace,
    home: Option<&Path>,
) -> std::io::Result<(String, Vec<String>)> {
    let args = crate::tools::format::command::split(configured, home).map_err(|error| {
        Error::new(
            ErrorKind::InvalidInput,
            t!("lsp-command-invalid", error = error.as_str()),
        )
    })?;
    let mut args = args.into_iter();
    let name = (args.next())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, t!("lsp-command-empty")))?;
    let name = place
        .program_name(name)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, t!("lsp-command-relative")))?;
    Ok((name, args.collect()))
}

impl Shell {
    /// 在后台准备语言服务器的命令，使用格式化工具的命令语法和登录环境。
    ///
    /// 未指定命令时，按 `servers` 中的顺序在 `PATH` 中查找参与自动选择的服务器。指定的命令须是绝对
    /// 路径或 `PATH` 中的程序名：相对路径会解析到各个项目自带的可执行文件。
    ///
    /// # Errors
    ///
    /// 根目录无效、命令无法解析或找不到程序时返回错误，错误说明按当前界面语言写出。
    pub fn lsp_command(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
        configured: Option<&str>,
    ) -> std::io::Result<Command> {
        self.lsp_command_skipping(servers, language, root, configured, &[])
    }

    /// 同 [`Shell::lsp_command`]，自动选择时不选 `failed` 中的程序（此前启动失败的），改选后面的
    /// 候选；没有别的候选时仍选它们，让失败的原因保持可见。配置的命令不受影响。
    ///
    /// # Errors
    ///
    /// 同 [`Shell::lsp_command`]。
    pub fn lsp_command_skipping(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
        configured: Option<&str>,
        failed: &[PathBuf],
    ) -> std::io::Result<Command> {
        if !root.is_absolute() || winc_backend::is_remote(root) {
            return Err(Error::new(ErrorKind::InvalidInput, t!("lsp-unavailable")));
        }
        let resolved = self.resolve_lsp(servers, language, root, configured, failed, false)?;
        let mut command = self.command(&resolved.program);
        command.args(resolved.args);
        Ok(command)
    }

    /// 检查项目根目录 `root` 所在主机上 `language` 的服务器命令能否运行。
    ///
    /// 本机的解析方式与 [`Shell::lsp_command`] 相同，插件声明的服务器另外运行其版本参数，配置的其他
    /// 命令只检查程序是否存在。版本查询在临时目录中运行，不读取项目中的工具链设置，最多等待 10 秒
    /// （`VERSION_TIMEOUT`），超时后终止整个进程组。发行版和远端主机见 [`LspPlace`]，在那台主机
    /// 上查找程序，不查询版本。会访问磁盘并等待进程结束或远端应答，应在后台线程调用。
    pub fn check_lsp(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
        configured: Option<&str>,
    ) -> LspCheck {
        let place = LspPlace::of(root);
        if place != LspPlace::Local {
            return place::check_at(&place, root, servers, language, configured);
        }
        let resolved = match self.resolve_lsp(servers, language, root, configured, &[], false) {
            Ok(resolved) => resolved,
            Err(error) => {
                return LspCheck::failed(servers, language, configured, &error);
            }
        };
        self.checked(resolved, true)
    }

    /// 检查插件为根目录 `root` 提供的服务器命令 `command` 能否运行，查找程序的方式同
    /// [`Shell::lsp_plugin_program`]。项目目录中的程序和不在本机上的程序不查询版本。应在后台
    /// 线程调用。
    pub fn check_lsp_plugin(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
        command: &str,
        bins: Option<&[String]>,
    ) -> LspCheck {
        match self.lsp_plugin_program(language, root, command, bins) {
            Ok((program, args, project)) => {
                let resolved = Resolved {
                    program,
                    args,
                    server: servers.with_command(language, command).cloned(),
                };
                self.checked(resolved, !project && LspPlace::of(root) == LspPlace::Local)
            }
            Err(error) => LspCheck::failed(servers, language, Some(command), &error),
        }
    }

    /// 返回已找到程序的命令 `resolved` 的检查结果，`run` 为 `true` 时运行其版本参数。
    fn checked(&self, resolved: Resolved, run: bool) -> LspCheck {
        let server = resolved.server.as_ref();
        let version = match server.and_then(|s| s.version.as_ref()).filter(|_| run) {
            Some(args) => self.query_version(&resolved.program, args),
            None => VersionCheck::Skipped,
        };
        LspCheck {
            missing: matches!(version, VersionCheck::Failed(_))
                && (resolved.server.as_ref())
                    .and_then(|server| server.rustup_component())
                    .is_some_and(|component| {
                        self.rustup_missing_component(&resolved.program, component)
                    }),
            program: Ok(resolved.program),
            server: resolved.server,
            version,
        }
    }

    /// 解析根目录为 `root` 的 `language` 服务器命令：`configured` 为配置的命令，`None` 时按
    /// `servers` 的顺序查找参与自动选择的服务器（见 [`Shell::resolve_auto`]）。
    ///
    /// 会在 `PATH` 中查找程序，应在后台线程调用。
    fn resolve_lsp(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
        configured: Option<&str>,
        failed: &[PathBuf],
        plugin: bool,
    ) -> std::io::Result<Resolved> {
        let Some(configured) = configured else {
            return self.resolve_auto(servers, language, root, failed);
        };
        let (mut name, args) =
            split_command(configured, &LspPlace::Local, local_home().as_deref())?;
        if plugin && cfg!(windows) {
            name = winc_config::plugin::windows_program(&name).into_owned();
        }
        let path = Path::new(&name);
        let program = if names_a_path(&name, cfg!(windows)) {
            (!winc_backend::is_remote(path) && is_executable(path)).then(|| path.to_owned())
        } else if plugin && cfg!(windows) {
            self.find_exact(&name)
        } else {
            self.find(&name)
        };
        let program = program.ok_or_else(|| {
            if path.is_absolute() {
                Error::new(
                    ErrorKind::NotFound,
                    t!("lsp-command-not-found", command = name.as_str()),
                )
            } else {
                LspPlace::Local.missing(&name)
            }
        })?;
        Ok(Resolved {
            program,
            args,
            server: servers.with_command(language, configured).cloned(),
        })
    }

    /// 按 `servers` 的顺序选取根目录为 `root` 的 `language` 服务器：第一个已安装、参与自动选择且
    /// 能够使用的。
    ///
    /// 找不到要加载的文件的服务器跳过，只适用于某种包的服务器也只接受确认属于这种包的程序（见
    /// [`npm`]）。`failed` 中的程序（此前启动失败的）排在其他候选之后，只在没有别的候选时选用。
    ///
    /// # Errors
    ///
    /// 都找不到时返回 [`ErrorKind::NotFound`]。跳过了找不到所需文件的服务器且没有别的服务器时返回
    /// [`ErrorKind::Unsupported`]，附插件给出的说明。
    fn resolve_auto(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
        failed: &[PathBuf],
    ) -> std::io::Result<Resolved> {
        let (mut unusable, mut first_failed) = (None, None);
        for server in servers.automatic(language) {
            let package = server.package.as_ref();
            let program = match package.and_then(|p| Some((p, p.without.as_deref()?))) {
                Some((package, without)) => npm::find_lacking(self, root, server, package, without),
                None => self.find(&server.name),
            };
            let Some(program) = program else { continue };
            if let Some((package, loads)) = package.and_then(|p| Some((p, p.loads.as_ref()?)))
                && !npm::usable(root, &program, &package.name, loads)
            {
                unusable = Some(loads.message.as_str());
                continue;
            }
            let candidate = Resolved {
                program,
                args: server.args.clone(),
                server: Some(Arc::clone(server)),
            };
            if !failed.contains(&candidate.program) {
                return Ok(candidate);
            }
            first_failed.get_or_insert(candidate);
        }
        first_failed.ok_or_else(|| match unusable {
            Some(message) => Error::new(ErrorKind::Unsupported, message),
            None => {
                let names: Vec<&str> = (servers.automatic(language))
                    .map(|server| server.name.as_str())
                    .collect();
                LspPlace::Local.missing(&names.join(", "))
            }
        })
    }

    /// 在项目目录 `root` 中按默认的本地 bin 目录（`.venv/bin`、`node_modules/.bin` 等）查找
    /// `language` 的服务器，返回程序路径和参数。找到的程序来自项目，标记为 `project = true`。
    ///
    /// 仅支持本机路径（非远端、非 WSL），其他主机类型直接返回 `None`。
    pub fn lsp_environment_program(
        &self,
        servers: &Servers,
        language: &str,
        root: &Path,
    ) -> Option<(PathBuf, Vec<String>)> {
        // 只在本机查找：远端和 WSL 项目目录的程序路径无法直接传给本机使用。
        if winc_backend::is_remote(root) {
            return None;
        }
        // 只适用于某种包的服务器可能与旧版本的程序同名，不凭名称选用。
        let named = |server: &&Arc<Server>| {
            (server.package.as_ref()).is_none_or(|package| package.without.is_none())
        };
        (servers.automatic(language).filter(named)).find_map(|server| {
            let program = crate::tools::format::find_in_project(&server.name, root)?;
            Some((program, server.args.clone()))
        })
    }

    /// 查询项目根目录 `root` 所在环境下的 npm 全局 `node_modules` 目录（`npm root -g`）。
    ///
    /// 用于兼容通过代理程序（如 NVM Desktop、Volta、mise、asdf 的 shims）启动的全局 npm 语言服务器：
    /// 代理程序并非符号链接，无法从其路径推断包目录。本机优先使用 `near` 同目录的 `npm`，其次从
    /// `PATH` 查找；会在后台启动外部进程，仅应在常规路径查找失败时调用。
    pub fn npm_global_root(&self, root: &Path, near: Option<&Path>) -> Option<PathBuf> {
        let place = LspPlace::of(root);
        let mut command = match place {
            LspPlace::Local => {
                let npm = near
                    .and_then(|dir| {
                        let names =
                            super::file_names("npm", std::env::var_os("PATHEXT").as_deref());
                        names
                            .into_iter()
                            .map(|name| dir.join(name))
                            .find(|candidate| is_executable(candidate))
                    })
                    .or_else(|| self.find("npm"))?;
                let mut command = self.command(&npm);
                let dir = if winc_backend::fs::is_dir(root) {
                    root.to_path_buf()
                } else {
                    std::env::temp_dir()
                };
                command.current_dir(dir);
                command
            }
            LspPlace::Remote(_) => {
                if !winc_backend::fs::is_dir(root) {
                    return None;
                }
                let mut command = Command::new("npm");
                command.current_dir(root);
                command
            }
        };
        command.args(["root", "-g"]).stderr(Stdio::piped());
        let output = process::run(
            &mut command,
            Vec::new(),
            VERSION_TIMEOUT,
            &Cancel::default(),
        )
        .ok()?;
        if !output.status.success() {
            return None;
        }
        let text = match place {
            LspPlace::Local => winc_backend::local::decode_console_output(&output.stdout),
            LspPlace::Remote(_) => String::from_utf8_lossy(&output.stdout),
        };
        let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
        Some(lsp_local_path(root, Path::new(line)))
    }

    /// 同一工具目录的 rustup 可为未安装组件的代理提供安装入口。查询失败时保留原有版本错误。
    fn rustup_missing_component(&self, program: &Path, component: &str) -> bool {
        let Some(rustup) = self
            .find("rustup")
            .filter(|rustup| rustup.parent() == program.parent())
        else {
            return false;
        };
        let mut command = self.lsp_inspect_command(&rustup, &["component", "list", "--installed"]);
        command.env("RUSTUP_AUTO_INSTALL", "0");
        let Ok(output) = process::run(
            &mut command,
            Vec::new(),
            VERSION_TIMEOUT,
            &Cancel::default(),
        ) else {
            return false;
        };
        let Ok(installed) = std::str::from_utf8(&output.stdout) else {
            return false;
        };
        let mut components = installed
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .peekable();
        output.status.success()
            && components.peek().is_some()
            && !components.any(|installed| {
                (installed.strip_prefix(component))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
            })
    }

    fn lsp_inspect_command<S: AsRef<OsStr>>(&self, program: &Path, args: &[S]) -> Command {
        let mut command = self.command(program);
        command
            .args(args)
            .current_dir(std::env::temp_dir())
            .stderr(Stdio::piped());
        command
    }

    /// 以 `args` 运行 `program` 查询版本，按退出状态判断能否运行。
    fn query_version(&self, program: &Path, args: &[String]) -> VersionCheck {
        let mut command = self.lsp_inspect_command(program, args);
        let output = match process::run(
            &mut command,
            Vec::new(),
            VERSION_TIMEOUT,
            &Cancel::default(),
        ) {
            Ok(output) => output,
            Err(error) => return VersionCheck::Failed(error.to_string()),
        };
        let line = |bytes: &[u8]| {
            let text = winc_backend::local::decode_console_output(bytes);
            let line = text.lines().map(str::trim).find(|line| !line.is_empty());
            line.map(str::to_owned)
        };
        if output.status.success() {
            return VersionCheck::Passed(line(&output.stdout).or_else(|| line(&output.stderr)));
        }
        let name = program.file_name().unwrap_or(program.as_os_str());
        let name = name.to_string_lossy();
        let reason =
            (line(&output.stderr).or_else(|| line(&output.stdout))).unwrap_or_else(|| match output
                .status
                .code()
            {
                Some(code) => t!("format-tool-error", tool = name.as_ref(), code = code),
                None => t!("format-tool-exited", tool = name.as_ref()),
            });
        VersionCheck::Failed(reason)
    }
}
