//! 新建终端时可选的 shell：「+」右侧的下拉菜单，列出终端所在主机上存在的 shell，默认 shell
//! 排在最前。打开的目录在远端主机上时列出那台主机的 shell（[`remote_shells`]），否则是本机的。
//!
//! 首次启动终端或打开设置时在后台线程检测：需要逐个查找 `PATH` 等目录中的程序。
//! 启动命令按空白分词，双引号括起的部分不拆开（[`command_words`]），含空白的路径加上双引号。

#![allow(
    clippy::disallowed_methods,
    reason = "只访问本机：列出本机安装的 shell；远端的由连接上的命令列出"
)]

use super::HeaderHit;
use crate::app::input::context_menu::{MenuButton, MenuTarget, menu_below};
use crate::app::{App, UserEvent};

/// 列出的 Unix shell，按这个顺序排在默认 shell 后面。
///
/// `sh`、`csh` 等虽然登记在 `/etc/shells`，但很少用作交互 shell，需要时在 `terminal.shell` 中设置。
const UNIX_SHELLS: &[&str] = &["zsh", "bash", "fish", "nu", "pwsh"];

/// `/etc/shells` 之外还要找的目录：用包管理器安装的 shell 不一定登记在那里。
const UNIX_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];

/// 菜单里的一个 shell。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShellChoice {
    /// 显示的名字。
    pub name: String,
    /// 启动命令，空白分隔程序和参数。
    pub command: String,
}

