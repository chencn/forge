//! 命令行参数的解析与用法说明，入口是 [`parse`] 与 [`usage`]。
//!
//! 不带参数时恢复上次的现场；给出目录或文件时打开它们，多个文件以第一个文件所在的目录作为项目。
//! 命令行上的 `文件:行[:列]` 跳到指定位置，行号和列号从 1 起。文件之后紧跟的至多两个正整数参数
//! （`文件 行 列`，`launch-editor` 对未知编辑器的调用方式）同样是该文件的行号和列号，但本机
//! 存在同名文件或目录时仍按文件打开。`ssh://主机/路径` 打开远端主机上
//! 的目录和文件（见 [`remote_open`]）。`-w`、`--wait` 在给出的文件的标签
//! 全部关闭后退出，供 `git` 等程序作为编辑器调用；`-d`、`--diff` 并排比较两个文件；`-` 读取标准
//! 输入；`-n`、`--new-instance` 不转交正在运行的 winc，由当前进程新建实例；`-a`、`--add` 把
//! 本机目录加到当前窗口的项目中。插件编写工具的子命令 `winc plugin` 见 [`plugin`]。

use std::ffi::OsString;
use std::iter::Peekable;
use std::path::PathBuf;

use winc_editor::goto::{self, TargetPos};
use winc_i18n::t;

pub mod plugin;

/// 命令行上要打开的一项目录或文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// 目录或文件的路径。
    pub path: PathBuf,
    /// `文件:行[:列]` 等写法中的位置，打开后选中该处；未指定时为 `None`。
    pub pos: Option<TargetPos>,
}

impl Target {
    /// 创建不带位置的目标。
    pub fn path(path: PathBuf) -> Self {
        Self { path, pos: None }
    }
}

/// 命令行上要比较的两个文件（`-d`、`--diff`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    /// 左侧的文件（原来的版本）。
    pub left: PathBuf,
    /// 右侧的文件（修改后的版本）。
    pub right: PathBuf,
}

/// 命令行上要三路合并的文件（`-m`、`--merge`）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// 当前一侧的版本。
    pub ours: PathBuf,
    /// 对方的版本。
    pub theirs: PathBuf,
    /// 两侧共同的祖先。
    pub base: PathBuf,
    /// 写入合并结果的文件，可以还不存在；它同时列在 [`Args::targets`] 中，按普通文件打开。
    pub result: PathBuf,
}

/// 解析后的命令行参数。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// 要打开的目录和文件，顺序与命令行一致。
    pub targets: Vec<Target>,
    /// `-a`、`--add`：把 `targets` 中的本机目录加到当前窗口的项目中。
    pub add: bool,
    /// 要比较的文件，每对各开一个差异标签，顺序与命令行一致。
    pub diffs: Vec<Diff>,
    /// 要三路合并的文件，结果文件各开一个标签，在其中解决冲突。
    pub merges: Vec<Merge>,
    /// `-w`、`--wait`：所有给出的文件的标签关闭后才退出。
    pub wait: bool,
    /// 是否读取标准输入（`-`）。
    pub stdin: bool,
    /// 是否只显示用法（`-h`、`--help`）。
    pub help: bool,
    /// 是否只显示版本号（`-v`、`--version`）。
    pub version: bool,
    /// `-n`、`--new-instance`：不交给正在运行的 winc，由当前进程新建实例；也不接收之后启动的
    /// winc 交来的目录和文件。
    pub new_instance: bool,
    /// 由命令行启动脚本（`bin/forge`、`bin/forge.cmd`）启动：窗口进程需要转到后台，命令才能立即返回
    /// （见 [`crate::shell_command::detach`]）。
    pub launcher: bool,
    /// 安装器要求正在运行的窗口退出以便替换程序文件：交给已运行实例后本进程立即退出，
    /// 没有已运行实例时也直接退出，不打开窗口。
    pub quit_for_update: bool,
    /// 已由 [`crate::shell_command::detach`] 转到后台，不再转移。
    pub detached: bool,
}

