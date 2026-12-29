//! 安装与移除本机插件。安装目录只在完整复制并校验后替换。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Duration;

use winc_config::plugin::Binary;
use winc_config::{PluginSource, files::canonicalize, plugin::relative_path};
use winc_preview::zip::Archive;

use super::binaries::{self, BIN_DIR, DIGEST_FILE};
use super::sources::{self, Candidate, PluginFound};
use super::*;
use winc_layout::PluginDoc;

static INSTALL_EPOCHS: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();

fn bump_install_epoch(folder: &Path) {
    let map = INSTALL_EPOCHS.get_or_init(Default::default);
    let mut map = map.lock().unwrap_or_else(PoisonError::into_inner);
    *map.entry(folder.to_path_buf()).or_insert(0) += 1;
}

pub(super) fn install_epoch(folder: &Path) -> u64 {
    let Some(map) = INSTALL_EPOCHS.get() else {
        return 0;
    };
    map.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(folder)
        .copied()
        .unwrap_or(0)
}

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    let mut attempt = 0;
    loop {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(err)
                if cfg!(windows)
                    && attempt < 6
                    && (err.kind() == io::ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(5 | 32))) =>
            {
                attempt += 1;
                std::thread::sleep(Duration::from_millis((50 * attempt).min(250)));
            }
            Err(err) => return Err(err),
        }
    }
}

/// 插件目录中临时目录名称的前缀：克隆的仓库和安装时的中间内容。
pub(crate) const TEMP_PREFIX: &str = "~winc-plugin-";

/// 插件目录中名为 `name` 的文件夹是否按插件读取：安装用的临时目录和以点开头的隐藏文件夹
/// （例如版本库的元数据）不是插件。
pub(crate) fn holds_plugin(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    !name.starts_with(TEMP_PREFIX) && !name.starts_with('.')
}
const TEMP_LOCK: &str = ".winc-lock";
/// 替换插件期间写在临时目录中的标记，内容是被替换的插件文件夹名。异常退出后清理临时目录时，
/// 插件文件夹已移入临时目录而新版本尚未移入的，据此放回旧版本。内容为空时保留临时目录。
const KEEP_MARKER: &str = ".winc-keep";

/// 替换期间临时目录中旧版本插件文件夹的名称。
const PREVIOUS: &str = "previous";

/// 临时目录守卫，离开作用域时自动删除对应的临时克隆目录。
#[derive(Debug)]
pub(super) struct TempDirGuard {
    path: PathBuf,
    lock: Option<std::fs::File>,
}

impl TempDirGuard {
    pub(super) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let lock = self.lock.take();
        let path = std::mem::take(&mut self.path);
        let remove = move || {
            drop(lock);
            remove_temp_dir(&path);
        };
        // 最后一个引用常在界面线程上释放（取消替换确认、关闭选择对话框），整个克隆目录交给后台
        // 线程删除。测试中就地删除，随后即可检查。
        if cfg!(test) {
            remove();
        } else {
            winc_editor::background::spawn_blocking(remove);
        }
    }
}

/// 已校验的安装来源和需要替换的版本。
#[derive(Debug, Clone)]
pub struct InstallPlugin {
    pub(super) source: PathBuf,
    /// 来源为压缩包时插件在包中的目录前缀（以 `/` 结尾，位于根目录时为空串）。
    archive: Option<String>,
    root: PathBuf,
    pub(super) id: String,
    pub(super) name: String,
    pub(super) version: String,
    pub(super) permissions: Vec<Permission>,
    pub(super) old: Option<(PathBuf, Option<String>)>,
    pub(super) git_source: Option<PluginSource>,
    /// 插件位于仓库子目录时该目录在克隆的提交中的树对象号。
    git_tree: Option<String>,
    temp: Option<Arc<TempDirGuard>>,
    /// 所选版本顶层 `CHANGELOG.md` 的文字，检查来源时读入内存：临时目录可能先于确认被删除。
    changelog: Option<Arc<str>>,
    /// 由「更新」或「全部更新」发起：同源替换时直接安装，不再逐个弹出替换确认。
    pub(super) updating: bool,
    /// 更新时新版本的版本号和目录内容都与已安装的相同：不替换目录，只记下新的来源。
    pub(super) unchanged: bool,
    /// 清单为本机声明的预编译程序，安装时下载并解压到 [`BIN_DIR`]。没有声明时为 `None`。
    binary: Option<Binary>,
    /// 来源为 ZIP 压缩包时原始归档字节的 SHA-256（小写十六进制），供风险清单匹配。
    pub(super) archive_sha256: Option<String>,
    /// 用户已在风险警告对话框中确认继续安装。
    pub(super) risk_confirmed: bool,
}

impl InstallPlugin {
    /// 更新时调用：比较新版本与已安装的插件，版本号和目录内容都相同时记下。声明了预编译程序
    /// 时，已安装的程序压缩包也须与清单中的 SHA-256 相同。
    pub(super) fn check_unchanged(&mut self) {
        let binary = self.binary.as_ref();
        self.unchanged = self.archive.is_none()
            && self.old.as_ref().is_some_and(|(path, version)| {
                version.as_deref() == Some(self.version.as_str())
                    && same_content(&self.source, path, binary.is_some())
                    && binary.is_none_or(|binary| {
                        binaries::installed_digest(path).is_some_and(|d| d == binary.sha256)
                    })
            });
    }

    /// 安装前提示的下载说明，没有预编译程序要下载时为 `None`。
    pub(super) fn download_line(&self) -> Option<String> {
        self.binary.as_ref().map(binaries::download_line)
    }
}

/// 插件目录操作的结果。
#[derive(Debug)]
pub enum PluginOperation {
    /// 安装成功，附带插件目录、标识、版本、权限声明、可选的 Git 来源与树对象号。
    Installed {
        /// 本地目录或压缩包是否以不同的内容替换了已安装的插件：没有可核对的来源，须重新开启。
        replaced_locally: bool,
        folder: PathBuf,
        id: String,
        version: String,
        permissions: Vec<Permission>,
        source: Option<PluginSource>,
        tree: Option<String>,
    },
    /// 已移除插件，参数是按其删除记录的插件标识、插件目录与是否为开发插件。
    Removed {
        id: Option<String>,
        folder: PathBuf,
        development: bool,
    },
    /// 插件目录已打开。
    Opened,
    /// 新建插件的结果：规范化后的插件目录，或失败的原因。
    Created(Result<PathBuf, String>),
}

