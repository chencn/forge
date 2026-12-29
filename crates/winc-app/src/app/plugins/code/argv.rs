//! 直接启动程序的请求共用的参数读取和权限核对：`winc/run` 与 `winc/openTerminal`。

use winc_config::Json;
use winc_config::plugin::{Permission, permits_direct};

use super::host::MAX_ARGS;
use super::messages::Reason;

/// 读取 `params` 中的程序和参数 `argv`：1 到 [`MAX_ARGS`] 个字符串，程序名不为空。
pub(super) fn read(params: &Json, method: &'static str) -> Result<Vec<String>, Reason> {
    let bad = || Reason::BadParams {
        method,
        field: "argv",
    };
    let argv = (params.get("argv").and_then(Json::as_array))
        .filter(|argv| (1..=MAX_ARGS).contains(&argv.len()))
        .ok_or_else(bad)?;
    (argv.iter())
        .map(|arg| arg.as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .filter(|argv| !argv[0].is_empty())
        .ok_or_else(bad)
}

/// 已批准的权限 `grants` 是否允许不经 shell 直接启动 `argv`。
///
/// 请求的各项均为原文，含目录变量的启动方式不能当作相对路径执行，因此不能授权这里的请求。
pub(super) fn permitted(grants: &[Permission], argv: &[String], windows: bool) -> bool {
    grants.iter().any(|grant| {
        if let Permission::Invocation { command, args } = grant
            && std::iter::once(command)
                .chain(args)
                .any(|word| word.contains("${plugin:dir}"))
        {
            return false;
        }
        permits_direct(std::slice::from_ref(grant), &argv[0], &argv[1..], windows)
    })
}
