//! 在终端中运行文件树里的脚本或当前标签的文件：按文件的种类拼出一个运行配置，交给运行配置的启动
//! 流程，输出留在以文件名命名的终端标签里。运行是用户对这个文件明确的操作，不再询问。

use std::path::Path;

use winc_config::RunConfig;

use super::{RunEntry, ShellKind, launch_kind, powershell_single, quote};
use crate::app::App;
use crate::app::terminal::helper::{Integration, default_shell_applies, launch, os_bytes};

/// 脚本的种类，决定交给哪个程序运行（见 [`script_kind`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    /// Windows 的批处理文件（`.cmd`、`.bat`），交给命令提示符。
    Batch,
    /// PowerShell 脚本（`.ps1`）。
    PowerShell,
    /// 开头是 `#!` 且有执行权限的文件，直接执行。
    Direct,
    /// 按扩展名交给的 shell，值是 shell 的命令名。
    Shell(&'static str),
}

/// 返回 shell `kind` 的命令行中执行程序 `program` 的写法。
///
/// PowerShell 和 Nushell 中带引号的路径是字符串，前面要加调用运算符。
pub(super) fn program_word(program: &str, kind: ShellKind) -> String {
    if kind == ShellKind::PowerShell {
        return format!("& '{}'", powershell_single(program));
    }
    let quoted = quote(program, kind);
    match kind {
        ShellKind::Nu if quoted.starts_with('"') => format!("^{quoted}"),
        _ => quoted,
    }
}

/// 返回文件 `path` 作为脚本的种类；不是能运行的脚本时为 `None`。
///
/// Windows（`windows`）上按扩展名识别批处理文件和 PowerShell 脚本。其他系统上开头是 `#!` 且有执行
/// 权限的文件（`direct`）直接执行，否则按扩展名识别 shell 脚本。
fn script_kind(path: &Path, (windows, direct): (bool, bool)) -> Option<Script> {
    // 每帧都要判断（标签栏右端的运行按钮），扩展名不转换大小写，免得每次分配。
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default();
    let is = |name: &str| extension.eq_ignore_ascii_case(name);
    if windows {
        return if is("cmd") || is("bat") {
            Some(Script::Batch)
        } else {
            is("ps1").then_some(Script::PowerShell)
        };
    }
    // 带 `#!` 的文件按作者写明的解释器运行，例如 `uv run --script` 的脚本。
    if direct {
        return Some(Script::Direct);
    }
    ["sh", "bash", "zsh", "fish"]
        .into_iter()
        .find(|shell| is(shell))
        .map(Script::Shell)
}

/// 返回运行 `script` 的命令，脚本的路径作为参数跟在后面；`kind` 是执行这一行的 shell，决定命令
/// 提示符怎样调用。命令在 WSL 发行版内执行时为 `None`。
///
/// `.ps1` 交给 PowerShell 并忽略执行策略（默认的策略不允许运行脚本）。执行这一行的就是 PowerShell
/// 时用同一个程序，脚本的版本与终端中的一致。
fn script_command(script: Script, kind: ShellKind) -> Option<&'static str> {
    if kind == ShellKind::Wsl {
        return None;
    }
    Some(match script {
        Script::Batch => match kind {
            ShellKind::Cmd => "call",
            // MSYS 的 shell 把 `/C` 当作路径改写，写成 `//C` 才原样传给 `cmd`。`/C` 之后的文字以
            // 引号开头时 cmd 可能去掉路径的引号，前面加上 `call` 使引号保留。
            _ => "cmd //C call",
        },
        Script::PowerShell => match kind {
            ShellKind::PowerShell => {
                "& (Get-Process -Id $PID).Path -NoLogo -ExecutionPolicy Bypass -File"
            }
            _ => "powershell -NoLogo -ExecutionPolicy Bypass -File",
        },
        Script::Direct => "exec",
        Script::Shell(shell) => shell,
    })
}

/// 返回运行脚本 `path` 的配置：名字是文件名，工作目录是脚本所在的目录（在所属的目录 `root` 中
/// 时写成相对路径）。`system` 是（`windows`，`direct`），见 [`script_kind`]。不是能运行的
/// 脚本时为 `None`。
pub(super) fn script_config(
    path: &Path,
    root: &Path,
    kind: ShellKind,
    system: (bool, bool),
) -> Option<RunConfig> {
    let script = script_kind(path, system)?;
    let file = path.to_string_lossy().into_owned();
    let (command, args) = match (script, kind) {
        // 这两种 shell 直接执行批处理文件，路径不再由 `cmd /C` 解析一次。
        (Script::Batch, ShellKind::PowerShell | ShellKind::Nu) => {
            (program_word(&file, kind), Vec::new())
        }
        _ => (script_command(script, kind)?.to_owned(), vec![file]),
    };
    let dir = path.parent()?;
    let cwd = match dir.strip_prefix(root) {
        Ok(inside) if inside.as_os_str().is_empty() => None,
        Ok(inside) => Some(inside.to_string_lossy().into_owned()),
        Err(_) => Some(dir.to_string_lossy().into_owned()),
    };
    Some(RunConfig {
        name: path.file_name()?.to_string_lossy().into_owned(),
        command,
        args,
        cwd,
        ..RunConfig::default()
    })
}