impl Args {
    /// 是否为一次性的临时打开（`--wait` 或读取标准输入）。
    ///
    /// 临时打开不恢复上次的现场，也不修改已保存的现场。
    pub fn one_off(&self) -> bool {
        self.wait || self.stdin
    }
}

/// 解析命令行参数（不含程序名）。
///
/// `-h`、`--help`、`-v`、`--version` 立即返回，不检查其后的参数。
///
/// # Errors
///
/// 出现无法识别的选项、`--diff` 之后不足两个文件，或使用 `--wait` 但没有给出文件、也没有读取
/// 标准输入时，返回面向用户的错误说明（含用法）。
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut parsed = Args::default();
    let mut options = true;
    let mut distro = None;
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        if options {
            match arg.to_str() {
                Some("--") => {
                    options = false;
                    continue;
                }
                Some("-a" | "--add") => {
                    parsed.add = true;
                    continue;
                }
                Some("-w" | "--wait") => {
                    parsed.wait = true;
                    continue;
                }
                // 其后的两个参数是要比较的文件：不拆出行号，以 `-` 开头也不当作选项。
                Some("-d" | "--diff") => {
                    let (Some(left), Some(right)) = (args.next(), args.next()) else {
                        let message = t!("cmd-cli-diff-needs-files");
                        return Err(format!("{message}\n\n{}", usage()));
                    };
                    let (left, right) = (PathBuf::from(left), PathBuf::from(right));
                    parsed.diffs.push(Diff { left, right });
                    continue;
                }
                // 其后的四个参数依次是当前、对方、共同祖先和结果（`git mergetool` 的
                // `$LOCAL $REMOTE $BASE $MERGED`），同样不拆出行号。
                Some("-m" | "--merge") => {
                    let paths: Vec<PathBuf> = args.by_ref().take(4).map(PathBuf::from).collect();
                    let Ok([ours, theirs, base, result]) = <[PathBuf; 4]>::try_from(paths) else {
                        let message = t!("cmd-cli-merge-needs-files");
                        return Err(format!("{message}\n\n{}", usage()));
                    };
                    parsed.targets.push(Target::path(result.clone()));
                    (parsed.merges).push(Merge {
                        ours,
                        theirs,
                        base,
                        result,
                    });
                    continue;
                }
                Some("-n" | "--new-instance") => {
                    parsed.new_instance = true;
                    continue;
                }
                // 一些工具按 `-g 文件:行[:列]` 调用编辑器；位置本来就写在参数里，标记无需处理。
                Some("-g" | "--goto") => continue,
                // 安装器调用的内部标记，不列入用法说明。
                Some("--quit-for-update") => {
                    parsed.quit_for_update = true;
                    continue;
                }
                // 启动脚本传入的标记，不列入用法说明。
                Some(LAUNCHER_FLAG) => {
                    parsed.launcher = true;
                    continue;
                }
                // 转到后台时传入的标记，不列入用法说明。
                Some(DETACHED_FLAG) => {
                    parsed.detached = true;
                    continue;
                }
                // WSL 中的启动脚本传入发行版名称，不列入用法说明。
                Some("--wsl") => {
                    let Some(name) = args.next() else {
                        let message = t!("cmd-cli-wsl-needs-name");
                        return Err(format!("{message}\n\n{}", usage()));
                    };
                    distro = Some(name.to_string_lossy().into_owned());
                    continue;
                }
                Some("-") => {
                    parsed.stdin = true;
                    continue;
                }
                Some("-h" | "--help") => {
                    parsed.help = true;
                    return Ok(parsed);
                }
                Some("-v" | "--version") => {
                    parsed.version = true;
                    return Ok(parsed);
                }
                Some(flag) if flag.starts_with('-') => {
                    let message = t!("cmd-cli-unknown-option", flag = flag);
                    return Err(format!("{message}\n\n{}", usage()));
                }
                _ => {}
            }
        }
        // 系统打开 `forge://` 链接时把整个链接作为参数传进来（Windows、Linux）。
        let text = arg.to_string_lossy();
        let scheme = text.split_once("://").map(|(scheme, _)| scheme);
        if scheme.is_some_and(|s| s.eq_ignore_ascii_case(LINK_SCHEME)) {
            let Some(target) = link(&text) else {
                return Err(t!("cmd-cli-bad-link", link = text.as_ref()).to_owned());
            };
            parsed.targets.push(target);
            continue;
        }
        if scheme.is_some_and(|s| s.eq_ignore_ascii_case(SSH_SCHEME)) {
            let Some(target) = ssh(&text) else {
                return Err(t!("cmd-cli-bad-ssh", link = text.as_ref()).to_owned());
            };
            parsed.targets.push(target);
            continue;
        }
        let numeric = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        let mut target = target(arg);
        if options && !numeric && target.pos.is_none() {
            target.pos = following_position(&target.path, &mut args);
        }
        parsed.targets.push(target);
    }
    if let Some(distro) = &distro {
        let local = parsed.targets.iter_mut();
        for target in local.filter(|t| !winc_backend::is_remote(&t.path)) {
            let path = std::mem::take(&mut target.path);
            target.path = winc_editor::wsl::from_distro(distro, path);
        }
        let diffs = (parsed.diffs.iter_mut()).flat_map(|d| [&mut d.left, &mut d.right]);
        let merges = (parsed.merges.iter_mut())
            .flat_map(|m| [&mut m.ours, &mut m.theirs, &mut m.base, &mut m.result]);
        for path in diffs.chain(merges) {
            *path = winc_editor::wsl::from_distro(distro, std::mem::take(path));
        }
    }
    if parsed.add {
        if parsed.one_off() || !parsed.diffs.is_empty() || !parsed.merges.is_empty() {
            return Err(t!("cmd-cli-add-conflicting-option").to_owned());
        }
        if parsed.targets.is_empty() {
            return Err(format!("{}\n\n{}", t!("cmd-cli-add-needs-folder"), usage()));
        }
    }
    check_remote(&parsed)?;
    let waits_for = !parsed.targets.is_empty() || !parsed.diffs.is_empty();
    if parsed.wait && !waits_for && !parsed.stdin {
        return Err(format!("{}\n\n{}", t!("cmd-cli-wait-needs-file"), usage()));
    }
    Ok(parsed)
}

