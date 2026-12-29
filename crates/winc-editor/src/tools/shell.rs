//! 运行外部程序（格式化工具、`git` 等）的公共部分：用户 shell 的环境（[`Shell`]）、在 `PATH`
//! 里找程序，以及带超时和取消的运行（`process::run`、[`Cancel`]）。
//!
//! 从图形界面启动的应用只继承系统提供的最小环境，`PATH` 里缺少用户自己装的工具，因此第一次
//! 用到时向用户的登录 shell 查询一次环境（见 `environment::resolve`），之后各处共用。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：在本机的 PATH 中查找程序"
)]

pub(crate) mod environment;
mod lsp;
pub(crate) mod process;

pub(super) use lsp::project_provides;
pub use lsp::{
    LspCheck, LspPlace, VersionCheck, lsp_local_path, lsp_native_path, lsp_path, lsp_real_path,
    lsp_uri, validate_lsp_command,
};
pub use process::{
    BackgroundExit, BackgroundOutput, Cancel, Feed, Head, HeadOutput, Kept, LISTING_LIMIT,
    PLUGIN_TEXT_LIMIT, capture_background, capture_head, capture_items, capture_listing,
};

use std::ffi::{OsStr, OsString};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use environment::Vars;

/// 运行外部程序所用的环境，各线程、各功能（格式化、`git`）共用同一个实例。
#[derive(Debug, Clone)]
pub struct Shell(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    /// 第一次用到时才获取：需要运行一次登录 shell，用不到外部程序的用户不必付出这一开销。
    /// [`Shell::refresh`] 会整体替换它。
    vars: RwLock<Option<Arc<Vars>>>,
    /// 取环境期间持有，使同时调用的线程等待同一次运行。
    resolving: Mutex<()>,
    /// 测试中直接给定，不运行用户的登录 shell。
    fixed: Option<Arc<Vars>>,
    /// `PATH` 各目录的文件清单，取到环境时列出，[`Shell::list`] 更新；尚未取到环境时为 `None`。
    listing: Mutex<Option<Arc<Listing>>>,
}

impl Default for Shell {
    fn default() -> Self {
        Shell::with(None)
    }
}

impl Shell {
    /// 使用给定的环境变量创建，不运行登录 shell（测试用）。
    pub fn with_vars(vars: Vec<(OsString, OsString)>) -> Self {
        Shell::with(Some(vars))
    }

    fn with(fixed: Option<Vars>) -> Self {
        let listing = fixed
            .as_ref()
            .map(|vars| Arc::new(Listing::read(path_value(vars, cfg!(windows)))));
        Shell(Arc::new(Shared {
            vars: RwLock::new(None),
            resolving: Mutex::new(()),
            fixed: fixed.map(Arc::new),
            listing: Mutex::new(listing),
        }))
    }

    /// 是否已取到环境：已取到时在 `PATH` 里找程序无需再等待。
    pub fn is_ready(&self) -> bool {
        self.0.fixed.is_some() || self.current().is_some()
    }

    /// 等到取到环境；已取到时立即返回。
    ///
    /// 第一次调用要运行登录 shell，会等待，应在后台线程调用。
    pub fn resolve(&self) {
        self.vars();
    }

    /// 返回运行外部程序所用的环境。
    ///
    /// 第一次调用时要运行登录 shell，最多等待 5 秒（`environment::SHELL_TIMEOUT`），随后列出
    /// `PATH` 的清单；同时调用的多个线程等待的是同一次运行。
    fn vars(&self) -> Arc<Vars> {
        if let Some(vars) = self.0.fixed.clone().or_else(|| self.current()) {
            return vars;
        }
        let _resolving = self.resolving();
        self.current().unwrap_or_else(|| self.load())
    }

