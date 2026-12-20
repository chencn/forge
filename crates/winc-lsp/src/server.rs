//! 内置命令、项目根目录与本地文件 URI。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// 一种内置语言服务器及其默认参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Server {
    /// 可执行文件名，同时用作默认的服务器名称。
    pub name: &'static str,
    /// 传给可执行文件的参数。
    pub args: &'static [&'static str],
    /// 使用此服务器的语言标识。
    pub languages: &'static [&'static str],
    /// 查询版本的参数，用于确认程序能够运行；没有可靠的版本参数时为 `None`。
    ///
    /// 参数须只打印信息后退出，不读取标准输入、不访问项目文件。
    pub version: Option<&'static [&'static str]>,
    /// 未配置命令时是否按表中顺序参与自动选择。只提供部分功能（例如只检查代码）的服务器为
    /// `false`，只在用户选用时与主服务器同时运行。[`TYPESCRIPT_NATIVE`] 同样为 `false`：它只在
    /// [`TYPESCRIPT_SERVER`] 无法使用时代为选用。
    pub auto: bool,
    /// 服务器自身选项所在的设置节，即这些选项在设置（`settings`）中的键。服务器以
    /// `workspace/configuration` 请求这一节，或从 `workspace/didChangeConfiguration` 的设置中
    /// 取出这一节。没有已知设置节的服务器为 `None`。
    pub section: Option<&'static str>,
}

impl Server {
    /// 返回在设置中选用此服务器时写入配置的命令：程序名与默认参数，以空格分隔。
    pub fn command_line(&self) -> String {
        std::iter::once(self.name)
            .chain(self.args.iter().copied())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// typescript-language-server 的名称。它加载 TypeScript 包中的 `lib/tsserver.js` 提供语言功能，
/// TypeScript 7 的包中已没有该文件。
pub const TYPESCRIPT_SERVER: &str = "typescript-language-server";

/// TypeScript 7 自带的原生语言服务器的名称：typescript 7 包中的 `tsc` 以 `--lsp --stdio` 启动。
/// TypeScript 5、6 的同名程序不支持这两个参数。
pub const TYPESCRIPT_NATIVE: &str = "tsc";

/// 内置服务器（项，14）。未配置命令时，同一语言按表中顺序选取第一个已安装且参与自动选择的
/// 命令。
///
/// 共用服务器的语言列在同一项中。为 Python 保留多个候选，可使用已安装的实现；Ruff 只检查和
/// 格式化代码、Oxlint 只检查代码，不参与自动选择。TypeScript 7 的 `tsc` 与其他版本同名，只凭程序名
/// 无法确认能否作为服务器运行，因此也不参与按顺序的选择（见 [`Server::auto`]）。
///
/// basedpyright、pyright 与 Vue 的服务器入口没有版本参数（前两者未指定通信方式时以非零状态退出，
/// 后者直接启动服务），因此不查询版本，只检查程序是否存在。
///
/// 设置节取自各服务器请求或读取设置时使用的名称。Pyright 的选项大多在 `python.analysis` 下，
/// 设置节为 `python`，basedpyright 改用 `basedpyright`。Ruff 在初始化选项中读取设置，clangd 从
/// 自身的配置文件读取选项，TypeScript 的服务器把选项分在多个顶层的键中，它们没有设置节。
pub const SERVERS: &[Server] = &[
    Server {
        name: "rust-analyzer",
        args: &[],
        languages: &["rust"],
        version: Some(&["--version"]),
        auto: true,
        section: Some("rust-analyzer"),
    },
    Server {
        name: "rust-glancer",
        args: &["lsp"],
        languages: &["rust"],
        version: Some(&["--version"]),
        auto: false,
        section: Some("rust-glancer"),
    },
    Server {
        name: "basedpyright-langserver",
        args: &["--stdio"],
        languages: &["python"],
        version: None,
        auto: true,
        section: Some("basedpyright"),
    },
    Server {
        name: "pyright-langserver",
        args: &["--stdio"],
        languages: &["python"],
        version: None,
        auto: true,
        section: Some("python"),
    },
    Server {
        name: "ty",
        args: &["server"],
        languages: &["python"],
        version: Some(&["--version"]),
        auto: true,
        section: Some("ty"),
    },
    Server {
        name: "pylsp",
        args: &[],
        languages: &["python"],
        version: Some(&["--version"]),
        auto: true,
        section: Some("pylsp"),
    },
    Server {
        name: "ruff",
        args: &["server"],
        languages: &["python"],
        version: Some(&["--version"]),
        auto: false,
        section: None,
    },
    Server {
        name: "clangd",
        args: &[],
        languages: &["c", "cpp"],
        version: Some(&["--version"]),
        auto: true,
        section: None,
    },
    Server {
        name: "gopls",
        args: &[],
        languages: &["go"],
        version: Some(&["version"]),
        auto: true,
        section: Some("gopls"),
    },
    Server {
        name: TYPESCRIPT_SERVER,
        args: &["--stdio"],
        languages: &["typescript", "tsx", "javascript"],
        version: Some(&["--version"]),
        auto: true,
        section: None,
    },
    Server {
        name: TYPESCRIPT_NATIVE,
        args: &["--lsp", "--stdio"],
        languages: &["typescript", "tsx", "javascript"],
        version: Some(&["--version"]),
        auto: false,
        section: None,
    },
    Server {
        name: "oxlint",
        args: &["--lsp"],
        languages: &["typescript", "tsx", "javascript"],
        version: Some(&["--version"]),
        auto: false,
        section: Some("oxc_language_server"),
    },
    Server {
        name: "vue-language-server",
        args: &["--stdio"],
        languages: &["vue"],
        version: None,
        auto: true,
        section: None,
    },
    Server {
        name: "texlab",
        args: &[],
        languages: &["latex"],
        version: Some(&["--version"]),
        auto: true,
        section: Some("texlab"),
    },
    Server {
        name: "lua-language-server",
        args: &[],
        languages: &["lua"],
        version: Some(&["--version"]),
        auto: true,
        section: Some("Lua"),
    },
];

/// 返回名为 `server` 的内置服务器的设置节（见 [`Server::section`]）。不是内置服务器或没有已知
/// 设置节时返回 `None`。
pub fn settings_section(server: &str) -> Option<&'static str> {
    SERVERS.iter().find(|s| s.name == server)?.section
}

/// 按表中顺序返回支持该语言的内置服务器，包括不参与自动选择的。
pub fn servers_for(language: &str) -> impl Iterator<Item = &'static Server> {
    SERVERS
        .iter()
        .filter(move |server| server.languages.contains(&language))
}