pub(super) fn invalid() -> String {
    t!("settings-plugin-invalid-package").to_owned()
}

pub(super) fn io_problem(error: io::Error) -> String {
    error.to_string()
}

/// 读写 `path` 失败时的说明，以路径开头。
pub(super) fn path_problem(path: &Path) -> impl Fn(io::Error) -> String + '_ {
    move |error| format!("{} · {error}", path.display())
}

/// 提示中显示的条目名称，控制字符转义显示。
fn shown_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_control() {
                c.escape_default().to_string()
            } else {
                c.to_string()
            }
        })
        .collect()
}

#[cfg(windows)]
#[allow(clippy::disallowed_methods, reason = "只清理本机插件临时目录")]
fn clear_readonly(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            clear_readonly(&path);
        } else if kind.is_file()
            && let Ok(metadata) = entry.metadata()
        {
            let mut permissions = metadata.permissions();
            if permissions.readonly() {
                #[allow(clippy::permissions_set_readonly_false)]
                permissions.set_readonly(false);
                let _ = std::fs::set_permissions(&path, permissions);
            }
        }
    }
}

pub(super) fn remove_temp_dir(path: &Path) {
    #[cfg(windows)]
    clear_readonly(path);
    if let Err(error) = fs::remove_all(path)
        && !fs::is_absent(&error)
    {
        eprintln!("winc: {error}");
    }
}

fn next_temp_dir(root: &Path) -> Result<PathBuf, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = root.join(format!("{TEMP_PREFIX}{}-{n}", std::process::id()));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(io_problem(error)),
        }
    }
}

#[allow(clippy::disallowed_methods, reason = "只锁定本机插件临时目录")]
pub(super) fn create_temp_dir(root: &Path) -> Result<Arc<TempDirGuard>, String> {
    let _lock = lock_plugins(root)?;
    let path = next_temp_dir(root)?;
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.join(TEMP_LOCK))
        .map_err(|error| {
            remove_temp_dir(&path);
            io_problem(error)
        })?;
    if let Err(error) = file.lock() {
        drop(file);
        remove_temp_dir(&path);
        return Err(io_problem(error));
    }
    Ok(Arc::new(TempDirGuard {
        path,
        lock: Some(file),
    }))
}

#[allow(clippy::disallowed_methods, reason = "只检查本机插件临时目录的锁")]
fn temp_is_busy(path: &Path) -> bool {
    let file = match std::fs::OpenOptions::new()
        .write(true)
        .open(path.join(TEMP_LOCK))
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => return true,
    };
    file.try_lock().is_err()
}

/// 清理上次异常退出遗留在本机插件目录中的临时目录。
pub(crate) fn cleanup_stale_temps(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let has_temp = entries
        .filter_map(Result::ok)
        .any(|entry| entry.kind.is_dir() && entry.name.to_string_lossy().starts_with(TEMP_PREFIX));
    if !has_temp {
        return;
    }
    let Ok(_lock) = lock_plugins(root) else {
        return;
    };
    cleanup_stale_temps_locked(root);
}

fn cleanup_stale_temps_locked(root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        if !entry.kind.is_dir() || !entry.name.to_string_lossy().starts_with(TEMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        if temp_is_busy(&path) || !settle_interrupted(root, &path) {
            continue;
        }
        remove_temp_dir(&path);
    }
}

/// 处理临时目录 `stage` 中异常中断的替换，返回之后能否删除这个临时目录。
///
/// 没有标记时可以删除。标记记下的插件文件夹已不存在、旧版本仍在临时目录中时，先把旧版本放回。
/// 标记为空、无法读取或放回失败时保留。
fn settle_interrupted(root: &Path, stage: &Path) -> bool {
    let name = match fs::read_to_string(stage.join(KEEP_MARKER)) {
        Ok(name) => name,
        Err(error) => return fs::is_absent(&error),
    };
    if name.contains('/') || relative_path(&name).is_none() || name.starts_with(TEMP_PREFIX) {
        return false;
    }
    let (dest, previous) = (root.join(&name), stage.join(PREVIOUS));
    if fs::symlink_metadata(&dest).is_ok()
        || !fs::symlink_metadata(&previous).is_ok_and(|metadata| metadata.is_dir())
    {
        return true;
    }
    fs::rename(&previous, &dest).is_ok()
}

/// 读出压缩包中目录前缀 `prefix` 下的清单，并按界面语言解析。
fn inspect_zip(zip: &Archive<'_>, prefix: &str) -> Result<Plugin, String> {
    let manifest_name = format!("{prefix}plugin.json");
    let index = zip
        .names()
        .position(|name| name == manifest_name)
        .ok_or_else(invalid)?;
    let size = zip.regular_size(index).ok_or_else(invalid)?;
    if size > super::MAX_MANIFEST_BYTES {
        return Err(t!("settings-plugin-manifest-too-large").to_owned());
    }
    let manifest = zip
        .read_at(index)
        .ok_or_else(invalid)?
        .map_err(|_| invalid())?;
    let manifest = std::str::from_utf8(&manifest).map_err(|_| invalid())?;
    let mut plugin = Plugin::parse(manifest, winc_version::VERSION)?;
    let locales = locales::load_locales_from_zip(zip, prefix);
    plugin.apply_locales(&locales, crate::current_locale());
    Ok(plugin)
}

/// 返回插件目录 `root` 中放新插件 `id` 的文件夹：以标识命名，该名称已被占用（例如另一个插件的
/// 文件夹）时依次加上 `-2`、`-3` 等后缀。
fn free_folder(root: &Path, id: &str) -> PathBuf {
    let mut path = root.join(id);
    let mut n = 1;
    while fs::symlink_metadata(&path).is_ok() {
        n += 1;
        path = root.join(format!("{id}-{n}"));
    }
    path
}

