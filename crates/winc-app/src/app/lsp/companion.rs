//! 由两个进程配合提供功能的语言服务器。
//!
//! 清单以 `companion` 声明与某个服务器配合的另一个服务器：前者以 `tsserver/request` 通知请求客户端
//! 代为执行命令，后者加载前者的包提供的插件后执行。查找时为前者的文档配上后者（[`companion`]），
//! 同一项目中后者自己的文档使用同一个进程（[`with_companion`]），[`Hub`](super::Hub) 在两个进程
//! 之间转发命令。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use winc_config::plugin::{Companion, Peer, SERVER_PACKAGE, Server, Servers, fill, server_name};
use winc_editor::shell::Shell;

use super::ServerKey;

/// 读取 `package.json` 的上限（字节，1 MiB）：清单通常只有几 KiB，上限防止误读巨大的同名文件。
const MANIFEST_LIMIT: u64 = 1 << 20;

/// 返回 `configured`（未配置时为 `None`）解析到程序 `program` 时对应的 `language` 服务器。
pub(super) fn preset<'a>(
    servers: &'a Servers,
    language: &str,
    configured: Option<&str>,
    program: &Path,
) -> Option<&'a Arc<Server>> {
    match configured {
        Some(command) => servers.with_command(language, command),
        None => {
            let name = server_name(program);
            servers
                .automatic(language)
                .find(|server| server.name == name)
        }
    }
}

/// 是否为加载了插件、执行转发来的命令的服务器。
pub(super) fn hosts_plugin(key: &ServerKey) -> bool {
    key.options.is_some()
}

/// 返回查找服务器 `server` 时使用的命令，官方插件的服务器按自动选择的方式查找。
fn line(server: &Server) -> Option<&str> {
    (!server.official).then_some(server.line.as_str())
}

/// 返回与服务器 `server`（已解析的程序为 `program`）配合的服务器，以 `root` 为根目录并带有
/// `companion` 声明的初始化选项。
///
/// 自动选中的不是 `companion` 声明的服务器时不使用：此时 `server` 发出的命令没有转发目标，由
/// [`Hub`](super::Hub) 立即以空结果回复。会在 `PATH` 中查找程序并访问磁盘，应在后台线程调用。
///
/// # Errors
///
/// 找不到配合的服务器或 `server` 的包，或项目中的包版本过低时返回插件给出的说明。
pub(super) fn companion(
    shell: &Shell,
    servers: &Servers,
    root: &Path,
    (server, companion, program): (&Server, &Companion, &Path),
    settings: &super::configured::Servers,
    project: Option<&super::configured::ProjectServers>,
) -> Result<ServerKey, String> {
    let language = companion.language.as_str();
    let wanted = (servers.for_language(language)).find(|other| other.name == companion.server);
    let command = wanted.and_then(|wanted| line(wanted));
    let (found, args) =
        (shell.lsp_program(servers, language, root, command, &[])).map_err(|error| match error
            .kind()
        {
            ErrorKind::Unsupported => companion.unusable.clone(),
            _ => companion.missing.clone(),
        })?;
    if server_name(&found) != companion.server {
        return Err(companion.unusable.clone());
    }
    let overrides = wanted.map(|w| w.env.clone()).unwrap_or_default();
    let plugin_env = !overrides.is_empty();
    let mut key = ServerKey {
        root: root.to_path_buf(),
        program: found,
        args: args.into_iter().map(Into::into).collect(),
        options: None,
        user_options: None,
        overrides,
        plugin_env,
        project: None,
        env: Vec::new(),
    }
    .configured(settings, project);
    key.options = Some(plugin_options(shell, &key, server, companion, program)?);
    Ok(key)
}

