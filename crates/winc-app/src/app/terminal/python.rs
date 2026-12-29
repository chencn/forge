//! 终端、调试与语言服务器使用的 Python 环境：用户为项目选择的解释器（命令「选择 Python 解释器」，
//! 见 [`picker`]），没有选择时按项目目录自动选择。
//!
//! 选择按打开的这组目录记在现场里（[`winc_config::Session::python`]）。调试 Python 程序与内置
//! Python 语言服务器使用选择的解释器；切换解释器时会通知运行中的服务器更新配置。新建的终端加载解释器
//! 所在的环境，选择的是不在环境中的解释器时不加载环境。远端的
//! 目录记的是那台主机上的路径，由那里的 shell 集成脚本加载环境。用户亲自
//! 选择的环境不再询问；自动找到的启动目录中的环境要先同意（见 [`App::python_choices`]）。

pub(crate) mod found;
pub(crate) mod picker;

use std::path::{Path, PathBuf};

use super::*;
use crate::app::terminal::helper::{bytes_path, default_shell_applies};

/// 新建的终端怎样加载 Python 环境。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TermPython {
    /// 不加载。
    Off,
    /// 加载启动目录中的 `.venv`、`venv`（有的话）。
    Found,
    /// 加载用户为项目选择的环境，值是环境的目录。
    Chosen(PathBuf),
}

impl TermPython {
    /// 远端的集成脚本接收的写法：`0` 不加载，`1` 加载启动目录中的，其他是环境的目录。
    pub(super) fn remote_arg(&self) -> &str {
        match self {
            TermPython::Off => "0",
            TermPython::Found => "1",
            TermPython::Chosen(root) => root.to_str().unwrap_or("0"),
        }
    }
}

/// 主机上的解释器 `python` 所在的环境的目录：解释器在 `bin` 中时是它的上一级，否则为 `None`。
fn host_env_root(python: &Path) -> Option<PathBuf> {
    let bin = python.parent().filter(|dir| dir.ends_with("bin"))?;
    bin.parent().map(Path::to_path_buf)
}

impl App {
    /// 用户为打开的这组目录选择的解释器；没有选择（自动）时为 `None`。
    pub(crate) fn chosen_python(&self) -> Option<PathBuf> {
        self.current_session()?.python.clone()
    }

    /// 用户为打开的这组目录选择的语言 `language` 的解释器，只有 Python 的解释器可以选择。
    pub(in crate::app) fn chosen_interpreter(&self, language: &str) -> Option<PathBuf> {
        self.chosen_python().filter(|_| language == "python")
    }

    /// 为打开的这组目录选择解释器 `python`，`None` 表示自动选择；写入现场。
    pub(in crate::app) fn choose_python(&mut self, python: Option<PathBuf>) {
        let Some(key) = self.session_key() else {
            return;
        };
        self.update_state(
            move |state| match state.sessions.iter_mut().find(|s| s.folder == key) {
                Some(session) => session.python = python,
                None => state.set_session(winc_config::Session {
                    folder: key,
                    python,
                    ..Default::default()
                }),
            },
        );
        self.reconfigure_lsp_settings();
    }

    /// 在目录 `dir` 新建的终端是否加载用户选择的环境：`dir` 是打开的某个目录或其中的目录，与
    /// 第一个目录在同一台机器上，且选择过解释器时返回加载方式，否则为 `None`。
    ///
    /// 远端的选择是那台主机上的路径，环境的目录按路径写法取得，不访问那台主机。
    fn chosen_term_python(&self, dir: &Path) -> Option<TermPython> {
        let python = self.chosen_python()?;
        let root = self.editor.root()?.to_path_buf();
        let host = |path: &Path| winc_backend::locate(path).map(|at| at.target);
        let remote = host(dir).is_some();
        let local_shell = default_shell_applies(&os_bytes(dir.as_os_str()), cfg!(windows));
        if host(&root) != host(dir) || !(remote || local_shell) {
            return None;
        }
        let mut folders = std::iter::once(root).chain(self.extra_folders());
        if !folders.any(|folder| dir.starts_with(folder)) {
            return None;
        }
        let env = match remote {
            true => host_env_root(&python),
            false => found::env_of(&python, cfg!(windows))
                .root()
                .map(Path::to_path_buf),
        };
        Some(env.map_or(TermPython::Off, TermPython::Chosen))
    }