/// 按优先顺序返回未配置命令时可自动选用的 `language` 的内置服务器。
pub fn auto_servers(language: &str) -> impl Iterator<Item = &'static Server> {
    servers_for(language).filter(|server| server.auto)
}

/// 返回 `language` 的内置服务器中 [`Server::command_line`] 与配置的命令 `configured` 相同的一个；
/// 没有时返回 `None`，即自定义命令。
pub fn server_with_command(language: &str, configured: &str) -> Option<&'static Server> {
    servers_for(language).find(|server| server.command_line() == configured.trim())
}

/// 返回打开文档时发送的协议语言标识。
pub fn language_id<'a>(language: &'a str, file: &Path) -> &'a str {
    match language {
        "tsx" => "typescriptreact",
        "javascript"
            if file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsx")) =>
        {
            "javascriptreact"
        }
        _ => language,
    }
}

/// 返回 `language` 的项目标记：服务器据以确定工作区的文件或目录；没有内置标记的语言返回空表。
///
/// 各项取自对应内置服务器查找工作区或项目配置时读取的文件。
pub fn root_markers(language: &str) -> &'static [&'static str] {
    match language {
        // rust-analyzer 从 Cargo 清单加载整个 Cargo 工作区，非 Cargo 项目由
        // `rust-project.json` 描述。
        "rust" => &["Cargo.toml", "rust-project.json"],
        // gopls 按 `go.work` 加载多模块工作区，没有时按 `go.mod` 加载单个模块。
        "go" => &["go.work", "go.mod"],
        // Pyright 系列读取 `pyrightconfig.json` 与 `pyproject.toml` 中的配置；其余为打包
        // 和依赖清单。
        "python" => &[
            "pyproject.toml",
            "pyrightconfig.json",
            "setup.py",
            "setup.cfg",
            "Pipfile",
        ],
        // clangd 在上级目录中查找编译数据库、编译参数与 `.clangd` 配置；CMake 项目的顶层是
        // 最外层的 `CMakeLists.txt`。
        "c" | "cpp" => &[
            "compile_commands.json",
            "compile_flags.txt",
            ".clangd",
            "CMakeLists.txt",
        ],
        // tsserver 按 `tsconfig.json` 与 `jsconfig.json` 划分项目，从 `package.json` 所在
        // 目录解析依赖；Vue 文件的脚本同样交给 tsserver，根目录须与脚本文件相同。
        "typescript" | "tsx" | "javascript" | "vue" => {
            &["package.json", "tsconfig.json", "jsconfig.json"]
        }
        // lua-language-server 读取工作区根目录中的 `.luarc.json` 与 `.luarc.jsonc`。
        "lua" => &[".luarc.json", ".luarc.jsonc"],
        // texlab 以这些文件所在的目录为编译的根目录。
        "latex" => &[
            ".texlabroot",
            "texlabroot",
            "Tectonic.toml",
            ".latexmkrc",
            "latexmkrc",
        ],
        _ => &[],
    }
}

