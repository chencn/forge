//! 找出本机上的 Python 解释器：项目中的虚拟环境、conda 环境、pyenv 安装的版本和 `PATH` 中的
//! 解释器，并判断任意一个解释器所在的环境（[`describe`]）。
//!
//! 只检查文件是否存在、读取环境的配置文件，不运行解释器：版本号来自环境的记录或文件名。

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use winc_backend::fs;

/// 解释器所在的环境。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Env {
    /// 虚拟环境（有 `pyvenv.cfg`），值是环境的目录。
    Venv(PathBuf),
    /// conda 环境（有 `conda-meta` 目录），值是环境的目录。
    Conda(PathBuf),
    /// 不在环境中的解释器：系统自带或另行安装的版本，包括 pyenv 安装的。
    System,
}

impl Env {
    /// 环境的目录；不在环境中时为 `None`。
    pub(crate) fn root(&self) -> Option<&Path> {
        match self {
            Env::Venv(root) | Env::Conda(root) => Some(root),
            Env::System => None,
        }
    }
}

/// 一个 Python 解释器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Interpreter {
    /// 解释器的可执行文件。
    pub(crate) python: PathBuf,
    /// 所在的环境。
    pub(crate) env: Env,
    /// 版本号，例如 `3.12.1` 或 `3.12`；无法得知时为 `None`。
    pub(crate) version: Option<String>,
}

/// 查找解释器的位置。
pub(crate) struct Places<'a> {
    /// 打开的各个目录：查找其中和各个直接子目录中的 `.venv`、`venv`。
    pub(crate) folders: &'a [PathBuf],
    /// 用户的主目录：查找 conda 登记的环境和 pyenv 安装的版本。
    pub(crate) home: Option<&'a Path>,
    /// 环境变量 `PATH` 的值。
    pub(crate) path: Option<&'a OsStr>,
    /// 是否按 Windows 上的目录布局查找。
    pub(crate) windows: bool,
}

/// 项目中虚拟环境的目录名。
const VENV_NAMES: [&str; 2] = [".venv", "venv"];

/// 未登记在 `~/.conda/environments.txt` 中时也查找的 conda 安装目录（相对于主目录）：各个发行版
/// 的安装程序默认装到这里。
const CONDA_HOMES: [&str; 5] = [
    "miniconda3",
    "anaconda3",
    "miniforge3",
    "mambaforge",
    "micromamba",
];

/// 列出 `places` 中的解释器：项目中的虚拟环境在前，其次是 conda 环境、pyenv 安装的版本和
/// `PATH` 中的解释器；同一个可执行文件只列一次，`PATH` 中指向同一个文件的只列第一个。
pub(crate) fn interpreters(places: &Places<'_>) -> Vec<Interpreter> {
    let windows = places.windows;
    let mut found: Vec<Interpreter> = Vec::new();
    let push = |interpreter: Option<Interpreter>, found: &mut Vec<Interpreter>| {
        if let Some(interpreter) = interpreter
            && !found.iter().any(|f| f.python == interpreter.python)
        {
            found.push(interpreter);
        }
    };
    for folder in places.folders {
        if winc_backend::is_remote(folder) {
            continue;
        }
        for dir in std::iter::once(folder.clone()).chain(subfolders(folder)) {
            for name in VENV_NAMES {
                push(env_python(&dir.join(name), windows), &mut found);
            }
        }
    }
    if let Some(home) = places.home {
        for root in conda_roots(home) {
            push(env_python(&root, windows), &mut found);
        }
        for python in pyenv_pythons(home, windows) {
            push(Some(describe(&python, windows)), &mut found);
        }
    }
    let mut seen = Vec::new();
    for python in path_pythons(places.path, windows) {
        // `python` 和 `python3` 常常是同一个文件的两个名字。
        let real = winc_config::files::canonicalize(&python).unwrap_or_else(|_| python.clone());
        if !seen.contains(&real) {
            seen.push(real);
            push(Some(describe(&python, windows)), &mut found);
        }
    }
    found
}

