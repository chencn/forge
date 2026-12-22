//! TypeScript 服务器的取舍：typescript-language-server 要加载 TypeScript 包中的
//! `lib/tsserver.js`，TypeScript 7 的包中已没有该文件，改由包中的 `tsc` 以 `--lsp --stdio` 提供
//! 语言服务器。
//!
//! 这里只检查文件，不启动进程，远端主机上另外运行 `readlink` 解析符号链接。判断
//! typescript-language-server 能否使用时模仿它查找 TypeScript 的顺序：先从项目根目录向上找
//! 项目安装的，再按 Node 的模块解析从它自己的安装位置向上找。只在确认找到的 TypeScript 都没有
//! `tsserver.js` 时才认为它无法使用，安装方式无法识别时按能使用处理。

use std::path::{Path, PathBuf};

use winc_backend::fs;
use winc_lsp::{TYPESCRIPT_NATIVE, TYPESCRIPT_SERVER};

use super::super::{Shell, file_names, is_executable};
use crate::tools::remote_env;

/// typescript-language-server 在各级目录中查找 TypeScript 的位置（包的 `lib` 目录），按它的
/// 查找顺序排列：npm 安装的包，以及 Yarn 与 pnpm 为编辑器生成的适配目录。
const MODULE_FOLDERS: [&str; 4] = [
    "node_modules/typescript/lib",
    ".vscode/pnpify/typescript/lib",
    ".yarn/sdks/typescript/lib",
    ".pnpm/sdks/typescript/lib",
];

/// 从 `dir` 向上查找项目安装的 TypeScript，返回第一级找到的 `lib` 目录。
///
/// 与 typescript-language-server 相同，只取最近的一级：该级的包没有 `tsserver.js` 时也不再向上找。
fn project_lib(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find_map(|level| {
        (MODULE_FOLDERS.iter())
            .map(|folder| level.join(folder))
            .find(|lib| fs::is_dir(lib))
    })
}

/// 仅查询项目文件，可用于本机、发行版和远端目录，不运行项目代码。
pub(in crate::tools) fn project_has_tsserver(root: &Path) -> bool {
    project_lib(root).is_some_and(|lib| fs::is_file(lib.join("tsserver.js")))
}

/// 根目录为 `root` 时，位于 `server` 的 typescript-language-server 能否找到 `tsserver.js`。
///
/// 项目安装的 TypeScript 有该文件时可以使用。否则看它随自身安装位置找到的 TypeScript：找到且
/// 有该文件时可以使用，找到但没有时不能使用，安装方式无法识别时按可以使用处理。
pub(super) fn tsserver_usable(root: &Path, server: &Path) -> bool {
    if project_has_tsserver(root) {
        return true;
    }
    let Some(package) = server_package(server) else {
        return true;
    };
    // Node 从包所在的目录向上，在各级的 `node_modules` 中解析 `typescript`，取第一个找到的包。
    let typescript = (package.ancestors())
        .map(|level| level.join("node_modules/typescript"))
        .find(|dir| fs::is_dir(dir));
    typescript.is_some_and(|dir| fs::is_file(dir.join("lib/tsserver.js")))
}

/// 返回 `path` 解析符号链接后的路径：远端路径在远端主机上解析，其余路径在本机解析。
fn real_path(path: &Path) -> Option<PathBuf> {
    match winc_backend::is_remote(path) {
        true => remote_env::real_path(path),
        false => winc_config::files::canonicalize(path).ok(),
    }
}

/// 返回程序 `server` 所属的 typescript-language-server 包目录，无法识别时返回 `None`。
///
/// 依次检查程序解析符号链接后所在的包（npm 在 Unix 上把程序链接到包内），以及程序目录下的
/// `node_modules`（npm 在 Windows 上放置启动脚本的方式）。
fn server_package(server: &Path) -> Option<PathBuf> {
    let linked = real_path(server).and_then(|real| {
        let found = real
            .ancestors()
            .find(|dir| dir.ends_with(TYPESCRIPT_SERVER));
        found.map(Path::to_path_buf)
    });
    let beside = (server.parent()).map(|dir| dir.join("node_modules").join(TYPESCRIPT_SERVER));
    [linked, beside]
        .into_iter()
        .flatten()
        .find(|dir| fs::is_file(dir.join("package.json")))
}

/// 返回程序 `tsc` 所属的 typescript 包目录，无法识别时返回 `None`。
///
/// 依次检查程序解析符号链接后所在的包的 `bin` 目录，程序目录下的 `node_modules/typescript`
/// （npm 在 Windows 上全局安装的方式），以及程序位于项目的 `node_modules/.bin` 时旁边的
/// `typescript`。
fn typescript_package(tsc: &Path) -> Option<PathBuf> {
    let linked = real_path(tsc).and_then(|real| {
        let bin = real.parent().filter(|dir| dir.ends_with("bin"))?;
        bin.parent().map(Path::to_path_buf)
    });
    let dir = tsc.parent();
    let global = dir.map(|dir| dir.join("node_modules/typescript"));
    let project = (dir.filter(|dir| dir.ends_with("node_modules/.bin")))
        .and_then(Path::parent)
        .map(|modules| modules.join("typescript"));
    [linked, global, project]
        .into_iter()
        .flatten()
        .find(|dir| dir.ends_with("typescript") && fs::is_file(dir.join("package.json")))
}

/// 程序 `tsc` 是否为 TypeScript 7 的原生程序：所属的 typescript 包中没有 `lib/tsserver.js`。
pub(super) fn is_native(tsc: &Path) -> bool {
    typescript_package(tsc).is_some_and(|package| !fs::exists(package.join("lib/tsserver.js")))
}

/// 查找根目录为 `root` 的项目可用的 TypeScript 7 原生服务器程序。
///
/// 先取项目安装的 TypeScript（与 typescript-language-server 查找的是同一个）旁的
/// `node_modules/.bin/tsc`，再在 `PATH` 中查找。只接受确认属于 TypeScript 7 的程序：旧版本的
/// `tsc` 不能作为服务器运行。会访问磁盘，应在后台线程调用。
pub(super) fn native_program(shell: &Shell, root: &Path) -> Option<PathBuf> {
    let project = project_lib(root)
        .filter(|lib| lib.ends_with("node_modules/typescript/lib"))
        .and_then(|lib| Some(lib.parent()?.parent()?.join(".bin")))
        .and_then(|bin| {
            let names = file_names(TYPESCRIPT_NATIVE, std::env::var_os("PATHEXT").as_deref());
            (names.into_iter())
                .map(|name| bin.join(name))
                .find(|path| is_executable(path))
        });
    (project.filter(|tsc| is_native(tsc)))
        .or_else(|| shell.find(TYPESCRIPT_NATIVE).filter(|tsc| is_native(tsc)))
}
