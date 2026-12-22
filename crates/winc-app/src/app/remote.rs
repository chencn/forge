//! 远程模块：经 `ssh` 连接其他主机，并把其上的目录作为工作区打开。
//!
//! 连接在后台线程上建立：启动系统的 `ssh`，在远端按需上传并启动服务进程（见
//! [`winc_backend::remote::Deploy`]），再取得目录在远端的真实路径。`ssh` 需要用户输入口令或
//! 确认主机密钥时，经 [`crate::askpass`] 以询问对话框提出。登录方式、主机密钥和其余设置
//! 都取自用户的 `ssh` 配置，这里不保存任何凭据。
//!
//! 模块关闭时命令不可用，不启动 `ssh`；关闭模块会断开已有的连接。

mod forwards;
pub(crate) mod hosts;
pub(crate) mod mounts;
pub(crate) mod passwords;
pub(crate) mod picker;
pub(crate) mod ports;
mod programs;
mod shell_setup;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};

use winc_backend::Target;
use winc_backend::remote::{self, ConnectError, Connection, Deploy, Exec, Stage};
use winc_editor::git::ASKPASS_ENDPOINT;
use winc_i18n::t;

use crate::app::NoticeKind;
use crate::app::animation::Card;
use crate::app::git::form::{FormDialog, FormKind, FormPlan};
use crate::app::git::question::Asker;
use crate::app::lifecycle::notice::{NoticeAction, NoticeKey};
use crate::app::workspace::project::{
    ProjectFolders, opens_on_host, project_error, project_folders,
};
use crate::app::{App, TextField, UserEvent};
use crate::askpass::{Listener, Question};
use crate::layout::DialogPart;

pub(crate) use shell_setup::{Setup, prepare_scripts, script_root, shell_pending, shells};

/// 取得目录在远端的真实路径的脚本，参数是用户输入的目录或项目文件。
///
/// 相对路径和以 `~/` 开头的路径相对于主目录，空的输入表示主目录；`pwd -P` 给出不经过符号
/// 链接的路径。是文件时给出所在目录的真实路径加文件名，退出码为 [`FILE`]。不存在时依次给出
/// 主目录、该目录的绝对路径和仍然存在的最近一级上级目录（进不去时为主目录），各占一行，退出码
/// 为 [`MISSING`]。
const RESOLVE: &str = concat!(
    r#"p=$1; case $p in ""|"~") p=. ;; "~/"*) p=${p#"~/"} ;; esac; cd || exit 1; "#,
    r#"if [ -f "$p" ]; then cd -- "$(dirname -- "$p")" || exit 1; "#,
    r#"printf '%s/%s\n' "$(pwd -P)" "$(basename -- "$p")"; exit 4; fi; "#,
    r#"if [ -e "$p" ]; then cd -- "$p" && pwd -P; exit; fi; h=$(pwd -P); "#,
    r#"case $p in /*) w=$p ;; *) w=$h/$p ;; esac; printf '%s\n%s\n' "$h" "$w"; "#,
    r#"while [ ! -d "$p" ]; do p=$(dirname -- "$p"); done; "#,
    r#"cd -- "$p" 2>/dev/null || cd; pwd -P; exit 3"#,
);

/// [`RESOLVE`] 在目录不存在时的退出码。
const MISSING: i32 = 3;

/// [`RESOLVE`] 在给出的路径是文件时的退出码。
const FILE: i32 = 4;

/// 在远端找到的目录（虚拟路径）。
#[derive(Debug)]
enum Reached {
    /// 要打开的目录。
    Folder(PathBuf),
    /// 要打开的项目文件，已在后台读好。
    Project(ProjectFolders),
    /// 给出的路径是文件，但无法作为项目打开：`reason` 是提示的原因。
    Rejected { file: PathBuf, reason: String },
    /// 要打开的目录 `wanted` 已不存在：`home` 是主目录，`nearest` 是仍然存在的最近一级上级
    /// 目录。
    Missing {
        wanted: PathBuf,
        home: PathBuf,
        nearest: PathBuf,
    },
}

/// 连接成功之后做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum After {
    /// 打开取得的目录。
    Open,
    /// 以取得的目录为起点，在面板中浏览并选择要打开的目录。
    Browse,
    /// 连接中断后自动重新连接到已打开的目录：不向用户提问，失败时改为提示并提供按钮。
    Restore,
}

impl Reached {
    /// 返回找到的目录；要打开的目录已不存在时仍返回该目录，按打开的目录被删除处理；给出的文件
    /// 无法打开时返回其所在的目录。
    fn into_folder(self) -> PathBuf {
        match self {
            Reached::Folder(folder) | Reached::Missing { wanted: folder, .. } => folder,
            Reached::Project(project) => project.root,
            Reached::Rejected { file, .. } => file.parent().map_or(file.clone(), Path::to_path_buf),
        }
    }
}

/// 一次连接的结果：找到的目录，或失败的原因（已是界面语言的文字）。
type Outcome = Result<Reached, String>;

/// 远程模块的状态。
pub(crate) struct RemoteState {
    /// 正在连接的主机；没有连接在进行时为 `None`。
    connecting: Option<Target>,
    /// 后台连接的结果，由 [`App::poll_remote`] 取走。
    outcome: Arc<Mutex<Option<Outcome>>>,
    /// `ssh` 的输入请求。
    questions: (Sender<Question>, Receiver<Question>),
    /// 用户是否关闭了本次连接的询问对话框：随后的失败按取消提示。
    pub(in crate::app) declined: bool,
    /// 本次连接中用户勾选「记住密码」后答复的登录密码：（`用户@主机`，密码）。只在连接期间
    /// 留在内存中，连接成功后保存到系统的凭据存储（见 [`passwords`]）。
    password: Option<(String, String)>,
    /// 是否已提示过当前目录所在主机的连接中断：重新连接之前不重复提示。
    lost: bool,
    /// 中止正在进行的连接；没有连接在进行时为 `None`。
    abort: Option<remote::Abort>,
    /// 正在进行的连接在登录之后到达的阶段，由后台写入；还在连接网络或登录时为 `None`。
    stage: Arc<Mutex<Option<Stage>>>,
    /// 正在进行的连接成功之后做什么。
    after: After,
    /// 连接对话框中填写的主机和端口；不是经对话框连接时为 `None`。对话框暂时让位给询问、
    /// 或连接失败后重新显示时按它恢复。
    form: Option<(String, String)>,
    /// 用户取消了自动的重新连接：此后不再自动重试，直到用户自己连接。
    paused: bool,
    /// 接下来对连接对话框的关闭是程序进行的（进入下一步、让位给询问），不是用户取消。
    stepping: bool,
    /// 选择面板在后台读好的目录。
    pub(in crate::app) listed: picker::Listings,
    /// 本次运行中在各主机上浏览到的位置：（主目录，最后浏览的目录），再浏览该主机时从这里开始
    /// （见 [`App::browse_host`]）。主目录未知时为空。
    pub(in crate::app) visited: HashMap<Target, (String, String)>,
    /// 正在进行的连接成功、打开目录之后要打开的文件，及参数中写的目录（见
    /// [`App::open_remote`]）；没有时为 `None`。
    files: Option<(PathBuf, Vec<crate::cli::Target>)>,
    /// 连接成功后要打开的项目文件，其第一个目录在远端（见 [`App::open_folder`]）。
    pub(in crate::app) project: Option<PathBuf>,
    /// 连上主机后没能恢复的、为它记住的转发：留在转发菜单里，由用户重试或不再记住。再次连上
    /// 同一台主机、转发成功或不再记住时移除。
    pub(in crate::app) unrestored: Vec<(Target, winc_config::ForwardPort)>,
}