/// 命令行启动脚本传给程序的标记，见 [`Args::launcher`]。
pub const LAUNCHER_FLAG: &str = "--launcher";

/// 转到后台的窗口进程收到的标记，见 [`Args::detached`]。
pub const DETACHED_FLAG: &str = "--detached";

/// 返回去掉启动脚本标记后的参数（`--` 之后的同名参数是文件名，保留）。
///
/// 窗口进程转到后台时使用：新进程收到这些参数，不会再次转移。
#[cfg_attr(not(windows), allow(dead_code))]
pub fn without_launcher_flag(args: impl IntoIterator<Item = OsString>) -> Vec<OsString> {
    let mut options = true;
    args.into_iter()
        .filter(|arg| {
            if arg == "--" {
                options = false;
            }
            !(options && arg == LAUNCHER_FLAG)
        })
        .collect()
}

/// 检查 `--diff` 要比较的文件和 `--merge` 要合并的三个版本都是本机上存在的文件；合并的结果
/// 文件可以还不存在。
///
/// # Errors
///
/// 比较或合并的路径不是文件，或 `--add` 的路径不是本机目录时，返回面向用户的说明。
pub fn check_inputs(args: &Args) -> Result<(), String> {
    if args.add
        && let Some(target) = args.targets.iter().find(|target| {
            target.pos.is_some()
                || winc_backend::is_remote(&target.path)
                || !winc_backend::fs::is_dir(&target.path)
        })
    {
        let path = target.path.display().to_string();
        return Err(t!("cmd-cli-add-not-folder", path = path).to_owned());
    }
    let missing = |path: &&PathBuf| !winc_backend::fs::metadata(path).is_ok_and(|m| m.is_file());
    let diffs = args.diffs.iter().flat_map(|d| [&d.left, &d.right]);
    if let Some(path) = diffs.into_iter().find(missing) {
        let path = path.display().to_string();
        return Err(t!("cmd-cli-diff-not-file", path = path).to_owned());
    }
    let merges = args
        .merges
        .iter()
        .flat_map(|m| [&m.ours, &m.theirs, &m.base]);
    if let Some(path) = merges.into_iter().find(missing) {
        let path = path.display().to_string();
        return Err(t!("cmd-cli-merge-not-file", path = path).to_owned());
    }
    Ok(())
}

