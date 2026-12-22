//! 调试适配器的启动：选择适配器、拼出启动参数，并在项目所在的主机上运行适配器。

use std::io;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use winc_config::Json;
use winc_config::plugin::Debugger;
use winc_editor::shell::{LspPlace, Shell, lsp_local_path, lsp_native_path};
use winc_lsp::dap::{self, Client};

use super::DebugEntry;
use crate::app::{App, UserEvent};

/// 一个可用的调试适配器，来自内置的列表或插件。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Adapter {
    /// 调试配置中 `type` 的值。
    pub name: String,
    /// 依次尝试的命令。
    pub commands: Vec<String>,
    /// 适用的语言的标识。
    pub languages: Vec<String>,
    /// 经适配器监听的端口交换消息，否则经标准输入输出。
    pub port: bool,
    /// 默认的启动参数，为对象。
    pub defaults: Json,
    /// 启动和附加时都有的参数，为对象。
    pub common: Json,
    /// 没有调试配置时调试当前文件的 `program` 参数。
    pub runs_file: Option<String>,
    /// 环境变量写成 `名=值` 的数组。
    pub env_list: bool,
    /// 安装适配器的命令，可以为空。
    pub install: &'static str,
    /// Windows 上安装适配器的命令，可以为空。
    pub install_windows: &'static str,
    /// 适配器运行在项目的 Python 解释器中。
    pub python: bool,
    /// 来自插件的适配器：按插件规则解析命令并优先查找 `bins`。
    pub plugin: bool,
    /// 插件声明的本地程序目录（如 `node_modules/.bin`）。
    pub bins: Option<Arc<[String]>>,
    /// 启动适配器时附加的环境变量。
    pub env: Vec<(String, String)>,
    /// 启动适配器时使用的项目的解释器，没有找到时不设置。
    pub interpreter: Arc<OnceLock<PathBuf>>,
}

impl From<&dap::Adapter> for Adapter {
    fn from(adapter: &dap::Adapter) -> Self {
        let owned = |list: &[&str]| list.iter().map(|&text| text.to_owned()).collect();
        Self {
            name: adapter.name.to_owned(),
            commands: owned(adapter.commands),
            languages: owned(adapter.languages),
            port: adapter.port,
            defaults: Json::parse(adapter.defaults).unwrap_or(Json::Null),
            common: Json::parse(adapter.common).unwrap_or(Json::Null),
            runs_file: adapter.runs_file.map(str::to_owned),
            env_list: adapter.env_list,
            install: adapter.install,
            install_windows: adapter.install_windows,
            python: adapter.name == "python",
            plugin: false,
            bins: None,
            env: Vec::new(),
            interpreter: Arc::default(),
        }
    }
}

impl Adapter {
    /// 返回插件为语言 `language` 声明的适配器 `debugger`，`command` 是代入设置后的命令行。
    pub(in crate::app) fn from_plugin(
        debugger: &Debugger,
        language: &str,
        command: String,
        bins: Option<Arc<[String]>>,
        env: Vec<(String, String)>,
    ) -> Self {
        Self {
            name: debugger.name.clone(),
            commands: vec![command],
            languages: vec![language.to_owned()],
            port: debugger.port,
            defaults: Json::Object(debugger.arguments.clone()),
            common: Json::Null,
            runs_file: debugger.program.clone(),
            env_list: false,
            install: "",
            install_windows: "",
            python: false,
            plugin: true,
            bins,
            env,
            interpreter: Arc::default(),
        }
    }

    /// 返回在目录 `folder` 所在的主机上安装适配器的命令，没有时为空。
    pub(super) fn install_command(&self, folder: &Path) -> String {
        if let Some(python) = self.interpreter.get() {
            let python = python.to_string_lossy();
            let quote = if python.contains(' ') { "\"" } else { "" };
            return format!("{quote}{python}{quote} -m pip install debugpy");
        }
        let windows = winc_backend::host_path::from_windows_text(&host_text(folder)).is_some();
        match windows {
            false => self.install,
            // 远端 Windows 主机的主目录无法得知，命令安装的位置不会被查找。
            true if winc_backend::is_remote(folder) => "",
            true => self.install_windows,
        }
        .to_owned()
    }
}

/// 返回路径 `path` 在其所在主机上的写法，Windows 主机上为带盘符的路径。
pub(super) fn host_text(path: &Path) -> String {
    (winc_backend::locate(path))
        .and_then(|at| winc_backend::host_path::windows_text(&at.path))
        .unwrap_or_else(|| lsp_native_path(path))
}