    /// 返回已取到的环境，尚未取到时返回 `None`。
    fn current(&self) -> Option<Arc<Vars>> {
        self.0
            .vars
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn resolving(&self) -> std::sync::MutexGuard<'_, ()> {
        self.0
            .resolving
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// 运行登录 shell 取环境，列出 `PATH` 的清单，随后替换已取到的环境。调用时须持有
    /// `resolving`。
    fn load(&self) -> Arc<Vars> {
        let vars = Arc::new(environment::resolve());
        // 远端连接所用的 `ssh` 也要用登录 shell 环境中的代理套接字，与格式化共用这一次查询。
        let socket = vars.iter().find(|(name, _)| name == "SSH_AUTH_SOCK");
        winc_backend::remote::set_agent_socket(socket.map(|(_, value)| value.clone()));
        winc_backend::remote::set_docker_environment(Arc::clone(&vars));
        let listing = Listing::read(path_value(&vars, cfg!(windows)));
        *self.listing() = Some(Arc::new(listing));
        *self.0.vars.write().unwrap_or_else(PoisonError::into_inner) = Some(vars.clone());
        vars
    }

    /// 重新取环境并列出 `PATH` 的清单，之后的查找与运行使用新的环境。测试中给定了环境时
    /// 什么也不做。
    ///
    /// 用于安装程序改变了登录 shell 的环境之后。要运行登录 shell，应在后台线程调用。
    pub fn refresh(&self) {
        if self.0.fixed.is_none() {
            let _resolving = self.resolving();
            self.load();
        }
    }

    /// Windows 上系统记录的 `PATH` 有变化时同 [`Shell::refresh`]，返回是否重新取过环境。没有变化时
    /// 不列出各目录。
    ///
    /// 要读取系统记录的环境，应在后台线程调用。
    pub fn refresh_path(&self) -> bool {
        let now = winc_backend::local::environment();
        let changed =
            self.0.fixed.is_none() && path_value(&now, cfg!(windows)) != self.path_now().as_deref();
        if changed {
            self.refresh();
        }
        changed
    }

    fn listing(&self) -> std::sync::MutexGuard<'_, Option<Arc<Listing>>> {
        self.0
            .listing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// 在 `PATH` 里找程序 `name`（Windows 上按 `PATHEXT` 补扩展名）；找不到时返回 `None`。
    ///
    /// 逐个目录检查文件，探测次数与 `PATH` 的目录数成正比，应在后台线程调用；第一次调用要先
    /// 取到环境，会等待。
    pub fn find(&self, name: &str) -> Option<PathBuf> {
        let vars = self.vars();
        let found = find_in_path(name, path_value(&vars, cfg!(windows)));
        // 清单中没有的程序是列出之后才安装的，此时更新清单。
        if found.is_some() && self.peek(name) == Some(None) {
            self.list();
        }
        found
    }

    /// 仅按给出的完整文件名查找 Windows 插件程序。
    pub fn find_exact(&self, name: &str) -> Option<PathBuf> {
        let vars = self.vars();
        let path = path_value(&vars, true)?;
        exact_in_dirs(name, std::env::split_paths(path), is_executable)
    }

    /// 按 `PATH` 的清单找程序 `name`，不等待：尚未取到环境时返回 `None`。
    ///
    /// 清单已排除不存在的文件，只检查各目录中同名的文件是否可执行，耗时与 `PATH` 的目录数
    /// 无关，可以在界面线程上调用。列出之后才安装的程序要到下一次 [`Shell::list`] 才能找到。
    pub fn peek(&self, name: &str) -> Option<Option<PathBuf>> {
        let listing = self.listing().clone()?;
        Some(listing.find(name))
    }

    /// 返回取到的环境中的 `PATH`，不等待：尚未取到环境时返回 `None`。
    pub fn path_now(&self) -> Option<OsString> {
        let vars = self.0.fixed.clone().or_else(|| self.current())?;
        path_value(&vars, cfg!(windows)).map(OsStr::to_os_string)
    }

    /// 返回取到的环境变量，不等待：尚未取到环境时返回 `None`。
    pub fn vars_now(&self) -> Option<Arc<Vec<(OsString, OsString)>>> {
        self.0.fixed.clone().or_else(|| self.current())
    }

    /// 重新列出 `PATH` 各目录的文件，返回清单是否有变化。
    ///
    /// 要读取每个目录，应在后台线程调用；第一次调用要先取到环境，会等待。
    pub fn list(&self) -> bool {
        let vars = self.vars();
        let listing = Listing::read(path_value(&vars, cfg!(windows)));
        let mut current = self.listing();
        if current.as_deref() == Some(&listing) {
            return false;
        }
        *current = Some(Arc::new(listing));
        true
    }

    /// 返回运行 `program` 的命令：环境换成用户 shell 的环境，并设置 `NO_COLOR=1`。
    ///
    /// 第一次调用要先取到环境，会等待。
    pub fn command(&self, program: &Path) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .envs(self.vars().iter().map(|(k, v)| (k, v)))
            .env("NO_COLOR", "1");
        command
    }
}

/// 本进程是否从终端启动，环境继承自终端中的 shell。
///
/// `TERM` 为 `linux` 时是在 Linux 的虚拟控制台登录后启动的图形会话：其中的程序都继承这个值，但
/// 没有 `.zshrc` 等交互式 shell 的设置，不算从终端启动。
pub fn started_from_terminal() -> bool {
    std::env::var_os("TERM").is_some_and(|term| term != "linux")
}

/// 命令名是否按路径解析：含路径分隔符，或在 Windows 上含盘符前缀。
///
/// Windows 上的 `C:server` 相对于 C 盘的当前目录，不能作为程序名在 `PATH` 中查找。
fn names_a_path(name: &str, windows: bool) -> bool {
    name.contains('/') || (windows && (name.contains('\\') || name.contains(':')))
}

