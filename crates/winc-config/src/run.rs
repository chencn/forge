//! 项目的运行配置：`root` 下的 `.winc/run.json`，由用户编辑，可以随仓库共享。
//!
//! 文件内容来自项目仓库，不可信：这里只负责解析和校验，运行前是否询问用户由调用方决定（见
//! [`RunConfig::approval`]）。

use std::path::{Path, PathBuf};

use winc_i18n::t;

use crate::json::Json;
use crate::{
    ConfigProblem,
    problem::{self, Problems},
};

mod debug;
mod detect;
mod draft;

pub use debug::DebugConfig;
use debug::debug_config;
pub(crate) use debug::{DEBUG, DEBUG_FIELDS};
use detect::{detect_commands, detect_configs};
pub use detect::python_tool;
pub use draft::{DebugDraft, add_debug_config, debug_draft, drafts_debug};

/// 一个运行配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunConfig {
    /// 名字，在同一个文件中唯一。
    pub name: String,
    /// 交给 shell 执行的命令行。
    pub command: String,
    /// 追加在命令行之后的参数，每项按原样传给程序。
    pub args: Vec<String>,
    /// 工作目录，相对路径相对于打开的目录；`None` 表示打开的目录。
    pub cwd: Option<String>,
    /// 额外的环境变量，每项是（键，值），按键排序。
    pub env: Vec<(String, String)>,
}

impl RunConfig {
    /// 返回运行内容的原文：用户同意运行后记下，命令、参数、目录或环境变量改变时重新询问。
    ///
    /// 名字不在其中。各部分前面记有种类和个数，每项前面记有长度：内容在相邻的项、参数与环境
    /// 变量之间移动时原文不同。
    pub fn approval(&self) -> String {
        let mut text = String::new();
        let mut add = |item: &str| {
            text.push_str(&item.len().to_string());
            text.push(':');
            text.push_str(item);
        };
        add(&self.command);
        add(self.cwd.as_deref().unwrap_or_default());
        add(&format!("args {}", self.args.len()));
        self.args.iter().for_each(|arg| add(arg));
        add(&format!("env {}", self.env.len()));
        for (key, value) in &self.env {
            add(key);
            add(value);
        }
        text
    }
}

/// 返回运行配置文件的路径。
pub fn run_configs_path(root: &Path) -> PathBuf {
    root.join(".winc").join("run.json")
}

/// 一个运行配置文件中可用的运行配置、调试配置和遇到的问题。
pub type LoadedConfigs = (Vec<RunConfig>, Vec<DebugConfig>, Vec<ConfigProblem>);

/// 读取 `root` 的运行配置和调试配置，返回可用的配置和遇到的问题。
///
/// 文件不存在时各项都为空。单项无效时跳过该项，其余仍可使用。`root` 可以在远端主机上，这时读取
/// 那台主机上的文件，要等待网络。
pub fn load_run_configs(root: &Path) -> LoadedConfigs {
    let path = run_configs_path(root);
    match winc_backend::fs::read_to_string(&path) {
        Ok(text) => parse_run_configs(&path, &text),
        Err(e) if winc_backend::fs::is_absent(&e) => LoadedConfigs::default(),
        Err(e) => {
            let problem = t!("config-run-read-failed", error = e.to_string());
            let problems = vec![ConfigProblem::file(&path, problem)];
            (Vec::new(), Vec::new(), problems)
        }
    }
}

/// `path` 变化时是否要重新识别项目的命令：它是项目根目录 `root` 下的标记文件。只比较路径，不
/// 访问文件。
pub fn affects_detected_configs(root: &Path, path: &Path) -> bool {
    detect::is_marker(root, path)
}

/// 返回从项目文件识别出的配置：没有配置文件时直接提供，不往项目里写文件。`root` 在远端主机上时
/// 读取那台主机上的项目文件，要等待网络。
pub fn detected_run_configs(root: &Path) -> Vec<RunConfig> {
    detect_configs(root)
}

