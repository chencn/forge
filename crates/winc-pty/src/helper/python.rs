//! Windows 原生交互式 shell 的 Python 环境：启动前将环境的程序目录加入环境变量。
//!
//! 加载用户为项目选择的环境（`WINC_PYTHON_ENV`，虚拟环境或 conda 环境），没有选择时探测启动目录
//! 中的 `.venv`、`venv`；不读取激活脚本，不影响 WSL、SSH 或运行配置。

use std::path::{Path, PathBuf};

/// 环境变量表，每项是 UTF-8 编码的（键，值）。
type Env = Vec<(Vec<u8>, Vec<u8>)>;

/// 加载一个环境时设置的两个变量：环境的目录和显示的名字。
type Vars = [(&'static [u8], Vec<u8>); 2];

/// conda 环境中加入 `PATH` 的目录（相对于环境的目录），顺序同 conda 自己的激活命令。
const CONDA_DIRS: [&str; 6] = [
    "",
    r"Library\mingw-w64\bin",
    r"Library\usr\bin",
    r"Library\bin",
    "Scripts",
    "bin",
];

/// 为没有参数的 Windows 原生 shell 加载 Python 环境。
///
/// 应在终端辅助进程中调用：最多检查两个环境的配置文件与解释器。没有选择环境、已有活动环境时
/// 保留原值。
pub(super) fn activate(cwd: &[u8], program: &[u8], args: &[Vec<u8>], env: &mut Env) {
    let name = program
        .rsplit(|&b| matches!(b, b'/' | b'\\'))
        .next()
        .unwrap_or(program);
    let shell = [b"cmd.exe".as_slice(), b"powershell.exe", b"pwsh.exe"];
    if !args.is_empty() || !shell.iter().any(|shell| name.eq_ignore_ascii_case(shell)) {
        return;
    }
    // `WINC_PYTHON=0` 表示用户没有允许为这个目录加载环境；原生 shell 没有集成脚本删除它们。
    let allowed = !env
        .iter()
        .any(|(key, value)| key == b"WINC_PYTHON" && value == b"0");
    let chosen = (env.iter())
        .find(|(key, _)| key == b"WINC_PYTHON_ENV")
        .and_then(|(_, value)| std::str::from_utf8(value).ok())
        .map(PathBuf::from)
        .filter(|root| root.is_absolute());
    env.retain(|(key, _)| key != b"WINC_PYTHON" && key != b"WINC_PYTHON_ENV");
    if !allowed {
        return;
    }
    let active = [b"VIRTUAL_ENV".as_slice(), b"CONDA_PREFIX"]
        .iter()
        .any(|key| {
            env.iter()
                .any(|(name, value)| name.eq_ignore_ascii_case(key) && !value.is_empty())
        });
    let roots = match chosen {
        Some(root) => vec![root],
        None if active => return,
        None => {
            let Ok(cwd) = std::str::from_utf8(cwd) else {
                return;
            };
            let root = Path::new(cwd);
            if !root.is_absolute() {
                return;
            }
            vec![root.join(".venv"), root.join("venv")]
        }
    };
    for root in roots {
        if let Some((dirs, vars)) = layout(&root) {
            apply(env, &dirs, vars);
            break;
        }
    }
}

/// 环境 `root` 要加入 `PATH` 的目录和要设置的变量；不是有效的环境时为 `None`。
fn layout(root: &Path) -> Option<(Vec<PathBuf>, Vars)> {
    let name = root.file_name()?.to_str()?;
    let path = root.to_str()?.as_bytes().to_vec();
    if root.join("pyvenv.cfg").is_file() && root.join("Scripts").join("python.exe").is_file() {
        let prompt = format!("({name}) ").into_bytes();
        let vars = [
            (b"VIRTUAL_ENV".as_slice(), path),
            (b"VIRTUAL_ENV_PROMPT".as_slice(), prompt),
        ];
        return Some((vec![root.join("Scripts")], vars));
    }
    if root.join("conda-meta").is_dir() && root.join("python.exe").is_file() {
        let in_envs = root
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "envs");
        let name = if in_envs { name } else { "base" };
        let vars = [
            (b"CONDA_PREFIX".as_slice(), path),
            (b"CONDA_DEFAULT_ENV".as_slice(), name.as_bytes().to_vec()),
        ];
        let dirs = CONDA_DIRS.iter().map(|dir| root.join(dir)).collect();
        return Some((dirs, vars));
    }
    None
}

/// 把目录 `dirs` 加到 `PATH` 最前，换上变量 `vars`，去掉 `PYTHONHOME`。
fn apply(env: &mut Env, dirs: &[PathBuf], vars: Vars) {
    let mut path: Vec<u8> = Vec::new();
    for dir in dirs {
        let Some(dir) = dir.to_str() else {
            return;
        };
        let dir = dir.trim_end_matches('\\');
        if !path.is_empty() {
            path.push(b';');
        }
        path.extend_from_slice(dir.as_bytes());
    }
    let old = env
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(b"PATH"));
    if let Some((_, old)) = old.filter(|(_, old)| !old.is_empty()) {
        path.push(b';');
        path.extend_from_slice(old);
    }
    let replaced = [b"PATH".as_slice(), b"PYTHONHOME"];
    env.retain(|(key, _)| {
        !(replaced.iter().chain(vars.iter().map(|(name, _)| name)))
            .any(|name| key.eq_ignore_ascii_case(name))
    });
    env.push((b"PATH".to_vec(), path));
    env.extend(vars.into_iter().map(|(name, value)| (name.to_vec(), value)));
}

#[cfg(test)]
mod tests;
