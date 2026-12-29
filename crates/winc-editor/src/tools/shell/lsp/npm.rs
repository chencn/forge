//! 由 npm 包提供的语言服务器的取舍：有的服务器要从项目或自身的安装位置加载另一个包中的文件，
//! 找不到时不能使用。有的服务器与旧版本的程序同名，只有确认属于新版本的包才能作为服务器运行。
//!
//! 这里只检查文件，不启动进程，远端主机上另外运行 `readlink` 解析符号链接。查找包的顺序与
//! typescript-language-server 相同：先从项目根目录向上找项目安装的，再按 Node 的模块解析从服务器
//! 自己的安装位置向上找。只在确认找到的包中没有所需的文件时才认为服务器不能使用，安装方式无法
//! 识别时按能使用处理。

use std::path::{Path, PathBuf};

use winc_backend::fs;
use winc_config::plugin::{Loads, NpmPackage, Server};

use super::super::{Shell, file_names, is_executable};
use crate::tools::remote_env;

/// 各级目录中存放包的位置：npm 安装的包，以及 Yarn 与 pnpm 为编辑器生成的适配目录。
const MODULE_FOLDERS: [&str; 4] = ["node_modules", ".vscode/pnpify", ".yarn/sdks", ".pnpm/sdks"];

/// 从 `dir` 向上遍历同主机上的各级祖先目录，远端路径不越出远端根目录。
fn same_host_ancestors(dir: &Path) -> impl Iterator<Item = &Path> {
    let remote = winc_backend::is_remote(dir);
    dir.ancestors()
        .take_while(move |level| !remote || winc_backend::is_remote(level))
}

/// 从 `dir` 向上查找项目安装的包 `package`，返回第一级找到的包中 `file` 所在的目录。
///
/// 只取最近的一级：该级的包没有 `file` 时也不再向上找。
fn project_folder(dir: &Path, package: &str, file: &str) -> Option<PathBuf> {
    let inside = Path::new(package).join(Path::new(file).parent()?);
    same_host_ancestors(dir).find_map(|level| {
        (MODULE_FOLDERS.iter())
            .map(|folder| level.join(folder).join(&inside))
            .find(|folder| fs::is_dir(folder))
    })
}

/// 项目 `root` 中是否有服务器要加载的文件。仅查询项目文件，可用于本机、发行版和远端目录，不运行
/// 项目代码。
pub(in crate::tools) fn project_provides(root: &Path, loads: &Loads) -> bool {
    let name = Path::new(&loads.file).file_name().unwrap_or_default();
    project_folder(root, &loads.package, &loads.file)
        .is_some_and(|folder| fs::is_file(folder.join(name)))
}

/// 根目录为 `root` 时，属于包 `package`、位于 `server` 的程序能否找到要加载的文件 `loads`。
///
/// 项目安装的包有该文件时可以使用。否则看它随自身安装位置找到的包：找到且有该文件时可以使用，
/// 找到但没有时不能使用，安装方式无法识别时按可以使用处理。
pub(super) fn usable(root: &Path, server: &Path, package: &str, loads: &Loads) -> bool {
    if project_provides(root, loads) {
        return true;
    }
    let Some(own) = server_package(server, package) else {
        return true;
    };
    // Node 从包所在的目录向上，在各级的 `node_modules` 中解析另一个包，取第一个找到的。
    let found = same_host_ancestors(&own)
        .map(|level| level.join("node_modules").join(&loads.package))
        .find(|dir| fs::is_dir(dir));
    found.is_some_and(|dir| fs::is_file(dir.join(&loads.file)))
}

/// 返回 `path` 解析符号链接后的路径：远端路径在远端主机上解析，其余路径在本机解析。
pub fn real_path(path: &Path) -> Option<PathBuf> {
    match winc_backend::is_remote(path) {
        true => remote_env::real_path(path),
        false => winc_config::files::canonicalize(path).ok(),
    }
}

/// 返回程序 `server` 所属的包 `package` 的目录，无法识别时返回 `None`。
///
/// 依次检查程序解析符号链接后所在的包（npm 在 Unix 上把程序链接到包内），以及程序目录下的
/// `node_modules`（npm 在 Windows 上放置启动脚本的方式）。
fn server_package(server: &Path, package: &str) -> Option<PathBuf> {
    let linked = real_path(server).and_then(|real| {
        let found = real.ancestors().find(|dir| dir.ends_with(package));
        found.map(Path::to_path_buf)
    });
    let beside = (server.parent()).map(|dir| dir.join("node_modules").join(package));
    [linked, beside]
        .into_iter()
        .flatten()
        .find(|dir| fs::is_file(dir.join("package.json")))
}

/// 返回程序 `program` 所属的包 `package` 的目录，程序须在包的 `bin` 目录中，无法识别时返回
/// `None`。
///
/// 依次检查程序解析符号链接后所在的包，程序目录下的 `node_modules`（npm 在 Windows 上全局安装的
/// 方式），以及程序位于项目的 `node_modules/.bin` 时旁边的包。
fn bin_package(program: &Path, package: &str) -> Option<PathBuf> {
    let linked = real_path(program).and_then(|real| {
        let bin = real.parent().filter(|dir| dir.ends_with("bin"))?;
        bin.parent().map(Path::to_path_buf)
    });
    let dir = program.parent();
    let global = dir.map(|dir| dir.join("node_modules").join(package));
    let project = (dir.filter(|dir| dir.ends_with("node_modules/.bin")))
        .and_then(Path::parent)
        .map(|modules| modules.join(package));
    [linked, global, project]
        .into_iter()
        .flatten()
        .find(|dir| dir.ends_with(package) && fs::is_file(dir.join("package.json")))
}

/// 程序 `program` 是否确认属于没有文件 `without` 的包 `package`。
pub(super) fn lacks(program: &Path, package: &NpmPackage, without: &str) -> bool {
    bin_package(program, &package.name).is_some_and(|dir| !fs::exists(dir.join(without)))
}

/// 查找根目录为 `root` 的项目可用的服务器 `server`，它所在的包 `package` 没有文件 `without`。
///
/// 先取项目安装的包旁的 `node_modules/.bin` 中的程序，再在 `PATH` 中查找。会访问磁盘，应在后台
/// 线程调用。
pub(super) fn find_lacking(
    shell: &Shell,
    root: &Path,
    server: &Server,
    package: &NpmPackage,
    without: &str,
) -> Option<PathBuf> {
    let installed = Path::new("node_modules")
        .join(&package.name)
        .join(Path::new(without).parent()?);
    let project = project_folder(root, &package.name, without)
        .and_then(|folder| {
            let level = folder.ancestors().nth(installed.components().count())?;
            (level.join(&installed) == folder).then(|| level.join("node_modules/.bin"))
        })
        .and_then(|bin| {
            let names = file_names(&server.name, std::env::var_os("PATHEXT").as_deref());
            (names.into_iter())
                .map(|name| bin.join(name))
                .find(|path| is_executable(path))
        });
    let lacks = |program: &PathBuf| lacks(program, package, without);
    (project.filter(lacks)).or_else(|| shell.find(&server.name).filter(lacks))
}