/// 配置文件不存在时新建，内容按项目类型生成；已存在时不改动。返回是否新建了文件。
///
/// `root` 在远端主机上时在那台主机上新建，要等待网络：文件由那台主机以不覆盖的方式创建，期间
/// 有别处建好同名文件时同样不改动。
///
/// # Errors
///
/// 无法创建目录或写入文件时返回对应的 `std::io::Error`。`root` 在远端主机上时还有连接的错误。
pub fn create_run_configs(root: &Path) -> std::io::Result<bool> {
    if winc_backend::fs::exists(run_configs_path(root)) {
        return Ok(false);
    }
    create(root, &template(root, None))
}

/// 以内容 `text` 新建 `root` 的配置文件，返回是否新建了文件，见 [`create_run_configs`]。
fn create(root: &Path, text: &str) -> std::io::Result<bool> {
    let path = run_configs_path(root);
    if winc_backend::is_remote(root) {
        if let Some(dir) = path.parent() {
            winc_backend::fs::create_dir_all(dir)?;
        }
        return match winc_backend::fs::create_new(&path, text.as_bytes()) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
            Err(e) => Err(e),
        };
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::files::write_atomic(&path, text)?;
    Ok(true)
}

/// 返回新建配置文件的内容，每项都写明全部字段，便于修改。
///
/// 认出项目类型时列出常用命令，否则是一个各 shell 都能运行的示例，不冒充项目的命令。`debug` 是
/// 调试配置的原文，为 `None` 时写入注释掉的示例。
fn template(root: &Path, debug: Option<&str>) -> String {
    let string = |text: &str| Json::String(text.to_owned()).compact();
    let note = t!("config-run-template-note");
    let mut commands = detect_commands(root);
    if commands.is_empty() {
        commands.push(("example".to_owned(), "echo \"Hello from Winc\"".to_owned()));
    }
    let items = commands.iter().map(|(name, command)| {
        let (name, command) = (string(name), string(command));
        [
            format!("    {{\n      \"name\": {name},\n"),
            format!("      \"command\": {command},\n"),
            "      \"args\": [],\n      \"cwd\": \".\",\n".to_owned(),
            "      \"env\": {}\n    }".to_owned(),
        ]
        .concat()
    });
    let items = items.collect::<Vec<_>>().join(",\n");
    let debug = match debug {
        Some(entry) => format!("  \"{DEBUG}\": [\n{entry}\n  ],\n"),
        None => {
            let example = DebugDraft {
                name: "main".to_owned(),
                build: Some("clang -g main.c -o main.out".to_owned()),
                program: Some("main.out".to_owned()),
            };
            let note = t!("config-debug-template-note");
            let example = example.text("  //   ");
            format!("  // {note}\n  // \"{DEBUG}\": [\n{example}\n  // ],\n")
        }
    };
    format!("{{\n{debug}  // {note}\n  \"configurations\": [\n{items}\n  ]\n}}\n")
}

/// 解析运行配置和调试配置，独立检查每一项的所有字段。
pub fn parse_run_configs(path: &Path, source: &str) -> LoadedConfigs {
    let root = match problem::root(path, source) {
        Ok(root) => root,
        Err(problems) => return (Vec::new(), Vec::new(), problems),
    };
    let mut pending = problem::Pending::default();
    let mut problems = pending.root();
    let mut configs: Vec<RunConfig> = Vec::new();
    let mut debug: Vec<DebugConfig> = Vec::new();
    for (key, value) in root.as_object().into_iter().flatten() {
        let problems = &mut problems.key(key);
        if key != CONFIGURATIONS && key != DEBUG {
            problems.unknown(
                key,
                [CONFIGURATIONS, DEBUG],
                t!("config-run-unsupported-key", key = key.as_str()),
            );
            continue;
        }
        let Some(items) = value.as_array() else {
            problems.push(t!("config-not-array", name = key.as_str()));
            continue;
        };
        for (index, item) in items.iter().enumerate() {
            let problems = &mut problems.index(index);
            let duplicate = if key == DEBUG {
                debug_config(item, problems).and_then(|config| {
                    let same = debug.iter().any(|c| c.name == config.name);
                    let name = same.then(|| config.name.clone());
                    if !same {
                        debug.push(config);
                    }
                    name
                })
            } else {
                config(item, problems).and_then(|config| {
                    let same = configs.iter().any(|c| c.name == config.name);
                    let name = same.then(|| config.name.clone());
                    if !same {
                        configs.push(config);
                    }
                    name
                })
            };
            if let Some(name) = duplicate {
                problems
                    .key("name")
                    .with_value(t!("config-run-duplicate-name", name = name));
            }
        }
    }
    (configs, debug, pending.finish(path, source))
}

