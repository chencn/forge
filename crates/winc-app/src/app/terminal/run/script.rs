//! 在终端中运行文件树里的脚本或当前标签的文件：按文件的种类拼出一个运行配置，交给运行配置的启动
//! 流程，输出留在以文件名命名的终端标签里。运行是用户对这个文件明确的操作，不再询问。

use std::borrow::Cow;
use std::path::{Path, PathBuf};

use winc_config::RunConfig;

use super::{RunEntry, ShellKind, launch_kind, quote};
use crate::app::App;
use crate::app::terminal::helper::{Integration, default_shell_applies, launch, os_bytes};

/// 返回在 shell `kind` 中调用程序 `program` 的写法：加引号，PowerShell 与 Nushell 中带引号的
/// 路径还要加调用前缀。
pub(super) fn program_word(program: &str, kind: ShellKind) -> String {
    let quoted = quote(program, kind);
    match kind {
        ShellKind::PowerShell if quoted.starts_with('\'') => format!("& {quoted}"),
        ShellKind::Nu if quoted.starts_with('"') => format!("^{quoted}"),
        _ => quoted,
    }
}

/// 脚本的种类，决定交给哪个程序运行（见 [`script_kind`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Script {
    /// Windows 的批处理文件（`.cmd`、`.bat`），交给命令提示符。
    Batch,
    /// PowerShell 脚本（`.ps1`）。
    PowerShell,
    /// Python 脚本（`.py`），交给项目的解释器（见 [`Python`]）。
    Python,
    /// 开头是 `#!` 且有执行权限的文件，直接执行。
    Direct,
    /// 按扩展名交给的 shell，值是 shell 的命令名。
    Shell(&'static str),
}

/// 运行 Python 脚本的解释器（见 [`python_for`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Python {
    /// 用户为项目选择的解释器（可执行文件）。
    Chosen(PathBuf),
    /// 交给 shell 执行的命令：`uv run python`、`poetry run python` 或系统的解释器。
    Command(&'static str),
    /// 项目目录中的虚拟环境：目录名（`.venv` 或 `venv`），以及脚本所在的目录在项目目录之下的
    /// 层数（脚本就在项目目录中时为 0）。
    Venv(&'static str, usize),
}

impl Python {
    /// 返回执行解释器的命令；`kind` 是执行这一行的 shell，`windows` 表示 Windows 上的环境布局。
    ///
    /// 虚拟环境的解释器写成相对于脚本所在目录（运行的工作目录）的路径，只由 `.`、`..` 和固定的
    /// 目录名组成，不需要按 shell 加引号。选择的解释器写成加了引号的绝对路径；PowerShell 中带
    /// 引号的路径是字符串，前面要加调用运算符 `&`。
    fn command(self, kind: ShellKind, windows: bool) -> Cow<'static, str> {
        let (name, depth) = match self {
            Python::Command(command) => return command.into(),
            Python::Chosen(python) => {
                return program_word(&python.to_string_lossy(), kind).into();
            }
            Python::Venv(name, depth) => (name, depth),
        };
        let separator = match kind {
            ShellKind::Posix | ShellKind::Fish | ShellKind::Nu => "/",
            _ => "\\",
        };
        let up = match depth {
            0 => ".".to_owned(),
            _ => vec![".."; depth].join(separator),
        };
        let (dir, program) = if windows {
            ("Scripts", "python.exe")
        } else {
            ("bin", "python")
        };
        [up.as_str(), name, dir, program].join(separator).into()
    }
}

/// 返回文件 `path` 作为脚本的种类；不是能运行的脚本时为 `None`。
///
/// Windows（`windows`）上按扩展名识别批处理文件、PowerShell 脚本和 Python 脚本。其他系统上开头是
/// `#!` 且有执行权限的文件（`direct`）直接执行，否则按扩展名识别 Python 脚本和 shell 脚本。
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
        } else if is("ps1") {
            Some(Script::PowerShell)
        } else {
            is("py").then_some(Script::Python)
        };
    }
    // 带 `#!` 的文件按作者写明的解释器运行，例如 `uv run --script` 的脚本。
    if direct {
        return Some(Script::Direct);
    }
    if is("py") {
        return Some(Script::Python);
    }
    ["sh", "bash", "zsh", "fish"]
        .into_iter()
        .find(|shell| is(shell))
        .map(Script::Shell)
}

