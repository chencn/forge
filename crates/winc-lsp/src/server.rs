//! 协议的语言标识、项目根目录与本地文件 URI。

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// 返回打开文档时发送的协议语言标识。
pub fn language_id<'a>(language: &'a str, file: &Path) -> &'a str {
    match language {
        "tsx" => "typescriptreact",
        // Angular 语言服务器打开模板时只为 `html` 加载所属的项目。
        "angular" => "html",
        "javascript"
            if file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsx")) =>
        {
            "javascriptreact"
        }
        "json"
            if file
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonc")) =>
        {
            "jsonc"
        }
        _ => language,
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

/// 一组项目标记：服务器据以确定工作区的文件或目录名，以及多级目录都有标记时的选取方式。
#[derive(Debug, Clone, Copy)]
pub struct RootMarkers<'a> {
    /// 文件或目录名，有其中任一个即为带标记的目录。
    pub files: &'a [String],
    /// 选取方式。
    pub pick: RootPick,
}

/// 从带标记的各级目录中选取根目录的方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootPick {
    /// 离文件最近的一级。
    Nearest,
    /// 最外层的一级：单体仓库的子项目共用顶层的配置与依赖。
    Outermost,
    /// 最近的、未在 `exclude` 中排除该包的 Cargo 工作区根目录，不在工作区中时取最近的一级。
    /// 外层只是普通包的清单不算：其中嵌套的独立工作区仍各自成根。
    CargoWorkspace,
}

/// 返回 `file` 的服务器使用的项目根目录，以及它是否仅为没有标记和版本库时退回的文件所在目录。
///
/// 范围依次取包含该文件的打开的文件夹、最近的版本库根目录、主目录以下。`markers` 按优先顺序
/// 排列，范围内第一组找到标记的决定根目录，没有标记时依次取前两者和文件的目录。主目录及其上级
/// 目录只在作为打开的文件夹时成为根，否则返回 `None`。`homes` 是主目录原样的和解析符号链接后的
/// 写法，为空时不限制。文件经 `fs` 访问，调用方应在后台线程调用。
pub fn root_info(
    file: &Path,
    markers: &[RootMarkers<'_>],
    folder: Option<&Path>,
    homes: &[PathBuf],
    fs: RootFs,
) -> Option<(PathBuf, bool)> {
    let dir = file.parent().filter(|dir| dir.is_absolute())?;
    let folder = folder.filter(|folder| dir.starts_with(folder));
    let in_home = |dir: &Path| homes.iter().any(|home| home.starts_with(dir));
    // 主目录中常有版本库或项目文件，但其中的内容不属于同一个项目，因此其中的标记不起作用。
    let below_home = || dir.ancestors().take_while(|dir| !in_home(dir));
    let repository = || {
        below_home()
            .find(|dir| (REPOSITORY_MARKERS.iter()).any(|name| (fs.exists)(&dir.join(name))))
    };
    let bound = folder.or_else(repository);
    let mut levels = Vec::new();
    for ancestor in below_home() {
        levels.push(ancestor);
        if Some(ancestor) == bound {
            break;
        }
    }
    let marked = markers.iter().find_map(|group| {
        let has = |dir: &&Path| (group.files.iter()).any(|name| (fs.exists)(&dir.join(name)));
        choose_root(group.pick, levels.iter().copied().filter(has), fs)
    });
    if let Some(root) = marked.or(bound) {
        return Some((root.to_path_buf(), false));
    }
    (!in_home(dir)).then(|| (dir.to_path_buf(), true))
}

/// 按 `pick` 从带项目标记的各级目录 `marked`（由近及远）中选出根目录。
fn choose_root<'a>(
    pick: RootPick,
    mut marked: impl Iterator<Item = &'a Path>,
    fs: RootFs,
) -> Option<&'a Path> {
    match pick {
        RootPick::Nearest => marked.next(),
        RootPick::Outermost => marked.last(),
        RootPick::CargoWorkspace => {
            let package = marked.next()?;
            let workspace = std::iter::once(package).chain(marked).find(|dir| {
                cargo_workspace(dir, fs).is_some_and(|excluded| {
                    let inside = package.strip_prefix(dir).unwrap_or(Path::new(""));
                    !excluded.iter().any(|path| inside.starts_with(path))
                })
            });
            workspace.or(Some(package))
        }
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
/// 文件 URI 或无法解码时返回 `None`。盘符同样改为大写。
pub fn uri_path(uri: &str) -> Option<Vec<u8>> {
    let rest = uri.strip_prefix("file://")?;
    let path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !path.starts_with('/') || path.contains(['#', '?']) {
        return None;
    }
    let mut bytes = percent_decode(path).filter(|bytes| !bytes.contains(&0))?;
    upper_drive(&mut bytes);
    Some(bytes)
}

/// 将服务器给出的文件 URI 改写为 [`file_uri`] 的写法，使同一文件的 URI 可以逐字节比较。
///
/// 服务器常由路径重新生成 URI，盘符的大小写、`:` 是否写作 `%3A`、保留字符和非 ASCII 字符是否
/// 编码都可能不同；解码后按同一规则重新编码即可消除差别。其他 URI 和无法解码的 URI 原样返回。
/// `windows` 表示服务器所在主机是否为 Windows，为真时把盘符改为大写。
pub(crate) fn canonical_uri(uri: &str, windows: bool) -> String {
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
