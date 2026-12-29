//! 调试时在终端中运行的命令：开始调试之前的构建，和调试适配器请求启动的程序。

use std::path::Path;

use winc_config::RunConfig;

use super::script::program_word;
use super::{RunEntry, ShellKind, launch_kind, remote};
use crate::app::App;
use crate::app::terminal::TermTab;
use crate::app::terminal::helper::{Integration, default_shell_applies, launch, os_bytes};

/// 检查环境变量名是否只含 ASCII 字母、数字和下划线，用于安全拼接取消环境变量的 shell 语句。
fn valid_env_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// 返回在目录 `folder` 中运行 `config` 的临时配置，不写入配置文件。
fn entry(folder: &Path, config: RunConfig) -> RunEntry {
    RunEntry {
        folder: folder.to_path_buf(),
        config,
        detected: false,
        install: None,
        plugin: None,
        debug: true,
        code: false,
    }
}

impl App {
    /// 在终端中运行命令行 `command`，标签名为 `name`，工作目录为 `folder`。
    pub(in crate::app) fn run_debug_build(&mut self, folder: &Path, name: String, command: String) {
        let config = RunConfig {
            name,
            command,
            ..RunConfig::default()
        };
        self.start_run(entry(folder, config));
    }

    /// 在项目 `folder` 所在主机的终端中启动被调试的程序：`args` 的第一项是程序，`cwd` 是工作目录，
    /// `env` 中值为 `None` 的变量会从子进程环境中移除，写法与运行配置中的相同。
    pub(in crate::app) fn run_debuggee(
        &mut self,
        folder: &Path,
        name: String,
        args: &[String],
        cwd: String,
        env: Vec<(String, Option<String>)>,
    ) {
        let Some((program, rest)) = args.split_first() else {
            return;
        };
        let shell = self.config.terminal_shell.as_deref();
        let kind = remote::host_kind(folder).unwrap_or_else(|| {
            let windows = cfg!(windows);
            let dir = os_bytes(folder.join(&cwd).as_os_str());
            let shell = shell.filter(|_| default_shell_applies(&dir, windows));
            launch_kind(&launch(shell, dir, windows, Integration::Off), windows)
        });
        let mut set = Vec::new();
        let mut unset = Vec::new();
        for (key, value) in env {
            match value {
                Some(value) => set.push((key, value)),
                None if valid_env_name(&key) => unset.push(key),
                None => {}
            }
        }
        let (command, args) = if unset.is_empty() {
            (program_word(program, kind), rest.to_vec())
        } else {
            match kind {
                ShellKind::Posix | ShellKind::Fish | ShellKind::Wsl => {
                    let mut all: Vec<String> = unset
                        .into_iter()
                        .flat_map(|key| ["-u".to_owned(), key])
                        .collect();
                    all.push(program.to_owned());
                    all.extend(rest.iter().cloned());
                    ("env".to_owned(), all)
                }
                ShellKind::PowerShell => {
                    let vars = unset
                        .into_iter()
                        .map(|key| format!("Env:{key}"))
                        .collect::<Vec<_>>()
                        .join(",");
                    let command = format!(
                        "Remove-Item {vars} -ErrorAction SilentlyContinue; {}",
                        program_word(program, kind)
                    );
                    (command, rest.to_vec())
                }
                ShellKind::Cmd => {
                    let prefix = unset
                        .into_iter()
                        .map(|key| format!("set \"{key}=\" & "))
                        .collect::<String>();
                    (
                        format!("{prefix}{}", program_word(program, kind)),
                        rest.to_vec(),
                    )
                }
                ShellKind::Nu => {
                    let command = format!(
                        "hide-env -i {}; {}",
                        unset.join(" "),
                        program_word(program, kind)
                    );
                    (command, rest.to_vec())
                }
            }
        };
        let config = RunConfig {
            name,
            command,
            args,
            cwd: Some(cwd),
            env: set,
            ..RunConfig::default()
        };
        // 程序在新的终端标签中运行，调试标签原本显示着时保持显示。
        let shown = self.debug_tab_shown();
        self.start_run(entry(folder, config));
        if shown {
            self.show_debug_tab();
        }
    }

    /// 停止在 `folder` 中运行的名为 `name` 的命令，标签保留，还在等待启动时不再启动。
    pub(in crate::app) fn stop_debug_run_tab(&mut self, folder: &Path, name: &str) {
        let config = RunConfig {
            name: name.to_owned(),
            ..RunConfig::default()
        };
        let entry = entry(folder, config);
        (self.terminal.run_queue).retain(|start| !start.entry.matches(&entry));
        self.stop_config(&entry);
    }

    /// 在 `folder` 中运行的名为 `name` 的命令还在运行或等待启动。
    pub(in crate::app) fn run_tab_pending(&self, folder: &Path, name: &str) -> bool {
        let ours = |run: &RunEntry| run.debug && run.folder == folder && run.config.name == name;
        let t = &self.terminal;
        let mut panes = t.all_tabs().flat_map(TermTab::panes);
        (t.run_queue.iter()).any(|start| ours(&start.entry))
            || !t.crashed
                && panes.any(|tab| tab.ended.is_none() && tab.run.as_ref().is_some_and(ours))
    }

    /// 终端标签 `id` 是在 `folder` 中运行的名为 `name` 的命令，且不是用户停止的。
    pub(in crate::app) fn is_run_tab(&mut self, id: u16, folder: &Path, name: &str) -> bool {
        let tab = self.terminal.by_id(id).filter(|tab| !tab.rerun);
        (tab.and_then(|tab| tab.run.as_ref()))
            .is_some_and(|run| run.debug && run.folder == folder && run.config.name == name)
    }
}
