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
mod lifecycle;
pub(crate) mod mounts;
pub(crate) mod passwords;
pub(crate) mod picker;
pub(crate) mod ports;
mod programs;
mod shell_setup;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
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
use winc_layout::DialogPart;

pub(crate) use shell_setup::{Setup, prepare_scripts, script_root, shell_pending, shells};

/// 取得目录在远端的真实路径的脚本，参数是用户输入的目录或项目文件。
///
/// 相对路径和以 `~/` 开头的路径相对于主目录，空的输入表示主目录；`pwd -P` 给出不经过符号
/// 链接的路径。是文件时给出所在目录的真实路径加文件名，退出码为 [`FILE`]。不存在时依次给出
/// 主目录、该目录的绝对路径和仍然存在的最近一级上级目录（进不去时为主目录），各占一行，退出码
/// 为 [`MISSING`]。
const RESOLVE: &str = concat!(
    r#"p=$1; case $p in ""|"~") p=. ;; "~/"*) p=${p#"~/"} ;; esac; cd 2>/dev/null || cd / || exit 1; "#,
    r#"if [ -f "$p" ]; then cd -- "$(dirname -- "$p")" || exit 1; "#,
    r#"printf '%s/%s\n' "$(pwd -P)" "$(basename -- "$p")"; exit 4; fi; "#,
    r#"if [ -e "$p" ]; then cd -- "$p" && pwd -P; exit; fi; h=$(pwd -P); "#,
    r#"case $p in /*) w=$p ;; *) w=$h/$p ;; esac; printf '%s\n%s\n' "$h" "$w"; "#,
    r#"while [ ! -d "$p" ]; do p=$(dirname -- "$p"); done; "#,
    r#"cd -- "$p" 2>/dev/null || cd 2>/dev/null || cd /; pwd -P; exit 3"#,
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
    /// 在取得的主目录新建终端，不打开目录。
    Terminal,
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

/// 打开目录之后要打开的文件，及参数中写的目录。没有时为 `None`。
type RemoteFiles = Option<(PathBuf, Vec<crate::cli::Target>)>;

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
    /// 正在下载远端服务程序的百分比（`0..=100`）；未在下载时为 `u8::MAX`。
    download_progress: Arc<AtomicU8>,
    /// 本次连接下载远端服务程序失败时的上下文，供界面提供「手动导入…」。
    failed_download: Arc<Mutex<Option<programs::FailedDownload>>>,
    /// 本次正在连接的目录参数，供手动导入成功后自动重试。
    connecting_folder: String,
    /// 下载失败后挂起的连接目标；用户手动导入服务程序后自动重试。
    retry_after_import: Option<(Target, String, After, RemoteFiles)>,
    /// 正在进行的连接成功之后做什么。
    after: After,
    /// 连接对话框中的连接成功之后做什么：浏览目录，或在主机上新建终端。
    dialog_after: After,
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
    files: RemoteFiles,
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
            download_progress: Arc::new(AtomicU8::new(u8::MAX)),
            failed_download: Arc::default(),
            connecting_folder: String::new(),
            retry_after_import: None,
            after: After::Open,
            dialog_after: After::Browse,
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
    let Ok(bytes) = std::fs::read(path) else {
        return;
    };
    // 注释可能以系统的代码页保存，不是 UTF-8 的字节不影响其余各行。
    let text = String::from_utf8_lossy(&bytes);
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

/// 读出对话框中填写的端口：1 到 65535 之间的数，空着时为 `Ok(None)`，其他写法为 `Err`。
fn parse_port(text: &str) -> Result<Option<u16>, ()> {
    match text.trim() {
        "" => Ok(None),
        text => text
            .parse()
            .ok()
            .filter(|&port| port > 0)
            .map(Some)
            .ok_or(()),
    }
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

/// 建立到 `target` 的连接并登记。`ssh` 的输入请求交给 `login` 中的端点，没有时不允许它提问，其中的
/// 标志是 `Passwords::filled`。连接状况变化时调用 `notify`。
#[allow(clippy::too_many_arguments)]
fn connect(
    target: &Target,
    integrate: bool,
    login: Option<(&Listener, &AtomicBool)>,
    notify: Option<&Notify>,
    abort: &remote::Abort,
    report: &dyn Fn(Stage),
    on_progress: programs::Progress,
    on_failure: Arc<Mutex<Option<programs::FailedDownload>>>,
) -> Result<(), String> {
    let deploy = Deploy {
        dir: hosts::server_dir(target).unwrap_or_default(),
        programs: programs::programs(on_progress, on_failure),
    };
    if deploy.programs.is_empty() {
        return Err(t!("workspace-remote-no-server").to_owned());
    }
    let _connecting = remote::Connecting::begin(target);
    let askpass = target
        .ssh_target()
        .and_then(|_| login.and_then(|(listener, _)| listener.askpass()));
    // 探测间隔和连接时限只在用户没有为该主机设置时添加，不覆盖用户的设置。本机容器和 WSL 不经 ssh。
    let options = match target.ssh_target() {
        Some(ssh_host) => remote::Ssh {
            batch: askpass.is_none(),
            ..remote::Ssh::filling(&ssh_host)
        },
        None => remote::Ssh::default(),
    };
    let prepare = |mut command: Command| {
        if let Some(askpass) = &askpass {
            // `SSH_ASKPASS_REQUIRE` 使 `ssh` 不依赖控制终端。
            command
                .env("SSH_ASKPASS", &askpass.program)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(ASKPASS_ENDPOINT, &askpass.endpoint);
            remote::set_askpass_display(&mut command);
        }
        command
    };
    let describe = |error: ConnectError| match error {
        ConnectError::Unsupported(system) => {
            t!("workspace-remote-unsupported-system", system = system)
        }
        ConnectError::TimedOut => t!("workspace-remote-install-timed-out").to_owned(),
        ConnectError::Failed(reason) if reason.is_empty() => {
            t!("workspace-remote-connection-failed").to_owned()
        }
        // 取出的内容不对时没有原因，按下载的内容不对说明。
        ConnectError::Fetch(reason) if reason.is_empty() => {
            let reason = crate::web::Failure::Invalid.message();
            t!("workspace-remote-download-failed", error = reason)
        }
        ConnectError::Fetch(reason) => reason,
        other => other.to_string(),
    };
    // 已知是登录 shell 为 cmd 或 PowerShell 的 Windows 主机时直接用那里的命令，不再先探测一次。
    // 容器和 WSL 发行版始终按 POSIX 方式进入，不做 Windows 主机探测。
    let known = target.is_ssh().then(|| windows_shell(target)).flatten();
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
            // 探测时的登录已经成功，再次登录时保存的密码仍可自动填入一次。
            if let Some((_, filled)) = login {
                filled.store(false, Ordering::Relaxed);
            }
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
#[allow(clippy::too_many_arguments)]
fn open(
    target: &Target,
    integrate: bool,
    folder: &str,
    login: Option<(&Listener, &AtomicBool)>,
    notify: Option<&Notify>,
    abort: &remote::Abort,
    report: &dyn Fn(Stage),
    on_progress: &programs::Progress,
    on_failure: &Arc<Mutex<Option<programs::FailedDownload>>>,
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
    if remote::is_connected(target) {
        match resolve(target, folder, abort) {
            Ok(outcome) => return outcome,
            Err(error) if abort.is_aborted() => return Err(error.to_string()),
            // 沿用的连接已经中断：重新连接一次。用户取消之后不再连接。
            Err(_) => {}
        }
    }
    connect(
        target,
        integrate,
        login,
        notify,
        abort,
        report,
        Arc::clone(on_progress),
        Arc::clone(on_failure),
    )?;
    resolve(target, folder, abort).map_err(|e| e.to_string())?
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
        self.remote.dialog_after = After::Browse;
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
        let key = parse_port(port)
            .ok()
            .and_then(|port| Target::with_port(host, port))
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
        let (problem, problem_in) = if !host.is_empty() && Target::with_port(host, None).is_none() {
            (Some(t!("workspace-remote-dialog-invalid-host")), None)
        } else if parse_port(port).is_err() {
            (
                Some(t!("workspace-remote-dialog-invalid-port")),
                Some(DialogPart::Second),
            )
        } else if !key.is_empty() && !key_exists(key) {
            // `ssh` 对不存在的密钥文件只是跳过，随后的失败看不出原因：在这里先说明。
            (
                Some(t!("workspace-remote-dialog-missing-key")),
                Some(DialogPart::Third),
            )
        } else {
            (None, None)
        };
        FormPlan {
            enabled: !host.is_empty() && problem.is_none(),
            problem: problem.map(str::to_owned),
            problem_in,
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
        let Some(target) = parse_port(&port)
            .ok()
            .and_then(|port| Target::with_port(&host, port))
        else {
            return;
        };
        // 同时只进行一次连接：没有开始的连接不显示为「正在连接」。
        if let Some(busy) = &self.remote.connecting {
            let message = t!("workspace-remote-connecting", host = busy.display_name());
            dialog.error = Some(message);
            self.request_redraw();
            return;
        }
        dialog.running = Some(CONNECTING);
        dialog.error = None;
        // 密钥文件按主机记下：此后经最近的目录、重新连接和终端登录这台主机时都用它。
        if self.state.remote_key(target.as_str()).unwrap_or_default() != key {
            let host = target.clone();
            self.update_state(move |state| state.set_remote_key(host.as_str(), &key));
        }
        self.remote.form = Some((host, port));
        self.remote_open(target, String::new(), self.remote.dialog_after);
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

    /// 连接对话框关闭时调用。用户取消（关闭按钮、`Esc`、「取消」）时中止它的主机正在进行的连接，
    /// 回到主机面板。程序自己关闭时不做任何事。
    pub(in crate::app) fn connect_dialog_closed(&mut self) {
        if std::mem::take(&mut self.remote.stepping) {
            return;
        }
        if self.dialog_connecting() {
            self.cancel_remote();
        }
        self.remote.form = None;
        match self.remote.dialog_after {
            After::Terminal => self.open_terminal_host_picker(),
            _ => self.open_remote_picker(),
        }
    }

    /// 询问答复之后回到连接对话框：它的主机仍在连接时按「正在连接」显示。
    pub(in crate::app) fn restore_connect_dialog(&mut self) {
        let Some((host, port)) = self.remote.form.clone() else {
            return;
        };
        if self.remote.connecting.is_none() {
            return;
        }
        let running = self.dialog_connecting().then_some(CONNECTING);
        self.open_connect_dialog(&host, &port, false);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            dialog.running = running;
        }
        self.turn_card(Card::Dialog);
    }

    /// 连接目标 `target` 当前是否允许使用：WSL 发行版属于本机子系统，不依赖 SSH 远程模块开关。
    pub(crate) fn target_allowed(&self, target: &Target) -> bool {
        target.distro().is_some() || self.remote_enabled()
    }

    /// 经 `winc-server` 连接并浏览 WSL 发行版 `distro` 中的目录；发行版名无法作为远端目标时
    /// 退回系统目录选择框。
    pub(in crate::app) fn browse_wsl_distro(&mut self, distro: String) {
        if let Some(target) = Target::wsl(&distro) {
            self.remote_open(target, String::new(), After::Browse);
        } else {
            self.pick(crate::app::Pick::WslFolder(distro));
        }
    }

    /// Windows 上 `\\wsl$\<发行版>\...` 目录对应的 `winc-server` 目标、Linux 路径与虚拟路径。
    ///
    /// 仅在有事件循环（非无头测试）时升级，避免测试在无 WSL 环境里拉起后台连接。
    pub(in crate::app) fn wsl_remote_folder(
        &self,
        path: &Path,
    ) -> Option<(Target, String, PathBuf)> {
        self.link.proxy.as_ref()?;
        let place = winc_editor::wsl::locate_here(path)?;
        let target = Target::wsl(&place.distro)?;
        let folder = if place.path.is_empty() {
            "/".to_owned()
        } else {
            place.path
        };
        let virtual_root = winc_backend::virtual_path(&target, folder.as_bytes());
        Some((target, folder, virtual_root))
    }

    /// 最近列表中的目录 `folder` 在远端主机上时，在后台连接（已有连接时沿用）并打开，返回真；
    /// 本机的目录返回假，由调用方按通常的方式打开。
    ///
    /// 远端的目录是否存在要向远端查询，不能在界面线程上判断。
    pub(in crate::app) fn reopen_remote(&mut self, folder: &Path) -> bool {
        if let Some((target, path, _)) = self.wsl_remote_folder(folder) {
            self.remote_open(target, path, After::Open);
            return true;
        }
        let Some(location) = winc_backend::locate(folder) else {
            return false;
        };
        if self.target_allowed(&location.target) {
            let path = String::from_utf8_lossy(&location.path).into_owned();
            self.remote_open(location.target, path, After::Open);
        } else {
            self.notify(NoticeKind::Warning, t!("workspace-remote-disabled"));
        }
        true
    }

    /// 远端主机上的项目文件 `path` 在后台读取并打开，返回是否为这样的文件。
    pub(crate) fn opens_remote_project(&mut self, path: &Path) -> bool {
        winc_backend::is_remote(path)
            && crate::app::workspace::project::opens_on_host(path)
            && self.reopen_remote(path)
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
        let Some(at) = winc_backend::locate(&open.folder) else {
            return;
        };
        if !self.target_allowed(&at.target) {
            self.notify(NoticeKind::Warning, t!("workspace-remote-disabled"));
            return;
        }
        if self.connecting_to(&open.folder) {
            let (_, files) = self.remote.files.get_or_insert((open.folder, Vec::new()));
            files.extend(open.files);
            return;
        }
        if self.remote.connecting.is_none() {
            self.remote.files = Some((open.folder, open.files));
        }
        let path = String::from_utf8_lossy(&at.path).into_owned();
        self.remote_open(at.target, path, After::Open);
    }

    /// 启动时调用：上次退出时开着的目录在远端主机或 WSL 发行版上时，重新连接并打开它，标签按那个
    /// 目录的现场恢复，返回是否开始了连接。连接在后台进行，窗口先显示开始页；需要口令时仍然询问。
    pub(crate) fn restore_remote_folder(&mut self) -> bool {
        if self.editor.root().is_some() {
            return false;
        }
        let folder = self.state.last.clone().filter(|folder| {
            self.wsl_remote_folder(folder).is_some()
                || winc_backend::locate(folder)
                    .is_some_and(|location| self.target_allowed(&location.target))
        });
        if let Some(folder) = &folder {
            self.reopen_remote(folder);
        }
        folder.is_some()
    }

    /// 在后台连接 `target`（已有连接时沿用）并取得其上目录 `folder` 的真实路径（空表示主目录），
    /// 完成后按 `after` 打开它或从它开始浏览；同时只进行一次连接。
    pub(in crate::app) fn remote_open(&mut self, target: Target, folder: String, after: After) {
        // 提示留在右上角并带「取消」：登录可能在等待网络，没有时限。
        if let Some(busy) = &self.remote.connecting {
            let message = t!("workspace-remote-connecting", host = busy.display_name());
            self.pin_notice(NoticeKey::Connect, message, NoticeAction::CancelConnect);
            return;
        }
        // 经对话框连接时进度和取消都在对话框里，不另外提示。
        if self.remote.form.is_none() {
            let host = target.display_name();
            let message = match after {
                After::Restore => t!("workspace-remote-reconnecting", host = host),
                After::Open | After::Browse | After::Terminal => {
                    t!("workspace-remote-connecting", host = host)
                }
            };
            self.pin_notice(NoticeKey::Connect, message, NoticeAction::CancelConnect);
        }
        // 自动重新连接不打扰用户：需要口令或确认时直接失败，由用户点「重新连接」再来。
        let quiet = after == After::Restore;
        // 用户自己发起的连接解除「不再自动重试」。
        self.remote.paused &= quiet;
        // 容器经它所在的主机登录，密钥文件按主机记录。
        if let Some(host) = target.ssh_target() {
            remote::set_identity(&host, self.state.remote_key(host.as_str()));
        }
        let stage = Arc::clone(&self.remote.stage);
        *stage.lock().unwrap_or_else(PoisonError::into_inner) = None;
        let progress = Arc::clone(&self.remote.download_progress);
        progress.store(u8::MAX, Ordering::Relaxed);
        let failed_download = Arc::clone(&self.remote.failed_download);
        *failed_download
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let abort = remote::Abort::default();
        self.remote.abort = Some(abort.clone());
        self.remote.connecting = Some(target.clone());
        self.remote.connecting_folder = folder.clone();
        self.remote.after = after;
        self.remote.declined = false;
        self.remote.password = None;
        let allowed = self.config.remote_remember_passwords == Some(true);
        let slot = Arc::clone(&self.remote.outcome);
        let wake = self.link.proxy.clone();
        let staged = wake.clone();
        let progressed = wake.clone();
        let questions = self.remote.questions.0.clone();
        let shell = self.format.formatter.shell().clone();
        let integrate = self.config.terminal_shell_integration != Some(false);
        self.spawn_blocking_then(UserEvent::RemoteConnected, move || {
            // 首次连接也要在启动 ssh -G 之前取到登录环境，避免与窗口启动或恢复现场竞速。
            if cfg!(unix) && !winc_editor::shell::started_from_terminal() {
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
            let filled = Arc::clone(&passwords.filled);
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
                if reached != Stage::Fetching {
                    progress.store(u8::MAX, Ordering::Relaxed);
                }
                *stage.lock().unwrap_or_else(PoisonError::into_inner) = Some(reached);
                if let Some(proxy) = &staged {
                    let _ = proxy.send_event(UserEvent::RemoteStage);
                }
            };
            let progress_cb = Arc::clone(&progress);
            let on_progress: programs::Progress = Arc::new(move |pct| {
                progress_cb.store(pct, Ordering::Relaxed);
                if let Some(proxy) = &progressed {
                    let _ = proxy.send_event(UserEvent::RemoteStage);
                }
            });
            let login = listener.as_ref().map(|listener| (listener, &*filled));
            let outcome = open(
                &target,
                integrate,
                &folder,
                login,
                notify.as_ref(),
                &abort,
                &report,
                &on_progress,
                &failed_download,
            );
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(outcome);
        });
    }

    /// 正在下载远端服务程序的进度百分比（`0..=99`）；未在下载时为 `None`。
    pub(crate) fn remote_download_progress(&self) -> Option<u8> {
        if self.remote_stage() != Some(Stage::Fetching) {
            return None;
        }
        let pct = self.remote.download_progress.load(Ordering::Relaxed);
        (pct <= 100).then_some(pct)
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
            let message = match (stage, self.remote_download_progress()) {
                (Stage::Fetching, Some(percent)) => {
                    t!(
                        "workspace-remote-downloading",
                        host = host,
                        percent = percent
                    )
                }
                (Stage::Fetching, None) => t!("workspace-remote-preparing", host = host),
                (Stage::Uploading, _) => t!("workspace-remote-installing", host = host),
                (Stage::Starting, _) => t!("workspace-remote-starting", host = host),
            };
            self.pin_notice(NoticeKey::Connect, message, NoticeAction::CancelConnect);
        }
        self.request_redraw();
    }

    /// 记录挂起重试目标并提示用户点击「手动导入…」选择已下载的服务程序。
    fn notify_failed_download(
        &mut self,
        target: Target,
        folder: String,
        files: RemoteFiles,
        failed: programs::FailedDownload,
    ) {
        self.remote.retry_after_import = Some((target, folder, self.remote.after, files));
        self.notify_with(
            NoticeKind::Error,
            t!(
                "workspace-remote-download-notice",
                reason = failed.reason.as_str()
            ),
            NoticeAction::ImportRemoteServer(failed.system),
        );
    }

    /// 用户从文件选择器选定了手动下载的服务程序：校验并写入缓存后自动重试刚才失败的连接。
    pub(in crate::app) fn remote_server_picked(&mut self, system: &str, path: &Path) {
        match programs::import_server(system, path) {
            Ok(_) => {
                self.notify(
                    NoticeKind::Info,
                    t!("workspace-remote-import-ok", system = system),
                );
                if let Some((target, folder, after, files)) = self.remote.retry_after_import.take()
                {
                    // 若连接对话框仍开着则切回「连接中」状态，否则清除 form 让右上角显示进度提示。
                    let own = self.dialog_is_for(&target);
                    if let Some(dialog) = self
                        .overlays
                        .form_dialog
                        .as_mut()
                        .filter(|d| own && matches!(d.kind, FormKind::Connect))
                    {
                        dialog.error = None;
                        dialog.running = Some(CONNECTING);
                    } else {
                        self.remote.form = None;
                    }
                    if self.remote.connecting.is_none() {
                        self.remote.files = files;
                    }
                    self.remote_open(target, folder, after);
                }
            }
            Err(error) => self.notify(NoticeKind::Error, error),
        }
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
        let connecting_folder = std::mem::take(&mut self.remote.connecting_folder);
        let failed_download = self
            .remote
            .failed_download
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.remote
            .download_progress
            .store(u8::MAX, Ordering::Relaxed);
        self.end_remote_questions();
        // 取消与完成同时发生时以取消为准：不打开用户已经放弃的目录。
        let aborted = (self.remote.abort.take()).is_some_and(|abort| abort.is_aborted());
        let outcome = match outcome {
            Ok(_) if aborted => Err(String::new()),
            other => other,
        };
        self.settle_remote_password(target.as_str(), outcome.is_ok());
        // 连接的提示到此为止；它的按钮已经没有可取消的对象。
        self.dismiss_notice(NoticeKey::Connect);
        // 连接期间模块被关闭：关闭时这条连接尚未登记，在这里断开。
        if !self.target_allowed(&target) {
            self.finish_connect_dialog();
            remote::disconnect(&target);
            return;
        }
        self.return_connect_dialog(&target);
        if outcome.is_ok() {
            self.restore_port_forwards(&target);
        }
        if self.remote.after == After::Restore {
            let root = winc_backend::virtual_path(&target, connecting_folder.as_bytes());
            if self.editor.root() != Some(root.as_path()) {
                return;
            }
        }
        // 经对话框连接：失败的原因写在对话框里（用户取消了询问时不写），改了可以再连。
        let form = self.remote.form.clone();
        if let (Err(error), Some((host, port))) =
            (&outcome, form.filter(|_| self.dialog_is_for(&target)))
        {
            let declined = std::mem::take(&mut self.remote.declined);
            self.open_connect_dialog(&host, &port, false);
            if let Some(dialog) = &mut self.overlays.form_dialog {
                dialog.error = (!declined).then(|| error.clone());
            }
            if !declined && let Some(failed) = failed_download {
                self.notify_failed_download(target, connecting_folder, files, failed);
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
            }) if self.remote.after == After::Open => {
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
            Ok(reached) if self.remote.after == After::Terminal => {
                // 下一步：关闭连接对话框，在主机的主目录新建终端。
                self.finish_connect_dialog();
                self.new_terminal_on_host(&reached.into_folder());
            }
            Ok(reached) if self.remote.after == After::Browse => {
                let folder = reached.into_folder();
                // 下一步：关闭连接对话框，在面板中选择目录。
                self.finish_connect_dialog();
                let home = winc_backend::native_lossy(&folder).into_owned();
                self.open_remote_browser(target, home);
            }
            Ok(Reached::Project(project)) => {
                self.remote.lost = false;
                let file = project.file.clone();
                *self.link.shared.remote_project.borrow_mut() = Some(project);
                self.open_folder(&file);
                if let Some((_, files)) = files {
                    self.open_files(&files);
                }
            }
            Ok(reached) => {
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
                        t!("workspace-remote-lost", host = target.display_name()),
                        NoticeAction::Reconnect(root),
                    );
                }
            }
            Err(error) => {
                // 重新连接失败后仍是断开的状态：下次获得焦点时再次提示。
                self.remote.lost = false;
                if let Some(failed) = failed_download {
                    self.notify_failed_download(target, connecting_folder, files, failed);
                } else {
                    let message = t!(
                        "workspace-remote-failed",
                        host = target.display_name(),
                        error = connection_summary(&error)
                    );
                    self.notify_with(
                        NoticeKind::Error,
                        message,
                        NoticeAction::ConnectionError(error),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