/// 把启动命令 `command` 按空白拆成程序和参数；双引号括起的部分（如含空格的路径）不拆开，
/// 引号去掉。
///
/// 反斜杠不作转义，Windows 路径中的 `\` 原样保留。
pub(super) fn command_words(command: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    // `started`：当前词已经开始，空的引号 `""` 也算一个词。
    let (mut quoted, mut started) = (false, false);
    for c in command.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            c if c.is_whitespace() && !quoted => {
                if std::mem::take(&mut started) {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// 返回能写入启动命令的 `word`：含空白时加上双引号。
fn quoted(word: &str) -> String {
    if word.contains(char::is_whitespace) {
        format!("\"{word}\"")
    } else {
        word.to_owned()
    }
}

/// 返回命令 `command` 的程序名：去掉目录和 `.exe`。
fn program_name(command: &str) -> String {
    let words = command_words(command);
    let program = words.first().map_or("", String::as_str);
    let file = program.rsplit(['/', '\\']).next().unwrap_or(program);
    file.strip_suffix(".exe").unwrap_or(file).to_owned()
}

/// 返回 Unix 上的 shell：`login` 是默认 shell，`list` 是 `/etc/shells` 的内容。
fn unix_shells(list: &str, login: Option<&str>, exists: impl Fn(&str) -> bool) -> Vec<ShellChoice> {
    let listed = list
        .lines()
        .map(str::trim)
        .filter(|line| line.starts_with('/'));
    let listed: Vec<&str> = listed.collect();
    let choice = |path: &str| {
        let command = quoted(path);
        ShellChoice {
            name: program_name(&command),
            command,
        }
    };
    let mut shells: Vec<ShellChoice> = login
        .filter(|path| path.starts_with('/') && exists(path))
        .map(choice)
        .into_iter()
        .collect();
    for name in UNIX_SHELLS {
        if shells.iter().any(|shell| shell.name == *name) {
            continue;
        }
        let extra = UNIX_DIRS.iter().map(|dir| format!("{dir}/{name}"));
        let found = (listed.iter().copied())
            .filter(|path| program_name(path) == *name)
            .map(str::to_owned)
            .chain(extra)
            .find(|path| exists(path));
        shells.extend(found.as_deref().map(choice));
    }
    shells
}

/// 在远端主机上列出 shell 的脚本，由 `sh -c` 运行，参数是 `/etc/shells` 之外要查看的路径
/// （[`remote_candidates`]）。输出登录 shell（`winc-login:`）和其中可以执行的路径
/// （`winc-shell:`），每行一个。
pub(crate) const REMOTE_DETECT: &str = concat!(
    r#"l=$(cat /etc/shells 2>/dev/null); "#,
    r#"s=${SHELL:-$(getent passwd "$(id -un)" 2>/dev/null | cut -d: -f7)}; "#,
    r#"printf 'winc-login:%s\n' "$s"; "#,
    r#"for p in "$s" $(printf '%s\n' "$l" | grep '^/') "$@"; do "#,
    r#"[ -x "$p" ] && printf 'winc-shell:%s\n' "$p"; done; exit 0"#,
);

/// 返回 [`REMOTE_DETECT`] 的参数：`/etc/shells` 之外各个目录中可能有的 shell。
pub(crate) fn remote_candidates() -> impl Iterator<Item = String> {
    UNIX_DIRS
        .iter()
        .flat_map(|dir| UNIX_SHELLS.iter().map(move |name| format!("{dir}/{name}")))
}

/// 把 [`REMOTE_DETECT`] 的输出整理成菜单里的 shell，规则与本机相同（[`unix_shells`]）。
pub(crate) fn remote_shells(output: &str) -> Vec<ShellChoice> {
    let login = output.lines().find_map(|l| l.strip_prefix("winc-login:"));
    let found = output.lines().filter_map(|l| l.strip_prefix("winc-shell:"));
    let found: Vec<&str> = found.map(str::trim).collect();
    let login = login.map(str::trim).filter(|login| !login.is_empty());
    unix_shells(&found.join("\n"), login, |path| found.contains(&path))
}

/// 返回 Windows 上的 shell：`has` 判断程序是否在 `PATH` 中，`git_bash` 是 Git Bash 的路径，
/// `msys2` 是 MSYS2 中装了的 shell（[`msys2_shells`]），`distros` 是 WSL 发行版。
///
/// 前三个的顺序与辅助进程选默认 shell 的顺序相同：`pwsh`、`powershell`、`cmd`。Git Bash 以登录、
/// 交互方式启动（`--login -i`），读取 `/etc/profile` 和用户的配置。
fn windows_shells(
    has: impl Fn(&str) -> bool,
    git_bash: Option<&str>,
    msys2: Vec<ShellChoice>,
    distros: &[String],
) -> Vec<ShellChoice> {
    let programs = ["pwsh", "powershell", "cmd"].into_iter();
    let programs = programs.filter(|name| has(&format!("{name}.exe")));
    let programs = programs.map(|name| ShellChoice {
        name: name.to_owned(),
        command: format!("{name}.exe"),
    });
    let git_bash = git_bash.map(|path| ShellChoice {
        name: "Git Bash".to_owned(),
        command: format!("{} --login -i", quoted(path)),
    });
    let distros = distros.iter().map(|distro| ShellChoice {
        name: format!("{distro} (WSL)"),
        command: format!("wsl.exe -d {}", quoted(distro)),
    });
    programs
        .chain(git_bash)
        .chain(msys2)
        .chain(distros)
        .collect()
}

/// MSYS2 的默认安装目录：（环境变量，其下的相对路径）。
const MSYS2_DIRS: [(&str, &str); 3] = [
    ("SystemDrive", "msys64"),
    ("SystemDrive", r"tools\msys64"),
    ("UserProfile", r"scoop\apps\msys2\current"),
];

/// MSYS2 中可以列出的 shell：（名称，`/usr/bin` 下的程序名）。
const MSYS2_SHELLS: [(&str, &str); 3] = [
    ("MSYS2", "bash"),
    ("MSYS2 zsh", "zsh"),
    ("MSYS2 fish", "fish"),
];

/// 返回 MSYS2 中装了的 shell，以 UCRT64 环境在当前目录启动登录 shell。
fn msys2_shells(
    var: impl Fn(&str) -> Option<String>,
    exists: impl Fn(&str) -> bool,
) -> Vec<ShellChoice> {
    let root = MSYS2_DIRS
        .into_iter()
        .filter_map(|(key, dir)| Some(format!(r"{}\{dir}", var(key)?.trim_end_matches('\\'))))
        .find(|root| exists(&format!(r"{root}\usr\bin\env.exe")));
    let Some(root) = root else {
        return Vec::new();
    };
    let env = quoted(&format!(r"{root}\usr\bin\env.exe"));
    MSYS2_SHELLS
        .into_iter()
        .filter(|(_, program)| exists(&format!(r"{root}\usr\bin\{program}.exe")))
        .map(|(name, program)| ShellChoice {
            name: name.to_owned(),
            command: format!("{env} MSYSTEM=UCRT64 CHERE_INVOKING=1 /usr/bin/{program} --login -i"),
        })
        .collect()
}

/// Git for Windows 的默认安装目录，每项为（环境变量，其下的相对路径）：全局安装（64 位、
/// 32 位）、当前用户安装和 Scoop。
const GIT_DIRS: [(&str, &str); 5] = [
    ("ProgramW6432", "Git"),
    ("ProgramFiles", "Git"),
    ("ProgramFiles(x86)", "Git"),
    ("LocalAppData", r"Programs\Git"),
    ("UserProfile", r"scoop\apps\git\current"),
];

/// 返回 Git Bash（Git for Windows 安装目录下的 `bin\bash.exe`）的路径；找不到时返回 `None`。
///
/// `path` 是 `PATH` 中的目录，`var` 读取环境变量，`installed` 是安装程序在注册表中登记的安装
/// 目录，`exists` 判断文件是否存在。先查 `PATH` 中含 `git.exe` 的 `cmd` 目录（安装程序将
/// `<安装目录>\cmd` 加入 `PATH`）；再查登记的目录，以找到自定义位置、又没有加入 `PATH` 的安装；
/// 最后查 [`GIT_DIRS`] 中的默认安装目录。登记的目录下没有 Git Bash（已卸载或移走）时继续往下查。
fn git_bash(
    path: &[String],
    var: impl Fn(&str) -> Option<String>,
    installed: impl IntoIterator<Item = String>,
    exists: impl Fn(&str) -> bool,
) -> Option<String> {
    let on_path = path.iter().filter_map(|dir| {
        let dir = dir.trim_end_matches('\\');
        let (parent, name) = dir.rsplit_once('\\')?;
        let git = name.eq_ignore_ascii_case("cmd") && exists(&format!(r"{dir}\git.exe"));
        git.then(|| parent.to_owned())
    });
    let defaults = GIT_DIRS
        .into_iter()
        .filter_map(|(key, dir)| Some(format!(r"{}\{dir}", var(key)?)));
    let mut bash = on_path
        .chain(installed)
        .chain(defaults)
        .map(|dir| format!(r"{dir}\bin\bash.exe"));
    bash.find(|bash| exists(bash))
}

/// Windows 主机上查找 shell 时可能要判断是否存在的文件：`PATH` 各目录中的 `pwsh.exe` 等和
/// `git.exe`，Git for Windows 与 MSYS2 默认安装目录中的程序。
///
/// `var` 读取那台主机上的环境变量。结果交给那台主机判断哪些存在，再用
/// [`remote_windows_shells`] 列出 shell：本机不能直接访问那台主机上的文件。
pub(crate) fn remote_windows_candidates(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let path = var("PATH").unwrap_or_default();
    let dirs: Vec<&str> = path.split(';').filter(|dir| !dir.is_empty()).collect();
    let mut found = Vec::new();
    for dir in &dirs {
        let dir = dir.trim_end_matches('\\');
        for name in ["pwsh.exe", "powershell.exe", "cmd.exe", "git.exe"] {
            found.push(format!(r"{dir}\{name}"));
        }
        if let Some((parent, _)) = dir.rsplit_once('\\') {
            found.push(format!(r"{parent}\bin\bash.exe"));
        }
    }
    for (key, dir) in GIT_DIRS {
        if let Some(base) = var(key) {
            found.push(format!(r"{base}\{dir}\bin\bash.exe"));
        }
    }
    for (key, dir) in MSYS2_DIRS {
        if let Some(base) = var(key) {
            let root = format!(r"{}\{dir}", base.trim_end_matches('\\'));
            found.push(format!(r"{root}\usr\bin\env.exe"));
            for (_, program) in MSYS2_SHELLS {
                found.push(format!(r"{root}\usr\bin\{program}.exe"));
            }
        }
    }
    found
}

/// 返回 Windows 主机上的 shell，规则与本机相同（[`windows_shells`]）：`var` 读取那台主机上的
/// 环境变量，`exists` 判断 [`remote_windows_candidates`] 中的文件是否存在。不列出 WSL 发行版：
/// 经 `ssh` 开的终端不便进入那台主机上的发行版。
pub(crate) fn remote_windows_shells(
    var: impl Fn(&str) -> Option<String>,
    exists: impl Fn(&str) -> bool,
) -> Vec<ShellChoice> {
    let path = var("PATH").unwrap_or_default();
    let dirs: Vec<String> = (path.split(';'))
        .filter(|dir| !dir.is_empty())
        .map(|dir| dir.trim_end_matches('\\').to_owned())
        .collect();
    let has = |name: &str| dirs.iter().any(|dir| exists(&format!(r"{dir}\{name}")));
    let git_bash = git_bash(&dirs, &var, [], &exists);
    let msys2 = msys2_shells(&var, &exists);
    windows_shells(has, git_bash.as_deref(), msys2, &[])
}

/// 检测本机的 shell。
#[cfg(not(windows))]
fn detect() -> Vec<ShellChoice> {
    let list = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let login = std::env::var("SHELL").ok();
    let exists = |path: &str| std::path::Path::new(path).is_file();
    unix_shells(&list, login.as_deref(), exists)
}

/// 检测本机的 shell。
#[cfg(windows)]
fn detect() -> Vec<ShellChoice> {
    let env = winc_backend::local::environment();
    let var = |key: &str| {
        let (_, value) = env
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))?;
        Some(value.to_string_lossy().into_owned())
    };
    let path = var("PATH").unwrap_or_default();
    let dirs: Vec<_> = std::env::split_paths(&path).collect();
    let has = |name: &str| dirs.iter().any(|dir| dir.join(name).is_file());
    let dirs: Vec<String> = dirs
        .iter()
        .map(|dir| dir.to_string_lossy().into_owned())
        .collect();
    let exists = |path: &str| std::path::Path::new(path).is_file();
    let git_bash = git_bash(
        &dirs,
        var,
        crate::system::git_for_windows_installs(),
        exists,
    );
    let msys2 = msys2_shells(var, exists);
    let distros = crate::system::read_wsl_distributions();
    windows_shells(has, git_bash.as_deref(), msys2, &distros)
}

/// 返回启动命令 `command` 中的程序路径，供在远端启动时使用。
pub(super) fn program_path(command: &str) -> Option<String> {
    command_words(command).into_iter().next()
}

/// 记录的 shell 是否仍然可用：绝对路径的程序已卸载时，恢复现场改用默认 shell，避免启动失败。
pub(super) fn still_usable(command: &str) -> bool {
    let words = command_words(command);
    let program = words.first().map_or("", String::as_str);
    !program.starts_with('/') || cfg!(windows) || std::path::Path::new(program).is_file()
}

impl App {
    /// 第一次启动终端或打开设置时在后台检测本机的 shell，结果由事件
    /// [`UserEvent::TerminalShells`] 送回。
    pub(in crate::app) fn detect_terminal_shells(&mut self) {
        if std::mem::replace(&mut self.terminal.shells_detected, true) {
            return;
        }
        let Some(proxy) = self.link.proxy.clone() else {
            return;
        };
        std::thread::spawn(move || {
            let _ = proxy.send_event(UserEvent::TerminalShells(detect()));
        });
    }

    /// 本机可选的 shell：检测到的在前，`terminal.shells` 中的在后。名称相同时用配置的。
    pub(crate) fn local_shells(&self) -> Vec<ShellChoice> {
        let custom = &self.config.terminal_shells;
        let detected = (self.terminal.shells.iter())
            .filter(|shell| !custom.contains_key(&shell.name))
            .cloned();
        let custom = custom.iter().map(|(name, command)| ShellChoice {
            name: name.clone(),
            command: command.clone(),
        });
        detected.chain(custom).collect()
    }

    /// 返回配置的 `terminal.shell`，未设置时返回 `None`。
    ///
    /// 命令与本机可选的某个 shell 相同时沿用其名称（如「Git Bash」）。
    pub(crate) fn configured_shell(&self) -> Option<ShellChoice> {
        let command = self.config.terminal_shell.as_deref()?;
        let command = command.trim();
        if command.is_empty() {
            return None;
        }
        let known = (self.local_shells().into_iter()).find(|shell| shell.command == command);
        Some(ShellChoice {
            name: known.map_or_else(|| program_name(command), |shell| shell.name),
            command: command.to_owned(),
        })
    }

    /// 菜单里的 shell：设置了 `terminal.shell` 时它是默认的，排在最前面。
    ///
    /// 打开的目录在远端主机上时列出那台主机的 shell，登录 shell 排在最前；`terminal.shell` 是
    /// 本机的命令，对远端不适用。检测完成之前只有配置的。
    pub(crate) fn terminal_shell_list(&self) -> Vec<ShellChoice> {
        if let Some(at) = self.editor.root().and_then(winc_backend::locate) {
            return crate::app::remote::shells(&at.target);
        }
        let mut shells = self.local_shells();
        if let Some(first) = self.configured_shell() {
            // 与默认 shell 同名而命令不同的，只略去检测到的，用户配置的仍然列出。
            let custom = &self.config.terminal_shells;
            shells.retain(|shell| {
                shell.command != first.command
                    && (shell.name != first.name || custom.contains_key(&shell.name))
            });
            shells.insert(0, first);
        }
        shells
    }

    /// 正在看的终端在远端主机上、而打开的目录不在那台主机时，返回这个终端的当前目录。
    fn foreign_terminal_cwd(&self) -> Option<&[u8]> {
        let cwd = &self.terminal.tab()?.cwd;
        let at = winc_backend::locate(&super::helper::bytes_path(cwd))?;
        let own = self.editor.root().and_then(winc_backend::locate);
        (own.map(|own| own.target) != Some(at.target)).then_some(cwd.as_slice())
    }

    /// 终端面板「+」菜单列出的 shell：正在看的终端在别的主机上时是那台主机的 shell，其余同
    /// [`App::terminal_shell_list`]。
    pub(crate) fn terminal_menu_shells(&self) -> Vec<ShellChoice> {
        let at = self.foreign_terminal_cwd();
        match at.and_then(|cwd| winc_backend::locate(&super::helper::bytes_path(cwd))) {
            Some(at) => crate::app::remote::shells(&at.target),
            None => self.terminal_shell_list(),
        }
    }

    /// 「+」右边的菜单是否显示：能选的 shell 不止一个，或远程模块开着（菜单里有「在 SSH 主机上
    /// 新建终端」）。
    pub(crate) fn terminal_menu_shown(&self) -> bool {
        self.terminal_menu_shells().len() > 1 || self.remote_enabled()
    }

    /// 打开辅助栏右上角的「⋯」更多菜单。
    pub(in crate::app) fn open_terminal_more_menu(&mut self) {
        let more = (self.hits.terminal.iter()).find(|(_, hit)| *hit == HeaderHit::More);
        let Some(&(more, _)) = more else {
            return;
        };
        let dock = self.terminal.group_dock(self.terminal.group_at);
        let aux = self
            .shown_aux_tab_in(dock)
            .filter(|_| self.aux_tab_shown_in_group(self.terminal.group_at));
        let (_, y) = menu_below(more);
        self.open_button_menu(
            MenuButton::TerminalMore,
            MenuTarget::TerminalMore(dock, aux),
            (more.right(), y),
        );
    }

    /// 打开右侧窄栏竖向模式的下拉终端会话列表。
    pub(in crate::app) fn open_terminal_picker_menu(&mut self) {
        if self.terminal.tabs.is_empty() {
            return;
        }
        let picker = (self.hits.terminal.iter()).find(|(_, hit)| *hit == HeaderHit::TerminalPicker);
        let Some(&(picker, _)) = picker else {
            return;
        };
        self.open_button_menu(
            MenuButton::TerminalPicker,
            MenuTarget::TerminalPicker,
            menu_below(picker),
        );
    }

    /// 用菜单里第 `index` 个 shell 新建一个终端标签。菜单列的是别的主机的 shell 时，新终端在
    /// 那台主机上，从正在看的终端的当前目录启动。
    pub(in crate::app) fn new_terminal_with_shell(&mut self, index: usize) {
        if let Some(shell) = self.terminal_menu_shells().into_iter().nth(index) {
            let cwd = self.foreign_terminal_cwd().map(<[u8]>::to_vec);
            self.new_terminal_tab_with(cwd.unwrap_or_default(), Some(shell.command));
        }
    }
}