/// 把目录 `folder` 所在主机上的路径 `text` 换算为本程序的路径。
pub(super) fn app_path(folder: &Path, text: &str) -> PathBuf {
    if let Some(at) = winc_backend::locate(folder)
        && let Some(wire) = winc_backend::host_path::from_windows_text(text)
    {
        return winc_backend::virtual_path(&at.target, &wire);
    }
    lsp_local_path(folder, Path::new(text))
}

/// 返回适配器给出的工作目录 `cwd` 在运行配置中的写法：远端主机上的绝对路径以 `/` 开头，其余换算为
/// 本程序的路径。
pub(super) fn run_cwd(folder: &Path, cwd: &str) -> String {
    if cwd.is_empty() {
        return ".".to_owned();
    }
    if winc_backend::locate(folder).is_some() {
        let wire = winc_backend::host_path::from_windows_text(cwd);
        return match wire {
            Some(wire) => String::from_utf8_lossy(&wire).into_owned(),
            None => cwd.to_owned(),
        };
    }
    app_path(folder, cwd).to_string_lossy().into_owned()
}

/// 是否是主机上的绝对路径或用户主目录下的路径。
fn rooted(text: &str) -> bool {
    text.starts_with(['/', '~'])
        || Path::new(text).is_absolute()
        || winc_backend::host_path::from_windows_text(text).is_some()
}

/// 把 `value` 各字符串中的变量换成 `variables` 中的值，每项是（变量，值）。
fn expand(value: &mut Json, variables: &[(&str, String)]) {
    match value {
        Json::String(text) => {
            for (name, value) in variables {
                if text.contains(name) {
                    *text = text.replace(name, value);
                }
            }
        }
        Json::Array(items) => items.iter_mut().for_each(|item| expand(item, variables)),
        Json::Object(items) => (items.values_mut()).for_each(|item| expand(item, variables)),
        Json::Null | Json::Bool(_) | Json::Number(_) => {}
    }
}

/// 检查 `value` 中是否引用了依赖当前文件的变量（`${file}` 或 `${fileDirname}`）。
fn uses_file_variable(value: &Json) -> bool {
    match value {
        Json::String(text) => text.contains("${file}") || text.contains("${fileDirname}"),
        Json::Array(items) => items.iter().any(uses_file_variable),
        Json::Object(items) => items.values().any(uses_file_variable),
        Json::Null | Json::Bool(_) | Json::Number(_) => false,
    }
}

/// 返回按配置 `entry` 启动程序的参数，为 JSON 对象的原文。配置引用了当前文件变量但没有打开的文件时
/// 返回 `None`。
///
/// 默认参数由 `adapter` 给出，配置中的同名参数优先。相对的 `program` 和 `cwd` 相对于配置所属的
/// 目录，没有 `cwd` 时为该目录。
pub(super) fn launch_arguments(adapter: &Adapter, entry: &DebugEntry) -> Option<String> {
    let folder = &entry.folder;
    let mut arguments = adapter.common.as_object().cloned().unwrap_or_default();
    if !entry.config.attach
        && let Json::Object(defaults) = &adapter.defaults
    {
        arguments.extend(defaults.clone());
    }
    arguments.extend(entry.config.arguments.clone());
    if entry.target.is_none() && arguments.values().any(uses_file_variable) {
        return None;
    }
    let mut variables = vec![("${workspaceFolder}", host_text(folder))];
    if let Some(file) = &entry.target {
        variables.push(("${file}", host_text(file)));
        let dir = file.parent().unwrap_or(folder);
        variables.push(("${fileDirname}", host_text(dir)));
    }
    arguments
        .values_mut()
        .for_each(|value| expand(value, &variables));
    for key in ["program", "cwd"] {
        if let Some(Json::String(path)) = arguments.get_mut(key)
            && !rooted(path)
        {
            *path = host_text(&winc_backend::join(folder, path));
        }
    }
    if !entry.config.attach {
        (arguments.entry("cwd".into())).or_insert_with(|| Json::String(host_text(folder)));
    }
    if adapter.env_list
        && let Some(env) = arguments.get_mut("env")
        && let Json::Object(items) = env
    {
        let items = (items.iter())
            .map(|(name, value)| format!("{name}={}", value.as_str().unwrap_or_default()))
            .map(Json::String)
            .collect();
        *env = Json::Array(items);
    }
    let request = if entry.config.attach {
        "attach"
    } else {
        "launch"
    };
    arguments.insert("request".into(), Json::String(request.into()));
    (arguments.entry("name".into())).or_insert_with(|| Json::String(entry.config.name.clone()));
    Some(Json::Object(arguments).compact())
}

/// 返回目录 `root` 中虚拟环境的解释器，没有时返回 `None`。读取磁盘，在后台线程上调用。
fn venv_python(root: &Path) -> Option<PathBuf> {
    [".venv", "venv"].into_iter().find_map(|name| {
        let dir = root.join(name);
        let mut candidates = ["bin/python", "Scripts/python.exe"]
            .map(|p| dir.join(p))
            .into_iter();
        candidates.find(|path| winc_backend::fs::exists(path))
    })
}