fn required(item: &Json, key: &str, problems: &mut Problems) -> Option<String> {
    let problems = &mut problems.key(key);
    let Some(value) = item.get(key) else {
        problems.on_key(t!("config-missing-field", key = key));
        return None;
    };
    let result = text(value).filter(|s| !s.trim().is_empty());
    if result.is_none() {
        problems.push(t!("config-run-required", name = key))
    }
    result
}

fn config(item: &Json, problems: &mut Problems) -> Option<RunConfig> {
    if item.as_object().is_none() {
        problems.push(t!("config-not-object", name = "configurations[]"));
        return None;
    }
    let name = required(item, "name", problems);
    let command = command_fields(item, FIELDS, problems);
    let cwd = if let Some(value) = item.get("cwd") {
        let cwd = text(value);
        if cwd.is_none() {
            problems
                .key("cwd")
                .push(t!("config-run-string", name = "cwd"));
            return None;
        }
        cwd
    } else {
        None
    };
    let (command, args, env) = command?;
    Some(RunConfig {
        name: name?,
        command,
        args,
        cwd,
        env,
    })
}

pub(crate) const CONFIGURATIONS: &str = "configurations";
pub(crate) const FIELDS: &[&str] = &["name", "command", "args", "cwd", "env"];
pub(crate) const SERVER_FIELDS: &[&str] = &["command", "args", "env"];
type CommandFields = (String, Vec<String>, Vec<(String, String)>);

/// 读取运行配置与语言服务器共用的命令、参数和环境变量。
pub(crate) fn command_fields(
    item: &Json,
    fields: &'static [&'static str],
    problems: &mut Problems,
) -> Option<CommandFields> {
    let object = item.as_object()?;
    let command = required(item, "command", problems);
    let mut args = Vec::new();
    let mut env = Vec::new();
    let mut valid = true;
    for (key, value) in object {
        let problems = &mut problems.key(key);
        match key.as_str() {
            "command" => {}
            "args" => {
                let Some(values) = value.as_array() else {
                    problems.push(t!("config-not-array", name = "args"));
                    valid = false;
                    continue;
                };
                for (index, arg) in values.iter().enumerate() {
                    if let Some(arg) = text(arg) {
                        args.push(arg)
                    } else {
                        problems
                            .index(index)
                            .push(t!("config-run-string", name = "args"));
                        valid = false
                    }
                }
            }
            "env" => {
                let Some(values) = value.as_object() else {
                    problems.push(t!("config-not-object", name = "env"));
                    valid = false;
                    continue;
                };
                for (name, value) in values {
                    let problems = &mut problems.key(name);
                    if name.is_empty() || name.contains(['=', '\0']) {
                        problems.on_key(t!("config-env-name-invalid", name = name.as_str()));
                        valid = false;
                    } else if let Some(value) = text(value) {
                        env.push((name.clone(), value));
                    } else {
                        problems.push(t!("config-run-string", name = name.as_str()));
                        valid = false
                    }
                }
            }
            name if fields.contains(&name) => {}
            _ => problems.unknown(
                key,
                fields.iter().copied(),
                t!("config-run-unsupported-key", key = key.as_str()),
            ),
        }
    }
    valid.then_some((command?, args, env))
}

/// 返回字符串的内容；不是字符串或含 NUL（无法传给操作系统）时返回 `None`。
pub(crate) fn text(value: &Json) -> Option<String> {
    value
        .as_str()
        .filter(|s| !s.contains('\0'))
        .map(str::to_owned)
}

mod command;
pub use command::split_tool_command;

#[cfg(test)]
mod tests;
