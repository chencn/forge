//! 单实例转交：新启动的进程把要打开的目录、文件和要比较的文件转交已在运行的 winc，随即退出。
//!
//! 已在运行的 winc 持有 [`AppLock`]（每个用户只有一个），等待连接的位置由 `app_socket_path`
//! 或 `app_pipe_name` 决定，后者只在 Windows 上使用。Unix 套接字放在只有当前用户能创建的目录中，
//! 命名管道拒绝来自其他主机的连接。消息格式为一行版本号，第 2 版在其后另有一行激活令牌（见
//! [`LaunchTokens`]），第 3 版添加带种类的项目，第 4 版的位置可以带范围，第 5 版要求等待（见
//! [`Launch::wait`]），格式见 [`encode`]。没有激活令牌、带种类的项目和范围时发送第 1 版消息。
//! 第 6 版添加安装器要求退出的控制消息（[`Launch::quit_for_update`]）。
//!
//! 持有 [`AppLock`] 的进程正在退出时回 `busy`，此时新进程自己打开目标。连不上时新进程争夺
//! [`AppLock`]（见 [`claim`]）：拿到的自己打开，没拿到的等持有者开始等待后再交给它。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：本机的单实例通道和私有目录"
)]

use std::path::{Path, PathBuf};

use winc_editor::goto::TargetPos;

use crate::cli::{Diff, Merge, Target};

/// 消息的第一行：协议名和版本。第 1 版不带激活令牌。
const HELLO: &str = "winc-open 1\n";
/// 带激活令牌的消息（第 2 版）的第一行，下一行是令牌。
const HELLO_TOKEN: &str = "winc-open 2\n";
/// 带要比较的文件的消息（第 3 版）的第一行，下一行是令牌（没有时为空行）。
const HELLO_DIFF: &str = "winc-open 3\n";
/// 位置带范围的消息（第 4 版）的第一行，下一行是令牌（没有时为空行）。
const HELLO_POS: &str = "winc-open 4\n";

/// 要求等待的消息（第 5 版）的第一行，下一行是令牌（没有时为空行）。
const HELLO_WAIT: &str = "winc-open 5\n";

/// 安装器要求退出的消息（第 6 版）的第一行，下一行是令牌（没有时为空行）。
const HELLO_QUIT: &str = "winc-open 6\n";

/// 把内容交给另一个应用实例的结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handoff {
    /// 对方已收下。
    Accepted,
    /// 连上了对方而对方没有收下：正在退出、界面线程迟迟不答复、不是本用户的进程或不认识消息。
    /// 也包括本平台没有可连接的位置，以及 Windows 上无权打开对方的管道的情形。
    Refused,
    /// 没有连上：还没有进程在等待，或者等待连接的管道实例暂时都被占用。
    Unreachable,
}

impl Handoff {
    /// 由 [`deliver`] 的结果 `accepted` 和是否连上过对方 `reached` 得出转交的结果。
    fn from(accepted: bool, reached: bool) -> Handoff {
        match (accepted, reached) {
            (true, _) => Handoff::Accepted,
            (false, true) => Handoff::Refused,
            (false, false) => Handoff::Unreachable,
        }
    }
}

/// 新启动的 winc 交来的内容。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Launch {
    /// 要打开的目录和文件；与 `folders`、`diffs` 都为空时把当前窗口切到前台。
    pub targets: Vec<Target>,
    /// 要加到本机项目窗口的目录（`--add`）。
    pub folders: Vec<PathBuf>,
    /// 要比较的文件（`--diff`）。
    pub diffs: Vec<Diff>,
    /// 要三路合并的文件（`--merge`）；结果文件同时列在 `targets` 中。
    pub merges: Vec<Merge>,
    /// 新进程收到的激活令牌（见 [`LaunchTokens`]）；没有时为 `None`。
    pub token: Option<String>,
    /// 新进程要等 `targets` 的标签全部关闭（`--wait`）：对方收下后保持连接，关闭后才断开。
    pub wait: bool,
    /// 安装器要求正在运行的实例退出（`--quit-for-update`）；不是要打开的标签。
    pub quit_for_update: bool,
}

/// Wayland 合成器交给新进程的激活令牌所在的环境变量。
#[cfg(unix)]
const WAYLAND_TOKEN: &str = "XDG_ACTIVATION_TOKEN";
/// X11 启动通知的令牌所在的环境变量。
#[cfg(unix)]
const X11_TOKEN: &str = "DESKTOP_STARTUP_ID";

/// 启动本进程的程序给出的激活令牌，按窗口系统分开保存；不合法的令牌视为没有。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchTokens {
    /// `XDG_ACTIVATION_TOKEN` 中的令牌。
    wayland: Option<String>,
    /// `DESKTOP_STARTUP_ID` 中的令牌。
    x11: Option<String>,
}

impl LaunchTokens {
    /// 读出环境变量中的激活令牌，并从本进程的环境中移除，子进程不再继承已使用的令牌。
    ///
    /// 须在启动其他线程之前调用：移除环境变量时不能有其他线程读取环境。
    #[cfg(all(unix, not(target_os = "macos")))]
    #[allow(unsafe_code)] // `std::env::remove_var`
    pub fn take() -> LaunchTokens {
        let read = |name| std::env::var(name).ok().filter(|token| valid_token(token));
        let tokens = LaunchTokens {
            wayland: read(WAYLAND_TOKEN),
            x11: read(X11_TOKEN),
        };
        // SAFETY: 调用方保证此时只有本线程，没有线程同时读写环境。
        unsafe {
            std::env::remove_var(WAYLAND_TOKEN);
            std::env::remove_var(X11_TOKEN);
        }
        tokens
    }

    /// 本平台没有激活令牌，返回空的结果。
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    pub fn take() -> LaunchTokens {
        LaunchTokens::default()
    }

    /// 交给正在运行的应用实例的令牌，优先取 Wayland 的。
    pub fn forwarded(&self) -> Option<&str> {
        self.wayland.as_deref().or(self.x11.as_deref())
    }

    /// 本进程第一个窗口使用的令牌；`wayland` 表示窗口系统是否为 Wayland。
    pub fn for_window(&self, wayland: bool) -> Option<String> {
        if wayland { &self.wayland } else { &self.x11 }.clone()
    }

    /// 转到后台的窗口进程所需的环境变量，见 [`crate::shell_command::detach`]。
    #[cfg(unix)]
    pub fn env(&self) -> impl Iterator<Item = (&'static str, &str)> {
        let wayland = self.wayland.as_deref().map(|token| (WAYLAND_TOKEN, token));
        let x11 = self.x11.as_deref().map(|token| (X11_TOKEN, token));
        wayland.into_iter().chain(x11)
    }
}