impl Default for RemoteState {
    fn default() -> Self {
        Self {
            connecting: None,
            outcome: Arc::default(),
            questions: channel(),
            declined: false,
            password: None,
            lost: false,
            abort: None,
            stage: Arc::default(),
            after: After::Open,
            form: None,
            paused: false,
            stepping: false,
            listed: picker::Listings::default(),
            visited: HashMap::new(),
            files: None,
            project: None,
            unrestored: Vec::new(),
        }
    }
}

/// 项目名菜单中列出的主机：菜单项按下标引用，打开菜单时更新（见 [`refresh_hosts`]）。
static HOSTS: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// 列出过的主机名。菜单项的文字要求 `'static`：每个不同的名字只保留一份，数量以用户配置过
/// 的主机为限。
static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// 返回项目名菜单中列出的主机，顺序同用户的 `ssh` 配置。
pub(crate) fn hosts() -> Vec<&'static str> {
    HOSTS.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// 用户的 `ssh` 配置文件（`~/.ssh/config`）的路径；不知道主目录时为 `None`。
fn ssh_config() -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    Some(PathBuf::from(home).join(".ssh").join("config"))
}

/// 配置文件 `path` 不存在时建一个空的，连同它所在的目录。
///
/// 权限按 `ssh` 的要求：目录只有用户本人可以进入，文件只有用户本人可以读写。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户主目录中的 ssh 配置"
)]
fn ensure_config(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        return Ok(());
    }
    let (mut dir, mut file) = (std::fs::DirBuilder::new(), std::fs::OpenOptions::new());
    dir.recursive(true);
    file.write(true).create_new(true);
    #[cfg(unix)]
    {
        std::os::unix::fs::DirBuilderExt::mode(&mut dir, 0o700);
        std::os::unix::fs::OpenOptionsExt::mode(&mut file, 0o600);
    }
    if let Some(parent) = path.parent() {
        dir.create(parent)?;
    }
    file.open(path).map(drop)
}

/// 选密钥文件时的起始目录：用户的 `~/.ssh`；不存在时为 `None`，由系统决定。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户主目录中的 ssh 目录"
)]
pub(in crate::app) fn key_dir() -> Option<PathBuf> {
    ssh_config()?
        .parent()
        .filter(|dir| dir.is_dir())
        .map(Path::to_path_buf)
}

/// 把密钥文件的路径 `path` 写成输入框中的样子：主目录 `home` 以内的部分以 `~/` 开头，写法
/// 同 `ssh`。
fn key_text(path: &Path, home: Option<&Path>) -> String {
    match home.and_then(|home| path.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.to_string_lossy()),
        None => path.to_string_lossy().into_owned(),
    }
}

/// 是否密钥文件 `key` 存在；开头的 `~/` 按用户的主目录展开，写法同 `ssh`。无法判断时返回真。
#[allow(clippy::disallowed_methods, reason = "只访问本机：用户的密钥文件")]
fn key_exists(key: &str) -> bool {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let rest = key.strip_prefix("~/");
    let rest = rest.or_else(|| key.strip_prefix("~\\").filter(|_| cfg!(windows)));
    match (rest, home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest).is_file(),
        // 其他以 `~` 开头的写法（`~用户/…`）由 `ssh` 展开，这里无法判断，不拦。
        _ if key.starts_with('~') => true,
        _ => Path::new(key).is_file(),
    }
}

/// 重新读取用户的 `ssh` 配置（`~/.ssh/config` 及其 `Include` 引入的文件）中的主机，返回个数。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户主目录中的 ssh 配置"
)]
pub(crate) fn refresh_hosts() -> usize {
    let mut found = Vec::new();
    if let Some(path) = ssh_config() {
        hosts_in(&path, 0, &mut found);
    }
    let mut names = NAMES.lock().unwrap_or_else(PoisonError::into_inner);
    let listed: Vec<&'static str> = (found.into_iter())
        .map(|host| match names.iter().find(|known| **known == host) {
            Some(known) => *known,
            None => {
                let kept: &'static str = host.leak();
                names.push(kept);
                kept
            }
        })
        .collect();
    let count = listed.len();
    *HOSTS.lock().unwrap_or_else(PoisonError::into_inner) = listed;
    count
}

/// `Include` 嵌套的最大层数（层），同 OpenSSH 读取配置时的上限。
const INCLUDE_DEPTH: usize = 16;

/// 返回 `ssh` 配置文件 `path` 及其 `Include` 引入的各个文件中 `Host` 行列出的主机，不重复。
///
/// `Include` 的路径相对于配置文件所在的目录（`~/.ssh`），开头的 `~/` 是用户的主目录，最后
/// 一段可以带通配符；嵌套不超过 [`INCLUDE_DEPTH`] 层。读不到的文件略过。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户主目录中的 ssh 配置"
)]
fn hosts_in(path: &Path, depth: usize, hosts: &mut Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    for host in config_hosts(&text) {
        if !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    if depth == INCLUDE_DEPTH {
        return;
    }
    let base = ssh_config().and_then(|config| config.parent().map(Path::to_path_buf));
    let home = base.as_deref().and_then(Path::parent);
    for included in arguments(&text, "include") {
        let pattern = match (included.strip_prefix("~/"), home, &base) {
            (Some(rest), Some(home), _) => home.join(rest),
            (None, _, Some(base)) => base.join(&included),
            _ => PathBuf::from(&included),
        };
        for file in matching_files(&pattern) {
            hosts_in(&file, depth + 1, hosts);
        }
    }
}

/// 返回与 `pattern` 相符的文件，按名字排序：最后一段不带通配符时就是它本身，带 `*`、`?` 时
/// 是所在目录中名字相符的各个文件。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户主目录中的 ssh 配置"
)]
fn matching_files(pattern: &Path) -> Vec<PathBuf> {
    let name = pattern.file_name().and_then(|name| name.to_str());
    let (Some(name), Some(dir)) = (name, pattern.parent()) else {
        return Vec::new();
    };
    if !name.contains(['*', '?']) {
        return vec![pattern.to_path_buf()];
    }
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut files: Vec<PathBuf> = entries
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|found| wild(name, found))
        })
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

/// 是否名字 `name` 与通配的写法 `pattern` 相符：`*` 是任意多个字符，`?` 是一个字符。
fn wild(pattern: &str, name: &str) -> bool {
    let (pattern, name): (Vec<char>, Vec<char>) =
        (pattern.chars().collect(), name.chars().collect());
    // `reach[i]`：写法的当前前缀能否与名字的前 `i` 个字符相符。
    let mut reach = vec![false; name.len() + 1];
    reach[0] = true;
    for symbol in pattern {
        let mut next = vec![false; name.len() + 1];
        next[0] = reach[0] && symbol == '*';
        for i in 1..=name.len() {
            next[i] = match symbol {
                '*' => reach[i] || next[i - 1],
                '?' => reach[i - 1],
                other => reach[i - 1] && other == name[i - 1],
            };
        }
        reach = next;
    }
    reach[name.len()]
}

/// 返回 `ssh` 配置 `text` 中关键字为 `keyword`（小写）的各行的参数，按出现的顺序。
fn arguments(text: &str, keyword: &str) -> Vec<String> {
    let mut found = Vec::new();
    for line in text.lines() {
        // 关键字与参数之间是空白，或一个 `=`（两侧可有空白）。
        let line = line.trim();
        let split = line.find(|c: char| c.is_whitespace() || c == '=');
        let (word, rest) = line.split_at(split.unwrap_or(line.len()));
        if !word.eq_ignore_ascii_case(keyword) {
            continue;
        }
        let rest = rest.trim_start().strip_prefix('=').unwrap_or(rest);
        // 参数以空白分隔，含空白的参数写在双引号内。
        let mut quoted = false;
        let words = rest.split(|c: char| {
            quoted ^= c == '"';
            !quoted && c.is_whitespace()
        });
        found.extend(
            words
                .map(|word| word.trim_matches('"'))
                .filter(|word| !word.is_empty())
                .map(str::to_owned),
        );
    }
    found
}