/// 查找项目根目录时访问文件的方式：本机的文件直接访问，远端的文件经连接访问。
#[derive(Debug, Clone, Copy)]
pub struct RootFs {
    /// 路径是否存在。
    pub exists: fn(&Path) -> bool,
    /// 读取文本文件的开头至多给定的字节数；无法读取时返回 `None`。
    pub read: fn(&Path, u64) -> Option<String>,
}

impl RootFs {
    /// 直接访问本机的文件。
    pub const LOCAL: Self = Self {
        exists: |path| path.exists(),
        read: |path, limit| {
            use std::io::Read as _;
            let mut text = String::new();
            let file = std::fs::File::open(path).ok()?;
            file.take(limit).read_to_string(&mut text).ok()?;
            Some(text)
        },
    };
}

/// 标记版本库根目录的文件或目录。
///
/// Git 工作树与子模块中的 `.git` 是文件；`.hg` 与 `.jj` 是 Mercurial 和 Jujutsu 的版本库目录。
const REPOSITORY_MARKERS: &[&str] = &[".git", ".hg", ".jj"];

/// 返回 `file` 的 `language` 服务器使用的项目根目录，按语言从查找范围内带项目标记的目录中选取
/// （见 `choose_root`）。
///
/// 范围依次取包含该文件的打开的文件夹、最近的版本库根目录、主目录以下；没有标记时依次取前两者
/// 和文件的目录。主目录及其上级目录只在作为打开的文件夹时成为根，否则返回 `None`。`homes` 是主目录
/// 原样的和解析符号链接后的写法，为空时不限制。文件经 `fs` 访问，调用方应在后台线程调用。
pub fn root_for(
    file: &Path,
    language: &str,
    folder: Option<&Path>,
    homes: &[PathBuf],
    fs: RootFs,
) -> Option<PathBuf> {
    let dir = file.parent().filter(|dir| dir.is_absolute())?;
    let folder = folder.filter(|folder| dir.starts_with(folder));
    let in_home = |dir: &Path| homes.iter().any(|home| home.starts_with(dir));
    let has =
        |dir: &Path, markers: &[&str]| markers.iter().any(|name| (fs.exists)(&dir.join(name)));
    // 主目录中常有版本库或项目文件，但其中的内容不属于同一个项目，因此其中的标记不起作用。
    let below_home = || dir.ancestors().take_while(|dir| !in_home(dir));
    let repository = || below_home().find(|dir| has(dir, REPOSITORY_MARKERS));
    let bound = folder.or_else(repository);
    let mut marked = Vec::new();
    for ancestor in below_home() {
        if has(ancestor, root_markers(language)) {
            marked.push(ancestor);
        }
        if Some(ancestor) == bound {
            break;
        }
    }
    let fallback = (!in_home(dir)).then_some(dir);
    (choose_root(language, &marked, fs))
        .or(bound)
        .or(fallback)
        .map(Path::to_path_buf)
}