/// 激活令牌能否写入消息：非空，且不含换行符和 NUL。
fn valid_token(token: &str) -> bool {
    !token.is_empty() && !token.contains(['\n', '\0'])
}

/// 返回整个应用的套接字路径（正在运行的 winc 监听的位置）；无法构造合法路径时返回 `None`。
#[cfg(unix)]
pub fn app_socket_path() -> Option<PathBuf> {
    private_file("app", "sock")
}

/// 返回只属于本进程的套接字路径：本进程不是接收启动请求的那一个时，自己终端中的 `winc --wait`
/// 连到这里。
#[cfg(unix)]
fn own_socket_path() -> Option<PathBuf> {
    private_file(&std::process::id().to_string(), "sock")
}

/// 本进程终端中的 `winc --wait` 连接的地址。
static OWN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// 返回本进程正在监听的地址；没有监听时返回 `None`。
pub(crate) fn own_address() -> Option<&'static Path> {
    OWN.get().map(PathBuf::as_path)
}

/// 返回当前用户私有目录中名为 `forge-{name}.{extension}` 的文件路径。
///
/// 套接字（`extension` 为 `sock`）的路径长度超出系统的限制时返回 `None`。
pub(crate) fn private_file(name: &str, extension: &str) -> Option<PathBuf> {
    // 限制取下限：macOS 的套接字路径最多 104 字节（含结尾的 NUL），Linux 为 108 字节，
    // 这里按 104 字节减去结尾 NUL 占用的 1 字节，路径本身不得超过 103 字节。
    const LIMIT: usize = 103;
    // macOS 的 `$TMPDIR` 每个用户各有一个，其他用户无法进入；Linux 使用 `$XDG_RUNTIME_DIR`。
    // 两者都可能被环境变量指到其他用户可写的目录，因此同样检查归属与权限，不合格时改用
    // 状态文件所在的目录。
    let runtime = if cfg!(target_os = "macos") {
        Some(std::env::temp_dir())
    } else {
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from)
    };
    let dir = runtime.filter(|dir| private_dir(dir)).or_else(|| {
        // 状态文件所在的目录在第一次启动时可能不存在，需要先以 0700 权限创建，否则无法
        // 获取锁文件，也无法创建套接字。
        let dir = winc_config::state_path()?.parent()?.to_path_buf();
        create_private_dir(&dir);
        Some(dir)
    })?;
    // 测试使用另一套名字，避免把目标交给本机正在运行的 winc 并使其切换到前台。
    let prefix = if cfg!(test) { "forge-test" } else { "forge" };
    let path = dir.join(format!("{prefix}-{name}.{extension}"));
    // 只有套接字的路径受这个限制；锁文件等其他文件不受限，Windows 上的数据目录常常更长。
    let fits = extension != "sock" || path.as_os_str().len() <= LIMIT;
    fits.then_some(path)
}

/// 是否只有当前用户能访问目录 `dir`：属主与主目录相同，且其他用户没有任何权限。
///
/// `$XDG_RUNTIME_DIR` 的规范要求权限为 0700。环境变量指向其他位置或目录权限被放宽时，
/// 该目录不被采用。
#[cfg(unix)]
fn private_dir(dir: &Path) -> bool {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let (Ok(metadata), Some(home)) = (std::fs::metadata(dir), std::env::var_os("HOME")) else {
        return false;
    };
    let Ok(home) = std::fs::metadata(home) else {
        return false;
    };
    metadata.is_dir() && metadata.uid() == home.uid() && metadata.permissions().mode() & 0o077 == 0
}

/// 创建目录 `dir` 及其上级目录，新建目录的权限为 0700。
///
/// 创建失败时不报告错误，由后续使用该目录的操作失败。
fn create_private_dir(dir: &Path) {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let _ = builder.create(dir);
}

/// 是否只有当前用户能访问目录 `dir`；不支持 Unix 权限的系统上只检查目录是否存在。
#[cfg(not(unix))]
fn private_dir(dir: &Path) -> bool {
    dir.is_dir()
}

/// 目标的位置是否超出第 1 至 3 版能表示的（行号，列号）：带范围，或行号从末尾倒数。
fn ranged(target: &Target) -> bool {
    target
        .pos
        .is_some_and(|pos| pos.line < 1 || pos.end.is_some())
}

/// 把位置写成第 4 版的字段 `行:列:结束行:结束列`：行号、列号从 1 起，没有的一项留空；没有位置
/// 时为空。
fn encode_pos(pos: Option<TargetPos>) -> String {
    let Some(pos) = pos else {
        return String::new();
    };
    let text = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_default();
    let (end_line, end_col) = pos
        .end
        .map_or((None, None), |(line, col)| (Some(line), col));
    let (col, end_line, end_col) = (text(pos.col), text(end_line), text(end_col));
    format!("{}:{col}:{end_line}:{end_col}", pos.line)
}

/// 还原 [`encode_pos`] 写出的字段；格式不对时返回 `None`。
fn decode_pos(field: &[u8]) -> Option<Option<TargetPos>> {
    if field.is_empty() {
        return Some(None);
    }
    let parts: Vec<&str> = std::str::from_utf8(field).ok()?.split(':').collect();
    let [line, col, end_line, end_col] = parts[..] else {
        return None;
    };
    let number = |text: &str| -> Option<Option<usize>> {
        match text {
            "" => Some(None),
            text => text.parse().ok().filter(|&n| n > 0).map(Some),
        }
    };
    let end = match (number(end_line)?, number(end_col)?) {
        (Some(line), col) => Some((line, col)),
        (None, None) => None,
        (None, Some(_)) => return None,
    };
    Some(Some(TargetPos {
        line: line.parse().ok().filter(|&n: &i64| n != 0)?,
        col: number(col)?,
        end,
    }))
}

/// 返回去掉范围和倒数行号的 `launch`，交给不支持第 4 版的较早版本。
fn without_ranges(launch: &Launch) -> Launch {
    let point = |pos: TargetPos| (pos.line > 0).then_some(TargetPos::point(pos.line, pos.col));
    let targets = (launch.targets.iter())
        .map(|target| Target {
            path: target.path.clone(),
            pos: target.pos.and_then(point),
        })
        .collect();
    Launch {
        targets,
        ..launch.clone()
    }
}