/// 返回 `ssh` 配置 `text` 中 `Host` 行列出的主机，按出现的顺序，不重复。
///
/// 只取可以直接连接的名字：带通配符（`*`、`?`）和取反（`!`）的是匹配规则，不是主机；不符合
/// [`Target`] 要求的名字也略过。
fn config_hosts(text: &str) -> Vec<String> {
    let mut hosts: Vec<String> = Vec::new();
    for name in arguments(text, "host") {
        let pattern = name.contains(['*', '?', '!']);
        if !pattern && Target::new(&name).is_some() && !hosts.contains(&name) {
            hosts.push(name);
        }
    }
    hosts
}

/// 连接对话框「正在连接」时 `FormDialog::running` 的取值：它不是 Git 操作的编号，只表示
/// 按钮暂不可用。
const CONNECTING: u64 = u64::MAX;

/// 把用户输入的 `主机`、`主机:端口`、`主机:目录` 或 `主机:端口:目录` 拆成连接目标和目录；没有
/// 目录时目录为空。主机之后全是数字的一段是端口。主机或端口不符合 [`Target`] 的要求时返回
/// `None`。IPv6 地址写在方括号中。
fn parse_destination(input: &str) -> Option<(Target, &str)> {
    let input = input.trim();
    if let Some(target) = Target::with_port(input, None) {
        return Some((target, ""));
    }
    // 主机的方括号中的 `:` 不拆分。
    let open = input
        .find('[')
        .filter(|&open| input.find(':').is_some_and(|colon| open < colon));
    let bracket = open.and_then(|_| input.find(']')).map_or(0, |at| at + 1);
    let (host, rest) = input[bracket..]
        .split_once(':')
        .map(|(tail, rest)| (&input[..bracket + tail.len()], rest))?;
    let (port, folder) = match rest.split_once(':') {
        Some((port, folder)) if is_port(port) => (Some(port), folder),
        None if is_port(rest) => (Some(rest), ""),
        _ => (None, rest),
    };
    let target = match port {
        Some(port) => Target::new(&format!("{host}:{port}"))?,
        None => Target::new(host)?,
    };
    Some((target, folder.trim()))
}

/// `text` 是否像端口：非空，全是数字。数值是否有效由 [`Target`] 判断。
fn is_port(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// 本次运行中认出的、登录 shell 为 cmd 或 PowerShell 的 Windows 主机：重新连接时直接用
/// Windows 的引导命令，不再先登录一次探测。
static WINDOWS_HOSTS: Mutex<Vec<(Target, remote::Shell)>> = Mutex::new(Vec::new());

/// 返回 `target` 是否是已知的、登录 shell 为 cmd 或 PowerShell 的 Windows 主机，是时给出 shell。
fn windows_shell(target: &Target) -> Option<remote::Shell> {
    let known = WINDOWS_HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    known
        .iter()
        .find(|(host, _)| host == target)
        .map(|&(_, shell)| shell)
}

/// 记下 `target` 是登录 shell 为 `shell` 的 Windows 主机。
fn remember_windows(target: &Target, shell: remote::Shell) {
    let mut known = WINDOWS_HOSTS.lock().unwrap_or_else(PoisonError::into_inner);
    known.retain(|(host, _)| host != target);
    known.push((target.clone(), shell));
}

/// 连接状况的变化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Signal {
    /// 连接意外中断。
    Ended,
    /// 对端有无响应的状况变了。
    Health,
    /// 集成脚本和 shell 列表已经准备完（或失败）。
    Shells,
}

/// 连接状况变化的通知。
type Notify = Arc<dyn Fn(Signal) + Send + Sync>;

/// 建立到 `target` 的连接并登记；`ssh` 的输入请求交给 `listener`，没有时不允许它提问。连接
/// 状况变化时调用 `notify`。
fn connect(
    target: &Target,
    integrate: bool,
    listener: Option<&Listener>,
    notify: Option<&Notify>,
    abort: &remote::Abort,
    report: &dyn Fn(Stage),
) -> Result<(), String> {
    let deploy = Deploy {
        dir: hosts::server_dir(target).unwrap_or_default(),
        programs: programs::programs(),
    };
    if deploy.programs.is_empty() {
        return Err(t!("workspace-remote-no-server").to_owned());
    }
    let askpass = listener.and_then(Listener::askpass);
    // 探测间隔和连接时限只在用户没有为该主机设置时添加，不覆盖用户的设置。
    let options = remote::Ssh {
        batch: askpass.is_none(),
        ..remote::Ssh::filling(target)
    };
    let prepare = |mut command: Command| {
        if let Some(askpass) = &askpass {
            // `SSH_ASKPASS_REQUIRE` 使 `ssh` 不依赖 `DISPLAY` 和控制终端。
            command
                .env("SSH_ASKPASS", &askpass.program)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(ASKPASS_ENDPOINT, &askpass.endpoint);
        }
        command
    };
    let describe = |error: ConnectError| match error {
        ConnectError::Unsupported(system) => {
            t!("workspace-remote-unsupported-system", system = system)
        }
        ConnectError::TimedOut => t!("workspace-remote-install-timed-out").to_owned(),
        // 取出的内容不对时没有原因，按下载的内容不对说明。
        ConnectError::Fetch(reason) if reason.is_empty() => {
            let reason = crate::web::Failure::Invalid.message();
            t!("workspace-remote-download-failed", error = reason)
        }
        ConnectError::Fetch(reason) => t!("workspace-remote-download-failed", error = reason),
        other => other.to_string(),
    };
    // 已知是登录 shell 为 cmd 或 PowerShell 的 Windows 主机时直接用那里的命令，不再先探测一次。
    let known = windows_shell(target);
    let deployed = match known {
        Some(shell) => Err(ConnectError::Windows(shell)),
        None => {
            let command = deploy
                .ssh_command(target, options)
                .map_err(|e| e.to_string())?;
            Connection::deploy_reporting(prepare(command), &deploy, abort, report)
        }
    };
    let connection = match deployed {
        Err(ConnectError::Windows(shell)) => {
            let command = deploy
                .windows_ssh_command(target, options)
                .map_err(|e| e.to_string())?;
            let connection =
                Connection::deploy_windows(prepare(command), &deploy, shell, abort, report);
            if connection.is_ok() {
                remember_windows(target, shell);
            }
            connection.map_err(describe)?
        }
        other => other.map_err(describe)?,
    };
    if let Some(notify) = notify.cloned() {
        let stalled = Arc::clone(&notify);
        connection.on_close(move || notify(Signal::Ended));
        connection.on_stall(move || stalled(Signal::Health));
    }
    // 在另一个线程上写集成脚本，不阻塞打开目录；那台主机上的终端在结束后启动。
    let done = notify.cloned().map(|notify| {
        let done: Box<dyn Fn() + Send> = Box::new(move || notify(Signal::Shells));
        done
    });
    Setup::begin(target, done).start(connection, deploy.dir, integrate);
    Ok(())
}

/// 返回 `folder` 在 `target` 上的真实路径所对应的虚拟路径；不存在时给出最近一级上级目录，
/// 不是目录或无法进入时返回原因。
fn resolve(target: &Target, folder: &str, abort: &remote::Abort) -> std::io::Result<Outcome> {
    let home = winc_backend::virtual_path(target, b"/");
    // Windows 主机上没有 `sh`（或 `pwd` 给出的是 MSYS 的写法）：由服务进程按同样的约定取得。
    let exec = match remote::host(target).is_some_and(remote::Host::is_windows) {
        true => Exec::this_server().arg("resolve").arg(folder),
        false => Exec::new("sh")
            .arg("-c")
            .arg(RESOLVE)
            .arg("winc")
            .arg(folder),
    };
    let output = remote::exec(&home, &exec, &|| abort.is_aborted())?;
    let text = output.stdout.strip_suffix(b"\n").unwrap_or(&output.stdout);
    let path = |bytes| winc_backend::virtual_path(target, bytes);
    Ok(match output.code {
        Some(0) => Ok(Reached::Folder(path(text))),
        Some(FILE) => Ok(read_project(path(text))),
        Some(MISSING) => {
            let mut lines = text.splitn(3, |&b| b == b'\n');
            let mut next = || path(lines.next().unwrap_or_default());
            let (home, wanted, nearest) = (next(), next(), next());
            Ok(Reached::Missing {
                wanted,
                home,
                nearest,
            })
        }
        _ => Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()),
    })
}