/// 判断解释器 `python` 所在的环境并读出版本号；`windows` 表示 Windows 上的目录布局。
pub(crate) fn describe(python: &Path, windows: bool) -> Interpreter {
    let env = env_of(python, windows);
    let version = match &env {
        Env::Venv(root) => venv_version(root),
        Env::Conda(root) => conda_version(root),
        Env::System => system_version(python),
    };
    Interpreter {
        python: python.to_path_buf(),
        env,
        version,
    }
}

/// 解释器 `python` 所在的环境，只检查两个文件是否存在；`windows` 表示 Windows 上的目录布局。
pub(crate) fn env_of(python: &Path, windows: bool) -> Env {
    let parent = python.parent();
    // 虚拟环境和 Unix 上的 conda 环境把解释器放在 `bin`（Windows 上为 `Scripts`）里；Windows 上的
    // conda 环境放在环境的目录中。
    let in_bin = parent.filter(|dir| {
        let name = dir.file_name().and_then(OsStr::to_str).unwrap_or_default();
        name == "bin" || (windows && name.eq_ignore_ascii_case("Scripts"))
    });
    let root = in_bin.and_then(Path::parent).or(parent);
    match root {
        Some(root) if fs::is_file(root.join("pyvenv.cfg")) => Env::Venv(root.to_path_buf()),
        Some(root) if fs::is_dir(root.join("conda-meta")) => Env::Conda(root.to_path_buf()),
        _ => Env::System,
    }
}

/// 环境 `root` 中的解释器；没有时为 `None`。
fn env_python(root: &Path, windows: bool) -> Option<Interpreter> {
    let candidates = if windows {
        [
            root.join("Scripts").join("python.exe"),
            root.join("python.exe"),
        ]
    } else {
        [
            root.join("bin").join("python"),
            root.join("bin").join("python3"),
        ]
    };
    let python = candidates.into_iter().find(|p| fs::is_file(p))?;
    let interpreter = describe(&python, windows);
    (interpreter.env != Env::System).then_some(interpreter)
}

/// 目录 `folder` 的直接子目录，按名字排列；跳过隐藏的目录和 `node_modules`。
fn subfolders(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = (entries.flatten())
        .filter(|entry| entry.kind.is_dir())
        .filter(|entry| {
            let name = entry.name.to_string_lossy();
            !name.starts_with('.') && name != "node_modules"
        })
        .map(|entry| entry.path())
        .collect();
    dirs.sort();
    dirs
}