/// 把 `launch` 编码成消息字节。
///
/// 第 1、2 版在消息头之后每项依次为路径、行号、列号三个以 NUL 结尾的字段，行号与列号从 0 起，
/// 未指定时为空。第 3 版每项先写种类，`open` 之后同上，`diff` 之后是左右两个路径，`merge`
/// 之后依次是当前、对方、共同祖先和结果，`add` 之后是目录路径。位置带范围时用第 4 版：同第 3 版，
/// `open` 之后是路径和位置（见 [`encode_pos`]）。
fn encode(launch: &Launch) -> Vec<u8> {
    let token = launch.token.as_deref().filter(|token| valid_token(token));
    let extended = launch.wait || launch.quit_for_update || launch.targets.iter().any(ranged);
    let tagged = extended
        || !launch.diffs.is_empty()
        || !launch.merges.is_empty()
        || !launch.folders.is_empty();
    let mut out = if launch.quit_for_update {
        format!("{HELLO_QUIT}{}\n", token.unwrap_or_default()).into_bytes()
    } else if extended {
        let hello = if launch.wait { HELLO_WAIT } else { HELLO_POS };
        format!("{hello}{}\n", token.unwrap_or_default()).into_bytes()
    } else {
        match (tagged, token) {
            (true, token) => format!("{HELLO_DIFF}{}\n", token.unwrap_or_default()).into_bytes(),
            (false, Some(token)) => format!("{HELLO_TOKEN}{token}\n").into_bytes(),
            (false, None) => HELLO.as_bytes().to_vec(),
        }
    };
    let mut field = |bytes: &[u8]| {
        out.extend_from_slice(bytes);
        out.push(0);
    };
    for target in &launch.targets {
        if tagged {
            field(b"open");
        }
        field(target.path.as_os_str().as_encoded_bytes());
        if extended {
            field(encode_pos(target.pos).as_bytes());
        } else {
            let start = target.pos.and_then(|pos| pos.start_0());
            let (line, col) = start.map_or((None, None), |(line, col)| (Some(line), col));
            for n in [line, col] {
                field(n.map(|n| n.to_string()).unwrap_or_default().as_bytes());
            }
        }
    }
    for folder in &launch.folders {
        field(b"add");
        field(folder.as_os_str().as_encoded_bytes());
    }
    for diff in &launch.diffs {
        field(b"diff");
        field(diff.left.as_os_str().as_encoded_bytes());
        field(diff.right.as_os_str().as_encoded_bytes());
    }
    for merge in &launch.merges {
        field(b"merge");
        for path in [&merge.ours, &merge.theirs, &merge.base, &merge.result] {
            field(path.as_os_str().as_encoded_bytes());
        }
    }
    if launch.wait {
        field(b"wait");
    }
    if launch.quit_for_update {
        field(b"quit");
    }
    out
}

/// 解码 [`encode`] 的结果；格式不对时返回 `None`。
fn decode(bytes: &[u8]) -> Option<Launch> {
    let token_line = |rest: &[u8]| -> Option<(String, usize)> {
        let end = rest.iter().position(|&b| b == b'\n')?;
        Some((std::str::from_utf8(&rest[..end]).ok()?.to_owned(), end + 1))
    };
    let mut tagged = [
        (HELLO_QUIT, true),
        (HELLO_WAIT, true),
        (HELLO_POS, true),
        (HELLO_DIFF, false),
    ]
    .into_iter();
    let (mut launch, token) = match tagged
        .find_map(|(hello, ranged)| Some((bytes.strip_prefix(hello.as_bytes())?, ranged)))
    {
        Some((rest, ranged)) => {
            let (token, start) = token_line(rest)?;
            (decode_items(&rest[start..], ranged)?, Some(token))
        }
        None => match bytes.strip_prefix(HELLO_TOKEN.as_bytes()) {
            Some(rest) => {
                let (token, start) = token_line(rest)?;
                let targets = decode_targets(&rest[start..])?;
                (Launch::with_targets(targets), Some(token))
            }
            None => {
                let targets = decode_targets(bytes.strip_prefix(HELLO.as_bytes())?)?;
                (Launch::with_targets(targets), None)
            }
        },
    };
    launch.token = token.filter(|token| valid_token(token));
    Some(launch)
}

impl Launch {
    /// 只打开 `targets` 的内容，没有要比较、合并的文件和令牌。
    fn with_targets(targets: Vec<Target>) -> Self {
        Self {
            targets,
            ..Self::default()
        }
    }
}

/// 解码第 1、2 版消息头之后的目标；格式不对时返回 `None`。
fn decode_targets(body: &[u8]) -> Option<Vec<Target>> {
    if body.is_empty() {
        return Some(Vec::new());
    }
    let body = body.strip_suffix(&[0])?;
    let fields: Vec<&[u8]> = body.split(|&b| b == 0).collect();
    if !fields.len().is_multiple_of(3) {
        return None;
    }
    (fields.chunks(3))
        .map(|item| target_from(item[0], item[1], item[2]))
        .collect()
}

/// 解码第 3、4 版消息头之后的各项：要打开的目标、要比较和合并的文件；格式不对时返回 `None`。
///
/// `ranged` 为真（第 4 版）时打开的一项是路径和位置（见 [`decode_pos`]），否则是路径、行号和
/// 列号（见 [`target_from`]）。
fn decode_items(body: &[u8], ranged: bool) -> Option<Launch> {
    let mut launch = Launch::default();
    if body.is_empty() {
        return Some(launch);
    }
    let mut fields = body.strip_suffix(&[0])?.split(|&b| b == 0);
    while let Some(kind) = fields.next() {
        match kind {
            b"open" if ranged => launch.targets.push(Target {
                path: path_from_bytes(fields.next()?)?,
                pos: decode_pos(fields.next()?)?,
            }),
            b"open" => {
                (launch.targets).push(target_from(fields.next()?, fields.next()?, fields.next()?)?)
            }
            b"add" => launch.folders.push(path_from_bytes(fields.next()?)?),
            b"diff" => launch.diffs.push(Diff {
                left: path_from_bytes(fields.next()?)?,
                right: path_from_bytes(fields.next()?)?,
            }),
            b"merge" => launch.merges.push(Merge {
                ours: path_from_bytes(fields.next()?)?,
                theirs: path_from_bytes(fields.next()?)?,
                base: path_from_bytes(fields.next()?)?,
                result: path_from_bytes(fields.next()?)?,
            }),
            b"wait" => launch.wait = true,
            b"quit" => launch.quit_for_update = true,
            _ => return None,
        }
    }
    Some(launch)
}