/// 为服务器 `key`（声明为 `own`）加上与它配合的服务器的初始化选项，使两种文档共用同一个进程。
/// 项目没有依赖 `companion` 声明的包、找不到配合的服务器或它的包，或项目中的包版本过低时原样
/// 返回，避免插件在旧版本中崩溃导致该语言的功能失效。
///
/// 会访问磁盘，应在后台线程调用。
pub(super) fn with_companion(
    shell: &Shell,
    servers: &Servers,
    own: &Server,
    mut key: ServerKey,
) -> ServerKey {
    key.options = (partners(servers, own)).find_map(|(server, companion)| {
        if !depends_on(&key.root, companion.dependency.as_deref()?) {
            return None;
        }
        let language = server.languages.first()?;
        let found = shell.lsp_program(servers, language, &key.root, line(server), &[]);
        plugin_options(shell, &key, server, companion, &found.ok()?.0).ok()
    });
    key
}

/// 返回 `servers` 中声明与服务器 `own` 配合的各服务器。
fn partners<'a>(
    servers: &'a Servers,
    own: &'a Server,
) -> impl Iterator<Item = (&'a Server, &'a Companion)> {
    (servers.iter())
        .filter_map(|server| Some((server.as_ref(), server.companion.as_deref()?)))
        .filter(|(_, companion)| companion.server == own.name)
}

/// 返回使服务器 `key` 与 `server` 配合的初始化选项（JSON 原文），其中的包目录从 `server` 的程序
/// `program`（根目录所在主机上的路径）的位置找到，写成那台主机上的路径。
///
/// # Errors
///
/// 找不到 `server` 的包，或项目中的包版本低于 `companion` 的要求时返回原因。
fn plugin_options(
    shell: &Shell,
    key: &ServerKey,
    server: &Server,
    companion: &Companion,
    program: &Path,
) -> Result<String, String> {
    let root = &key.root;
    let program = winc_editor::shell::lsp_local_path(root, program);
    let package = (server.package.as_ref())
        .and_then(|package| {
            server_package(&program, &package.name)
                .or_else(|| global_package(shell, root, &program, &package.name))
        })
        .ok_or_else(|| companion.package_missing.clone())?;
    if let Some(peer) = &companion.peer
        && !(peer.unless.as_deref()).is_some_and(|path| has_custom_path(key, path))
        && let Some((found, required)) = incompatible_peer(root, &package, peer)
    {
        let message = peer.message.replace("${required}", &required);
        return Err(message.replace("${found}", &found));
    }
    let location = winc_editor::shell::lsp_native_path(&package);
    let options = fill(
        &companion.initialization_options,
        SERVER_PACKAGE,
        &mut || Some(location.clone()),
    );
    Ok(options.map_or_else(|| "{}".to_owned(), |options| options.compact()))
}

/// 目录 `dir` 是否为 npm 包目录。
fn is_package_dir(dir: &Path) -> bool {
    winc_backend::fs::is_file(dir.join("package.json"))
}

/// 返回程序 `program` 所属的包 `name` 的目录。
///
/// 依次检查：程序解析符号链接后所在的包（npm 在 Unix 上把程序链接到包内）；程序目录下的
/// `node_modules`（npm 在 Windows 上放置启动脚本的方式）；程序位于 `node_modules/.bin` 时
/// 上级的包，最后是程序上级目录的 `lib/node_modules`。
fn server_package(program: &Path, name: &str) -> Option<PathBuf> {
    let nested = Path::new("node_modules").join(name);
    let linked = (winc_editor::shell::lsp_real_path(program)).and_then(|real| {
        let found = real.ancestors().find(|dir| dir.ends_with(name));
        found.map(Path::to_path_buf)
    });
    let beside = program.parent().map(|bin| bin.join(&nested));
    let dot_bin = program
        .parent()
        .filter(|bin| bin.file_name() == Some(std::ffi::OsStr::new(".bin")))
        .and_then(Path::parent)
        .map(|modules| modules.join(name));
    let prefix =
        (program.parent().and_then(Path::parent)).map(|prefix| prefix.join("lib").join(nested));
    [linked, beside, dot_bin, prefix]
        .into_iter()
        .flatten()
        .find(|dir| is_package_dir(dir))
}