/// 返回命令行用法说明。
pub fn usage() -> String {
    t!("cmd-cli-usage").to_owned()
}

/// 路径 `path` 是否以分隔符结尾（`新目录/`）：这样写的是目录，不存在时不新建同名的文件。
pub(crate) fn names_folder(path: &std::path::Path) -> bool {
    let text = path.as_os_str().to_string_lossy();
    text.ends_with('/') || (cfg!(windows) && text.ends_with('\\'))
}

/// 打开文件或目录的链接的前缀，链接为 `forge://file/<绝对路径>[:行[:列]]`。
pub const LINK_SCHEME: &str = "forge";

/// 把 `forge://file/<绝对路径>[:位置]` 链接解析为要打开的 [`Target`]，位置的写法见 [`goto`]。
///
/// 路径按百分号编码解码；查询（`?`）忽略，路径末尾没有位置时片段可以是行号锚点（`#L10-L20`）。
/// Windows 路径写作 `forge://file/C:/目录/文件`。不是这种链接、路径不是绝对路径、是网络路径或
/// 远端主机的虚拟路径，或解码后不是 UTF-8 时返回 `None`。
pub fn link(url: &str) -> Option<Target> {
    let (scheme, rest) = url.split_once("://")?;
    let rest = rest.strip_prefix("file")?;
    if !scheme.eq_ignore_ascii_case(LINK_SCHEME) || !rest.starts_with('/') {
        return None;
    }
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let path = percent_decode(&rest[..rest.find('?').unwrap_or(rest.len())])?;
    // `/C:/…` 是 Windows 盘符路径，去掉开头的斜杠。
    let path = match path.as_bytes() {
        [b'/', drive, b':', ..] if drive.is_ascii_alphabetic() => path[1..].to_owned(),
        _ => path,
    };
    // 链接可以来自网页：不接受以两个分隔符开头的网络路径和设备路径（`//主机/共享`、
    // `\\?\…`），在 Windows 上查看它们是否存在就会向那台主机发起连接和身份验证。
    if winc_backend::names_host(&path) {
        return None;
    }
    let mut target = target(OsString::from(path));
    target.pos = target.pos.or_else(|| goto::parse_anchor(fragment));
    // 虚拟路径指定连接的主机，网页同样不能指定。打开时会消去 `..`，按消去之后的路径判断。
    if winc_backend::is_remote(&winc_editor::given_path(&target.path)) {
        return None;
    }
    target.path.is_absolute().then_some(target)
}

/// 解码百分号编码（`%20` 为空格）；编码不完整或结果不是 UTF-8 时返回 `None`。
fn percent_decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    String::from_utf8(bytes).ok()
}

/// 远端主机上的目录和文件的参数前缀，参数为 `ssh://[用户@]主机[:端口]/绝对路径[:行[:列]]`。
pub const SSH_SCHEME: &str = "ssh";