/// 由路径、0 起行号、0 起列号三个字段还原目标；行号、列号为空时未指定，不是数字时返回 `None`。
fn target_from(path: &[u8], line: &[u8], col: &[u8]) -> Option<Target> {
    let number = |field: &[u8]| -> Option<Option<usize>> {
        if field.is_empty() {
            return Some(None);
        }
        std::str::from_utf8(field).ok()?.parse().ok().map(Some)
    };
    let col = number(col)?.map(|col: usize| col.saturating_add(1));
    let pos = match number(line)? {
        Some(line) => Some(TargetPos::point(
            i64::try_from(line).ok()?.checked_add(1)?,
            col,
        )),
        None => None,
    };
    Some(Target {
        path: path_from_bytes(path)?,
        pos,
    })
}

/// 经 `send` 把 `launch` 交出，返回对方是否已收下。
///
/// `send` 发出一条消息并返回对方答复的一行，对方未答复即断开时为空字符串。未答复第 4 版消息的
/// 是较早的版本，去掉范围后重发；带令牌的第 2 版消息未得到答复时，对方是不支持第 2 版的较早版本，
/// 改发第 1 版消息；答复 `busy` 时不重发。第 3 版消息没有可退回的版本，未收下时由新进程自己打开。
fn deliver(launch: &Launch, send: impl Fn(&[u8]) -> std::io::Result<String>) -> bool {
    let reply = |launch: &Launch| send(&encode(launch));
    let mut current = launch.clone();
    if current.targets.iter().any(ranged) {
        match reply(&current) {
            Ok(line) if line == "ok\n" => return true,
            Ok(line) if line.is_empty() => current = without_ranges(&current),
            Ok(_) | Err(_) => return false,
        }
    }
    let token = current.token.as_deref().is_some_and(valid_token);
    match reply(&current) {
        Ok(line)
            if line.is_empty()
                && token
                && current.diffs.is_empty()
                && current.merges.is_empty()
                && current.folders.is_empty() =>
        {
            let untokened = Launch {
                token: None,
                ..current
            };
            reply(&untokened).is_ok_and(|line| line == "ok\n")
        }
        Ok(line) => line == "ok\n",
        Err(_) => false,
    }
}

/// 单实例监听端并发处理连接的工作线程数：足以应对批量连续启动，又保持固定开销。
#[cfg(any(unix, windows))]
const INSTANCE_WORKERS: usize = 4;

/// 工作线程池共享的待处理队列与关闭标志。
#[cfg(any(unix, windows))]
struct PoolQueue<S> {
    items: std::collections::VecDeque<S>,
    closed: bool,
}

/// 固定大小的工作线程池：监听线程只负责接收连接并入队，避免单个慢请求堵住后续转交。
#[cfg(any(unix, windows))]
struct StreamPool<S> {
    shared: std::sync::Arc<(std::sync::Mutex<PoolQueue<S>>, std::sync::Condvar)>,
}

#[cfg(any(unix, windows))]
impl<S: Send + 'static> StreamPool<S> {
    fn start(workers: usize, handle: impl Fn(S) + Send + Sync + 'static) -> Option<Self> {
        let pool = Self {
            shared: std::sync::Arc::new((
                std::sync::Mutex::new(PoolQueue {
                    items: std::collections::VecDeque::new(),
                    closed: false,
                }),
                std::sync::Condvar::new(),
            )),
        };
        let handle = std::sync::Arc::new(handle);
        for index in 0..workers {
            let shared = pool.shared.clone();
            let handle = handle.clone();
            std::thread::Builder::new()
                .name(format!("winc-instance-worker-{index}"))
                .spawn(move || {
                    loop {
                        let stream = {
                            let (lock, cv) = &*shared;
                            let Ok(mut state) = lock.lock() else {
                                break;
                            };
                            while state.items.is_empty() && !state.closed {
                                let Ok(guard) = cv.wait(state) else {
                                    return;
                                };
                                state = guard;
                            }
                            match state.items.pop_front() {
                                Some(stream) => stream,
                                None => break,
                            }
                        };
                        handle(stream);
                    }
                })
                .ok()?;
        }
        Some(pool)
    }

    fn push(&self, stream: S) {
        let (lock, cv) = &*self.shared;
        if let Ok(mut state) = lock.lock()
            && !state.closed
        {
            state.items.push_back(stream);
            cv.notify_one();
        }
    }
}

/// 将 `launch` 交给 `open` 并等待界面线程在 `timeout` 内答复，返回是否收下与答复接收端。
#[cfg(any(unix, windows))]
fn dispatch_launch<F: Fn(Launch, std::sync::mpsc::Sender<bool>)>(
    open: &std::sync::Mutex<F>,
    launch: Launch,
    timeout: std::time::Duration,
) -> Option<(bool, std::sync::mpsc::Receiver<bool>)> {
    let (answer, answered) = std::sync::mpsc::channel();
    {
        let open = open.lock().ok()?;
        open(launch, answer);
    }
    let accepted = answered.recv_timeout(timeout) == Ok(true);
    Some((accepted, answered))
}

#[cfg(any(unix, windows))]
impl<S> Drop for StreamPool<S> {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        if let Ok(mut state) = lock.lock() {
            state.closed = true;
            cv.notify_all();
        }
    }
}

/// 保持到要求等待的进程的连接 `stream`，直到界面线程丢弃答复通道（相关标签已全部关闭）。
#[cfg(any(unix, windows))]
fn hold<T: Send + 'static>(stream: T, answered: std::sync::mpsc::Receiver<bool>) {
    let _ = std::thread::Builder::new()
        .name("winc-wait".into())
        .spawn(move || {
            while answered.recv().is_ok() {}
            drop(stream);
        });
}

/// 把 [`encode`] 写出的路径字节还原成路径。
#[cfg(unix)]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    Some(PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
}

/// 把 [`encode`] 写出的路径字节还原成路径；不是 UTF-8 时返回 `None`。
#[cfg(not(unix))]
fn path_from_bytes(bytes: &[u8]) -> Option<PathBuf> {
    std::str::from_utf8(bytes).ok().map(PathBuf::from)
}

#[cfg(unix)]
mod imp {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::Sender;
    use std::time::Duration;

    use super::{Handoff, Launch, app_socket_path, decode, deliver, own_socket_path};

