//! 配置、状态和文档共用的文件操作：应用配置目录、原子写入用的临时文件和落盘。

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::Json;
use winc_backend::local::restore_permissions;
pub use winc_backend::local::{create_temporary, replace_file, sync_dir, sync_file};

/// 便携数据目录的名称，位于 `forge.exe` 所在的目录中（见 [`portable_dir`]）。
const PORTABLE_DIR: &str = "data";

/// 用户数据目录的名称：配置、状态与缓存都放在各自平台根目录下这个名字的文件夹中。
/// 与安装目录分开。
pub(crate) const APP_DIR: &str = "app.forge.desktop";

/// 返回便携版的数据目录：Windows 上 `forge.exe` 所在的目录中有 `data` 目录时为该目录，否则为
/// `None`。结果在首次调用时确定。
///
/// 存在时配置、状态、未保存内容的备份、崩溃日志和单实例锁都放在其中，不写入用户目录。只在
/// Windows 上生效：便携版以 zip 分发，解压后的目录即程序所在的目录。
pub fn portable_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if !cfg!(windows) {
            return None;
        }
        portable_dir_beside(&std::env::current_exe().ok()?)
    })
    .clone()
}

/// 返回可执行文件 `exe` 旁边的便携数据目录；不存在或不是目录时返回 `None`。
pub(crate) fn portable_dir_beside(exe: &Path) -> Option<PathBuf> {
    let dir = exe.parent()?.join(PORTABLE_DIR);
    dir.is_dir().then_some(dir)
}

/// 便携版首次运行时导入用户目录中已有的配置和状态，返回是否导入了文件。
///
/// 便携数据目录中既没有 `config.json` 也没有 `state.json` 时，从用户目录复制这两个文件（存在哪个
/// 复制哪个）：由安装版或不使用数据目录的便携版换用时，设置和最近打开的目录不会丢失。只读取
/// 用户目录，不修改其中的文件。不是便携版时不做处理。
pub fn import_into_portable() -> bool {
    let Some(dir) = portable_dir() else {
        return false;
    };
    let state = crate::state::user_state_dir();
    import_missing(
        &dir,
        [(user_config_dir(), "config.json"), (state, "state.json")],
    )
}

/// 目录 `into` 中没有 `sources` 列出的任何文件时，把各来源目录中存在的同名文件复制进来，返回
/// 是否复制了文件；`into` 中已有其中任意一个时不做处理。
pub(crate) fn import_missing(into: &Path, sources: [(Option<PathBuf>, &str); 2]) -> bool {
    if sources.iter().any(|(_, name)| into.join(name).exists()) {
        return false;
    }
    let mut copied = false;
    for (dir, name) in sources {
        let Some(from) = dir.map(|dir| dir.join(name)).filter(|from| from.is_file()) else {
            continue;
        };
        copied |= std::fs::copy(&from, into.join(name)).is_ok();
    }
    copied
}

/// 与当前配置格式不兼容的配置文件名；目录中只有这些文件时视为需要重置。
const LEGACY_CONFIG_FILES: [&str; 2] = ["settings.json", "history.json"];

/// 删除与当前配置格式不兼容的配置与本机数据，返回是否清除了这些数据。
///
/// 当前版本使用 `config.json` 和 `state.json`，`settings.json` 等文件不能沿用：
/// 启动时若配置目录里只有这些文件、还没有 `config.json`，就删除配置目录和本机数据目录，
/// 从默认配置开始。便携版不使用用户目录，不做处理；已有 `config.json` 时不再触发。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户配置目录和本机数据目录"
)]
pub fn reset_legacy_forge() -> bool {
    if portable_dir().is_some() {
        return false;
    }
    let Some(config) = user_config_dir() else {
        return false;
    };
    let state = crate::state::user_state_dir();
    reset_legacy_in(&config, state.as_deref())
}

/// [`reset_legacy_forge`] 的实际操作，显式指定目录以便测试。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：用户配置目录和本机数据目录"
)]
fn reset_legacy_in(config: &Path, state: Option<&Path>) -> bool {
    if config.join("config.json").exists()
        || !LEGACY_CONFIG_FILES
            .iter()
            .any(|name| config.join(name).is_file())
    {
        return false;
    }
    let mut removed = std::fs::remove_dir_all(config).is_ok();
    if let Some(state) = state.filter(|state| *state != config) {
        removed |= std::fs::remove_dir_all(state).is_ok();
    }
    removed
}