/// 通过 `npm root -g` 回退查找全局安装的包 `name` 的目录（兼容使用代理程序 shims 的 Node.js 版本
/// 管理器，如 NVM Desktop、mise、asdf 等）。
fn global_package(shell: &Shell, root: &Path, program: &Path, name: &str) -> Option<PathBuf> {
    let dir = shell.npm_global_root(root, program.parent())?.join(name);
    is_package_dir(&dir).then_some(dir)
}

/// 用户或项目的初始化选项中以点号分隔的 `path` 是否写了非空的文字。
fn has_custom_path(key: &ServerKey, path: &str) -> bool {
    let options = (key.user_options.as_deref()).and_then(winc_config::Json::parse);
    options.is_some_and(|options| {
        (path
            .split('.')
            .try_fold(&options, |json, name| json.get(name)))
        .and_then(winc_config::Json::as_str)
        .is_some_and(|text| !text.trim().is_empty())
    })
}

/// 项目安装的包 `peer`（含 monorepo 向上提升）版本低于 `package` 目录中的服务器的要求时，返回
/// `(当前版本, 最低版本)`。
fn incompatible_peer(root: &Path, package: &Path, peer: &Peer) -> Option<(String, String)> {
    let required = required_peer(package, peer)?;
    let manifest = Path::new("node_modules")
        .join(&peer.package)
        .join("package.json");
    let remote = winc_backend::is_remote(root);
    let found = root
        .ancestors()
        .take_while(|dir| !remote || winc_backend::is_remote(dir))
        .find_map(|dir| {
            read_manifest(&dir.join(&manifest))?
                .get("version")?
                .as_str()
                .map(str::to_owned)
        })?;
    let parsed = parse_major_minor(&found)?;
    (parsed < required).then(|| (found, format!("{}.{}", required.0, required.1)))
}

/// 返回 `package` 目录中的服务器要求的包 `peer` 的最低 `(major, minor)` 版本。
fn required_peer(package: &Path, peer: &Peer) -> Option<(u32, u32)> {
    let manifest = read_manifest(&package.join("package.json"))?;
    if let Some(spec) = manifest
        .get("peerDependencies")
        .and_then(|deps| deps.get(&peer.package))
        .and_then(winc_config::Json::as_str)
        && let Some(version) = parse_major_minor(spec)
    {
        return Some(version);
    }
    let version = parse_major_minor(manifest.get("version")?.as_str()?)?;
    (version >= peer.since).then_some(peer.minimum)
}

/// 从版本号或范围字符串（如 `"4.7.4"`、`">=5.0.0"`、`^5.0`）中提取首个 `major.minor`。
fn parse_major_minor(text: &str) -> Option<(u32, u32)> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let mut parts = text[start..].split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor_str: String = parts
        .next()?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    let minor: u32 = minor_str.parse().ok()?;
    Some((major, minor))
}

/// 读取并解析不超过 [`MANIFEST_LIMIT`] 的 JSON 清单文件。
fn read_manifest(path: &Path) -> Option<winc_config::Json> {
    let small = winc_backend::fs::metadata(path).is_ok_and(|meta| meta.len <= MANIFEST_LIMIT);
    let text = small
        .then(|| winc_backend::fs::read_to_string(path).ok())
        .flatten()?;
    winc_config::Json::parse(text.strip_prefix('\u{feff}').unwrap_or(&text))
}