    /// 收到交来的目标之后等待界面线程答复的时长（毫秒）。
    ///
    /// 取值由界面线程的正常处理耗时决定，取自调参：界面线程阻塞（例如系统菜单处于打开状态）
    /// 超过该时长仍未答复时回 `busy`，由新进程自己打开目标。
    const ANSWER_TIMEOUT: Duration = Duration::from_millis(1500);
    /// 新进程等待对方回复的时长（秒）。
    ///
    /// 取值由 [`ANSWER_TIMEOUT`] 决定：比对方等待界面线程答复的时长更长，保证对方先给出答复。
    const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
    /// 单条消息可读取的最大字节数（字节），超过时按格式错误处理。
    ///
    /// 取值由系统对命令行参数总长的限制决定：macOS 为 1 MiB，Linux 默认为 2 MiB；参数中的相对
    /// 路径改写为绝对路径后长度会增加，因此留出余量。
    pub(super) const MESSAGE_LIMIT: u64 = 16 << 20;
    /// 把 `launch` 转交正在运行的 winc，返回转交的结果。
    ///
    /// 内容投递到 [`app_socket_path`] 对应的套接字，由对方决定切换到已打开该目录的窗口还是
    /// 新建窗口，没有要打开的内容时对方把当前窗口切换到前台。无法构造套接字路径时没有进程能在
    /// 那里等待，按 [`Handoff::Refused`] 处理。
    pub fn forward_to_app(launch: &Launch) -> Handoff {
        app_socket_path().map_or(Handoff::Refused, |path| forward_to(&path, launch))
    }

    /// 把 `launch` 转交 `path` 上的 winc，返回转交的结果。
    ///
    /// 连接失败时为 [`Handoff::Unreachable`]，连上后写入失败或对方没有回复 `ok` 时为
    /// [`Handoff::Refused`]。
    pub fn forward_to(path: &Path, launch: &Launch) -> Handoff {
        let reached = std::cell::Cell::new(false);
        let accepted = deliver(launch, |message| {
            let mut stream = UnixStream::connect(path)?;
            reached.set(true);
            stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
            stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
            stream.write_all(message)?;
            stream.shutdown(std::net::Shutdown::Write)?;
            let mut reply = String::new();
            let mut reader = BufReader::new(stream);
            reader.read_line(&mut reply)?;
            if launch.wait && reply == "ok\n" {
                // 对方在标签全部关闭后断开连接；退出时连接同样断开。
                reader.get_ref().set_read_timeout(None)?;
                let _ = std::io::copy(&mut reader, &mut std::io::sink());
            }
            Ok(reply)
        });
        Handoff::from(accepted, reached.get())
    }

    /// 在整个应用的套接字上等待其他 winc 交来的目标，丢弃时停止监听并删除套接字文件。
    pub struct Listener {
        path: PathBuf,
        stop: Arc<AtomicBool>,
    }

    impl Listener {
        /// 开始在整个应用的套接字上等待其他 winc 交来的目标，无法创建套接字时返回 `None`。
        ///
        /// 每收到一次，就在后台线程中以交来的内容和答复通道调用 `open`：界面线程收下时向通道
        /// 发送 `true`，发送成功才打开目标，发送失败说明新进程已不再等待并自行打开；不收时发送
        /// `false` 或关闭通道。
        ///
        /// 调用方必须已持有 [`AppLock`](super::AppLock)：此时同名的套接字文件只可能由异常退出的
        /// 进程留下，先移除再创建。无法创建时返回 `None`，其他 winc 仍然自行打开目标。
        pub fn bind_app(open: impl Fn(Launch, Sender<bool>) + Send + 'static) -> Option<Listener> {
            Self::bind_at(app_socket_path()?, open)
        }

        /// 在只属于本进程的套接字上等待，`open` 的约定同 [`Listener::bind_app`]。
        pub fn bind_own(open: impl Fn(Launch, Sender<bool>) + Send + 'static) -> Option<Listener> {
            Self::bind_at(own_socket_path()?, open)
        }

        /// 记下监听的地址，供本进程开出的终端使用。
        pub fn advertise(&self) {
            let _ = super::OWN.set(self.path.clone());
        }

