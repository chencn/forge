//! 格式化命令的拆分和占位符展开：命令不经过 shell，按空白拆成参数。

use std::ffi::{OsStr, OsString};
use std::path::Path;

pub(in crate::tools) use winc_config::split_tool_command as split;

/// 占位符：被格式化文件的完整路径。
pub(super) const FILE: &str = "{file}";
/// 占位符：交给工具就地改写的临时文件，工具的结果从该文件读回。
pub(super) const TEMP_FILE: &str = "{temp-file}";
/// 占位符：文件所属 crate 的 Rust 版次（`edition`）。
pub(super) const RUST_EDITION: &str = "{rust-edition}";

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