/// 根目录 `root` 的 `package.json` 是否在依赖中列出包 `name`。
fn depends_on(root: &Path, name: &str) -> bool {
    let Some(manifest) = read_manifest(&root.join("package.json")) else {
        return false;
    };
    ["dependencies", "devDependencies", "peerDependencies"]
        .into_iter()
        .filter_map(|field| manifest.get(field)?.as_object())
        .any(|deps| deps.contains_key(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PACKAGE: &str = "@vue/language-server";

    /// Vue 的服务器对项目 TypeScript 版本的要求。
    fn peer() -> Peer {
        Peer {
            package: "typescript".to_owned(),
            minimum: (5, 0),
            since: (2, 0),
            unless: None,
            message: String::new(),
        }
    }

    #[test]
    fn old_project_typescript_is_rejected_for_vue_plugin_unless_tsserver_path_overridden() {
        let dir = std::env::temp_dir().join(format!("winc-vue-ts-compat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ts_pkg = dir.join("node_modules/typescript");
        let vue_pkg = dir.join("vue-ls");
        std::fs::create_dir_all(&ts_pkg).unwrap();
        std::fs::create_dir_all(&vue_pkg).unwrap();
        std::fs::write(vue_pkg.join("package.json"), r#"{"version":"3.4.4"}"#).unwrap();

        std::fs::write(ts_pkg.join("package.json"), r#"{"version":"4.7.4"}"#).unwrap();
        assert_eq!(
            incompatible_peer(&dir, &vue_pkg, &peer()),
            Some(("4.7.4".into(), "5.0".into()))
        );
        // monorepo 子包下可向上找到提升到根目录的 node_modules/typescript。
        let sub = dir.join("packages/web");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(
            incompatible_peer(&sub, &vue_pkg, &peer()),
            Some(("4.7.4".into(), "5.0".into()))
        );

        std::fs::write(ts_pkg.join("package.json"), r#"{"version":"5.9.3"}"#).unwrap();
        assert_eq!(incompatible_peer(&dir, &vue_pkg, &peer()), None);

        let mut key = ServerKey {
            root: dir.clone(),
            program: PathBuf::from("typescript-language-server"),
            args: Vec::new(),
            options: None,
            user_options: None,
            overrides: Vec::new(),
            plugin_env: false,
            project: None,
            env: Vec::new(),
        };
        let unless = "tsserver.path";
        assert!(!has_custom_path(&key, unless));
        key.user_options = Some(r#"{"tsserver":{"path":"/opt/ts5/tsserver.js"}}"#.into());
        assert!(has_custom_path(&key, unless));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn vue_package_resolves_dot_bin_and_shim_via_npm_global_root() {
        let dir = std::env::temp_dir().join(format!("winc-vue-shim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        // 1. 项目本地 `node_modules/.bin/vue-language-server` 直接解析到同级 `node_modules/@vue/language-server`。
        let local_bin = dir.join("project/node_modules/.bin");
        let local_pkg = dir.join("project/node_modules/@vue/language-server");
        std::fs::create_dir_all(&local_bin).unwrap();
        std::fs::create_dir_all(&local_pkg).unwrap();
        std::fs::write(local_pkg.join("package.json"), r#"{"version":"3.4.4"}"#).unwrap();
        let local_vue = local_bin.join("vue-language-server");
        std::fs::write(&local_vue, "").unwrap();
        assert_eq!(server_package(&local_vue, PACKAGE), Some(local_pkg));

        // 2. 代理程序（如 NVMD/Volta/mise shims）既非符号链接、同目录又无 `node_modules` 时，
        //    回退到同目录的 `npm root -g` 找到真实包目录。
        #[cfg(unix)]
        {
            let shim_bin = dir.join("nvmd/bin");
            let global_root = dir.join("nvmd/versions/24.16.0/node_modules");
            let global_pkg = global_root.join("@vue/language-server");
            std::fs::create_dir_all(&shim_bin).unwrap();
            std::fs::create_dir_all(&global_pkg).unwrap();
            std::fs::write(global_pkg.join("package.json"), r#"{"version":"3.4.4"}"#).unwrap();
            let shim_vue = shim_bin.join("vue-language-server");
            std::fs::write(&shim_vue, "").unwrap();
            assert_eq!(server_package(&shim_vue, PACKAGE), None);

            let shim_npm = shim_bin.join("npm");
            winc_backend::testing::write_script(
                &shim_npm,
                &format!("#!/bin/sh\nprintf '%s\\n' '{}'\n", global_root.display()),
            );
            let shell = Shell::with_vars(Vec::new());
            let project = dir.join("project");
            assert_eq!(
                global_package(&shell, &project, &shim_vue, PACKAGE),
                Some(global_pkg)
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}