        /// 在套接字 `path` 上等待交给整个应用的目标，`open` 的约定同 [`Listener::bind_app`]。
        ///
        /// 无法创建套接字时返回 `None`。
        pub(super) fn bind_at(
            path: PathBuf,
            open: impl Fn(Launch, Sender<bool>) + Send + 'static,
        ) -> Option<Listener> {
            let _ = std::fs::remove_file(&path);
            let listener = UnixListener::bind(&path).ok()?;
            // 权限设为 0600，只允许当前用户连接。
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let open = Arc::new(std::sync::Mutex::new(open));
            let pool = super::StreamPool::start(
                super::INSTANCE_WORKERS,
                move |mut stream: UnixStream| {
                    let _ = stream.set_read_timeout(Some(REPLY_TIMEOUT));
                    let mut bytes = Vec::new();
                    let read = (&mut stream)
                        .take(MESSAGE_LIMIT + 1)
                        .read_to_end(&mut bytes);
                    if read.is_err() || bytes.len() as u64 > MESSAGE_LIMIT {
                        return;
                    }
                    // 内容不是 winc 发出的或格式不正确时不答复。
                    let Some(launch) = decode(&bytes) else {
                        return;
                    };
                    let waits = launch.wait;
                    let Some((accepted, answered)) =
                        super::dispatch_launch(&open, launch, ANSWER_TIMEOUT)
                    else {
                        return;
                    };
                    let reply: &[u8] = if accepted { b"ok\n" } else { b"busy\n" };
                    let _ = stream.write_all(reply);
                    if accepted && waits {
                        super::hold(stream, answered);
                    }
                },
            )?;
            std::thread::Builder::new()
                .name("winc-instance".into())
                .spawn(move || {
                    for stream in listener.incoming() {
                        if stopped.load(Ordering::Relaxed) {
                            break;
                        }
                        if let Ok(stream) = stream {
                            pool.push(stream);
                        }
                    }
                })
                .ok()?;
            Some(Listener { path, stop })
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // 监听线程阻塞在 `accept` 上，需要先连接一次使其返回，线程读到停止标志后退出，
            // 之后才能移除套接字文件；先移除文件会使该连接失败，监听线程无法退出。
            self.stop.store(true, Ordering::Relaxed);
            let _ = UnixStream::connect(&self.path);
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// 返回整个应用的命名管道名，格式为 `\\.\pipe\forge-<用户名>-app`。
///
/// 便携版的管道名中另有便携数据目录的散列（见 [`path_tag`]）：便携版与安装版、不同位置的便携版
/// 各自是独立的应用，不互相转交目标。
#[cfg(windows)]
pub fn app_pipe_name() -> PathBuf {
    pipe_name("app")
}

/// 返回以 `role` 结尾的命名管道名。
#[cfg(windows)]
fn pipe_name(role: &str) -> PathBuf {
    let user = std::env::var("USERNAME").unwrap_or_default();
    // 测试使用另一套名字，避免把目标交给本机正在运行的 winc 并使其切换到前台。
    let prefix = if cfg!(test) { "forge-test" } else { "forge" };
    let tag = (winc_config::files::portable_dir())
        .map(|dir| format!("-{:016x}", crate::windows::path_tag(&dir)))
        .unwrap_or_default();
    PathBuf::from(format!(r"\\.\pipe\{prefix}-{user}{tag}-{role}"))
}

#[cfg(windows)]
#[allow(unsafe_code)] // 建命名管道、等连接（`CreateNamedPipeW`、`ConnectNamedPipe`）
mod imp {
    use std::fs::File;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::IO::CancelIoEx;
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId,
        GetNamedPipeServerProcessId, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    use super::{Handoff, Launch, app_pipe_name, decode, deliver};

    /// 收到交来的目标之后等待界面线程答复的时长（毫秒）。
    ///
    /// 取值由界面线程的正常处理耗时决定，取自调参：界面线程阻塞超过该时长仍未答复时回
    /// `busy`，由新进程自己打开目标。
    const ANSWER_TIMEOUT: Duration = Duration::from_millis(1500);
    /// 管道上一次读写（发出目标并等回复、读入一条消息）最长的时间（秒）。
    ///
    /// 取值由 [`ANSWER_TIMEOUT`] 决定：比对方等待界面线程答复的时长更长，保证对方先给出答复。
    const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
    /// 读写超时之后再次取消的间隔（毫秒）：取消只对正在进行的那一次读写有效。
    const CANCEL_AGAIN: Duration = Duration::from_millis(50);
    /// 单条消息可读取的最大字节数（字节），超过时按格式错误处理。
    ///
    /// 取值由系统对命令行参数总长的限制决定：macOS 为 1 MiB，Linux 默认为 2 MiB；参数中的
    /// 相对路径改写为绝对路径后长度会增加，因此留出余量。
    pub(super) const MESSAGE_LIMIT: u64 = 16 << 20;

    /// 执行 `io`（在 `pipe` 上的读写），超过 [`REPLY_TIMEOUT`] 仍未完成时取消其中正在进行的
    /// 读写，使它以错误返回。
    ///
    /// 管道的读写没有超时：对方连上后什么也不发，或迟迟不回复时，等待的一方会一直停住。
    fn within<T>(pipe: &File, io: impl FnOnce() -> T) -> T {
        // 句柄以整数交给看守线程：它在 `pipe` 被丢弃之前结束（下面等它）。
        let handle = pipe.as_raw_handle() as usize;
        let (done, finished) = channel::<()>();
        let watchdog = std::thread::spawn(move || {
            let mut limit = REPLY_TIMEOUT;
            while finished.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                // SAFETY: `io` 尚未结束（通道还开着），句柄仍然有效；没有正在进行的读写时
                // 调用失败，没有其他效果。
                unsafe { CancelIoEx(handle as HANDLE, std::ptr::null()) };
                limit = CANCEL_AGAIN;
            }
        });
        let result = io();
        drop(done);
        let _ = watchdog.join();
        result
    }

    /// 返回进程 `process` 的用户（令牌中的 `TOKEN_USER`，其中的指针指向缓冲区自身）。
    fn user_of(process: HANDLE) -> Option<Vec<u64>> {
        let mut token = std::ptr::null_mut();
        // SAFETY: `process` 是调用方给出的有效进程句柄，`token` 是可写的栈变量。
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return None;
        }
        // `TOKEN_USER` 加上最长的 SID（68 字节）不超过 128 字节；用 `u64` 保证对齐。
        let mut buffer = vec![0u64; 16];
        let (mut needed, size) = (0, (buffer.len() * 8) as u32);
        // SAFETY: `token` 是刚打开的令牌句柄；缓冲区可写、长度如实给出；用完后关闭句柄。
        let ok = unsafe {
            let ok = GetTokenInformation(
                token,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                size,
                &mut needed,
            );
            CloseHandle(token);
            ok
        };
        (ok != 0).then_some(buffer)
    }

    /// 进程 `pid` 是否与本进程属于同一个用户；查不到时按不是处理。
    ///
    /// 管道的名字全机可见：别的用户可以抢先建一个同名的管道等着收目标，也可以连上来。
    fn same_user(pid: u32) -> bool {
        // SAFETY: 只请求查询权限；失败时返回空句柄。
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return false;
        }
        let theirs = user_of(process);
        // SAFETY: `process` 是上面打开的句柄，只关闭一次。
        unsafe { CloseHandle(process) };
        // SAFETY: `GetCurrentProcess` 返回的伪句柄总是有效，不需要关闭。
        let ours = user_of(unsafe { GetCurrentProcess() });
        let (Some(theirs), Some(ours)) = (theirs, ours) else {
            return false;
        };
        let sid = |user: &[u64]| {
            // SAFETY: 缓冲区由 `GetTokenInformation` 填好，开头是一个 `TOKEN_USER`，对齐足够。
            unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        };
        // SAFETY: 两个 SID 都指向各自仍然存活的缓冲区，由系统填写，格式有效。
        unsafe { EqualSid(sid(&theirs), sid(&ours)) != 0 }
    }

    /// 管道 `pipe` 另一端的进程编号：`server` 为真时取服务的一方，否则取连上来的一方。
    fn peer(pipe: &File, server: bool) -> Option<u32> {
        let (mut pid, handle) = (0, pipe.as_raw_handle() as HANDLE);
        // SAFETY: 句柄来自仍然存活的 `pipe`，`pid` 是可写的栈变量；调用失败时返回 0。
        let ok = unsafe {
            match server {
                true => GetNamedPipeServerProcessId(handle, &mut pid),
                false => GetNamedPipeClientProcessId(handle, &mut pid),
            }
        };
        (ok != 0).then_some(pid)
    }

    /// 把 `launch` 转交正在运行的 winc，返回转交的结果。
    ///
    /// 内容投递到 [`app_pipe_name`] 对应的命名管道。
    pub fn forward_to_app(launch: &Launch) -> Handoff {
        forward_to(&app_pipe_name(), launch)
    }