pub(super) fn installed(
    root: &Path,
    id: &str,
) -> Result<Option<(PathBuf, Option<String>)>, String> {
    let entries = match fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if fs::is_absent(&error) => return Ok(None),
        Err(error) => return Err(io_problem(error)),
    };
    let mut matches = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_problem)?;
        if entry.kind.is_dir() && holds_plugin(&entry.name) {
            let path = entry.path();
            let plugin = read_manifest(&path).ok();
            // 按清单中的标识匹配。清单无法读取时，以标识命名的文件夹视为该插件，以便替换修复。
            if plugin
                .as_ref()
                .map_or(entry.name == id, |plugin| plugin.id == id)
            {
                matches.push((path, plugin.map(|plugin| plugin.version)));
            }
        }
    }
    if matches.len() > 1 {
        return Err(t!("settings-plugin-duplicate", id = id));
    }
    Ok(matches.pop())
}

/// 用已读出的清单准备安装 `source`（已规范化的目录或压缩包）中的插件。
fn prepare_plugin_at(
    source: PathBuf,
    root: &Path,
    archive: Option<String>,
    plugin: Plugin,
) -> Result<InstallPlugin, String> {
    let old = installed(root, &plugin.id)?;
    // 插件目录可以是符号链接，与已规范化的来源比较时同样规范化。
    let real = |path: &Path| canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let real_root = real(root);
    if old.as_ref().is_some_and(|(path, _)| real(path) == source)
        || source == real_root
        || real_root.starts_with(&source)
    {
        return Err(invalid());
    }
    // 不替换为本机 Winc 无法运行的版本：替换后已安装的版本即失效，且无法回退。
    if old.is_some() && !plugin.compatible {
        return Err(t!(
            "settings-plugin-update-incompatible",
            name = plugin.name.as_str(),
            version = plugin.version.as_str(),
            winc = plugin.winc.as_str()
        ));
    }
    let changelog = (old.is_some() && archive.is_none())
        .then(|| docs::PluginDocs::find(&source))
        .and_then(|docs| docs::read_doc(docs.get(PluginDoc::Changelog)?).ok())
        .map(Arc::from);
    let binary = binaries::for_machine(&plugin)?;
    Ok(InstallPlugin {
        source,
        archive,
        root: root.to_path_buf(),
        old,
        id: plugin.id,
        name: plugin.name,
        version: plugin.version,
        permissions: plugin.permissions,
        git_source: None,
        git_tree: None,
        temp: None,
        changelog,
        updating: false,
        unchanged: false,
        binary,
        archive_sha256: None,
        risk_confirmed: false,
    })
}

pub(super) fn prepare_folder(folder: PathBuf, root: &Path) -> Result<InstallPlugin, String> {
    let folder = canonicalize(&folder).map_err(path_problem(&folder))?;
    let plugin = read_localized_manifest(&folder)?;
    prepare_plugin_at(folder, root, None, plugin)
}

/// 返回来源中插件所在目录的名称，插件位于来源根目录时返回来源的文件名。
fn folder_label(source: &Path, folder: &str) -> String {
    let name = folder
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    if name.is_empty() {
        source
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    } else {
        name.to_owned()
    }
}

/// 准备「安装插件…」所选的目录或压缩包：只有一个插件时返回它，有多个时返回待选择的列表。
fn prepare_source(source: PathBuf, root: PathBuf, archive: bool) -> Result<PluginFound, String> {
    let source = canonicalize(&source).map_err(path_problem(&source))?;
    let items = if archive {
        let bytes = read_bounded_zip(&source)?;
        let zip_sha256 = {
            use sha2::{Digest, Sha256};
            format!("{:x}", Sha256::digest(&bytes))
        };
        let zip = Archive::open(&bytes).map_err(|_| invalid())?;
        sources::zip_plugins(&zip)?
            .into_iter()
            .map(|prefix| Candidate {
                folder: folder_label(&source, &prefix),
                plugin: inspect_zip(&zip, &prefix).and_then(|plugin| {
                    let mut prepared =
                        prepare_plugin_at(source.clone(), &root, Some(prefix), plugin)?;
                    prepared.archive_sha256 = Some(zip_sha256.clone());
                    Ok(prepared)
                }),
            })
            .collect()
    } else {
        let mut folders = sources::plugin_folders(&source)?;
        // 目录中没有插件时按目录本身准备，报告缺少清单。
        if folders.is_empty() {
            folders.push(source.clone());
        }
        folders
            .into_iter()
            .map(|folder| Candidate {
                folder: folder_label(&folder, ""),
                plugin: prepare_folder(folder, &root),
            })
            .collect()
    };
    sources::found(source.display().to_string(), items)
}

/// 准备克隆的仓库中位于 `source` 的插件，`path` 是它相对仓库的路径，`trees` 是克隆的
/// 提交中各插件目录的路径与树对象号。
pub(super) fn prepare_from_git(
    source: PathBuf,
    root: &Path,
    url: &str,
    commit: &str,
    path: Option<String>,
    trees: &[(String, String)],
    temp: &Arc<TempDirGuard>,
) -> Result<InstallPlugin, String> {
    let mut prepared = prepare_folder(source, root)?;
    prepared.git_tree = (trees.iter())
        .find(|(name, _)| path.as_ref() == Some(name))
        .map(|(_, tree)| tree.clone());
    prepared.git_source = Some(PluginSource {
        registry: None,
        url: url.to_owned(),
        commit: commit.to_owned(),
        path,
    });
    prepared.temp = Some(Arc::clone(temp));
    Ok(prepared)
}

/// 访达为带自定义图标的文件夹生成的隐藏文件，不属于插件内容。
const FINDER_ICON: &str = "Icon\r";

/// 把插件目录 `from` 复制到 `into`，顶层的 `.git` 和各层的 [`FINDER_ICON`] 不复制。
///
/// 遇到符号链接、无法在所有系统上使用的名称或其他种类的条目时，返回指明其相对路径的原因。
fn copy_folder(from: &Path, into: &Path) -> Result<(), String> {
    let mut dirs = vec![(from.to_path_buf(), into.to_path_buf(), String::new())];
    while let Some((from, into, prefix)) = dirs.pop() {
        for entry in fs::read_dir(&from).map_err(path_problem(&from))? {
            let entry = entry.map_err(path_problem(&from))?;
            if (prefix.is_empty() && entry.name == ".git") || entry.name == FINDER_ICON {
                continue;
            }
            let label = format!("{prefix}{}", shown_name(&entry.name.to_string_lossy()));
            let Some(name) = entry
                .name
                .to_str()
                .filter(|name| relative_path(name).is_some() && !name.contains('/'))
            else {
                return Err(t!("settings-plugin-entry-name", path = label));
            };
            let source = entry.path();
            let dest = into.join(name);
            if entry.kind.is_dir() {
                fs::create_dir(&dest).map_err(path_problem(&dest))?;
                dirs.push((source, dest, format!("{label}/")));
            } else if entry.kind.is_file() {
                fs::copy(&source, dest).map_err(path_problem(&source))?;
            } else if entry.kind.is_symlink() {
                return Err(t!("settings-plugin-entry-link", path = label));
            } else {
                return Err(t!("settings-plugin-entry-kind", path = label));
            }
        }
    }
    Ok(())
}

