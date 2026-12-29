//! 格式化命令的拆分和占位符展开：命令不经过 shell，按空白拆成参数。

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

pub(in crate::tools) use winc_config::split_tool_command as split;
use winc_i18n::t;

use super::{FormatError, ToolPlace};

/// 占位符：被格式化文件的完整路径。
pub(super) const FILE: &str = "{file}";
/// 占位符：交给工具就地改写的临时文件，工具的结果从该文件读回。
pub(super) const TEMP_FILE: &str = "{temp-file}";
/// 占位符：文件所属 crate 的 Rust 版次（`edition`）。
pub(super) const RUST_EDITION: &str = "{rust-edition}";

/// 占位符：存放 winc 的目录，见 [`winc_dir`]。
const WINC_DIR: &str = "{winc-dir}";

/// 把 `args` 中的占位符 [`WINC_DIR`] 替换为存放 winc 的目录，程序和参数都可以使用。
///
/// # Errors
///
/// 工具不在本机运行，或无法确定该目录时返回 [`FormatError::Failed`]。
pub(super) fn expand_winc_dir(args: &mut [String], place: &ToolPlace) -> Result<(), FormatError> {
    if !args.iter().any(|arg| arg.contains(WINC_DIR)) {
        return Ok(());
    }
    if *place != ToolPlace::Local {
        return Err(FormatError::Failed(
            t!("format-command-winc-dir-remote").to_owned(),
        ));
    }
    let dir = winc_dir().and_then(|dir| dir.into_os_string().into_string().ok());
    let Some(dir) = dir else {
        return Err(FormatError::Failed(
            t!("format-command-winc-dir-failed").to_owned(),
        ));
    };
    for arg in args {
        *arg = arg.replace(WINC_DIR, &dir);
    }
    Ok(())
}

/// 返回存放 winc 的目录：macOS 上是应用包所在的目录，Linux 上以 AppImage 运行时是该文件所在的
/// 目录，其他情况是可执行文件所在的目录。
///
/// 应用包和 AppImage 更新时整个替换，工具只能放在它们旁边。
fn winc_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    let exe = {
        let exe = winc_config::files::canonicalize(exe).ok()?;
        let bundle = exe.ancestors().nth(3).filter(|bundle| {
            bundle.extension().is_some_and(|e| e == "app")
                && exe
                    .parent()
                    .is_some_and(|dir| dir.ends_with("Contents/MacOS"))
        });
        bundle.map(Path::to_path_buf).unwrap_or(exe)
    };
    #[cfg(target_os = "linux")]
    let exe = match (std::env::var_os("APPDIR"), std::env::var_os("APPIMAGE")) {
        (Some(dir), Some(image)) if exe.starts_with(&dir) => PathBuf::from(image),
        _ => exe,
    };
    exe.parent().map(Path::to_path_buf)
}

/// 展开 `arg` 中的占位符 [`FILE`]、[`TEMP_FILE`] 和 [`RUST_EDITION`]，结果仍是同一个参数。
///
/// 文件路径按 `OsStr` 原样放入（非 UTF-8 的路径也不改变），其中的空格等字符不会把参数拆开。
/// `edition` 为 `None` 时，`{rust-edition}` 展开为 `2021`；`temp` 为 `None` 时 `{temp-file}`
/// 原样保留。
pub(super) fn expand(
    arg: &str,
    file: &Path,
    temp: Option<&Path>,
    edition: Option<&str>,
) -> OsString {
    let mut out = OsString::new();
    let mut rest = arg;

    loop {
        let next = [FILE, TEMP_FILE, RUST_EDITION]
            .into_iter()
            .filter_map(|p| rest.find(p).map(|at| (at, p)))
            .min();
        let Some((at, placeholder)) = next else {
            out.push(rest);
            return out;
        };

        out.push(&rest[..at]);
        match placeholder {
            FILE => out.push(file),
            TEMP_FILE => out.push(temp.map_or(OsStr::new(TEMP_FILE), Path::as_os_str)),
            _ => out.push(edition.unwrap_or("2021")),
        }
        rest = &rest[at + placeholder.len()..];
    }
}

#[cfg(test)]
mod tests;