/// 把 `ssh://[用户@]主机[:端口]/绝对路径[:位置]` 解析为 [`Target`]，路径是该主机的虚拟路径，
/// 位置的写法见 [`goto`]。
///
/// 主机按 [`winc_backend::Target`] 校验，可以是 `~/.ssh/config` 中的别名；IPv6 地址写在方括号
/// 中，`%` 写作 `%25`（RFC 6874）。路径末尾的位置总是拆出，路径中的 `:` 写作 `%3A`；之后路径按
/// 百分号编码解码，查询忽略，片段同 [`link`]。不符合时返回 `None`。
fn ssh(url: &str) -> Option<Target> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case(SSH_SCHEME) {
        return None;
    }
    let slash = rest.find('/')?;
    let host = winc_backend::Target::new(&rest[..slash].replace("%25", "%"))?;
    let rest = &rest[slash..];
    let (rest, fragment) = rest.split_once('#').unwrap_or((rest, ""));
    let rest = &rest[..rest.find('?').unwrap_or(rest.len())];
    let (path, pos) = goto::split_position(rest);
    let pos = pos.or_else(|| goto::parse_anchor(fragment));
    let path = percent_decode(path)?;
    Some(Target {
        path: winc_backend::virtual_path(&host, path.as_bytes()),
        pos,
    })
}

/// 命令行上 `ssh://` 参数要打开的远端项目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteOpen {
    /// 连接目标。
    pub target: winc_backend::Target,
    /// 作为项目打开的目录（虚拟路径）。
    pub folder: PathBuf,
    /// 在项目中打开的文件，带行号时跳到该位置。
    pub files: Vec<Target>,
}

/// 返回命令行目标中的远端项目；没有 `ssh://` 参数时返回 `None`。
///
/// 远端路径在连接之前分不出目录和文件，按写法区分：带行号的、位于另一个参数之下的是文件，
/// 其余的是目录（只有一个）。只给出文件时，第一个文件所在的目录作为项目。
pub fn remote_open(targets: &[Target]) -> Option<RemoteOpen> {
    let target = winc_backend::locate(&targets.first()?.path)?.target;
    let folder = (targets.iter())
        .find(|t| !remote_file(t, targets))
        .map(|t| t.path.clone())
        .or_else(|| Some(targets.first()?.path.parent()?.to_path_buf()))?;
    let files = targets.iter().filter(|t| remote_file(t, targets));
    Some(RemoteOpen {
        target,
        folder,
        files: files.cloned().collect(),
    })
}

/// `ssh://` 参数 `target` 是否按文件打开，见 [`remote_open`]。
fn remote_file(target: &Target, targets: &[Target]) -> bool {
    target.pos.is_some()
        || (targets.iter()).any(|t| t.path != target.path && target.path.starts_with(&t.path))
}

/// 检查 `ssh://` 参数：都指向同一个连接目标，不与本机路径（含 `--diff`、`--merge` 的文件）、
/// `--wait` 和 `-` 一起使用，其中至多一个是目录。
fn check_remote(parsed: &Args) -> Result<(), String> {
    let mut remote = parsed.targets.iter().map(|t| winc_backend::locate(&t.path));
    let Some(first) = remote.next().flatten() else {
        return match remote.flatten().next() {
            Some(_) => Err(t!("cmd-cli-ssh-mixed").to_owned()),
            None => Ok(()),
        };
    };
    let compared = !parsed.diffs.is_empty() || !parsed.merges.is_empty();
    if compared || remote.any(|at| at.is_none_or(|at| at.target != first.target)) {
        return Err(t!("cmd-cli-ssh-mixed").to_owned());
    }
    if parsed.wait || parsed.stdin {
        return Err(t!("cmd-cli-ssh-one-off").to_owned());
    }
    // 同一个目录写了几次仍是一个目录。
    let targets = &parsed.targets;
    let mut folders = (targets.iter()).filter(|t| !remote_file(t, targets));
    if let Some(folder) = folders.next()
        && folders.any(|t| t.path != folder.path)
    {
        return Err(t!("cmd-cli-ssh-folders").to_owned());
    }
    Ok(())
}