/// 返回环境 `vars` 中 `PATH` 的值。
///
/// Windows 上环境变量名不区分大小写，系统默认写作 `Path`；`ignore_case` 为真时按此比较。
fn path_value(vars: &Vars, ignore_case: bool) -> Option<&OsStr> {
    vars.iter()
        .find(|(name, _)| {
            if ignore_case {
                name.eq_ignore_ascii_case("PATH")
            } else {
                name == "PATH"
            }
        })
        .map(|(_, value)| value.as_os_str())
}

/// 在 `path`（`PATH` 的值）中查找程序；只考虑绝对路径的目录。
fn find_in_path(name: &str, path: Option<&OsStr>) -> Option<PathBuf> {
    let names = file_names(name, std::env::var_os("PATHEXT").as_deref());
    std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute())
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| is_executable(candidate))
}

fn exact_in_dirs(
    name: &str,
    dirs: impl Iterator<Item = PathBuf>,
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    dirs.filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| exists(candidate))
}

/// `PATH` 中各个绝对路径的目录及其文件名的散列（升序），按 `PATH` 的顺序排列，重复的目录只保留
/// 第一个。
///
/// 散列为 `None` 的目录无法列出（存在但没有读取权限），查找时直接检查其中的文件。清单只用于
/// 排除不存在的文件，命中后仍检查文件本身，因此散列冲突和文件名的大小写不影响查找结果。
#[derive(Debug, PartialEq)]
struct Listing(Vec<(PathBuf, Option<Vec<u64>>)>);

impl Listing {
    /// 列出 `path`（`PATH` 的值）中各目录的文件。
    fn read(path: Option<&OsStr>) -> Listing {
        let mut dirs: Vec<(PathBuf, Option<Vec<u64>>)> = Vec::new();
        for dir in path.into_iter().flat_map(std::env::split_paths) {
            if dir.is_absolute() && dirs.iter().all(|(listed, _)| *listed != dir) {
                let names = names_in(&dir);
                dirs.push((dir, names));
            }
        }
        Listing(dirs)
    }

    /// 查找程序 `name`，目录和文件名的先后顺序与 [`find_in_path`] 相同。
    fn find(&self, name: &str) -> Option<PathBuf> {
        let names = file_names(name, std::env::var_os("PATHEXT").as_deref());
        let keys: Vec<u64> = names.iter().map(|name| name_key(name)).collect();
        self.0
            .iter()
            .flat_map(|(dir, listed)| {
                let listed =
                    move |key| listed.as_ref().is_none_or(|l| l.binary_search(key).is_ok());
                let present = names.iter().zip(&keys).filter(move |(_, key)| listed(key));
                present.map(move |(name, _)| dir.join(name))
            })
            .find(|candidate| is_executable(candidate))
    }
}

/// 返回目录 `dir` 中各文件名的散列（升序）：目录不存在时为空，无法列出时返回 `None`。
fn names_in(dir: &Path) -> Option<Vec<u64>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            let absent = matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
            return absent.then(Vec::new);
        }
    };
    let mut keys = Vec::new();
    for entry in entries {
        keys.push(name_key(&entry.ok()?.file_name().to_string_lossy()));
    }
    keys.sort_unstable();
    keys.dedup();
    Some(keys)
}

/// 返回文件名转为小写后的散列。
fn name_key(name: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    name.to_lowercase().hash(&mut hasher);
    hasher.finish()
}

/// 返回程序在磁盘上可能使用的文件名。
///
/// Windows 上命令里写 `prettier`，磁盘上的文件可能是 `prettier.cmd`、`rustfmt.exe`：按
/// `PATHEXT` 依次追加扩展名（没有 `PATHEXT` 时使用 `.COM;.EXE;.BAT;.CMD`）；已带扩展名的原样返回。
/// 其他系统上就是程序名本身。
pub(crate) fn file_names(name: &str, pathext: Option<&OsStr>) -> Vec<String> {
    if cfg!(not(windows)) || Path::new(name).extension().is_some() {
        return vec![name.to_owned()];
    }
    windows_names(name, pathext.map(OsStr::to_string_lossy).as_deref())
}

/// 按以 `;` 分隔的 `pathext` 生成文件名：忽略不以 `.` 开头的项，扩展名转为小写。
pub(super) fn windows_names(name: &str, pathext: Option<&str>) -> Vec<String> {
    pathext
        .unwrap_or(".COM;.EXE;.BAT;.CMD")
        .split(';')
        .filter(|ext| ext.starts_with('.'))
        .map(|ext| format!("{name}{}", ext.to_ascii_lowercase()))
        .collect()
}

/// 是否为可执行文件：Unix 上要求是普通文件且设置了执行权限位，其他平台只要求是普通文件。
/// 远端主机上的路径按那台主机上的权限位判断，要等远端应答。
pub(crate) fn is_executable(path: &Path) -> bool {
    if winc_backend::is_remote(path) {
        return winc_backend::fs::metadata(path).is_ok_and(|metadata| metadata.is_executable());
    }
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    metadata.is_file()
}

#[cfg(test)]
mod tests;