/// 返回应用配置目录：便携版为便携数据目录（见 [`portable_dir`]），否则为用户目录中的配置
/// 目录，规则与 [`config_path`](crate::config_path) 相同；无法确定用户目录时返回 `None`。
pub(crate) fn config_dir() -> Option<PathBuf> {
    portable_dir().or_else(user_config_dir)
}

/// 返回存放可以随时删除的缓存的目录；无法确定用户目录时返回 `None`。目录不一定已经存在。
///
/// 各平台按自己的约定：
///
/// - macOS：`~/Library/Caches/app.forge.desktop`
/// - Linux：`$XDG_CACHE_HOME/app.forge.desktop`，未设置时为 `~/.cache/app.forge.desktop`
/// - Windows：`%LOCALAPPDATA%\app.forge.desktop\cache`（不随账户漫游）
///
/// 便携版放在便携数据目录的 `cache` 中（见 [`portable_dir`]）。
pub fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = portable_dir() {
        return Some(dir.join("cache"));
    }
    let home = || std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        home().map(|home| home.join("Library").join("Caches").join(APP_DIR))
    } else if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(home)
            .map(|dir| dir.join(APP_DIR).join("cache"))
    } else {
        xdg_dir("XDG_CACHE_HOME")
            .or_else(|| home().map(|home| home.join(".cache")))
            .map(|dir| dir.join(APP_DIR))
    }
}

/// 环境变量 `var` 指定的 XDG 目录：XDG 规范要求绝对路径，相对路径的设置按未设置处理，否则
/// 目录会随工作目录变化。
pub(crate) fn xdg_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
}

/// 返回用户目录中的应用配置目录，不考虑便携版；无法确定用户目录时返回 `None`。
pub(crate) fn user_config_dir() -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").map(PathBuf::from);

    if cfg!(target_os = "macos") {
        home().map(|home| {
            home.join("Library")
                .join("Application Support")
                .join(APP_DIR)
        })
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(home)
            .map(|dir| dir.join(APP_DIR))
    } else {
        xdg_dir("XDG_CONFIG_HOME")
            .or_else(|| home().map(|home| home.join(".config")))
            .map(|dir| dir.join(APP_DIR))
    }
}

/// 返回用户目录中各程序存放配置的目录，即应用配置目录的上一级（如 macOS 上的
/// `~/Library/Application Support`）；无法确定用户目录时返回 `None`。
pub fn user_config_root() -> Option<PathBuf> {
    user_config_dir().and_then(|dir| dir.parent().map(Path::to_path_buf))
}

/// 记录标签和备份的路径。无法表示为字符串的路径保留本机的字节或宽字符。
pub fn tab_path_json(path: &Path) -> Json {
    if let Some(text) = path.to_str() {
        return Json::String(text.to_owned());
    }
    #[cfg(unix)]
    let units = path.as_os_str().as_encoded_bytes().iter().copied();
    #[cfg(windows)]
    let units = std::os::windows::ffi::OsStrExt::encode_wide(path.as_os_str());
    let raw = units.map(|n| Json::Number(f64::from(n))).collect();
    Json::object([(std::env::consts::FAMILY, Json::Array(raw))])
}

/// 读回 [`tab_path_json`] 记录的非空路径，仅在相同的系统系列上还原原始编码。
pub fn read_tab_path(value: &Json) -> Option<PathBuf> {
    if let Some(text) = value.as_str() {
        return (!text.is_empty()).then(|| PathBuf::from(text));
    }
    #[cfg(unix)]
    type Unit = u8;
    #[cfg(windows)]
    type Unit = u16;
    let raw = value.get(std::env::consts::FAMILY)?.as_array()?;
    let unit = |v: &Json| {
        let n = v.as_number()?;
        (n > 0.0 && n <= f64::from(Unit::MAX) && n.fract() == 0.0).then_some(n as Unit)
    };
    let units = raw.iter().map(unit).collect::<Option<Vec<_>>>()?;
    if units.is_empty() {
        return None;
    }
    #[cfg(unix)]
    let name: std::ffi::OsString = std::os::unix::ffi::OsStringExt::from_vec(units);
    #[cfg(windows)]
    let name: std::ffi::OsString = std::os::windows::ffi::OsStringExt::from_wide(&units);
    Some(PathBuf::from(name))
}

