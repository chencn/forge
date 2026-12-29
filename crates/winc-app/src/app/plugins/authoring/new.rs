//! `winc plugin new`：按插件标识生成与「新建插件」相同的插件目录，再按 `winc plugin check`
//! 检查生成结果。名称按标识拟定，可在语言文件中修改。`--code` 生成代码插件。

use std::io::Write;
use std::path::{Path, PathBuf};

use winc_i18n::t;

use super::super::scaffold::{create, default_name};
use super::{EXIT_UNREADABLE, check};

/// 在 `output`（未给出时为当前目录中名为 `id` 的目录）中生成标识为 `id` 的插件，返回退出码。
/// `code` 为真时生成代码插件。
///
/// `id` 已通过 [`winc_config::plugin::valid_id`]。
pub(super) fn run(
    id: &str,
    output: Option<&Path>,
    code: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let folder = output.map_or_else(|| PathBuf::from(id), Path::to_path_buf);
    let folder = match create(&folder, id, &default_name(id), code) {
        Ok(folder) => folder,
        Err(error) => {
            let _ = writeln!(err, "{error}");
            return EXIT_UNREADABLE;
        }
    };
    let path = folder.display().to_string();
    let _ = writeln!(out, "{}", t!("cmd-cli-plugin-new-created", path = path));
    check::run(Some(&folder), out, err)
}