    /// 返回各个待建标签怎样加载 Python 环境；有环境尚未询问过时弹出提示并返回 `None`，回答之后
    /// 再建。
    ///
    /// 用户为项目选择过解释器时，打开的目录中的终端加载它所在的环境，不再询问。否则看启动目录中
    /// 的 `.venv`、`venv`：环境里的程序排在 `PATH` 最前，会先于系统中的同名命令运行，因此每个环境
    /// 只在用户同意后加载；回答按环境的目录记录（见 [`App::answered_python_environment`]）。没有
    /// 窗口（测试）时无法询问，按同意处理。
    pub(in crate::app) fn python_choices(&mut self) -> Option<Vec<TermPython>> {
        let count = self.terminal.want.len();
        if self.config.terminal_shell_integration == Some(false) {
            return Some(vec![TermPython::Off; count]);
        }
        if self.terminal.python_asking.is_some() {
            return None;
        }
        let root = self.terminal_cwd();
        let mut choices = Vec::with_capacity(count);
        for want in &self.terminal.want {
            let dir = bytes_path(if want.is_empty() { &root } else { want });
            // 没有打开目录时终端从用户的家目录启动，那里的环境是用户自己的，不询问。
            if dir.as_os_str().is_empty() {
                choices.push(TermPython::Found);
                continue;
            }
            if let Some(chosen) = self.chosen_term_python(&dir) {
                choices.push(chosen);
                continue;
            }
            let candidates = [".venv", "venv"].map(|name| dir.join(name));
            // 远端的目录不能在界面线程上查询：按文件树上看得到的目录判断，看不到时不加载，
            // 不会在没有询问的情况下加载远端的环境。
            let venv = if winc_backend::is_remote(&dir) {
                let listed = |venv: &PathBuf| self.known_folder(venv) == Some(true);
                match candidates.into_iter().find(listed) {
                    Some(venv) => Some(venv),
                    None => {
                        choices.push(TermPython::Off);
                        continue;
                    }
                }
            } else {
                // 集成脚本也加载没有 `pyvenv.cfg` 的 conda 环境，同样要先询问。
                let found = |venv: &PathBuf| {
                    winc_backend::fs::is_file(venv.join("pyvenv.cfg"))
                        || winc_backend::fs::is_dir(venv.join("conda-meta"))
                };
                candidates.into_iter().find(found)
            };
            let Some(venv) = venv else {
                choices.push(TermPython::Found);
                continue;
            };
            // 只有同意被长期记录（记为 1）；拒绝只在本次运行中有效，不会永久关闭这个环境的加载。
            if self.terminal.python_declined.contains(&venv) {
                choices.push(TermPython::Off);
            } else if self.state.trusted_repo(&venv) == Some(1) || self.window.handle.is_none() {
                choices.push(TermPython::Found);
            } else {
                self.ask_python_environment(venv);
                return None;
            }
        }
        Some(choices)
    }

    /// 询问是否为终端加载 Python 环境 `venv`。
    fn ask_python_environment(&mut self, venv: PathBuf) {
        let message = winc_i18n::t!("terminal-python-confirm");
        let path = venv.display().to_string();
        let detail = winc_i18n::t!("terminal-python-confirm-detail", path = path);
        use crate::app::lifecycle::alert::AlertButton;
        let buttons = vec![
            AlertButton::new(winc_i18n::t!("terminal-python-confirm-action")),
            AlertButton::cancel(winc_i18n::t!("terminal-python-confirm-decline")),
        ];
        let asked = venv.clone();
        let shown = self.show_alert(message, &detail, buttons, None, move |index, _| {
            Some(UserEvent::PythonEnvironment(asked.clone(), index == 0))
        });
        // 提示框暂时无法弹出（已有别的提示框）时不记录，下一次排版再问。
        if shown {
            self.terminal.python_asking = Some(venv);
        }
    }

    /// 提示框中回答了是否加载 Python 环境 `venv`，然后建等着的标签。
    ///
    /// 同意长期记录，同一个环境不再询问；拒绝只记到本次运行结束。
    pub(crate) fn answered_python_environment(&mut self, venv: PathBuf, load: bool) {
        if load {
            self.terminal
                .python_declined
                .retain(|declined| *declined != venv);
            self.update_state(move |state| state.trust_repo(&venv, 1));
        } else if !self.terminal.python_declined.contains(&venv) {
            self.terminal.python_declined.push(venv);
        }
        self.terminal.python_asking = None;
        self.relayout();
        self.request_redraw();
    }
}