/// 读取远端的项目文件 `file`（在后台线程上调用）。
fn read_project(file: PathBuf) -> Reached {
    let read = match opens_on_host(&file) {
        true => project_folders(&file).map_err(|error| project_error(&file, &error)),
        false => Err(t!(
            "workspace-remote-not-project",
            name = winc_editor::display_name(&file)
        )),
    };
    match read {
        Ok(project) => Reached::Project(project),
        Err(reason) => Reached::Rejected { file, reason },
    }
}

/// 把 `files` 中位于参数中写的目录 `wanted` 之下的路径换到远端取得的目录 `folder` 之下：
/// `folder` 是不经过符号链接的真实路径，可能与参数的写法不同。
fn rebase(files: &[crate::cli::Target], wanted: &Path, folder: &Path) -> Vec<crate::cli::Target> {
    let moved = |file: &crate::cli::Target| {
        let rest = file.path.strip_prefix(wanted).ok()?;
        Some(crate::cli::Target {
            path: folder.join(rest),
            ..file.clone()
        })
    };
    files
        .iter()
        .map(|f| moved(f).unwrap_or_else(|| f.clone()))
        .collect()
}

/// OpenSSH 的警告以整行 `@` 作边框，正文两端也可能带有 `@`。保留用户名中的 `@`。
fn diagnostic_lines(error: &str) -> impl Iterator<Item = &str> {
    error
        .lines()
        .map(str::trim)
        .map(|line| {
            if line.starts_with('@') && line.ends_with('@') {
                line.trim_matches('@').trim()
            } else {
                line
            }
        })
        .filter(|line| !line.is_empty())
}

/// 连接失败时优先说明具体原因。私钥被忽略之后还会有一行笼统的认证失败。
pub(crate) fn connection_summary(error: &str) -> &str {
    // 远端服务程序下载失败的离线指引首行即错误原因，其余行是下载地址与手动导入步骤。
    let mut lines = diagnostic_lines(error);
    if let Some(first) = lines.next()
        && lines.any(|line| line.contains("http://") || line.contains("https://"))
    {
        return first;
    }
    let mut last = None;
    let mut key_error = None;
    for line in diagnostic_lines(error) {
        if line.starts_with("WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED") {
            return t!("workspace-remote-host-key-changed");
        }
        if line == "Host key verification failed." {
            return t!("workspace-remote-host-key-failed");
        }
        if line.starts_with("WARNING: UNPROTECTED PRIVATE KEY FILE")
            || (line.starts_with("Permissions ") && line.contains(" are too open"))
            || (line.starts_with("Load key ") && line.ends_with(": bad permissions"))
        {
            key_error = Some(t!("workspace-remote-key-permissions"));
        } else if line.starts_with("Load key ") {
            key_error.get_or_insert(line);
        }
        last = Some(line);
    }
    match key_error.or(last) {
        None => t!("workspace-remote-connection-failed"),
        Some(line) if line.ends_with("Permission denied (publickey).") => {
            t!("workspace-remote-publickey-failed")
        }
        Some(line) if line.contains("Permission denied (") => t!("workspace-remote-auth-failed"),
        Some(line) => line,
    }
}

/// 各主机正在进行的连接：同一台主机同时只建立一条，见 [`turn`]。
static TURNS: Mutex<Vec<(Target, Arc<Mutex<()>>)>> = Mutex::new(Vec::new());

/// 等别的窗口到 `target` 的连接结束的间隔（毫秒）：期间检查用户是否取消了这一次。
const TURN_POLL: std::time::Duration = std::time::Duration::from_millis(50);

/// 返回到 `target` 的连接要先占用的锁：几个窗口同时连接同一台主机时逐个进行，后来的发现已有
/// 连接就沿用。否则后登记的连接会顶掉先登记的，先前窗口正在进行的请求全部失败。
fn turn(target: &Target) -> Arc<Mutex<()>> {
    let mut connecting = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, turn)) = connecting.iter().find(|(host, _)| host == target) {
        return Arc::clone(turn);
    }
    let turn = Arc::default();
    connecting.push((target.clone(), Arc::clone(&turn)));
    turn
}

/// 连接 `target`（已有连接时沿用）并取得 `folder` 的虚拟路径。
fn open(
    target: &Target,
    integrate: bool,
    folder: &str,
    listener: Option<&Listener>,
    notify: Option<&Notify>,
    abort: &remote::Abort,
    report: &dyn Fn(Stage),
) -> Outcome {
    if abort.is_aborted() {
        return Err(t!("workspace-remote-canceled").to_owned());
    }
    let turn = turn(target);
    let _held = loop {
        match turn.try_lock() {
            Ok(held) => break held,
            Err(std::sync::TryLockError::Poisoned(held)) => break held.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) if abort.is_aborted() => {
                return Err(t!("workspace-remote-canceled").to_owned());
            }
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(TURN_POLL),
        }
    };
    let existing = remote::is_connected(target);
    if !existing {
        connect(target, integrate, listener, notify, abort, report)?;
    }
    match resolve(target, folder, abort) {
        Ok(outcome) => outcome,
        // 沿用的连接已经中断：重新连接一次。用户取消之后不再连接。
        Err(_) if existing && !abort.is_aborted() => {
            connect(target, integrate, listener, notify, abort, report)?;
            resolve(target, folder, abort).map_err(|e| e.to_string())?
        }
        Err(error) => Err(error.to_string()),
    }
}

impl App {
    /// 远程模块是否启用。
    pub(crate) fn remote_enabled(&self) -> bool {
        self.config.remote_enabled.unwrap_or(false)
    }

    /// 在后台整理本机缓存的远端服务进程，远程模块打开着时预先取得最常用的一个（见
    /// [`programs::maintain`]）。`startup` 为真时在本进程中只做一次：每个窗口启动时都会调用。
    pub(in crate::app) fn prepare_remote_servers(&self, startup: bool) {
        static STARTED: std::sync::Once = std::sync::Once::new();
        let prefetch = self.remote_enabled();
        match startup {
            true => STARTED.call_once(|| programs::maintain(prefetch)),
            false => programs::maintain(prefetch),
        }
    }

    /// 连接主机 `host`（项目名菜单中列出的主机），连接后在面板中浏览其上的目录。
    pub(in crate::app) fn browse_remote_host(&mut self, host: &str) {
        self.open_connect_dialog(host, "", true);
    }