    /// 把 `launch` 转交 `pipe` 上的 winc，返回转交的结果。
    ///
    /// 打不开管道（还没有进程创建它，或者它的实例都已被其他连接占用）时为
    /// [`Handoff::Unreachable`]。无权打开管道、对方不是本用户的进程、写入失败、超过
    /// [`REPLY_TIMEOUT`] 或对方没有回复 `ok` 时为 [`Handoff::Refused`]。
    pub fn forward_to(pipe: &Path, launch: &Launch) -> Handoff {
        let reached = std::cell::Cell::new(false);
        let accepted = deliver(launch, |message| {
            let opened = File::options().read(true).write(true).open(pipe);
            // 以管理员身份运行的 winc 创建的管道不允许普通进程打开，再试也不会成功。
            reached.set(match &opened {
                Ok(_) => true,
                Err(error) => error.kind() == std::io::ErrorKind::PermissionDenied,
            });
            let stream = opened?;
            // 目标和激活令牌只交给本用户的进程；系统只允许拥有前台权限的进程切换前台窗口，
            // 由用户启动的新进程有，正在运行的没有：转让给它，否则它的窗口留在后台。
            let server = peer(&stream, true).filter(|pid| same_user(*pid));
            let Some(server) = server else {
                return Err(std::io::ErrorKind::PermissionDenied.into());
            };
            crate::windows::allow_foreground(server);
            let reply = within(&stream, || {
                (&stream).write_all(&(message.len() as u64).to_le_bytes())?;
                (&stream).write_all(message)?;
                let mut reply = String::new();
                BufReader::new(&stream).read_line(&mut reply)?;
                Ok::<_, std::io::Error>(reply)
            })?;
            if launch.wait && reply == "ok\n" {
                // 对方在标签全部关闭后断开连接；退出时连接同样断开。
                let _ = std::io::copy(&mut &stream, &mut std::io::sink());
            }
            Ok(reply)
        });
        Handoff::from(accepted, reached.get())
    }

    /// 创建一个等待连接的管道实例；`first` 为真时要求它是该名字的第一个实例。
    ///
    /// 其他进程先创建了同名的管道时返回 `None`，目标不会被交给该管道。
    pub(crate) fn create(name: &[u16], first: bool) -> Option<File> {
        let flags = PIPE_ACCESS_DUPLEX
            | if first {
                FILE_FLAG_FIRST_PIPE_INSTANCE
            } else {
                0
            };
        let mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
        // SAFETY: `name` 是以 NUL 结尾的 UTF-16 字符串；安全属性指针为空，使用默认安全描述符，
        // 只有当前用户和管理员能创建同名的管道实例。
        let handle = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                flags,
                mode,
                PIPE_UNLIMITED_INSTANCES,
                4096,
                4096,
                0,
                std::ptr::null(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        // SAFETY: `handle` 是 `CreateNamedPipeW` 刚返回的有效句柄，所有权交给 `File`，
        // 在 `File` 被丢弃时关闭。
        Some(unsafe { File::from_raw_handle(handle) })
    }

    /// 是否已有客户端连上管道 `pipe`；调用之前已连上的也算已连接。
    pub(crate) fn connect(pipe: &File) -> bool {
        use std::os::windows::io::AsRawHandle;
        // SAFETY: 句柄有效且归 `pipe` 所有；不使用重叠 I/O，调用阻塞到有客户端连上为止。
        let ok = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) };
        // SAFETY: 紧接上一个调用读取其错误码，线程错误码在该调用返回后立即可读。
        ok != 0 || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED
    }

    /// 在整个应用的命名管道上等待其他 winc 交来的目标，丢弃时停止监听。
    pub struct Listener {
        pipe: PathBuf,
        stop: Arc<AtomicBool>,
    }

    impl Listener {
        /// 开始在整个应用的命名管道上等待其他 winc 交来的目标，无法创建管道时返回 `None`。
        ///
        /// 每收到一次，就在后台线程中以交来的内容和答复通道调用 `open`：界面线程收下时向通道
        /// 发送 `true`，不收时发送 `false` 或直接丢弃通道。无法创建管道时返回 `None`，其他 winc
        /// 仍然自行打开目标。
        pub fn bind_app(open: impl Fn(Launch, Sender<bool>) + Send + 'static) -> Option<Listener> {
            Self::bind_at(app_pipe_name(), open)
        }

        /// 在只属于本进程的命名管道上等待，`open` 的约定同 [`Listener::bind_app`]。
        pub fn bind_own(open: impl Fn(Launch, Sender<bool>) + Send + 'static) -> Option<Listener> {
            Self::bind_at(super::pipe_name(&std::process::id().to_string()), open)
        }

        /// 记下监听的地址，供本进程开出的终端使用。
        pub fn advertise(&self) {
            let _ = super::OWN.set(self.pipe.clone());
        }

        /// 在命名管道 `pipe` 上等待交给整个应用的目标，`open` 的约定同 [`Listener::bind_app`]。
        ///
        /// 无法创建管道时返回 `None`。
        pub(super) fn bind_at(
            pipe: PathBuf,
            open: impl Fn(Launch, Sender<bool>) + Send + 'static,
        ) -> Option<Listener> {
            let name: Vec<u16> = pipe.as_os_str().encode_wide().chain([0]).collect();
            let mut next = create(&name, true)?;
            let stop = Arc::new(AtomicBool::new(false));
            let stopped = stop.clone();
            let open = Arc::new(std::sync::Mutex::new(open));
            let pool = super::StreamPool::start(super::INSTANCE_WORKERS, move |stream: File| {
                // 只收本用户的进程交来的；对方连上后迟迟不发时放弃这一个，不耽误后面的。
                if !peer(&stream, false).is_some_and(same_user) {
                    return;
                }
                let Some(launch) = within(&stream, || read_message(&mut &stream)) else {
                    return;
                };
                let waits = launch.wait;
                let Some((accepted, answered)) =
                    super::dispatch_launch(&open, launch, ANSWER_TIMEOUT)
                else {
                    return;
                };
                let reply: &[u8] = if accepted { b"ok\n" } else { b"busy\n" };
                within(&stream, || {
                    let _ = (&stream).write_all(reply);
                    let _ = (&stream).flush();
                });
                if accepted && waits {
                    super::hold(stream, answered);
                }
            })?;
            std::thread::Builder::new()
                .name("winc-instance".into())
                .spawn(move || {
                    loop {
                        let connected = connect(&next);
                        if stopped.load(Ordering::Relaxed) {
                            break;
                        }
                        // 先创建下一个实例再处理当前连接：处理期间到达的连接也有实例可连。
                        let Some(waiting) = create(&name, false) else {
                            break;
                        };
                        let stream = std::mem::replace(&mut next, waiting);
                        if connected {
                            pool.push(stream);
                        }
                    }
                })
                .ok()?;
            Some(Listener { pipe, stop })
        }
    }

    /// 读取一条带长度前缀的消息并解码，读取失败或格式错误时返回 `None`。
    ///
    /// 长度超过 [`MESSAGE_LIMIT`] 或数据不足时同样返回 `None`。
    pub(super) fn read_message(stream: &mut impl Read) -> Option<Launch> {
        let mut length = [0; 8];
        stream.read_exact(&mut length).ok()?;
        let length = u64::from_le_bytes(length);
        if length > MESSAGE_LIMIT {
            return None;
        }
        let mut bytes = vec![0; length as usize];
        stream.read_exact(&mut bytes).ok()?;
        decode(&bytes)
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            // 监听线程阻塞在 `ConnectNamedPipe` 上，需要先连接一次使其返回，线程读到停止
            // 标志后退出。
            self.stop.store(true, Ordering::Relaxed);
            let _ = File::options().read(true).write(true).open(&self.pipe);
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use super::{Handoff, Launch};

    /// 把 `launch` 转交正在运行的 winc，返回转交的结果。
    ///
    /// 不支持的平台上没有可连接的位置，始终返回 [`Handoff::Refused`]，由新进程自行打开目标。
    pub fn forward_to_app(_launch: &Launch) -> Handoff {
        Handoff::Refused
    }

    /// 不支持的平台上始终返回 [`Handoff::Refused`]。
    pub fn forward_to(_path: &std::path::Path, _launch: &Launch) -> Handoff {
        Handoff::Refused
    }

    /// 不支持的平台上的空实现，不会等待目标。
    pub struct Listener;

    impl Listener {
        /// 开始等待目标，不支持的平台上始终返回 `None`。
        pub fn bind_app(
            _open: impl Fn(Launch, std::sync::mpsc::Sender<bool>) + Send + 'static,
        ) -> Option<Listener> {
            None
        }

        /// 开始在本进程自己的地址上等待，不支持的平台上始终返回 `None`。
        pub fn bind_own(
            _open: impl Fn(Launch, std::sync::mpsc::Sender<bool>) + Send + 'static,
        ) -> Option<Listener> {
            None
        }

        /// 不支持的平台上没有可记下的地址。
        pub fn advertise(&self) {}
    }
}