/// conda 的环境目录：`~/.conda/environments.txt` 中登记的，以及常见安装目录（[`CONDA_HOMES`]）
/// 和其中 `envs` 下的各个环境。
fn conda_roots(home: &Path) -> Vec<PathBuf> {
    let listed = fs::read_to_string(home.join(".conda").join("environments.txt"));
    let mut roots: Vec<PathBuf> = (listed.iter())
        .flat_map(|text| text.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(PathBuf::from)
        .collect();
    for base in CONDA_HOMES.map(|name| home.join(name)) {
        if !fs::is_dir(base.join("conda-meta")) {
            continue;
        }
        let mut envs: Vec<PathBuf> = (fs::read_dir(base.join("envs")).into_iter().flatten())
            .flatten()
            .filter(|entry| entry.kind.is_dir())
            .map(|entry| entry.path())
            .collect();
        envs.sort();
        roots.extend(std::iter::once(base).chain(envs));
    }
    let mut unique = Vec::new();
    for root in roots {
        if !unique.contains(&root) {
            unique.push(root);
        }
    }
    unique
}

/// pyenv 安装的各个版本的解释器（`~/.pyenv/versions/*`），新版本在前。
fn pyenv_pythons(home: &Path, windows: bool) -> Vec<PathBuf> {
    let versions = home.join(".pyenv").join("versions");
    let Ok(entries) = fs::read_dir(&versions) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = (entries.flatten())
        .filter(|entry| entry.kind.is_dir())
        .map(|entry| entry.path())
        .collect();
    dirs.sort_by_key(|dir| std::cmp::Reverse(version_key(dir)));
    let program = if windows { "python.exe" } else { "python" };
    (dirs.into_iter())
        .map(|dir| dir.join("bin").join(program))
        .filter(|python| fs::is_file(python))
        .collect()
}

/// 按版本号排序的键：目录名中各段数字，例如 `3.12.1` 为 `[3, 12, 1]`。
fn version_key(dir: &Path) -> Vec<u32> {
    let name = dir.file_name().and_then(OsStr::to_str).unwrap_or_default();
    name.split('.')
        .map_while(|part| part.parse().ok())
        .collect()
}

/// `PATH` 中的解释器，按 `PATH` 的顺序。Windows 上跳过应用商店的占位程序（`WindowsApps`），
/// 它只是打开商店的安装页面。
fn path_pythons(path: Option<&OsStr>, windows: bool) -> Vec<PathBuf> {
    let Some(path) = path else {
        return Vec::new();
    };
    let names: &[&str] = if windows {
        &["python.exe"]
    } else {
        &["python3", "python"]
    };
    let dirs = std::env::split_paths(path).filter(|dir| {
        !windows
            || !dir
                .to_string_lossy()
                .to_ascii_lowercase()
                .contains("windowsapps")
    });
    (dirs.flat_map(|dir| names.iter().map(move |name| dir.join(name))))
        .filter(|python| fs::is_file(python))
        .collect()
}

/// 虚拟环境 `root` 的版本号，读自 `pyvenv.cfg` 的 `version_info` 或 `version`。
fn venv_version(root: &Path) -> Option<String> {
    let config = fs::read_to_string(root.join("pyvenv.cfg")).ok()?;
    let value = |key: &str| {
        config.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == key).then(|| value.trim().to_owned())
        })
    };
    let version = value("version_info").or_else(|| value("version"))?;
    numeric(&version)
}

/// conda 环境 `root` 的版本号，取自 `conda-meta` 中 Python 包的记录名（`python-3.11.5-….json`）。
fn conda_version(root: &Path) -> Option<String> {
    let entries = fs::read_dir(root.join("conda-meta")).ok()?;
    entries.flatten().find_map(|entry| {
        let name = entry.name.to_str()?;
        let rest = name.strip_prefix("python-")?;
        let version = rest.split('-').next()?;
        version
            .starts_with(|c: char| c.is_ascii_digit())
            .then(|| version.to_owned())
    })
}

/// 不在环境中的解释器 `python` 的版本号：取自它最终指向的文件名（`python3.12`），或所在的安装
/// 目录名（pyenv 的 `versions/3.12.1`，Windows 上的 `Python312`）。
fn system_version(python: &Path) -> Option<String> {
    let real = winc_config::files::canonicalize(python).unwrap_or_else(|_| python.to_path_buf());
    let name = real.file_name().and_then(OsStr::to_str).unwrap_or_default();
    if let Some(version) = name.strip_prefix("python").and_then(numeric) {
        return Some(version);
    }
    let dir = real.parent()?;
    let dir = match dir.file_name().and_then(OsStr::to_str) {
        Some("bin") => dir.parent()?,
        _ => dir,
    };
    let name = dir.file_name().and_then(OsStr::to_str)?;
    let digits = (name.strip_prefix("Python"))
        .filter(|d| d.len() >= 2 && d.bytes().all(|b| b.is_ascii_digit()));
    if let Some(digits) = digits {
        let (major, minor) = digits.split_at(1);
        return Some(format!("{major}.{minor}"));
    }
    numeric(name)
}

/// 版本号文字开头由数字和点组成的部分，至少有两段（`3.12`）；不是这样时为 `None`。
fn numeric(text: &str) -> Option<String> {
    let parts: Vec<&str> = (text.split('.'))
        .take(3)
        .map_while(|part| part.chars().all(|c| c.is_ascii_digit()).then_some(part))
        .filter(|part| !part.is_empty())
        .collect();
    (parts.len() >= 2).then(|| parts.join("."))
}