    /// 打开连接远端主机的对话框，填好主机 `host` 和端口 `port`（可以为空）；`start` 为真且
    /// 填写的内容有效时立即开始连接。
    ///
    /// 连接期间对话框一直在：按钮显示「正在连接…」，失败的原因写在对话框里，改了再连；成功
    /// 后进入选择目录的面板。取消回到主机面板。
    pub(in crate::app) fn open_connect_dialog(&mut self, host: &str, port: &str, start: bool) {
        self.remote.form = Some((host.to_owned(), port.to_owned()));
        // 已有的对话框（例如上一次的）由这一个替换，不算用户取消。
        if matches!(
            self.overlays.form_dialog.as_ref().map(|d| &d.kind),
            Some(FormKind::Connect)
        ) {
            self.remote.stepping = true;
            self.close_form_dialog();
        }
        let mut name = TextField::default();
        name.insert(host);
        self.show_form_dialog(FormKind::Connect, name, DialogPart::Branch);
        // 为这台主机指定过的密钥文件。
        let key = (Target::with_port(host, port.parse().ok()))
            .and_then(|target| self.state.remote_key(target.as_str()))
            .unwrap_or_default()
            .to_owned();
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.second = TextField::with_filter(|c| c.is_ascii_digit());
            dialog.second.insert(port);
            dialog.third.insert(&key);
        }
        if start {
            self.submit_form_dialog();
        }
    }

    /// 详情中去掉警告边框，复制时保留收到的原文。
    pub(in crate::app) fn show_connection_error(&mut self, error: String) {
        self.show_error_details(
            t!("workspace-remote-connection-failed"),
            &error,
            diagnostic_lines(&error),
        );
    }

    /// 连接对话框按当前填写的内容能不能连接，以及主按钮上的字。
    pub(in crate::app) fn connect_plan(&self, dialog: &FormDialog) -> FormPlan {
        let (host, port) = (dialog.name.text().trim(), dialog.second.text().trim());
        let key = dialog.third.text().trim();
        let problem = if !host.is_empty() && Target::with_port(host, None).is_none() {
            Some(t!("workspace-remote-dialog-invalid-host"))
        } else if !port.is_empty() && Target::with_port("host", port.parse().ok()).is_none() {
            Some(t!("workspace-remote-dialog-invalid-port"))
        } else if !key.is_empty() && !key_exists(key) {
            // `ssh` 对不存在的密钥文件只是跳过，随后的失败看不出原因：在这里先说明。
            Some(t!("workspace-remote-dialog-missing-key"))
        } else {
            None
        };
        FormPlan {
            enabled: !host.is_empty() && problem.is_none(),
            problem: problem.map(str::to_owned),
            problem_in: None,
            confirm: match (dialog.running, self.remote_stage()) {
                (None, _) => t!("workspace-remote-dialog-connect"),
                (Some(_), None) => t!("workspace-remote-dialog-connecting"),
                (Some(_), Some(Stage::Fetching)) => t!("workspace-remote-dialog-preparing"),
                (Some(_), Some(Stage::Uploading)) => t!("workspace-remote-dialog-installing"),
                (Some(_), Some(Stage::Starting)) => t!("workspace-remote-dialog-starting"),
            },
            base: String::new(),
            base_enabled: false,
            dir: None,
        }
    }

    /// 提交连接对话框：开始连接，对话框留着显示进度。
    pub(in crate::app) fn submit_connect(&mut self) {
        let Some(dialog) = &mut self.overlays.form_dialog else {
            return;
        };
        let (host, port, key) = (
            dialog.name.text().trim().to_owned(),
            dialog.second.text().trim().to_owned(),
            dialog.third.text().trim().to_owned(),
        );
        let Some(target) = Target::with_port(&host, port.parse().ok().filter(|_| !port.is_empty()))
        else {
            return;
        };
        dialog.running = Some(CONNECTING);
        dialog.error = None;
        // 密钥文件按主机记下：此后经最近的目录、重新连接和终端登录这台主机时都用它。
        if self.state.remote_key(target.as_str()).unwrap_or_default() != key {
            let host = target.clone();
            self.update_state(move |state| state.set_remote_key(host.as_str(), &key));
        }
        self.remote.form = Some((host, port));
        self.remote_open(target, String::new(), After::Browse);
        self.request_redraw();
    }

    /// 在编辑器中打开用户的 `ssh` 配置文件，没有时先建一个空的：主机的别名、密钥、跳板机等
    /// 都在其中设置，对本程序和终端里的 `ssh` 同样生效。
    pub(in crate::app) fn open_ssh_config(&mut self) {
        let Some(path) = ssh_config() else {
            return;
        };
        match ensure_config(&path) {
            Ok(()) => self.open_path(&path),
            Err(error) => self.notify(
                NoticeKind::Error,
                t!("workspace-remote-config-failed", error = error.to_string()),
            ),
        }
    }

    /// 在系统的面板中选好了密钥文件：填进连接对话框的密钥一行，焦点移到那里。
    pub(in crate::app) fn key_file_picked(&mut self, path: &Path) {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        let text = key_text(path, home.as_deref().map(Path::new));
        let dialog =
            (self.overlays.form_dialog.as_mut()).filter(|d| matches!(d.kind, FormKind::Connect));
        if let Some(dialog) = dialog {
            dialog.third.set_text("");
            dialog.third.insert(&text);
            dialog.focus = DialogPart::Third;
            dialog.error = None;
        }
        self.request_redraw();
    }

    /// 连接对话框即将被程序关闭（进入下一步、让位给询问）：这次关闭不算用户取消。
    pub(in crate::app) fn connect_dialog_steps_aside(&mut self) {
        let shown = self
            .overlays
            .form_dialog
            .as_ref()
            .map(|dialog| &dialog.kind);
        self.remote.stepping = matches!(shown, Some(FormKind::Connect));
    }

    /// 连接对话框关闭时调用。用户取消（关闭按钮、`Esc`、「取消」）时中止正在进行的连接，回到
    /// 主机面板；程序自己关闭时不做任何事。
    pub(in crate::app) fn connect_dialog_closed(&mut self) {
        if std::mem::take(&mut self.remote.stepping) {
            return;
        }
        self.remote.form = None;
        self.cancel_remote();
        self.open_remote_picker();
    }

    /// 询问答复之后回到连接对话框：连接仍在进行时按「正在连接」显示。
    pub(in crate::app) fn restore_connect_dialog(&mut self) {
        let Some((host, port)) = self.remote.form.clone() else {
            return;
        };
        if self.remote.connecting.is_none() {
            return;
        }
        self.open_connect_dialog(&host, &port, false);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.running = Some(CONNECTING);
        }
        self.turn_card(Card::Dialog);
    }

    /// 最近列表中的目录 `folder` 在远端主机上时，在后台连接（已有连接时沿用）并打开，返回真；
    /// 本机的目录返回假，由调用方按通常的方式打开。
    ///
    /// 远端的目录是否存在要向远端查询，不能在界面线程上判断。
    pub(in crate::app) fn reopen_remote(&mut self, folder: &Path) -> bool {
        let Some(location) = winc_backend::locate(folder) else {
            return false;
        };
        if self.remote_enabled() {
            let path = String::from_utf8_lossy(&location.path).into_owned();
            self.remote_open(location.target, path, After::Open);
        } else {
            self.notify(NoticeKind::Warning, t!("workspace-remote-disabled"));
        }
        true
    }

    /// 是否为远端主机的窗口：开着远端主机上的目录，或没有目录、正在连接远端主机。
    pub(crate) fn is_remote_window(&self) -> bool {
        match self.editor.root() {
            Some(root) => winc_backend::is_remote(root),
            None => self.remote.connecting.is_some(),
        }
    }

    /// 打开 `ssh://` 参数指定的远端项目 `open` 并切到前台：本窗口开着该目录时直接打开其中的
    /// 文件；否则在后台连接（已有连接时沿用），打开目录之后再打开文件，带行号的跳到该位置。
    pub(crate) fn open_remote(&mut self, open: crate::cli::RemoteOpen) {
        self.raise();
        if self.editor.root() == Some(open.folder.as_path()) {
            self.open_files(&open.files);
            return;
        }
        if !self.remote_enabled() {
            self.notify(NoticeKind::Warning, t!("workspace-remote-disabled"));
            return;
        }
        let Some(at) = winc_backend::locate(&open.folder) else {
            return;
        };
        // 已有连接在进行时 `remote_open` 只提示，这次的文件不记下。
        if self.remote.connecting.is_none() {
            self.remote.files = Some((open.folder, open.files));
        }
        let path = String::from_utf8_lossy(&at.path).into_owned();
        self.remote_open(at.target, path, After::Open);
    }

    /// 启动时调用：上次退出时开着的目录在远端主机上时，重新连接并打开它，标签按那个目录的
    /// 现场恢复，返回是否开始了连接。连接在后台进行，窗口先显示开始页；需要口令时仍然询问。
    pub(crate) fn restore_remote_folder(&mut self) -> bool {
        let wanted = self.editor.root().is_none() && self.remote_enabled();
        let folder = self.state.last.clone().filter(|_| wanted);
        if let Some(folder) = &folder {
            self.reopen_remote(folder);
        }
        folder.is_some()
    }

    /// 在后台连接 `target`（已有连接时沿用）并取得其上目录 `folder` 的真实路径（空表示主目录），
    /// 完成后按 `after` 打开它或从它开始浏览；同时只进行一次连接。
    fn remote_open(&mut self, target: Target, folder: String, after: After) {
        // 提示留在右上角并带「取消」：登录可能在等待网络，没有时限。
        if let Some(busy) = &self.remote.connecting {
            let message = t!("workspace-remote-connecting", host = busy.as_str());
            self.pin_notice(NoticeKey::Connect, message, NoticeAction::CancelConnect);
            return;
        }
        // 经对话框连接时进度和取消都在对话框里，不另外提示。
        if self.remote.form.is_none() {
            let host = target.as_str();
            let message = match after {
                After::Restore => t!("workspace-remote-reconnecting", host = host),
                After::Open | After::Browse => t!("workspace-remote-connecting", host = host),
            };
            self.pin_notice(NoticeKey::Connect, message, NoticeAction::CancelConnect);
        }
        // 自动重新连接不打扰用户：需要口令或确认时直接失败，由用户点「重新连接」再来。
        let quiet = after == After::Restore;
        // 用户自己发起的连接解除「不再自动重试」。
        self.remote.paused &= quiet;
        remote::set_identity(&target, self.state.remote_key(target.as_str()));
        let stage = Arc::clone(&self.remote.stage);
        *stage.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let abort = remote::Abort::default();
        self.remote.abort = Some(abort.clone());
        self.remote.connecting = Some(target.clone());
        self.remote.after = after;
        self.remote.declined = false;
        self.remote.password = None;
        let allowed = self.config.remote_remember_passwords == Some(true);
        let slot = Arc::clone(&self.remote.outcome);
        let wake = self.link.proxy.clone();
        let staged = wake.clone();
        let questions = self.remote.questions.0.clone();
        let shell = self.format.formatter.shell().clone();
        let integrate = self.config.terminal_shell_integration != Some(false);
        self.spawn_blocking_then(UserEvent::RemoteConnected, move || {
            // 首次连接也要在启动 ssh -G 之前取到登录环境，避免与窗口启动或恢复现场竞速。
            if cfg!(unix) && std::env::var_os("TERM").is_none() {
                shell.resolve();
            }
            // 端点只在连接期间存在，`listener` 在任务结束时被丢弃。
            let notify = wake.clone().map(|proxy| {
                let target = target.clone();
                let notify = move |signal| {
                    let _ = proxy.send_event(match signal {
                        Signal::Ended => UserEvent::RemoteClosed(target.clone()),
                        Signal::Health => UserEvent::RemoteHealth,
                        Signal::Shells => UserEvent::RemoteShells,
                    });
                };
                Arc::new(notify) as Notify
            });
            let passwords = passwords::Passwords::new(target.as_str(), allowed);
            let listener = match wake {
                Some(proxy) if !quiet => Listener::bind(false, move |question| {
                    if let Some(question) = passwords.screen(question) {
                        let _ = questions.send(question);
                        let _ = proxy.send_event(UserEvent::RemoteQuestion);
                    }
                }),
                // 自动重新连接只用保存的密码答复，其余请求按取消答复，同不提问时直接失败。
                _ if quiet && passwords.saved() => Listener::bind(false, move |question| {
                    drop(passwords.screen(question));
                }),
                _ => None,
            };
            let report = |reached| {
                *stage.lock().unwrap_or_else(PoisonError::into_inner) = Some(reached);
                if let Some(proxy) = &staged {
                    let _ = proxy.send_event(UserEvent::RemoteStage);
                }
            };
            let (listener, notify) = (listener.as_ref(), notify.as_ref());
            let outcome = open(
                &target, integrate, &folder, listener, notify, &abort, &report,
            );
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
        });
    }

    /// 正在进行的连接在登录之后到达的阶段；没有连接在进行、还在连接网络或登录时为 `None`。
    fn remote_stage(&self) -> Option<Stage> {
        let stage = *(self.remote.stage.lock()).unwrap_or_else(PoisonError::into_inner);
        stage.filter(|_| self.remote.connecting.is_some())
    }

    /// 连接到达了新的阶段：更新右上角的提示；连接对话框按钮上的字在绘制时读取。
    pub(in crate::app) fn remote_stage_changed(&mut self) {
        let (Some(stage), Some(target)) = (self.remote_stage(), &self.remote.connecting) else {
            return;
        };
        if self.notices.shows(NoticeKey::Connect) {
            let host = target.as_str();
            let message = match stage {
                Stage::Fetching => t!("workspace-remote-preparing", host = host),
                Stage::Uploading => t!("workspace-remote-installing", host = host),
                Stage::Starting => t!("workspace-remote-starting", host = host),
            };
            self.pin_notice(NoticeKey::Connect, message, NoticeAction::CancelConnect);
        }
        self.request_redraw();
    }

    /// 处理后台连接的结果：成功时打开目录，失败时说明原因；用户取消输入时只提示已取消。
    pub(in crate::app) fn poll_remote(&mut self) {
        let outcome = self
            .remote
            .outcome
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let (Some(outcome), Some(target)) = (outcome, self.remote.connecting.take()) else {
            return;
        };
        let files = self.remote.files.take();
        self.end_remote_questions();
        // 取消与完成同时发生时以取消为准：不打开用户已经放弃的目录。
        let aborted = (self.remote.abort.take()).is_some_and(|abort| abort.is_aborted());
        let outcome = match outcome {
            Ok(_) if aborted => Err(String::new()),
            other => other,
        };
        self.settle_remote_password(target.as_str(), outcome.is_ok());
        if outcome.is_ok() && self.remote_enabled() {
            self.restore_port_forwards(&target);
        }
        // 连接的提示到此为止；它的按钮已经没有可取消的对象。
        self.dismiss_notice(NoticeKey::Connect);
        // 经对话框连接：失败的原因写在对话框里（用户取消了询问时不写），改了可以再连。
        if let (Err(error), Some((host, port))) = (&outcome, self.remote.form.clone()) {
            let declined = std::mem::take(&mut self.remote.declined);
            self.open_connect_dialog(&host, &port, false);
            if let Some(dialog) = &mut self.overlays.form_dialog {
                dialog.error = (!declined).then(|| error.clone());
            }
            return;
        }
        match outcome {
            // 连接已建立，保留；只提示文件无法打开的原因。
            Ok(Reached::Rejected { reason, .. }) => self.notify(NoticeKind::Error, reason),
            Ok(Reached::Missing {
                wanted,
                home,
                nearest,
            }) if self.remote_enabled() && self.remote.after == After::Open => {
                // 与本机最近列表中找不到的目录相同：移出最近列表；连接保留，从最近一级上级目录
                // 开始选择别的目录。
                self.remote.lost = false;
                if self.state.recent.contains(&wanted) {
                    self.forget_missing_recent(&wanted);
                } else {
                    let path = winc_editor::display_path(&wanted, None);
                    self.notify(
                        NoticeKind::Error,
                        t!("workspace-folder-missing", path = path),
                    );
                }
                let native = |path: &Path| winc_backend::native_lossy(path).into_owned();
                self.browse_remote_folder(target, native(&home), native(&nearest));
            }
            Ok(reached) if self.remote_enabled() && self.remote.after == After::Browse => {
                let folder = reached.into_folder();
                // 下一步：关闭连接对话框，在面板中选择目录。
                self.remote.form = None;
                self.connect_dialog_steps_aside();
                if self.remote.stepping {
                    self.close_form_dialog();
                }
                let home = winc_backend::native_lossy(&folder).into_owned();
                self.open_remote_browser(target, home);
            }
            Ok(Reached::Project(project)) if self.remote_enabled() => {
                self.remote.lost = false;
                let file = project.file.clone();
                *self.link.shared.remote_project.borrow_mut() = Some(project);
                self.open_folder(&file);
                if let Some((_, files)) = files {
                    self.open_files(&files);
                }
            }
            Ok(reached) if self.remote_enabled() => {
                let folder = reached.into_folder();
                self.remote.lost = false;
                if self.editor.root() == Some(folder.as_path()) {
                    // 重新连接到已打开的目录：按窗口重新获得焦点处理，重读文件树和文档。断开期间
                    // 主机的系统未知，插件按系统筛选的贡献也要重新收集。
                    self.check_disk();
                    if self.plugins.is_some() {
                        self.refresh_plugins();
                    }
                } else {
                    self.open_folder(&folder);
                }
                if let Some((wanted, files)) = files {
                    self.open_files(&rebase(&files, &wanted, &folder));
                }
            }
            // 连接期间模块被关闭：关闭时这条连接尚未登记，在这里断开。
            Ok(_) => remote::disconnect(&target),
            Err(_) if std::mem::take(&mut self.remote.declined) => {
                self.remote.paused = self.remote.after == After::Restore;
                self.flash(t!("workspace-remote-canceled"));
            }
            // 自动重新连接没有成功：说明连接已断开，留一个按钮；每次中断只提示一次，之后窗口
            // 重新获得焦点时仍会再试。
            Err(_) if self.remote.after == After::Restore => {
                let root = self.editor.root().map(Path::to_path_buf);
                if let Some(root) = root.filter(|_| !self.remote.lost) {
                    self.remote.lost = true;
                    self.notify_with(
                        NoticeKind::Error,
                        t!("workspace-remote-lost", host = target.as_str()),
                        NoticeAction::Reconnect(root),
                    );
                }
            }
            Err(error) => {
                // 重新连接失败后仍是断开的状态：下次获得焦点时再次提示。
                self.remote.lost = false;
                self.notify(
                    NoticeKind::Error,
                    t!(
                        "workspace-remote-failed",
                        host = target.as_str(),
                        error = error
                    ),
                );
            }
        }
    }

    /// 处理 `ssh` 送达的输入请求；没有连接在进行时丢弃，askpass 程序按取消处理。
    pub(in crate::app) fn poll_remote_questions(&mut self) {
        while let Ok(question) = self.remote.questions.1.try_recv() {
            if self.remote.connecting.is_some() {
                self.open_question(Asker::Remote, question);
            }
        }
    }

    /// 到 `target` 的连接意外中断：打开的目录在该主机上时自动重新连接一次（不向用户提问）；
    /// 不成功时提示，并提供重新连接的按钮。
    ///
    /// 没有定时的重试：连接中断时、之后窗口每次重新获得焦点时各试一次（见
    /// [`App::check_remote`]），电脑从睡眠中醒来、网络恢复后回到窗口即可接上。
    pub(in crate::app) fn remote_closed(&mut self, target: &Target) {
        let root = self.editor.root().map(Path::to_path_buf);
        let Some(root) = root.filter(|root| {
            winc_backend::locate(root).is_some_and(|location| location.target == *target)
        }) else {
            return;
        };
        // 连接对话框开着时不抢它的位置：那里的连接结束后，下一次获得焦点再试。
        let busy = self.remote.connecting.is_some() || self.remote.form.is_some();
        if busy || self.remote.paused || !self.remote_enabled() {
            return;
        }
        let Some(location) = winc_backend::locate(&root) else {
            return;
        };
        let path = String::from_utf8_lossy(&location.path).into_owned();
        self.remote_open(location.target, path, After::Restore);
    }

    /// 窗口重新获得焦点时调用：打开的目录所在主机的连接已不可用时重新连接（见
    /// [`App::remote_closed`]）。连接是进程内各窗口共用的，中断的通知只送到发起连接的窗口。
    pub(in crate::app) fn check_remote(&mut self) {
        let target = (self.editor.root())
            .and_then(winc_backend::locate)
            .map(|location| location.target);
        if let Some(target) = target.filter(|target| !remote::is_connected(target)) {
            self.remote_closed(&target);
        }
    }

    /// 记为正在连接 `devbox`，返回这次连接的中止入口；不启动 `ssh`。用到它的测试只在 Unix 上
    /// 编译。
    #[cfg(all(test, unix))]
    pub(in crate::app) fn begin_connection_for_test(&mut self) -> remote::Abort {
        let abort = remote::Abort::default();
        self.remote.abort = Some(abort.clone());
        self.remote.connecting = Target::new("devbox");
        abort
    }

    /// 取消正在进行的连接（提示上的「取消」）：结束 `ssh`，后台的连接随即以失败返回；服务
    /// 进程已经启动、正在取得目录的路径时同样有效。
    pub(in crate::app) fn cancel_remote(&mut self) {
        if let Some(abort) = &self.remote.abort {
            self.remote.declined = true;
            abort.abort();
        }
    }

    /// 命令「断开 SSH 连接」：关闭打开的远端目录，并断开到该主机的连接。
    ///
    /// 连接是进程内各窗口共用的：其他窗口打开着同一主机上的目录时，它们会提示连接已断开。
    pub(in crate::app) fn remote_disconnect(&mut self) {
        let target = (self.editor.root())
            .and_then(winc_backend::locate)
            .map(|location| location.target);
        let Some(target) = target else {
            return;
        };
        // 已提示过：关闭目录的过程中不再弹出连接中断的提示。
        self.remote.lost = true;
        self.close_folder();
        remote::disconnect(&target);
    }

    /// 关闭远程模块时调用：断开全部连接。
    pub(in crate::app) fn stop_remote(&mut self) {
        remote::disconnect_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 同一台主机的连接共用一把锁，逐个进行；不同主机互不相干。
    #[test]
    fn connections_to_one_host_take_turns() {
        let (here, there) = (
            Target::new("turn-a").unwrap(),
            Target::new("turn-b").unwrap(),
        );
        let (first, second) = (turn(&here), turn(&here));
        assert!(Arc::ptr_eq(&first, &second));
        let held = first.lock().unwrap();
        assert!(second.try_lock().is_err());
        assert!(turn(&there).try_lock().is_ok());
        drop(held);
        assert!(second.try_lock().is_ok());
    }

    #[test]
    fn hosts_in_included_files_are_listed_once() {
        let dir = std::env::temp_dir().join(format!("winc-ssh-include-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("d")).unwrap();
        let at = |name: &str| dir.join(name).display().to_string();
        let main = format!(
            "Host first\nInclude {} {}\nHost last\n",
            at("d/*.conf"),
            at("gone")
        );
        std::fs::write(dir.join("config"), main).unwrap();
        std::fs::write(dir.join("d/b.conf"), "Host beta first\n").unwrap();
        std::fs::write(dir.join("d/a.conf"), "Host alpha\n").unwrap();
        std::fs::write(dir.join("d/skipped.txt"), "Host hidden\n").unwrap();
        // 引入自己的文件不会一直读下去。
        let again = format!("Host loop\nInclude {}\n", at("d/c.conf"));
        std::fs::write(dir.join("d/c.conf"), again).unwrap();
        let mut hosts = Vec::new();
        hosts_in(&dir.join("config"), 0, &mut hosts);
        assert_eq!(hosts, ["first", "last", "alpha", "beta", "loop"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_chosen_key_file_is_written_relative_to_the_home_folder() {
        let home = Path::new("/home/me");
        let shown = |path| key_text(Path::new(path), Some(home));
        assert_eq!(shown("/home/me/.ssh/id_ed25519"), "~/.ssh/id_ed25519");
        assert_eq!(shown("/keys/work"), "/keys/work");
        // 只是名字的前缀相同，不在主目录之下。
        assert_eq!(shown("/home/mercury/key"), "/home/mercury/key");
        assert_eq!(key_text(Path::new("/keys/work"), None), "/keys/work");
    }

    #[test]
    fn a_missing_ssh_config_is_created_empty_and_an_existing_one_is_kept() {
        let home = std::env::temp_dir().join(format!("winc-ssh-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let path = home.join(".ssh").join("config");
        ensure_config(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(path.parent().unwrap()), mode(&path)), (0o700, 0o600));
        }
        std::fs::write(&path, "Host devbox\n").unwrap();
        ensure_config(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"Host devbox\n");
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn destinations_split_into_a_host_and_a_folder() {
        let parsed = |input| {
            parse_destination(input).map(|(target, folder)| (target.as_str().to_owned(), folder))
        };
        let host = "me@devbox".to_owned();
        assert_eq!(
            parsed("me@devbox:/srv/app"),
            Some((host.clone(), "/srv/app"))
        );
        assert_eq!(parsed("  me@devbox:~/x y  "), Some((host.clone(), "~/x y")));
        assert_eq!(parsed("me@devbox"), Some((host.clone(), "")));
        assert_eq!(parsed("me@devbox:"), Some((host, "")));
        // 主机之后的内容原样作为目录，其中的 `:` 不再拆分。
        assert_eq!(parsed("box:/a:b"), Some(("box".to_owned(), "/a:b")));
        // IPv6 地址。
        let ipv6 = "me@[2001:db8::1]".to_owned();
        assert_eq!(parsed("me@2001:db8::1"), Some((ipv6.clone(), "")));
        assert_eq!(parsed("me@[2001:db8::1]"), Some((ipv6.clone(), "")));
        assert_eq!(parsed("me@[2001:db8::1]:~/app"), Some((ipv6, "~/app")));
        assert_eq!(
            parsed("[::1]:22022:/srv/a[1]:b"),
            Some(("[::1]:22022".to_owned(), "/srv/a[1]:b"))
        );
        assert_eq!(
            parsed("box:/srv/a[1]:b"),
            Some(("box".to_owned(), "/srv/a[1]:b"))
        );
        assert_eq!(parsed("[::1]x:/srv"), None);
        // 主机之后全是数字的一段是端口，其后才是目录。
        assert_eq!(
            parsed("me@box:22022"),
            Some(("me@box:22022".to_owned(), ""))
        );
        assert_eq!(
            parsed("me@box:22022:"),
            Some(("me@box:22022".to_owned(), ""))
        );
        assert_eq!(
            parsed("me@box:22022:~/app"),
            Some(("me@box:22022".to_owned(), "~/app"))
        );
        assert_eq!(
            parsed("box:22:/srv:x"),
            Some(("box:22".to_owned(), "/srv:x"))
        );
        assert_eq!(parsed("box:~/2024"), Some(("box".to_owned(), "~/2024")));
        // 不是有效的端口：不当作目录去连接。
        assert_eq!(parsed("box:0"), None);
        assert_eq!(parsed("box:99999"), None);
        // 不能作为 `ssh` 主机参数的输入被拒绝：选项、空白和 shell 的特殊字符。
        for input in [
            "",
            ":/srv",
            "-oProxyCommand=x:/",
            "a b:/",
            "a;b:/",
            "$(x):/",
        ] {
            assert_eq!(parsed(input), None, "{input:?}");
        }
    }

    #[test]
    fn hosts_come_from_the_host_lines_of_the_ssh_configuration() {
        let config = "\
# comment
Host devbox
  HostName 10.0.0.5
  User me
host = staging  \"build box\" *.internal !bastion
Host *
  ServerAliveInterval 30
HOST=prod devbox
Match host other
Hostname not-a-host
Include extra
Host -oProxyCommand=x a;b
";
        // 通配和取反的规则、重复的名字、不能作为 `ssh` 主机参数的名字都不列出。
        assert_eq!(config_hosts(config), ["devbox", "staging", "prod"]);
        assert!(config_hosts("").is_empty());
        // `Include` 的参数和通配的文件名。
        let config = "Include config.d/* \"~/My Hosts/extra\"\ninclude=one\nHost x\n";
        assert_eq!(
            arguments(config, "include"),
            ["config.d/*", "~/My Hosts/extra", "one"]
        );
        assert!(wild("*.conf", "work.conf") && wild("*", "anything") && wild("a?c", "abc"));
        assert!(!wild("*.conf", "work.conf.bak") && !wild("a?c", "ac") && !wild("", "x"));
        assert!(wild("", "") && wild("**", ""));
    }

    /// 经真实的 `ssh` 连接并取得主目录：需要环境变量 `WINC_TEST_SSH_TARGET`（免输入即可登录的
    /// 主机）和 `WINC_SERVER_DIR`（其中有该主机所用系统的服务进程）。
    #[test]
    #[ignore = "需要一台可以免输入登录的主机"]
    fn over_ssh() {
        let target = Target::new(&std::env::var("WINC_TEST_SSH_TARGET").unwrap()).unwrap();
        let visit = |folder| {
            open(
                &target,
                true,
                folder,
                None,
                None,
                &remote::Abort::default(),
                &|_| {},
            )
        };
        let home = visit("~").unwrap().into_folder();
        assert!(winc_backend::fs::is_dir(&home), "{}", home.display());
        let sub = visit(".ssh").unwrap().into_folder();
        assert_eq!(sub, home.join(".ssh"));
        // 不存在的目录：给出主目录和仍然存在的最近一级上级目录。
        let missing = visit("/winc/no/such/folder");
        let Ok(Reached::Missing {
            wanted,
            home: found,
            nearest,
        }) = missing
        else {
            panic!("{missing:?}");
        };
        let root = winc_backend::virtual_path(&target, b"/");
        assert_eq!(
            wanted,
            winc_backend::virtual_path(&target, b"/winc/no/such/folder")
        );
        assert_eq!((found, nearest), (home.clone(), root));
        let gone = home.join(".ssh/winc-no-such-folder/inner");
        let gone = winc_backend::locate(&gone).unwrap().path;
        let gone = String::from_utf8_lossy(&gone).into_owned();
        let missing = visit(&gone);
        assert!(
            matches!(&missing, Ok(Reached::Missing { nearest, .. }) if *nearest == sub),
            "{missing:?}"
        );

        // 那台主机上登录 shell 的 `PATH` 和按名字查找程序：格式化工具由此找到。
        let path = winc_editor::remote_env::login_path(&home).unwrap();
        assert!(path.split(':').any(|dir| dir == "/usr/bin"), "{path}");
        let names = ["sh".to_owned(), "winc-no-such-tool".to_owned()];
        let found = winc_editor::remote_env::find_programs(&target, &names).unwrap();
        let sh = found[0].as_deref().unwrap();
        assert!(sh.is_absolute() && sh.ends_with("sh"), "{}", sh.display());
        assert_eq!(found[1], None);

        // shell 集成脚本在连接之后写到那台主机上，只有用户本人可以读；shell 随后列出。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while shell_pending(&target) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            script_root(&target).is_some_and(|dir| dir.ends_with(winc_pty::scripts::REMOTE_DIR))
        );
        let found = shells(&target);
        assert!(found.iter().all(|shell| shell.command.starts_with('/')));
        assert!(!found.is_empty());
        for (name, content) in winc_pty::scripts::remote() {
            let file = home.join(winc_pty::scripts::REMOTE_DIR).join(name);
            assert_eq!(
                winc_backend::fs::read_to_string(&file).unwrap(),
                content,
                "{name}"
            );
            let mode = winc_backend::fs::metadata(&file)
                .unwrap()
                .unix
                .unwrap()
                .mode;
            assert_eq!(mode & 0o077, 0, "{name}");
        }
        remote::disconnect(&target);
    }
}