pub use imp::{Listener, forward_to, forward_to_app};
#[cfg(windows)]
pub(crate) use imp::{connect as connect_pipe, create as create_pipe};

/// 「整个应用」这一角色的持有凭据。
///
/// 每个用户同时只有一个进程能获取（文件锁，进程退出时由系统释放）；持有该凭据的进程在本地
/// 套接字（Windows 上为命名管道）上等待，其他 winc 把要打开的目录和文件交给该进程。
/// 几个 winc 几乎同时启动时，未获取到凭据的进程等持有者开始等待后把目标交给它（见 [`claim`]）。
pub struct AppLock {
    _file: std::fs::File,
}

impl AppLock {
    /// 获取锁，失败时返回 `None`。
    ///
    /// 锁已被另一个 winc 持有时，或无法创建锁文件时返回 `None`。
    pub fn acquire() -> Option<AppLock> {
        let file = lock_file()?;
        file.try_lock().ok()?;
        Some(AppLock { _file: file })
    }
}

/// 打开（必要时创建）整个应用的锁文件，不加锁。无法打开时返回 `None`。
fn lock_file() -> Option<std::fs::File> {
    let path = private_file("app", "lock")?;
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .ok()
}

/// [`claim`] 两次尝试之间的间隔（毫秒）。
///
/// 取值由连接失败的开销决定：没有进程等待时连接立即失败，间隔短也只占用很少的处理器时间，
/// 持有者开始等待后其余进程很快就能交出目标。
const CLAIM_RETRY: std::time::Duration = std::time::Duration::from_millis(20);

/// [`claim`] 等持有 [`AppLock`] 的进程开始等待的最长时间（秒）。
///
/// 取值由持有者从获取凭据到开始等待的耗时决定：这段时间包括读入文件、加载字体和建立事件循环，
/// 正常远短于该值。持有者长时间停在启动阶段时，超过该值后本进程自己打开目标，仍能出现窗口。
const CLAIM_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// [`claim`] 的结果。
pub enum Claim {
    /// 目标已交给另一个 winc，本进程应当退出。
    Forwarded,
    /// 本进程自己打开窗口。拿到 [`AppLock`] 时带着它，由本进程等待之后启动的 winc。
    Own(Option<AppLock>),
}

/// 第一次转交没有连上任何 winc（[`Handoff::Unreachable`]）之后，争当整个应用。
///
/// 文件管理器一次打开多个文件时为每个文件各启动一个进程。拿到 [`AppLock`] 的进程成为整个应用，
/// 其余进程每隔 [`CLAIM_RETRY`] 经 `handoff` 再交一次：对方收下即退出，对方拒绝、超过
/// [`CLAIM_TIMEOUT`] 或无法使用锁文件时自己打开；持有者退出后由本进程拿到凭据。
pub fn claim(handoff: impl Fn() -> Handoff) -> Claim {
    let Some(file) = lock_file() else {
        return Claim::Own(None);
    };
    let deadline = std::time::Instant::now() + CLAIM_TIMEOUT;
    loop {
        match file.try_lock() {
            Ok(()) => return Claim::Own(Some(AppLock { _file: file })),
            Err(std::fs::TryLockError::WouldBlock) => {}
            Err(std::fs::TryLockError::Error(_)) => return Claim::Own(None),
        }
        match handoff() {
            Handoff::Accepted => return Claim::Forwarded,
            Handoff::Refused => return Claim::Own(None),
            Handoff::Unreachable if std::time::Instant::now() >= deadline => {
                return Claim::Own(None);
            }
            Handoff::Unreachable => std::thread::sleep(CLAIM_RETRY),
        }
    }
}

/// 返回 `path` 的绝对路径，写法见 [`winc_editor::given_path`]：经过符号链接时保留链接。
///
/// 交给另一个进程前需要先解析相对路径。相对路径相对于 shell 的当前目录（见 `shell_cwd`），
/// 即用户在 shell 中看到的路径；对方判断是否为同一个目录时按真实路径比较。
pub fn absolute(path: &Path) -> PathBuf {
    if winc_backend::is_remote(path) || path.is_absolute() {
        return winc_editor::given_path(path);
    }
    winc_editor::given_path(&shell_cwd().join(path))
}

/// 返回 shell 的当前目录，见 [`pick_cwd`]。
fn shell_cwd() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_default();
    pick_cwd(std::env::var_os("PWD").map(PathBuf::from), cwd)
}

/// 在 shell 记下的当前目录 `pwd`（环境变量 `PWD`）和进程的当前目录 `cwd`（真实路径）中选一个：
/// `pwd` 是绝对路径且与 `cwd` 是同一个目录时用它，保留 shell 进入时经过的符号链接。
fn pick_cwd(pwd: Option<PathBuf>, cwd: PathBuf) -> PathBuf {
    let pwd = pwd.filter(|pwd| pwd.is_absolute() && winc_editor::same_folder(pwd, &cwd));
    pwd.unwrap_or(cwd)
}

#[cfg(test)]
mod tests;
