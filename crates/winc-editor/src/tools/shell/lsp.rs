//! 语言服务器的命令：解析配置的命令或按语言选取内置服务器，以及设置页检查命令能否运行。
//!
//! 启动服务器（[`Shell::lsp_command`]）与设置页的检查（[`Shell::check_lsp`]）共用同一次解析，
//! 设置页显示的服务器即为启动时使用的服务器。

use std::io::{Error, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use winc_i18n::t;
use winc_lsp::Server;

mod place;
mod typescript;

pub use place::{LspPlace, lsp_local_path, lsp_native_path, lsp_path, lsp_uri};
pub(in crate::tools) use typescript::project_has_tsserver;

use super::process::{self, Cancel};
use super::{Shell, is_executable, names_a_path};

/// 查询版本的最长等待时间（10 秒）。
///
/// 经 xcrun 转发的程序首次运行要先定位工具链，Node、Python 实现的服务器要先加载解释器和依赖，
/// 都比普通命令行工具慢。取值留出冷启动的余量，避免把启动慢误判为无法运行；超时后按无法运行处理。
const VERSION_TIMEOUT: Duration = Duration::from_secs(10);

/// 设置页中一条语言服务器命令的检查结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspCheck {
    /// 解析出的可执行文件；命令无效或找不到程序时为原因，按当前界面语言写出。
    pub program: Result<PathBuf, String>,
    /// 命令对应的内置服务器：未配置命令时为按顺序选中的服务器，配置的命令与某个内置服务器的
    /// [`Server::command_line`] 相同时为该服务器，其余为 `None`。
    pub server: Option<&'static Server>,
    /// 查询版本的结果。
    pub version: VersionCheck,
    /// 已确认程序或其工具链组件不存在，区别于命令无效或主机无法查询。
    pub missing: bool,
}

impl LspCheck {
    /// 解析命令失败时的检查结果，`error` 为失败的原因。
    fn failed(language: &str, configured: Option<&str>, error: &Error) -> Self {
        let server =
            configured.and_then(|command| winc_lsp::server_with_command(language, command));
        // 设置页的说明行已写出配置的命令，找不到程序时不在提醒中再写一遍。
        let reason = match (error.kind(), configured) {
            (ErrorKind::NotFound, Some(_)) => t!("lsp-command-missing").to_owned(),
            _ => error.to_string(),
        };
        Self {
            missing: error.kind() == ErrorKind::NotFound,
            program: Err(reason),
            server,
            version: VersionCheck::Skipped,
        }
    }
}