/// 文件 `path` 是否开头是 `#!` 且有执行权限；读不了时为否。
fn runs_directly(path: &Path) -> bool {
    let Ok(opened) = winc_backend::fs::open(path, 2) else {
        return false;
    };
    let unix = opened.metadata.unix;
    unix.is_some_and(|unix| unix.mode & 0o111 != 0) && opened.head == b"#!"
}

impl App {
    /// 返回在终端中运行文件 `path` 时执行命令的 shell 的类别和打开的目录；终端模块关着、文件或
    /// 打开的目录在远端主机上时为 `None`。不访问磁盘。
    fn script_shell(&self, path: &Path) -> Option<(ShellKind, &Path)> {
        let root = self.editor.root()?;
        let local = !winc_backend::is_remote(path) && !winc_backend::is_remote(root);
        if !self.terminal_enabled() || !local {
            return None;
        }
        let windows = cfg!(windows);
        let dir = os_bytes(path.parent()?.as_os_str());
        let shell = self.config.terminal_shell.as_deref();
        let shell = shell.filter(|_| default_shell_applies(&dir, windows));
        let kind = launch_kind(&launch(shell, dir, windows, Integration::Off), windows);
        Some((kind, root))
    }

    /// 返回在终端中运行文件 `path` 的配置（见 [`script_config`]）；不能运行时为 `None`，条件见
    /// [`App::script_shell`]。读取文件开头的两个字节。
    fn script_run(&self, path: &Path) -> Option<RunEntry> {
        let (kind, root) = self.script_shell(path)?;
        let windows = cfg!(windows);
        let direct = !windows && runs_directly(path);
        let ws = self.editor.workspace.as_ref();
        let folder = ws.and_then(|ws| ws.folder_of(path)).unwrap_or(root);
        let config = script_config(path, folder, kind, (windows, direct))?;
        Some(RunEntry {
            folder: folder.to_path_buf(),
            config,
            plugin: None,
            debug: false,
            code: false,
            detected: false,
            install: None,
        })
    }

    /// 文件树中的文件 `path` 是否列出「在终端中运行」。
    pub(in crate::app) fn can_run_script(&self, path: &Path) -> bool {
        self.script_run(path).is_some()
    }

    /// 当前标签的文件是否可能在终端中运行：决定是否列出「运行当前文件」、是否显示标签栏右端的
    /// 运行按钮，每帧调用。
    ///
    /// 不访问磁盘：开头是否为 `#!` 按标签的内容判断，不检查执行权限，也不判断设置的 shell；运行时
    /// 按磁盘上的文件确认（[`App::run_active_file`]）。
    pub(crate) fn may_run_active_file(&self) -> bool {
        let Some(doc) = self.editor.active() else {
            return false;
        };
        let (Some(path), Some(root)) = (doc.path.as_deref(), self.editor.root()) else {
            return false;
        };
        let remote = winc_backend::is_remote(path) || winc_backend::is_remote(root);
        if !self.terminal_enabled() || remote {
            return false;
        }
        let windows = cfg!(windows);
        // WSL 发行版中的文件交给发行版内的 shell，不支持运行；先按开头排除，免得每帧分配。
        let unc = path
            .to_str()
            .is_some_and(|p| p.starts_with(r"\\") || p.starts_with("//"));
        if windows && unc && winc_editor::wsl::locate(path).is_some() {
            return false;
        }
        let text = doc.text().rope();
        let shebang =
            text.is_some_and(|t| t.len_chars() >= 2 && t.char(0) == '#' && t.char(1) == '!');
        script_kind(path, (windows, !windows && shebang)).is_some()
    }

    /// 在终端中运行当前标签的文件（「运行当前文件」），见 [`App::run_script`]；文件不能运行时
    /// 在状态栏说明。
    pub(in crate::app) fn run_active_file(&mut self) {
        let Some(path) = self.editor.active().and_then(|doc| doc.path.clone()) else {
            return;
        };
        if !self.can_run_script(&path) {
            let name = winc_editor::display_name(&path).into_owned();
            self.flash(winc_i18n::t!("terminal-run-file-unsupported", name = name));
            return;
        }
        self.run_script(&path);
    }

    /// 在终端中运行脚本 `path`：它开着且有未保存的修改时先保存，保存不了就不运行。
    pub(in crate::app) fn run_script(&mut self, path: &Path) {
        let Some(entry) = self.script_run(path) else {
            return;
        };
        let file = self.editor.document_path(path);
        let mut docs = self.editor.documents.iter();
        let open = docs.find(|doc| doc.path.as_deref() == Some(&*file));
        if let Some(id) = open.filter(|doc| doc.is_dirty()).map(|doc| doc.id)
            && !self.write_document(id, None, true)
        {
            return;
        }
        self.start_run(entry);
    }
}