/// 文件 `a` 与 `b` 的内容和可执行位是否都相同。
fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(left), Ok(right)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) else {
        return false;
    };
    let exec = |metadata: &fs::Metadata| metadata.unix.map(|unix| unix.mode & 0o111);
    left.len == right.len
        && exec(&left) == exec(&right)
        && matches!((fs::read(a), fs::read(b)), (Ok(left), Ok(right)) if left == right)
}

/// 目录 `from` 复制后的内容是否与已安装的插件目录 `installed` 相同：各层条目的名称和种类相同，
/// 文件的内容和可执行位相同。`from` 顶层的 `.git` 和各层的 [`FINDER_ICON`] 不复制，也不比较。
/// `downloaded` 为真时两侧顶层的 [`BIN_DIR`] 由下载的程序替换，同样不比较。
fn same_content(from: &Path, installed: &Path, downloaded: bool) -> bool {
    let list = |dir: &Path, top: bool, source: bool| {
        let entries = fs::read_dir(dir).ok()?;
        let mut kinds = entries
            .map(|entry| entry.ok().map(|entry| (entry.name, entry.kind)))
            .collect::<Option<std::collections::BTreeMap<_, _>>>()?;
        kinds.retain(|name, _| {
            !(top && source && name == ".git")
                && !(top && downloaded && name == BIN_DIR)
                && name != FINDER_ICON
        });
        Some(kinds)
    };
    let mut dirs = vec![(from.to_path_buf(), installed.to_path_buf(), true)];
    while let Some((from, installed, top)) = dirs.pop() {
        let (Some(left), Some(right)) = (list(&from, top, true), list(&installed, top, false))
        else {
            return false;
        };
        if left != right {
            return false;
        }
        for (name, kind) in left {
            let (from, installed) = (from.join(&name), installed.join(&name));
            match kind {
                fs::Kind::Dir => dirs.push((from, installed, false)),
                fs::Kind::File if same_file(&from, &installed) => {}
                _ => return false,
            }
        }
    }
    true
}

/// 读取本地插件压缩包，先核对为普通文件且不超过大小上限。
fn read_bounded_zip(source: &Path) -> Result<Vec<u8>, String> {
    const MAX_ZIP_BYTES: u64 = 260 * 1024 * 1024;
    let meta = fs::symlink_metadata(source).map_err(path_problem(source))?;
    if !meta.is_file() || meta.len > MAX_ZIP_BYTES {
        return Err(invalid());
    }
    fs::read(source).map_err(path_problem(source))
}

/// 把压缩包中目录前缀 `prefix` 之下的条目解压到 `into`，其他插件、来源中的其他文件和
/// [`sources::zip_metadata`] 不解压。
fn unpack(source: &Path, into: &Path, prefix: &str) -> Result<(), String> {
    let bytes = read_bounded_zip(source)?;
    unpack_bytes(&bytes, into, prefix)
}

/// 同 [`unpack`]，压缩包的内容 `bytes` 已在内存中。
fn unpack_bytes(bytes: &[u8], into: &Path, prefix: &str) -> Result<(), String> {
    const MAX_ENTRIES: usize = 10_000;
    const MAX_FILE_BYTES: usize = 256 * 1024 * 1024;
    const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

    let zip = Archive::open(bytes).map_err(|_| invalid())?;
    let mut seen = std::collections::BTreeSet::new();
    let mut total = 0usize;
    for (index, name) in zip.names().enumerate() {
        let Some(name) = name.strip_prefix(prefix).filter(|name| !name.is_empty()) else {
            continue;
        };
        if sources::zip_metadata(name) {
            continue;
        }
        let file = !name.ends_with('/');
        let name = name.strip_suffix('/').unwrap_or(name);
        let path = relative_path(name)
            .ok_or_else(|| t!("settings-plugin-entry-name", path = shown_name(name)))?;
        if seen.len() >= MAX_ENTRIES || !seen.insert(name.to_lowercase()) {
            return Err(invalid());
        }
        let dest = into.join(path);
        if file {
            let Some(size) = zip.regular_size(index) else {
                return Err(t!("settings-plugin-entry-link", path = shown_name(name)));
            };
            if size > MAX_FILE_BYTES
                || total
                    .checked_add(size)
                    .is_none_or(|sum| sum > MAX_TOTAL_BYTES)
            {
                return Err(invalid());
            }
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(io_problem)?;
            }
            let bytes = zip
                .read_at(index)
                .ok_or_else(invalid)?
                .map_err(|_| invalid())?;
            if bytes.len() != size {
                return Err(invalid());
            }
            total += size;
            fs::create_new(&dest, &bytes).map_err(io_problem)?;
            if zip.is_executable(index) {
                make_executable(&dest).map_err(io_problem)?;
            }
        } else {
            fs::create_dir_all(dest).map_err(io_problem)?;
        }
    }
    Ok(())
}

/// 给可以读取文件 `path` 的各类用户加上执行权限。Windows 上没有可执行位。
#[allow(clippy::disallowed_methods, reason = "只修改本机插件目录")]
pub(super) fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = std::fs::metadata(path)?.permissions();
        let mode = permissions.mode();
        permissions.set_mode(mode | ((mode & 0o444) >> 2));
        std::fs::set_permissions(path, permissions)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// 插件目录中的锁文件：安装、更新、移除和清理临时目录时独占，读取插件目录时共享。
const PLUGINS_LOCK: &str = ".winc-plugin-lock";

/// 读取插件目录 `root` 时持有的共享锁，等到正在进行的安装、更新或移除结束，不会读到替换到一半
/// 的插件目录。还没有锁文件时（从未在此安装过插件）不锁定。
#[allow(clippy::disallowed_methods, reason = "只锁定本机插件目录")]
pub(super) fn share_plugins(root: &Path) -> Option<std::fs::File> {
    let file = std::fs::File::open(root.join(PLUGINS_LOCK)).ok()?;
    file.lock_shared().ok()?;
    Some(file)
}