/// 返回把 `target` 交给另一个 winc 进程时的参数：本机的是绝对路径，远端的是 `ssh://` 写法，
/// 有位置时在后面写上位置（见 [`TargetPos::suffix`]）。
#[cfg_attr(not(any(target_os = "macos", test)), allow(dead_code))]
pub fn argument(target: &Target) -> OsString {
    let mut arg = match winc_backend::locate(&target.path) {
        Some(at) => {
            let host = at.target.as_str();
            OsString::from(format!("ssh://{host}{}", percent_encode(&at.path)))
        }
        None => OsString::from(crate::instance::absolute(&target.path)),
    };
    if let Some(pos) = target.pos {
        arg.push(pos.suffix());
    }
    arg
}

/// 把路径编码为 URL 的路径部分：保留字母、数字、`/` 和 `-._~`，其余字节写作 `%XX`。
fn percent_encode(path: &[u8]) -> String {
    let mut out = String::with_capacity(path.len());
    for &byte in path {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// 读取文件参数之后作为行号、列号给出的参数：至多两个正整数，依次为行号和列号。
///
/// 文件参数本身是数字时不读取，连续的数字参数仍各自是一个目标。
///
/// 本机存在与该数字同名的文件或目录时不当作位置，该参数和之后的参数留给后续解析。`path` 是
/// 目录时没有行号可言，不读取。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：命令行参数是本机路径"
)]
fn following_position(
    path: &std::path::Path,
    args: &mut Peekable<impl Iterator<Item = OsString>>,
) -> Option<TargetPos> {
    let number = |arg: &OsString| {
        let text = arg.to_str()?;
        let n = goto::number(text)?;
        (!std::path::Path::new(text).exists()).then_some(n)
    };
    // 普通的多文件调用不额外查询文件系统。确认是位置之后才消费参数。
    let line = number(args.peek()?)?;
    if names_folder(path) || path.is_dir() {
        return None;
    }
    args.next();
    let col = args.peek().and_then(number);
    if col.is_some() {
        args.next();
    }
    Some(TargetPos::point(line as i64, col))
}

/// 把一个命令行参数解析为 [`Target`]，识别末尾的位置（写法见 [`goto`]）。
///
/// 仅当整个参数作为路径不存在、末尾是位置且前面的路径非空时才拆分，因此名字本身带冒号和数字的
/// 已有文件仍按原名打开。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：命令行参数是本机路径"
)]
fn target(arg: OsString) -> Target {
    let arg = match arg.to_str().and_then(unquoted).filter(|_| cfg!(windows)) {
        Some(path) => OsString::from(path),
        None => arg,
    };
    let whole = Target::path(PathBuf::from(&arg));
    let Some(text) = arg.to_str() else {
        return whole;
    };
    if whole.path.exists() {
        return whole;
    }
    match goto::split_position(text) {
        (path, Some(pos)) => Target {
            path: PathBuf::from(path),
            pos: Some(pos),
        },
        (_, None) => whole,
    }
}

/// 返回被 Windows 的命令行规则吃掉结尾反斜杠的路径 `text` 原来的写法；不是这种情况时返回
/// `None`。
///
/// 资源管理器把 `%V` 换成路径放在引号里传入；路径是盘符根目录时写成 `"C:\"`，其中的 `\"`
/// 按规则是一个引号，程序收到的是 `C:"`。引号不能出现在 Windows 的文件名里，结尾有引号的
/// 只能是这种情况。
fn unquoted(text: &str) -> Option<String> {
    let path = text.strip_suffix('"')?;
    (!path.is_empty() && !path.contains('"')).then(|| format!("{path}\\"))
}

#[cfg(test)]
mod tests;