/// 返回运行 `script` 的命令，脚本的路径作为参数跟在后面；`kind` 是执行这一行的 shell，决定命令
/// 提示符怎样调用。命令在 WSL 发行版内执行时为 `None`。
///
/// `.ps1` 交给 PowerShell 并忽略执行策略（默认的策略不允许运行脚本）。
fn script_command(
    script: Script,
    kind: ShellKind,
    windows: bool,
    python: impl FnOnce() -> Python,
) -> Option<Cow<'static, str>> {
    if kind == ShellKind::Wsl {
        return None;
    }
    Some(match script {
        Script::Batch => match kind {
            ShellKind::Cmd => "call",
            // MSYS 的 shell 把 `/C` 当作路径改写，写成 `//C` 才原样传给 `cmd`。
            ShellKind::Posix | ShellKind::Fish => "cmd //C",
            _ => "cmd /C",
        }
        .into(),
        Script::PowerShell => "powershell -NoLogo -ExecutionPolicy Bypass -File".into(),
        Script::Python => python().command(kind, windows),
        Script::Direct => "exec".into(),
        Script::Shell(shell) => shell.into(),
    })
}

/// 返回运行脚本 `path` 的配置：名字是文件名，工作目录是脚本所在的目录（在所属的目录 `root` 中
/// 时写成相对路径）。`system` 是（`windows`，`direct`），见 [`script_kind`]；`python` 只在
/// `path` 是 Python 脚本时调用。不是能运行的脚本时为 `None`。
pub(super) fn script_config(
    path: &Path,
    root: &Path,
    kind: ShellKind,
    system: (bool, bool),
    python: impl FnOnce() -> Python,
) -> Option<RunConfig> {
    let script = script_kind(path, system)?;
    let command = script_command(script, kind, system.0, python)?;
    let dir = path.parent()?;
    let cwd = match dir.strip_prefix(root) {
        Ok(inside) if inside.as_os_str().is_empty() => None,
        Ok(inside) => Some(inside.to_string_lossy().into_owned()),
        Err(_) => Some(dir.to_string_lossy().into_owned()),
    };
    Some(RunConfig {
        name: path.file_name()?.to_string_lossy().into_owned(),
        command: command.into_owned(),
        args: vec![path.to_string_lossy().into_owned()],
        cwd,
        env: Vec::new(),
    })
}

/// 返回在项目目录 `folder` 中运行 Python 脚本 `path` 的解释器：用户为项目选择过解释器
/// （`chosen`）时用它；否则项目由 uv 或 Poetry 管理时交给它们（[`winc_config::python_tool`]），
/// `folder` 中有虚拟环境（`.venv`、`venv`）时使用其中的解释器，再否则使用系统的解释器
/// （Windows（`windows`）上为 `python`，其他系统上为 `python3`）。
///
/// 检查 `folder` 中几个文件是否存在，耗时与项目规模无关。
pub(super) fn python_for(
    path: &Path,
    folder: &Path,
    windows: bool,
    chosen: Option<&Path>,
) -> Python {
    if let Some(python) = chosen {
        return Python::Chosen(python.to_path_buf());
    }
    if let Some(tool) = winc_config::python_tool(folder) {
        return Python::Command(tool);
    }
    let dir = path.parent().and_then(|dir| dir.strip_prefix(folder).ok());
    let depth = dir.map(|rest| rest.components().count());
    // 环境的解释器来自项目目录。运行脚本本身就是执行项目中的代码，不另外询问；终端加载环境要先
    // 同意，是因为环境会影响之后输入的每一条命令。
    let venv = [".venv", "venv"].into_iter().find(|name| {
        let config = folder.join(name).join("pyvenv.cfg");
        winc_backend::fs::is_file(&config)
    });
    match (venv, depth) {
        (Some(name), Some(depth)) => Python::Venv(name, depth),
        _ => Python::Command(if windows { "python" } else { "python3" }),
    }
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
    /// [`App::script_shell`]。读取文件开头的两个字节，Python 脚本另见 [`python_for`]。
    fn script_run(&self, path: &Path) -> Option<RunEntry> {
        let (kind, root) = self.script_shell(path)?;
        let windows = cfg!(windows);
        let direct = !windows && runs_directly(path);
        let ws = self.editor.workspace.as_ref();
        let folder = ws.and_then(|ws| ws.folder_of(path)).unwrap_or(root);
        let chosen = self.chosen_python();
        let python = || python_for(path, folder, windows, chosen.as_deref());
        let config = script_config(path, folder, kind, (windows, direct), python)?;
        Some(RunEntry {
            folder: folder.to_path_buf(),
            config,
            plugin: None,
            debug: false,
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