/// 从带项目标记的各级目录 `marked`（由近及远）中选出根目录。
///
/// - Rust：最近的、未在 `exclude` 中排除该包的 Cargo 工作区根目录；不在工作区中时取最近的清单。
///   外层只是普通包的清单不算：其中嵌套的独立工作区仍各自成根。
/// - Go：最近的 `go.work` 所在目录；没有时取最外层的 `go.mod`，同一服务器可加载其下各模块。
/// - 其余语言取最外层：单体仓库的子项目共用顶层的配置与依赖。
fn choose_root<'a>(language: &str, marked: &[&'a Path], fs: RootFs) -> Option<&'a Path> {
    match language {
        "rust" => {
            let package = marked.first()?;
            let workspace = marked.iter().find(|dir| {
                cargo_workspace(dir, fs).is_some_and(|excluded| {
                    let inside = package.strip_prefix(dir).unwrap_or(Path::new(""));
                    !excluded.iter().any(|path| inside.starts_with(path))
                })
            });
            workspace.or(Some(package)).copied()
        }
        "go" => (marked.iter().find(|dir| (fs.exists)(&dir.join("go.work"))))
            .or(marked.last())
            .copied(),
        _ => marked.last().copied(),
    }
}

/// 读取 `dir` 中的 `Cargo.toml`：声明了工作区（`[workspace]` 表或其子表）时返回 `[workspace]`
/// 表中 `exclude` 列出的相对路径，否则返回 `None`。
///
/// 只读取前 1 MiB：清单通常只有几 KiB，上限防止误读到巨大的同名文件。按行识别表头和数组，
/// 不支持跨行的字符串，也不识别写作 `workspace.exclude` 的点分键。
fn cargo_workspace(dir: &Path, fs: RootFs) -> Option<Vec<PathBuf>> {
    let text = (fs.read)(&dir.join("Cargo.toml"), 1 << 20)?;
    let mut workspace = false;
    let mut table = false;
    let mut exclude = None;
    let mut lines = text.lines().map(str::trim);
    while let Some(line) = lines.next() {
        if line.starts_with('[') {
            table = line.starts_with("[workspace]");
            workspace |= table || line.starts_with("[workspace.");
        } else if let Some(rest) = line.strip_prefix("exclude").filter(|_| table)
            && let Some(list) = rest.trim_start().strip_prefix('=')
        {
            let mut list = list.to_owned();
            while !list.contains(']')
                && let Some(next) = lines.next()
            {
                list.push_str(next);
            }
            exclude = Some(list);
        }
    }
    if !workspace {
        return None;
    }
    let list = exclude.unwrap_or_default();
    let paths = list
        .split(['"', '\''])
        .skip(1)
        .step_by(2)
        .map(|path| PathBuf::from(path.strip_prefix("./").unwrap_or(path)))
        .collect();
    Some(paths)
}

/// 将本机的绝对路径转为文件 URI，保留 Unix 路径中的原始字节。
///
/// Windows 的盘符写作大写。百分号编码只保留字母、数字和 `/ - . _ ~ :`。
pub fn file_uri(path: &Path) -> Option<String> {
    if !path.is_absolute() {
        return None;
    }
    let mut uri = String::from("file://");
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        encode_uri_path(path.as_os_str().as_bytes(), &mut uri);
    }
    #[cfg(windows)]
    {
        let mut bytes = windows_uri_path(path.to_str()?).into_bytes();
        upper_drive(&mut bytes);
        encode_uri_path(&bytes, &mut uri);
    }
    Some(uri)
}

/// 将另一台主机上以 `/` 开头的绝对路径（原始字节）转为文件 URI，编码规则同 [`file_uri`]。
///
/// 用于在 WSL 发行版或经连接的远端主机上运行的服务器：路径是那台主机上的写法，Windows 主机的
/// 路径写作 `/C:/…`。不以 `/` 开头时返回 `None`。
pub fn path_uri(path: &[u8]) -> Option<String> {
    if path.first() != Some(&b'/') {
        return None;
    }
    let mut uri = String::from("file://");
    let mut bytes = path.to_vec();
    upper_drive(&mut bytes);
    encode_uri_path(&bytes, &mut uri);
    Some(uri)
}

/// 返回文件 URI 中解码后的路径（原始字节，以 `/` 开头），与 [`path_uri`] 互逆；不是没有主机名的
/// 文件 URI 或无法解码时返回 `None`。
pub fn uri_path(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') || path.contains(['#', '?']) {
        return None;
    }
    percent_decode(path).filter(|bytes| !bytes.contains(&0))
}