#[allow(clippy::disallowed_methods, reason = "只锁定本机插件目录")]
fn lock_plugins(root: &Path) -> Result<std::fs::File, String> {
    fs::create_dir_all(root).map_err(io_problem)?;
    // 插件目录本身可以是指向其他位置的符号链接，其中的条目仍按不跟随链接处理。
    if !fs::metadata(root).is_ok_and(|metadata| metadata.is_dir()) {
        let path = root.display().to_string();
        return Err(t!("settings-plugin-root-not-folder", path = path));
    }
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(PLUGINS_LOCK))
        .map_err(io_problem)?;
    file.lock().map_err(io_problem)?;
    Ok(file)
}

/// 用下载的压缩包 `bytes` 替换插件目录 `data` 中的 [`BIN_DIR`]，并记下压缩包的 SHA-256。
fn place_binary(data: &Path, binary: &Binary, bytes: &[u8]) -> Result<(), String> {
    let dir = data.join(BIN_DIR);
    if let Err(error) = fs::remove_all(&dir)
        && !fs::is_absent(&error)
    {
        return Err(path_problem(&dir)(error));
    }
    fs::create_dir(&dir).map_err(path_problem(&dir))?;
    unpack_bytes(bytes, &dir, "")?;
    let digest = dir.join(DIGEST_FILE);
    fs::create_new(&digest, binary.sha256.as_bytes()).map_err(path_problem(&digest))
}

pub(super) fn install(prepared: InstallPlugin) -> Result<PluginOperation, String> {
    let InstallPlugin {
        source,
        archive,
        root,
        id,
        name,
        version,
        old,
        git_source,
        git_tree,
        temp,
        binary,
        ..
    } = prepared;
    // 下载在持有插件目录的锁之前进行，不阻塞其他窗口读取插件。
    let downloaded = (binary.as_ref())
        .map(|binary| binaries::download(&name, binary))
        .transpose()?;
    let _lock = lock_plugins(&root)?;
    cleanup_stale_temps_locked(&root);
    if installed(&root, &id)? != old {
        return Err(t!("settings-plugin-install-changed").to_owned());
    }
    let dest = match &old {
        Some((path, _)) => path.clone(),
        None => free_folder(&root, &id),
    };
    if fs::symlink_metadata(&dest).is_ok_and(|metadata| !metadata.is_dir()) {
        return Err(invalid());
    }

    let stage = next_temp_dir(&root)?;
    let data = stage.join("data");
    let backup = stage.join(PREVIOUS);
    let mut retain_backup = false;
    let result = (|| {
        fs::create_dir(&data).map_err(io_problem)?;
        if let Some(prefix) = &archive {
            unpack(&source, &data, prefix)?
        } else {
            copy_folder(&source, &data)?
        }
        let plugin = read_manifest(&data)?;
        if plugin.id != id
            || plugin.version != version
            || binaries::selected(&plugin) != binary.as_ref()
        {
            return Err(t!("settings-plugin-install-changed").to_owned());
        }
        if let (Some(binary), Some(bytes)) = (&binary, &downloaded) {
            place_binary(&data, binary, bytes)?;
        }
        let unchanged = same_content(&data, &dest, binary.is_some())
            && binary.as_ref().is_none_or(|binary| {
                binaries::installed_digest(&dest).as_deref() == Some(binary.sha256.as_str())
            });
        let replaced_locally = old.is_some() && git_source.is_none() && !unchanged;
        if old.is_some() {
            let name = dest.file_name().and_then(std::ffi::OsStr::to_str);
            let marker = name.unwrap_or_default().as_bytes();
            fs::write(stage.join(KEEP_MARKER), marker).map_err(io_problem)?;
            rename_with_retry(&dest, &backup).map_err(io_problem)?;
        }
        if let Err(error) = rename_with_retry(&data, &dest) {
            if old.is_some()
                && let Err(restore) = rename_with_retry(&backup, &dest)
            {
                retain_backup = true;
                return Err(t!(
                    "settings-plugin-restore-failed",
                    path = backup.display().to_string(),
                    error = restore.to_string()
                ));
            }
            return Err(io_problem(error));
        }
        bump_install_epoch(&dest);
        Ok(PluginOperation::Installed {
            replaced_locally,
            folder: dest,
            id,
            version: plugin.version,
            permissions: plugin.permissions,
            source: git_source,
            tree: git_tree,
        })
    })();
    if !retain_backup {
        remove_temp_dir(&stage);
    }
    drop(temp);
    result
}