/// 规范化路径：解开符号链接、`.` 和 `..`，规则同 [`std::fs::canonicalize`]。
///
/// Windows 上 [`std::fs::canonicalize`] 返回带 `\\?\` 前缀的路径：该前缀显示出来不直观，其他程序
/// 可能不认。不需要该前缀也能表示时去掉它，规则见 [`simplify_verbatim`]。
///
/// # Errors
///
/// 路径不存在或无法读取时返回对应的 `std::io::Error`。
#[allow(clippy::disallowed_methods)] // 唯一直接调用 `std::fs::canonicalize` 的地方
pub fn canonicalize(path: impl AsRef<Path>) -> std::io::Result<PathBuf> {
    // 远端主机上的路径在连接时已取得真实路径，原样返回；本机的文件系统中没有它。
    if winc_backend::is_remote(path.as_ref()) {
        return Ok(path.as_ref().to_path_buf());
    }
    let path = std::fs::canonicalize(path)?;
    Ok(if cfg!(windows) {
        simplify_verbatim(path)
    } else {
        path
    })
}

/// 去掉 Windows 路径中不必要的 `\\?\` 前缀，见 [`canonicalize`]；去掉后含义可能改变时原样返回。
///
/// 网络路径换回 `\\服务器\共享`，盘符开头的路径去掉前缀；去掉后的路径不超过 `MAX_PATH`、各段不
/// 以点或空格结尾时才去掉。不访问文件系统，路径不必存在。
pub fn simplify_verbatim(path: PathBuf) -> PathBuf {
    /// 不带 `\\?\` 前缀时路径的最大长度（`MAX_PATH`，含结尾的 NUL）。
    const MAX_PATH: usize = 260;
    let Some(text) = path.to_str() else {
        return path;
    };
    let plain = if let Some(unc) = text.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        let drive = rest.as_bytes();
        if drive.len() < 3
            || !drive[0].is_ascii_alphabetic()
            || drive[1] != b':'
            || drive[2] != b'\\'
        {
            return path;
        }
        rest.to_owned()
    } else {
        return path;
    };
    let awkward = plain
        .split('\\')
        .any(|part| part.ends_with('.') || part.ends_with(' '));
    if awkward || plain.encode_utf16().count() >= MAX_PATH {
        return path;
    }
    PathBuf::from(plain)
}

/// 原子地写入 `path`：先写同目录下的临时文件并落盘，再改名覆盖，中途断电不会留下半截文件。
///
/// `path` 是符号链接时写到链接指向的文件，链接本身保留；文件已存在时新文件沿用原来的权限。
/// 目录不存在时先创建；失败时删除临时文件。
///
/// # Errors
///
/// 目录创建失败、临时文件写入或落盘失败、改名失败时返回对应的 `std::io::Error`。
pub(crate) fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    write_atomic_as(path, text.as_bytes(), false)
}

/// 原子写入文件并限制为仅本人可读写（Unix 上权限为 `0600`），无论原文件的权限如何：
/// 用于含凭据、匿名统计标识或风险清单缓存等文件。权限在临时文件新建时即设为 `0600`，改名之前
/// 其他用户读不到内容；目录不存在时先创建，失败时删除临时文件。
///
/// # Errors
///
/// 目录创建失败、临时文件写入或落盘失败、改名失败时返回对应的 `std::io::Error`。
pub fn write_private(path: &Path, contents: impl AsRef<[u8]>) -> std::io::Result<()> {
    write_atomic_as(path, contents.as_ref(), true)
}

fn write_atomic_as(path: &Path, bytes: &[u8], private: bool) -> std::io::Result<()> {
    use std::io::Write;

    // 链接指向的文件尚不存在时写到它指向的位置，那里的目录也不存在时替换链接本身。
    let path = canonicalize(path).unwrap_or_else(|_| {
        winc_backend::fs::link_target(path)
            .filter(|target| target.parent().is_some_and(Path::is_dir))
            .unwrap_or_else(|| path.to_path_buf())
    });
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map_or(Cow::Borrowed("file"), |n| n.to_string_lossy());
    let existing = std::fs::metadata(&path).ok();
    let (temp, mut file) = create_temporary(dir, &name, private || existing.is_some())?;
    let result = (|| {
        file.write_all(bytes)?;
        sync_file(&file)?;
        if let Some(metadata) = existing.as_ref().filter(|_| !private) {
            restore_permissions(&file, metadata.permissions())?;
        }
        replace_file(&temp, &path)?;
        sync_dir(dir);
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

#[cfg(test)]
mod tests;