/// 运行内置服务器的版本参数（[`Server::version`]）的结果。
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
    /// 对应的内置服务器，含义同 [`LspCheck::server`]。
    server: Option<&'static Server>,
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
    /// 未指定命令时，按语言的内置顺序在 `PATH` 中查找参与自动选择的服务器。
    /// typescript-language-server 要加载的 TypeScript 没有 `tsserver.js` 时改用 TypeScript 7 的
    /// 服务器。指定的命令须是绝对路径或 `PATH` 中的程序名：相对路径会解析到各个项目自带的可执行
    /// 文件。
    ///
    /// # Errors
    ///
    /// 根目录无效、命令无法解析或找不到程序时返回错误，错误说明按当前界面语言写出。
    pub fn lsp_command(
        &self,
        language: &str,
        root: &Path,
        configured: Option<&str>,
    ) -> std::io::Result<Command> {
        self.lsp_command_skipping(language, root, configured, &[])
    }

    /// 同 [`Shell::lsp_command`]，自动选择时不选 `failed` 中的程序（此前启动失败的），改选后面的
    /// 候选；没有别的候选时仍选它们，让失败的原因保持可见。配置的命令不受影响。
    ///
    /// # Errors
    ///
    /// 同 [`Shell::lsp_command`]。
    pub fn lsp_command_skipping(
        &self,
        language: &str,
        root: &Path,
        configured: Option<&str>,
        failed: &[PathBuf],
    ) -> std::io::Result<Command> {
        if !root.is_absolute() || winc_backend::is_remote(root) {
            return Err(Error::new(ErrorKind::InvalidInput, t!("lsp-unavailable")));
        }
        let resolved = self.resolve_lsp(language, root, configured, failed, false)?;
        let mut command = self.command(&resolved.program);
        command.args(resolved.args);
        Ok(command)
    }

    /// 检查项目根目录 `root` 所在主机上 `language` 的服务器命令能否运行。
    ///
    /// 本机的解析方式与 [`Shell::lsp_command`] 相同，内置服务器另外运行其版本参数，配置的其他
    /// 命令只检查程序是否存在。版本查询在临时目录中运行，不读取项目中的工具链设置，最多等待 10 秒
    /// （`VERSION_TIMEOUT`），超时后终止整个进程组。发行版和远端主机见 [`LspPlace`]，在那台主机
    /// 上查找程序，不查询版本。会访问磁盘并等待进程结束或远端应答，应在后台线程调用。
    pub fn check_lsp(&self, language: &str, root: &Path, configured: Option<&str>) -> LspCheck {
        let place = LspPlace::of(root);
        if place != LspPlace::Local {
            return place::check_at(&place, root, language, configured);
        }
        let resolved = match self.resolve_lsp(language, root, configured, &[], false) {
            Ok(resolved) => resolved,
            Err(error) => {
                return LspCheck::failed(language, configured, &error);
            }
        };
        let version = match resolved.server.and_then(|server| server.version) {
            Some(args) => self.query_version(&resolved.program, args),
            None => VersionCheck::Skipped,
        };
        LspCheck {
            missing: resolved
                .server
                .is_some_and(|server| server.name == "rust-analyzer")
                && matches!(version, VersionCheck::Failed(_))
                && self.rustup_missing_analyzer(&resolved.program),
            program: Ok(resolved.program),
            server: resolved.server,
            version,
        }
    }

    /// 解析根目录为 `root` 的 `language` 服务器命令：`configured` 为配置的命令，`None` 时按内置
    /// 顺序查找参与自动选择的服务器（见 [`Shell::resolve_auto`]）。
    ///
    /// 会在 `PATH` 中查找程序，应在后台线程调用。
    fn resolve_lsp(
        &self,
        language: &str,
        root: &Path,
        configured: Option<&str>,
        failed: &[PathBuf],
        plugin: bool,
    ) -> std::io::Result<Resolved> {
        let Some(configured) = configured else {
            return self.resolve_auto(language, root, failed);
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
            server: winc_lsp::server_with_command(language, configured),
        })
    }

    /// 按内置顺序选取根目录为 `root` 的 `language` 服务器：第一个已安装、参与自动选择且能够使用的。
    ///
    /// typescript-language-server 找不到 `tsserver.js`（TypeScript 7 不再提供）时跳过。没有可用的
    /// 服务器时改用 TypeScript 7 的原生服务器（[`winc_lsp::TYPESCRIPT_NATIVE`]），只适用于它支持的
    /// 语言，也只接受确认属于 TypeScript 7 的程序。`failed` 中的程序（此前启动失败的）排在其他
    /// 候选之后，只在没有别的候选时选用。
    ///
    /// # Errors
    ///
    /// 都找不到时返回 [`ErrorKind::NotFound`]。跳过了 typescript-language-server 且没有原生服务器
    /// 时返回 [`ErrorKind::Unsupported`]，说明 TypeScript 7 没有 `tsserver.js` 及解决办法。
    fn resolve_auto(
        &self,
        language: &str,
        root: &Path,
        failed: &[PathBuf],
    ) -> std::io::Result<Resolved> {
        let resolved = |program, server: &'static Server| Resolved {
            program,
            args: server.args.iter().map(|&arg| arg.to_owned()).collect(),
            server: Some(server),
        };
        let (mut skipped, mut first_failed) = (false, None);
        let found = winc_lsp::auto_servers(language).find_map(|server| {
            let program = self.find(server.name)?;
            if server.name == winc_lsp::TYPESCRIPT_SERVER
                && !typescript::tsserver_usable(root, &program)
            {
                skipped = true;
                return None;
            }
            let candidate = resolved(program, server);
            if failed.contains(&candidate.program) {
                first_failed.get_or_insert(candidate);
                return None;
            }
            Some(candidate)
        });
        if let Some(found) = found {
            return Ok(found);
        }
        let native = winc_lsp::servers_for(language)
            .find(|server| server.name == winc_lsp::TYPESCRIPT_NATIVE)
            .and_then(|server| Some(resolved(typescript::native_program(self, root)?, server)))
            .filter(|native| !failed.contains(&native.program));
        native.or(first_failed).ok_or_else(|| match skipped {
            true => Error::new(ErrorKind::Unsupported, t!("lsp-typescript-no-tsserver")),
            false => {
                let servers = winc_lsp::servers_for(language)
                    .filter(|s| s.auto || s.name == winc_lsp::TYPESCRIPT_NATIVE)
                    .map(|s| s.name)
                    .collect::<Vec<_>>()
                    .join(", ");
                LspPlace::Local.missing(&servers)
            }
        })
    }

    /// 在项目目录 `root` 中按默认的本地 bin 目录（`.venv/bin`、`node_modules/.bin` 等）查找
    /// `language` 的内置服务器，返回程序路径和参数。找到的程序来自项目，标记为 `project = true`。
    ///
    /// 仅支持本机路径（非远端、非 WSL），其他主机类型直接返回 `None`。
    pub fn lsp_environment_program(
        &self,
        language: &str,
        root: &Path,
    ) -> Option<(PathBuf, Vec<String>)> {
        // 只在本机查找：远端和 WSL 项目目录的程序路径无法直接传给本机使用。
        if winc_backend::is_remote(root) || crate::tools::wsl::locate_here(root).is_some() {
            return None;
        }
        for server in winc_lsp::auto_servers(language) {
            if let Some(program) = crate::tools::format::find_in_project(server.name, root) {
                let args = server.args.iter().map(|&a| a.to_owned()).collect();
                return Some((program, args));
            }
        }
        None
    }

    /// 同一工具目录的 rustup 可为未安装组件的代理提供安装入口。查询失败时保留原有版本错误。
    fn rustup_missing_analyzer(&self, program: &Path) -> bool {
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
            && !components.any(|component| {
                component == "rust-analyzer" || component.starts_with("rust-analyzer-")
            })
    }

    fn lsp_inspect_command(&self, program: &Path, args: &[&str]) -> Command {
        let mut command = self.command(program);
        command
            .args(args)
            .current_dir(std::env::temp_dir())
            .stderr(Stdio::piped());
        command
    }

    /// 以 `args` 运行 `program` 查询版本，按退出状态判断能否运行。
    fn query_version(&self, program: &Path, args: &[&str]) -> VersionCheck {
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