/// 返回在目录 `root` 所在主机上运行适配器的程序和参数：依次尝试 `commands`，取第一个能找到的。
///
/// 内置适配器与用户自定义命令按常规规则查找（支持 Windows 的 `.cmd`/`.bat` 包装脚本），插件适配器按
/// 插件规则并优先查找 `bins`。不知道用户的主目录时跳过参数在主目录下的命令，脚本入口文件不存在时也
/// 跳过，避免启动解释器后才报找不到脚本。
///
/// # Errors
///
/// 一个程序也找不到时返回最后一个错误。
fn resolve(
    shell: &Shell,
    root: &Path,
    commands: &[String],
    plugin: bool,
    bins: Option<&[String]>,
) -> io::Result<(PathBuf, Vec<String>)> {
    let mut error = io::Error::from(io::ErrorKind::NotFound);
    for command in commands {
        let found = if plugin {
            shell
                .lsp_plugin_program("debug", root, command, bins)
                .map(|(program, args, _)| (program, args))
        } else {
            shell.lsp_program("debug", root, Some(command), &[])
        };
        match found {
            Ok((_, args)) if args.iter().any(|arg| arg.starts_with("~/")) => {
                error = io::Error::from(io::ErrorKind::NotFound);
            }
            Ok((_, args))
                if args.first().is_some_and(|arg| {
                    arg.ends_with(".js") && !winc_backend::fs::exists(app_path(root, arg))
                }) =>
            {
                error = io::Error::from(io::ErrorKind::NotFound);
            }
            Ok((program, args)) => return Ok((program, args)),
            Err(failed) => error = failed,
        }
    }
    Err(error)
}

impl App {
    /// 返回目录 `folder` 中可用的适配器：内置的在前，插件的在后。
    pub(super) fn debug_adapters(&self, folder: &Path) -> impl Iterator<Item = Adapter> {
        let plugins = self.contributions().into_iter();
        (dap::ADAPTERS.iter().map(Adapter::from)).chain(
            plugins
                .flat_map(|found| found.debug_adapters(folder))
                .cloned(),
        )
    }

    /// 返回代替配置 `entry` 的默认适配器的命令：配置中的 `adapter` 优先，其次是用户设置中的命令。
    /// 用户设置中的命令只用于本机的目录。
    pub(super) fn custom_adapter(&self, entry: &DebugEntry) -> Option<String> {
        let config = &entry.config;
        config.command.clone().or_else(|| {
            let local = LspPlace::of(&entry.folder) == LspPlace::Local;
            let command = self.config.debug_adapters.get(&config.adapter);
            command.filter(|_| local).cloned()
        })
    }

    /// 在后台启动配置 `entry` 的适配器 `adapter`，返回会话的连接。
    ///
    /// # Errors
    ///
    /// 无法创建线程时返回错误。
    pub(super) fn connect_debugger(
        &self,
        adapter: &Adapter,
        entry: &DebugEntry,
    ) -> io::Result<Client> {
        let root = entry.folder.clone();
        let shell = self.format.formatter.shell().clone();
        let custom = self.custom_adapter(entry);
        let chosen = self.chosen_python();
        let python = adapter.python && custom.is_none();
        let plugin = adapter.plugin && custom.is_none();
        let bins = adapter.bins.clone();
        let env = if custom.is_none() {
            adapter.env.clone()
        } else {
            Vec::new()
        };
        let commands = custom.map_or_else(|| adapter.commands.clone(), |command| vec![command]);
        let used = Arc::clone(&adapter.interpreter);
        let host = root.clone();
        let connect = Arc::new(move |port| match winc_backend::locate(&host) {
            Some(at) => winc_backend::remote::open_port(&at.target, port),
            None => TcpStream::connect(("127.0.0.1", port)),
        });
        let proxy = self.link.proxy.clone();
        let dir = root.clone();
        Client::start(
            dir,
            adapter.port,
            connect,
            move || {
                let interpreter = (python.then_some(()))
                    .and_then(|()| chosen.or_else(|| venv_python(&root)))
                    .map(|path| PathBuf::from(host_text(&path)));
                let (program, args) = match interpreter {
                    Some(python) => {
                        let _ = used.set(python.clone());
                        (python, vec!["-m".into(), "debugpy.adapter".into()])
                    }
                    None => resolve(&shell, &root, &commands, plugin, bins.as_deref())?,
                };
                shell.lsp_launch(&root, &program, &args, &env)
            },
            move || {
                if let Some(proxy) = &proxy {
                    let _ = proxy.send_event(UserEvent::Debug);
                }
            },
        )
    }
}
