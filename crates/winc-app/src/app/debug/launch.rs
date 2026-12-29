//! 调试适配器的启动：选择适配器、拼出启动参数，并在项目所在的主机上运行适配器。

use std::io;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use winc_config::Json;
use winc_config::plugin::{Debugger, Interpreter, Platform};
use winc_editor::shell::{LspPlace, Shell, lsp_local_path, lsp_native_path};
use winc_lsp::dap::Client;

use super::DebugEntry;
use crate::app::plugins::program_platform;
use crate::app::{App, UserEvent};

/// 插件提供的一个调试适配器。
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Adapter {
    /// 清单中的声明。
    pub declared: Arc<Debugger>,
    /// 代入设置后的命令，依次尝试。
    pub commands: Vec<String>,
    /// 适用的语言的标识。
    pub languages: Vec<&'static str>,
    /// 来自官方插件：命令与用户自定义的命令一样查找，在 Windows 上可以是 `.cmd` 包装脚本。
    pub official: bool,
    /// 插件声明的本地程序目录（如 `node_modules/.bin`）。
    pub bins: Option<Arc<[String]>>,
    /// 启动适配器时附加的环境变量。
    pub env: Vec<(String, String)>,
    /// 启动适配器时使用的项目的解释器，没有找到时不设置。每次会话各有一个。
    pub interpreter: Arc<OnceLock<PathBuf>>,
}

impl Adapter {
    /// 除适用的语言外，是否与 `other` 相同。
    pub(in crate::app) fn same_program(&self, other: &Self) -> bool {
        self.declared == other.declared
            && self.commands == other.commands
            && self.bins == other.bins
            && self.env == other.env
    }

    /// 是否适用于标识为 `language` 的语言。
    pub(super) fn debugs(&self, language: &str) -> bool {
        self.languages.contains(&language)
    }

    /// 返回在目录 `folder` 所在的主机上安装适配器的命令，没有时为空。
    pub(super) fn install_command(&self, folder: &Path) -> String {
        if let Some(program) = self.interpreter.get()
            && let Some(interpreter) = &self.declared.interpreter
        {
            if interpreter.install_args.is_empty() {
                return String::new();
            }
            let program = program.to_string_lossy();
            let quote = if program.contains(' ') { "\"" } else { "" };
            let args = interpreter.install_args.join(" ");
            return format!("{quote}{program}{quote} {args}");
        }
        // 远端 Windows 主机的主目录无法得知，命令安装的位置不会被查找。
        if on_windows(folder) && winc_backend::is_remote(folder) {
            return String::new();
        }
        let install = self.declared.install.as_ref();
        let install = install.and_then(|install| install.on(host_platform(folder)));
        install.unwrap_or_default().to_owned()
    }
}

/// 返回目录 `folder` 所在主机的系统，未知时为 `None`。Windows 主机的系统可以由路径得知。
fn host_platform(folder: &Path) -> Option<Platform> {
    program_platform(Some(folder)).or_else(|| on_windows(folder).then_some(Platform::Windows))
}