impl App {
    pub(in crate::app) fn plugins_root(&self) -> Option<PathBuf> {
        self.plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref())
            .map(|catalog| catalog.folder.clone())
            .or_else(winc_config::plugins_dir)
    }

    /// 返回已登记的开发插件目录。
    pub(crate) fn development_plugins(&self) -> &[PathBuf] {
        &self.config.plugins_dev
    }

    /// 把目录 `path` 按真实路径登记为开发插件。已登记过时不重复登记。位于插件目录之中时不登记，
    /// 提示其中的插件已经加载。
    pub(in crate::app) fn register_plugin_folder(&mut self, path: PathBuf) {
        if !self.plugins_enabled() || !path.is_absolute() || winc_backend::is_remote(&path) {
            return;
        }
        let real = |path: &Path| canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let path = real(&path);
        let root = self.plugins_root();
        if root.is_some_and(|root| path.starts_with(real(&root))) {
            let shown = path.display().to_string();
            let message = t!("settings-plugin-dev-installed", path = shown);
            self.notify(NoticeKind::Info, message);
            return;
        }
        let registered = &self.config.plugins_dev;
        if registered.iter().any(|folder| real(folder) == path) {
            return;
        }
        self.config.plugins_dev.push(path);
        self.save_config();
    }

    pub(in crate::app) fn prepare_plugin(&mut self, source: PathBuf, archive: bool) {
        if !self.plugins_enabled() {
            return;
        }
        let Some(root) = self.plugins_root() else {
            return;
        };
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let result = prepare_source(source, root, archive);
                let _ = proxy.send_event(UserEvent::PluginPrepared(Box::new(result)));
            });
        } else {
            let result = prepare_source(source, root, archive);
            self.plugin_found(result);
        }
    }

    fn same_plugin_origin(&self, id: &str, next: &PluginSource) -> bool {
        self.state
            .plugin_source(id)
            .is_some_and(|prior| prior.same_origin(next))
    }

    pub(in crate::app) fn plugin_prepared(&mut self, result: Result<InstallPlugin, String>) {
        if !self.plugins_enabled() {
            return;
        }
        let result = match result {
            Ok(plugin) => {
                if let Some(risk) = risks::match_prepared(&plugin) {
                    if risk.action == risks::RiskAction::Block {
                        self.show_risk_blocked_install(&plugin.name, &risk.reason);
                        if self.plugin_update_confirming(&plugin.id) {
                            self.next_plugin_update();
                        }
                        return;
                    }
                    if !plugin.risk_confirmed {
                        let name = plugin.name.clone();
                        let sequenced = self.plugin_update_confirming(&plugin.id);
                        let shown = self.show_risk_warning_dialog(
                            &name,
                            &risk.reason,
                            true,
                            sequenced,
                            RiskProceed::InstallPrepared(Box::new(plugin)),
                        );
                        if sequenced && !shown {
                            self.next_plugin_update();
                        }
                        return;
                    }
                }
                Ok(plugin)
            }
            err => err,
        };
        match result {
            Ok(plugin) if plugin.unchanged => self.keep_unchanged_plugin(plugin),
            Ok(plugin)
                if plugin.old.is_some()
                    && plugin.updating
                    && plugin
                        .git_source
                        .as_ref()
                        .is_some_and(|next| self.same_plugin_origin(&plugin.id, next))
                    && plugin.binary.as_ref().is_none_or(|binary| {
                        plugin.old.as_ref().is_some_and(|(old_dir, _)| {
                            binaries::installed_digest(old_dir).as_deref()
                                == Some(binary.sha256.as_str())
                        })
                    }) =>
            {
                self.install_plugin(plugin);
            }
            Ok(plugin) if plugin.old.is_some() => {
                let old = plugin
                    .old
                    .as_ref()
                    .and_then(|(_, version)| version.as_deref())
                    .unwrap_or_else(|| t!("settings-plugin-error"));
                let message = t!("settings-plugin-replace", name = plugin.name.as_str());
                let mut detail = t!(
                    "settings-plugin-replace-detail",
                    old = old,
                    new = plugin.version.as_str()
                );
                if let Some(next) = plugin.git_source.as_ref().filter(|s| s.registry.is_some())
                    && !self.same_plugin_origin(&plugin.id, next)
                {
                    let prior = self.state.plugin_source(&plugin.id);
                    detail.push('\n');
                    let old = match prior {
                        None => t!("settings-plugin-source-local"),
                        Some(source)
                            if source.registry.is_none() && source.same_repository(&next.url) =>
                        {
                            t!("settings-plugin-source-manual")
                        }
                        Some(source) => source.url.as_str(),
                    };
                    detail.push_str(&t!(
                        "settings-plugin-transfer",
                        old = old,
                        new = next.url.as_str()
                    ));
                }
                if plugin.git_source.is_none() {
                    detail.push('\n');
                    detail.push_str(t!("settings-plugin-replace-reapprove"));
                }
                if let Some(line) = plugin.download_line() {
                    detail.push('\n');
                    detail.push_str(&line);
                }
                let sequenced = self.plugin_update_confirming(&plugin.id);
                let changelog = plugin.changelog.clone().map(|text| {
                    let title = t!(
                        "settings-plugin-changelog-title",
                        name = plugin.name.as_str()
                    );
                    (title, text)
                });
                let mut buttons = vec![AlertButton::destructive(t!("cmd-replace"))];
                if changelog.is_some() {
                    buttons.push(AlertButton::new(PluginDoc::Changelog.label()));
                }
                buttons.push(AlertButton::cancel(t!("common-cancel")));
                let cancel = buttons.len() - 1;
                // 「查看更新日志」关掉确认框，在阅读标签中显示读入内存的更新日志，不替换。
                let shown = self.show_alert(&message, &detail, buttons, None, move |index, _| {
                    if index == 0 {
                        Some(UserEvent::PluginReplace(Box::new(plugin.clone())))
                    } else if index == cancel {
                        sequenced.then_some(UserEvent::PluginUpdateNext)
                    } else {
                        let (title, text) = changelog.clone()?;
                        let event = docs::PluginDocEvent::Changelog {
                            title,
                            text,
                            sequenced,
                        };
                        Some(UserEvent::PluginDoc(Box::new(event)))
                    }
                });
                if sequenced && !shown {
                    self.next_plugin_update();
                }
            }
            Ok(plugin) if plugin.binary.is_some() => {
                let message = plugin.name.clone();
                let detail = plugin.download_line().unwrap_or_default();
                let sequenced = self.plugin_update_confirming(&plugin.id);
                let buttons = vec![
                    AlertButton::new(t!("settings-plugin-install")),
                    AlertButton::cancel(t!("common-cancel")),
                ];
                let shown = self.show_alert(&message, &detail, buttons, None, move |index, _| {
                    if index == 0 {
                        Some(UserEvent::PluginReplace(Box::new(plugin.clone())))
                    } else {
                        sequenced.then_some(UserEvent::PluginUpdateNext)
                    }
                });
                if sequenced && !shown {
                    self.next_plugin_update();
                }
            }
            Ok(plugin) => self.install_plugin(plugin),
            Err(error) => self.plugin_operation(Err(error)),
        }
    }

    /// 更新的插件目录和版本都没有变化：不替换目录，只记下新的来源。单独更新时提示已是最新。
    fn keep_unchanged_plugin(&mut self, plugin: InstallPlugin) {
        if !self.plugin_update_all_running() {
            self.notify(NoticeKind::Info, t!("settings-plugin-git-up-to-date"));
        }
        self.plugin_update_installing(&plugin.id);
        let folder = plugin
            .old
            .as_ref()
            .map(|(path, _)| path.clone())
            .unwrap_or_else(|| plugin.root.join(&plugin.id));
        self.plugin_operation(Ok(PluginOperation::Installed {
            replaced_locally: false,
            folder,
            id: plugin.id,
            version: plugin.version,
            permissions: plugin.permissions,
            source: plugin.git_source,
            tree: plugin.git_tree,
        }));
    }

    pub(in crate::app) fn install_plugin(&mut self, prepared: InstallPlugin) {
        if let Some(risk) = risks::match_prepared(&prepared)
            && risk.action == risks::RiskAction::Block
        {
            self.show_risk_blocked_install(&prepared.name, &risk.reason);
            self.plugin_update_installed(Some(&prepared.id));
            return;
        }
        self.plugin_update_installing(&prepared.id);
        if prepared.old.is_some() && self.keep_editing_pages_anywhere(Some(&prepared.id)) {
            self.plugin_update_installed(Some(&prepared.id));
            return;
        }
        // 下载或等待替换确认期间，所选提交可能已被撤销或下架。
        if let Some(source) = prepared
            .git_source
            .as_ref()
            .filter(|s| s.registry.is_some())
            && let Some(index) = self.latest_registry()
            && !index
                .entry(&prepared.id)
                .is_some_and(|entry| entry.confirms(&prepared.version, source))
        {
            self.plugin_operation(Err(t!("settings-plugin-registry-changed").to_owned()));
            return;
        }
        let stop_id = prepared.old.as_ref().map(|_| prepared.id.clone());
        self.run_plugin_fs_operation(stop_id, move || install(prepared));
    }

    pub(in crate::app) fn ask_remove_plugin(&mut self, path: &Path) {
        let Some(plugin) = self.plugin_in(path) else {
            return;
        };
        if let Ok(manifest) = &plugin.manifest {
            let id = manifest.id.clone();
            if self.keep_editing_pages_anywhere(Some(&id)) {
                return;
            }
        }
        let Some(plugin) = self.plugin_in(path) else {
            return;
        };
        let message = t!("settings-plugin-remove-confirm", name = plugin.name());
        let path_label = path.display().to_string();
        let detail = if plugin.development {
            t!(
                "settings-plugin-remove-development-detail",
                path = path_label
            )
        } else {
            t!("settings-plugin-remove-detail", path = path_label)
        };
        let path = path.to_path_buf();
        self.show_confirm(&message, &detail, t!("settings-plugin-remove"), move |ok| {
            ok.then(|| UserEvent::PluginRemove(path.clone()))
        });
    }

    pub(in crate::app) fn remove_plugin(&mut self, path: PathBuf) {
        let Some(catalog) = self
            .plugins
            .as_ref()
            .and_then(|plugins| plugins.catalog.as_ref())
        else {
            return;
        };
        let Some(plugin) = catalog.plugin_in(&path) else {
            return;
        };
        let id = plugin
            .manifest
            .as_ref()
            .ok()
            .map(|plugin| plugin.id.clone());
        // 清单无法读取时，按目录名删除安装时以该名称记下的记录。
        let records = id.clone().or_else(|| {
            let name = path.file_name()?.to_str()?;
            winc_config::plugin::valid_id(name).then(|| name.to_owned())
        });
        let development = plugin.development;
        let root = catalog.folder.clone();
        if let Some(check) = records.clone()
            && self.keep_editing_pages_anywhere(Some(&check))
        {
            return;
        }
        if development {
            self.config.plugins_dev.retain(|folder| *folder != path);
            self.plugin_operation(Ok(PluginOperation::Removed {
                id: records,
                folder: path,
                development: true,
            }));
            self.save_config();
            return;
        }
        let stop_id = records.clone();
        self.run_plugin_fs_operation(stop_id, move || {
            let _lock = lock_plugins(&root)?;
            if path.parent() != Some(root.as_path())
                || !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir())
            {
                return Err(invalid());
            }
            let current = read_manifest(&path).ok().map(|plugin| plugin.id);
            if current != id {
                return Err(t!("settings-plugin-install-changed").to_owned());
            }
            // 先整个移入临时目录再删除：删除中途失败时，剩下的内容留在临时目录中，下次清理时删除，
            // 不会在插件目录中留下残缺的插件。
            let trash = next_temp_dir(&root)?;
            if let Err(error) = rename_with_retry(&path, &trash.join(PREVIOUS)) {
                remove_temp_dir(&trash);
                return Err(path_problem(&path)(error));
            }
            remove_temp_dir(&trash);
            Ok(PluginOperation::Removed {
                id: records,
                folder: path,
                development: false,
            })
        });
    }

    pub(in crate::app) fn open_plugin_folder(&mut self, path: PathBuf) {
        self.run_plugin_operation(move || {
            crate::system::open_with_default_app(&path).map_err(path_problem(&path))?;
            Ok(PluginOperation::Opened)
        });
    }

    pub(in crate::app) fn open_plugins_folder(&mut self) {
        if let Some(root) = winc_config::plugins_dir() {
            self.run_plugin_operation(move || {
                fs::create_dir_all(&root).map_err(io_problem)?;
                crate::system::open_with_default_app(&root).map_err(io_problem)?;
                Ok(PluginOperation::Opened)
            });
        }
    }

    /// 是否有标识为 `id` 的开发插件。
    fn development_plugin_has(&self, id: &str) -> bool {
        let catalog = self.plugins.as_ref().and_then(|p| p.catalog.as_ref());
        catalog.is_some_and(|catalog| {
            (catalog.plugins.iter()).any(|plugin| {
                plugin.development && plugin.manifest.as_ref().is_ok_and(|m| m.id == id)
            })
        })
    }

    /// 插件目录中除 `folder` 之外是否还有标识为 `id` 的插件。
    fn plugin_id_remains(&self, id: &str, folder: &Path) -> bool {
        let catalog = self.plugins.as_ref().and_then(|p| p.catalog.as_ref());
        catalog.is_some_and(|catalog| {
            catalog.plugins.iter().any(|plugin| {
                plugin.folder != folder && plugin.manifest.as_ref().is_ok_and(|m| m.id == id)
            })
        })
    }

    fn run_plugin_fs_operation(
        &mut self,
        plugin_id: Option<String>,
        work: impl FnOnce() -> Result<PluginOperation, String> + Send + 'static,
    ) {
        if !self.plugins_enabled() {
            return;
        }
        if let Some(plugin) = plugin_id {
            if self.link.proxy.is_some() {
                self.link
                    .shared
                    .queue_plugin_fs_op(self.link.key, plugin, Box::new(work));
            } else {
                if let Some(handle) = self.stop_code_plugin_for_fs(&plugin) {
                    handle.wait(Duration::from_secs(2));
                }
                let result = work();
                self.plugin_operation(result);
                self.code_settled();
            }
        } else {
            self.run_plugin_operation(work);
        }
    }

    pub(super) fn run_plugin_operation(
        &mut self,
        work: impl FnOnce() -> Result<PluginOperation, String> + Send + 'static,
    ) {
        if !self.plugins_enabled() {
            return;
        }
        if let Some(proxy) = self.link.proxy.clone() {
            winc_editor::background::spawn_blocking(move || {
                let _ = proxy.send_event(UserEvent::PluginOperation(Box::new(work())));
            });
        } else {
            let result = work();
            self.plugin_operation(result);
        }
    }

    pub(crate) fn plugin_operation(&mut self, result: Result<PluginOperation, String>) {
        match result {
            Ok(PluginOperation::Installed {
                folder,
                id,
                version,
                permissions,
                mut source,
                tree,
                replaced_locally,
            }) => {
                // 写入目录期间收到的撤销也适用于刚安装的提交。
                if let Some(source) = &mut source
                    && let Some(record) = &mut source.registry
                    && let Some(index) = self.latest_registry()
                {
                    record.status = index.installed_status(&id, &source.commit);
                }
                self.forget_plugin_update(&id);
                let installed = id.clone();
                // 来源改变后须重新批准，机密设置只留给同一来源的插件。开发插件的批准另行记录，
                // 机密设置在开发插件覆盖时归它所有。
                let moved = match (self.state.plugin_source(&id), source.as_ref()) {
                    (Some(a), Some(b)) => !a.same_origin(b),
                    (None, None) => false,
                    _ => true,
                };
                if moved && !self.development_plugin_has(&id) {
                    self.forget_all_plugin_secrets(&id);
                }
                let official_tools = !replaced_locally
                    && official::is_official(&id)
                    && source.as_ref().is_some_and(official::is_ours);
                if moved && official_tools && self.config.plugins_active.remove(&id).is_some() {
                    self.save_config();
                    self.refresh_plugins();
                }
                let active_full = self.config.plugins_active.get(&id) == Some(&true);
                let carry_id = id.clone();
                let carry_version = version.clone();
                let carry_permissions = permissions.clone();
                self.update_state(move |state| {
                    if moved && official_tools {
                        // 从官方市场安装的官方语言插件立即可提供工具，首次完整开启时仍须确认。
                        state.approve_plugin(&carry_id, &carry_version, &carry_permissions);
                    } else if moved || replaced_locally {
                        state.forget_plugin_approval(&carry_id);
                    } else if state
                        .carry_plugin_approval(&carry_id, &carry_version, &carry_permissions)
                        .is_none()
                        && official_tools
                        && !active_full
                    {
                        state.approve_plugin(&carry_id, &carry_version, &carry_permissions);
                    }
                    match source {
                        Some(source) => {
                            state.record_plugin_source(&carry_id, source);
                            if let Some(tree) = &tree {
                                state.set_plugin_source_tree(&carry_id, tree);
                            }
                        }
                        None => state.forget_plugin_source(&carry_id),
                    }
                });
                self.link
                    .shared
                    .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
                if !moved
                    && !replaced_locally
                    && self.config.plugins_active.get(&id).copied() != Some(false)
                    && let Some(pending) = self
                        .state
                        .plugin_pending(&id, &version, &permissions)
                        .filter(|pending| !pending.is_empty())
                        .map(<[Permission]>::to_vec)
                {
                    let name = self
                        .plugin_in(&folder)
                        .map(|plugin| plugin.name().to_owned())
                        .unwrap_or_else(|| id.clone());
                    let approval = PluginApproval {
                        id: id.clone(),
                        folder: folder.clone(),
                        development: false,
                        version,
                        permissions,
                        change: None,
                    };
                    if self.approval_at(&folder).as_ref() == Some(&approval) {
                        self.notify_plugin_permissions(&name, approval, pending);
                    } else if let Some(plugins) = self.plugins.as_mut()
                        && !plugins
                            .deferred_permission_prompts
                            .iter()
                            .any(|(f, _)| f == &folder)
                    {
                        plugins.deferred_permission_prompts.push((folder, id));
                    }
                }
                self.refresh_community_view();
                self.request_redraw();
                self.plugin_update_installed(Some(&installed));
            }
            Ok(PluginOperation::Removed {
                id,
                folder,
                development,
            }) => {
                // 开发插件只删除登记的路径和按目录保存的批准。同一标识的其他目录仍在时，按标识
                // 保存的记录归它所有。
                if development && let Some(id) = &id {
                    let (id, folder) = (id.clone(), folder.clone());
                    self.update_state(move |state| {
                        let development = Some(folder.as_path());
                        state.forget_plugin_approval(ApprovalKey {
                            id: &id,
                            development,
                        });
                    });
                    self.link
                        .shared
                        .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
                }
                if let Some(id) =
                    id.filter(|id| !development && !self.plugin_id_remains(id, &folder))
                {
                    let approved = id.clone();
                    self.update_state(move |state| {
                        state.forget_plugin_approval(&approved);
                        state.forget_all_plugin_inputs(&approved);
                        state.forget_plugin_source(&approved);
                        state.forget_plugin_defaults(&approved);
                    });
                    self.link
                        .shared
                        .request(crate::winc::Request::PluginGrantsChanged(self.link.key));
                    self.forget_plugin_update(&id);
                    // 官方插件记为关闭，不再自动安装。
                    if official::is_official(&id) {
                        self.forget_used_plugin(&id);
                        self.config.plugins_active.insert(id.clone(), false);
                    } else {
                        self.config.plugins_active.remove(&id);
                    }
                    self.forget_all_plugin_secrets(&id);
                    self.save_config();
                }
                self.refresh_plugins();
            }
            Ok(PluginOperation::Created(result)) => self.new_plugin_created(result),
            Ok(_) => {}
            Err(error) => {
                if !self.plugin_install_failed(vec![error], false) {
                    self.plugin_update_installed(None);
                }
            }
        }
        if let Some(proxy) = &self.link.proxy {
            let _ = proxy.send_event(UserEvent::RefreshPlugins);
        }
    }
}

#[cfg(test)]
mod tests;