/// 将服务器给出的文件 URI 改写为 [`file_uri`] 的写法，使同一文件的 URI 可以逐字节比较。
///
/// 服务器常由路径重新生成 URI，盘符的大小写、`:` 是否写作 `%3A`、保留字符和非 ASCII 字符是否
/// 编码都可能不同；解码后按同一规则重新编码即可消除差别。其他 URI 和无法解码的 URI 原样返回。
pub(crate) fn canonical_uri(uri: &str) -> String {
    canonical(uri, cfg!(windows))
}

/// 按 [`canonical_uri`] 改写 URI；`windows` 为真时把盘符改为大写。
fn canonical(uri: &str, windows: bool) -> String {
    let Some((host, path)) = (uri.strip_prefix("file://"))
        .and_then(|rest| Some(rest.split_at(rest.find('/')?)))
        .filter(|(_, path)| !path.contains(['#', '?']))
    else {
        return uri.to_owned();
    };
    let Some(mut bytes) = percent_decode(path) else {
        return uri.to_owned();
    };
    if windows {
        upper_drive(&mut bytes);
    }
    let mut canonical = String::with_capacity(uri.len());
    canonical.push_str("file://");
    canonical.push_str(host);
    encode_uri_path(&bytes, &mut canonical);
    canonical
}

/// 把路径的字节按百分号编码追加到 `uri`，只保留字母、数字和 `/ - . _ ~ :`。
fn encode_uri_path(bytes: &[u8], uri: &mut String) {
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~' | b':') {
            uri.push(char::from(byte));
        } else {
            let _ = write!(uri, "%{byte:02X}");
        }
    }
}

/// 解码百分号编码；`%` 之后不是两位十六进制数时返回 `None`。
fn percent_decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte == b'%' {
            let hex = std::str::from_utf8(rest.get(..2)?).ok()?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &rest[2..];
        } else {
            bytes.push(byte);
        }
    }
    Some(bytes)
}

/// 把以 `/` 开头的 URI 路径中的盘符改为大写。Windows 的盘符不区分大小写。
fn upper_drive(path: &mut [u8]) {
    if let [b'/', drive, b':', ..] = path {
        drive.make_ascii_uppercase();
    }
}

/// 将 Windows 绝对路径改写为文件 URI 中 `file://` 之后、编码之前的部分。
///
/// 盘符路径以 `/` 开头，UNC 路径以主机名开头。`\\?\` 与 `\\?\UNC\` 前缀只关闭 Windows 的
/// 路径规范化，不属于路径本身，因此先去掉。
#[cfg(any(windows, test))]
fn windows_uri_path(path: &str) -> String {
    let path = match path.strip_prefix(r"\\?\UNC\") {
        Some(unc) => format!("//{unc}"),
        None => path.strip_prefix(r"\\?\").unwrap_or(path).to_owned(),
    };
    let path = path.replace('\\', "/");
    match path.strip_prefix("//") {
        Some(unc) => unc.to_owned(),
        None => format!("/{path}"),
    }
}

/// 将文件 URI 还原为本机路径。Unix 上不接受非本机的主机名。
pub fn file_path(uri: &str) -> Option<PathBuf> {
    let uri = uri.strip_prefix("file://")?;
    let slash = uri.find('/')?;
    let (host, path) = uri.split_at(slash);
    if path.contains(['#', '?']) {
        return None;
    }
    let local = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    let mut bytes = Vec::with_capacity(path.len());
    if !local {
        if !cfg!(windows)
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
        {
            return None;
        }
        bytes.extend_from_slice(b"//");
        bytes.extend_from_slice(host.as_bytes());
    }
    bytes.extend(percent_decode(path)?);
    if bytes.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStringExt;
        PathBuf::from(std::ffi::OsString::from_vec(bytes))
    };
    #[cfg(windows)]
    let path = {
        let decoded = String::from_utf8(bytes).ok()?;
        let decoded = if local {
            decoded.strip_prefix('/')?
        } else {
            &decoded
        };
        PathBuf::from(decoded.replace('/', "\\"))
    };
    path.is_absolute().then_some(path)
}

#[cfg(test)]
mod tests;