/// 目录 `folder` 是否在 Windows 主机上。
fn on_windows(folder: &Path) -> bool {
    winc_backend::host_path::from_windows_text(&host_text(folder)).is_some()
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
    let declared = &adapter.declared;
    let mut arguments = declared.common.clone();
    if !entry.config.attach {
        arguments.extend(declared.arguments.clone());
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
        if let Some(variable) = &declared.import_variable {
            let markers = &declared.root_markers;
            let target = entry.target.as_deref();
            add_import_roots(&mut arguments, (variable, markers), folder, target);
        }
    }
    if declared.env_list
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

/// 从程序 `target` 向上查找含有 `markers` 之一的项目目录。给出 `ceiling` 时不越过该目录，在远端
/// 路径不可于界面线程阻塞查询时跳过磁盘探测。
pub(super) fn project_root(
    markers: &[String],
    target: &Path,
    ceiling: Option<&Path>,
) -> Option<PathBuf> {
    if winc_backend::is_remote(target) && !winc_backend::remote::may_block() {
        return None;
    }
    let home = std::env::home_dir();
    for dir in target.parent()?.ancestors() {
        if let Some(ceiling) = ceiling
            && !dir.starts_with(ceiling)
        {
            break;
        }
        if ceiling.is_none() && (dir.parent().is_none() || home.as_deref() == Some(dir)) {
            break;
        }
        if markers
            .iter()
            .any(|marker| winc_backend::fs::exists(dir.join(marker)))
        {
            return Some(dir.to_path_buf());
        }
    }
    None
}

/// 从启动配置中的 `program`（不含未展开变量的相对或绝对路径）或触发调试的当前文件 `target`
/// 定位工作区 `folder` 内由 `markers` 标记的子项目根目录。
fn target_root(
    markers: &[String],
    folder: &Path,
    program: Option<&str>,
    target: Option<&Path>,
) -> Option<PathBuf> {
    let script = program
        .filter(|p| !p.is_empty() && !p.contains("${"))
        .map(|p| match rooted(p) {
            true => app_path(folder, p),
            false => winc_backend::join(folder, p),
        });
    script
        .as_deref()
        .or(target)
        .and_then(|file| project_root(markers, file, Some(folder)))
}

/// 在启动参数的环境变量 `variable` 中加入 `markers` 标记的项目目录、工作目录和打开的目录，使直接按
/// 路径运行的子目录中的脚本（如 `tests/test_example.py`）可以导入项目中的模块。用户在配置的 `env`
/// 中为该变量写的路径保留在最前。
fn add_import_roots(
    arguments: &mut std::collections::BTreeMap<String, Json>,
    (variable, markers): (&str, &[String]),
    folder: &Path,
    target: Option<&Path>,
) {
    let windows = on_windows(folder);
    let (sep, sep_str) = if windows { (';', ";") } else { (':', ":") };
    let same = |a: &str, b: &str| {
        if windows {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    let mut roots = Vec::new();
    let program = arguments.get("program").and_then(Json::as_str);
    if let Some(subroot) = target_root(markers, folder, program, target) {
        roots.push(host_text(&subroot));
    }
    if let Some(cwd) = arguments.get("cwd").and_then(Json::as_str)
        && !cwd.is_empty()
        && !roots.iter().any(|existing| same(existing, cwd))
    {
        roots.push(cwd.to_owned());
    }
    let folder_host = host_text(folder);
    if !folder_host.is_empty() && !roots.iter().any(|existing| same(existing, &folder_host)) {
        roots.push(folder_host);
    }
    if roots.is_empty() {
        return;
    }
    if !matches!(arguments.get("env"), Some(Json::Object(_))) {
        if arguments.contains_key("env") {
            return;
        }
        arguments.insert("env".into(), Json::Object(Default::default()));
    }
    let Some(Json::Object(env)) = arguments.get_mut("env") else {
        return;
    };
    let key = env
        .keys()
        .find(|name| same(name, variable))
        .cloned()
        .unwrap_or_else(|| variable.to_owned());
    let mut parts: Vec<String> = env
        .get(&key)
        .and_then(Json::as_str)
        .map(|existing| {
            existing
                .split(sep)
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for root in roots {
        if !parts.iter().any(|existing| same(existing, &root)) {
            parts.push(root);
        }
    }
    env.insert(key, Json::String(parts.join(sep_str)));
}

/// 返回目录 `root` 中 `paths` 里第一个存在的解释器，没有时返回 `None`。读取磁盘，在后台线程上调用。
fn find_interpreter(paths: &[String], root: &Path) -> Option<PathBuf> {
    let at = |path: &String| {
        let parts = path.split('/');
        parts.fold(root.to_path_buf(), |dir, part| {
            winc_backend::join(&dir, part)
        })
    };
    (paths.iter().map(at)).find(|path| winc_backend::fs::exists(path))
}

/// 返回在目录 `root` 所在主机上运行适配器的程序和参数：依次尝试 `commands`，取第一个能找到的。
///
/// 官方插件的适配器与用户自定义命令按常规规则查找（支持 Windows 的 `.cmd`/`.bat` 包装脚本），
/// `plugin` 为真时按插件规则并优先查找 `bins`。不知道用户的主目录时跳过参数在主目录下的命令，脚本
/// 入口文件不存在时也跳过，避免启动解释器后才报找不到脚本。
///
/// # Errors
///
/// 一个程序也找不到时返回第一个错误，其中是首选命令的程序名。
fn resolve(
    shell: &Shell,
    root: &Path,
    commands: &[String],
    plugin: bool,
    bins: Option<&[String]>,
) -> io::Result<(PathBuf, Vec<String>)> {
    let mut error = None;
    for command in commands {
        let found = if plugin {
            shell
                .lsp_plugin_program("debug", root, command, bins)
                .map(|(program, args, _)| (program, args))
        } else {
            shell.lsp_program(&Default::default(), "debug", root, Some(command), &[])
        };
        match found {
            Ok((_, args)) if args.iter().any(|arg| arg.starts_with("~/")) => {}
            Ok((_, args))
                if args.first().is_some_and(|arg| {
                    arg.ends_with(".js") && !winc_backend::fs::exists(app_path(root, arg))
                }) => {}
            Ok((program, args)) => return Ok((program, args)),
            Err(failed) => error = error.or(Some(failed)),
        }
    }
    Err(error.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
}

impl App {
    /// 返回已安装的插件在目录 `folder` 中可用的适配器：官方插件的在其他插件之后，同类型的只取优先
    /// 的一个。
    pub(super) fn installed_adapters(&self, folder: &Path) -> impl Iterator<Item = &Adapter> {
        let platform = host_platform(folder);
        let plugins = self.contributions().into_iter();
        plugins.flat_map(move |found| found.debug_adapters(platform))
    }

    /// 返回已安装的插件中类型为 `name` 的适配器首选的命令，没有时为空。
    pub(crate) fn debug_adapter_command(&self, name: &str) -> &str {
        (self.installed_adapters(Path::new("")))
            .find(|adapter| adapter.declared.name == name)
            .and_then(|adapter| adapter.commands.first())
            .map_or("", String::as_str)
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
        let declared = Arc::clone(&adapter.declared);
        let interpreter = declared.interpreter.as_ref().filter(|_| custom.is_none());
        let chosen = interpreter.and_then(|found| self.chosen_interpreter(&found.language));
        let interpreter = interpreter.cloned();
        let plugin = !adapter.official && custom.is_none();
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
        let program = entry
            .config
            .arguments
            .get("program")
            .and_then(Json::as_str)
            .map(str::to_owned);
        let target = entry.target.clone();
        let dir = root.clone();
        Client::start(
            dir,
            adapter.declared.port,
            connect,
            move || {
                let find = |Interpreter { paths, args, .. }: Interpreter| {
                    let markers = &declared.root_markers;
                    let path = chosen.or_else(|| {
                        target_root(markers, &root, program.as_deref(), target.as_deref())
                            .and_then(|subroot| find_interpreter(&paths, &subroot))
                            .or_else(|| find_interpreter(&paths, &root))
                    })?;
                    Some((PathBuf::from(host_text(&path)), args))
                };
                let (program, args) = match interpreter.and_then(find) {
                    Some((path, args)) => {
                        let _ = used.set(path.clone());
                        (path, args)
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
