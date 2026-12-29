//! 文件授权与已打开文档的异步范围核对。

use std::path::Path;
use std::sync::OnceLock;

use winc_editor::Document;

use super::workspace::Receipt;
use super::*;

/// 不限制目录时返回空根目录，未获授权时返回错误。
///
/// # Errors
///
/// 没有文件权限或工作区不可用时拒绝访问。
pub(super) fn root<'a>(
    grants: &[Permission],
    folder: Option<&'a Path>,
) -> Result<Option<&'a Path>, (i32, String)> {
    if grants.contains(&Permission::AllFiles) {
        return Ok(None);
    }
    if grants.contains(&Permission::WorkspaceFiles) && folder.is_some() {
        return Ok(folder);
    }
    Err(host::denied())
}

/// 在解析前排除其他目录和上级路径，兼容 Windows 盘符大小写与 verbatim 前缀。
pub(super) fn inside(path: &Path, dir: &Path) -> bool {
    winc_backend::fs::path_inside(path, dir)
}

/// 路径是否位于工作区的逻辑根目录或其规范化真实根目录之内。
pub(super) fn inside_roots(path: &Path, root: Option<&Path>, real_root: Option<&Path>) -> bool {
    root.is_some_and(|dir| inside(path, dir)) || real_root.is_some_and(|dir| inside(path, dir))
}

/// 仅拥有文件访问权限的插件可以读取未命名缓冲区。
pub(super) fn untitled_permitted(grants: &[Permission]) -> bool {
    grants.contains(&Permission::AllFiles) || grants.contains(&Permission::WorkspaceFiles)
}

/// 按插件已批准的文件权限决定路径是否可见。
pub(super) fn path_visible<'a>(
    grants: &[Permission],
    (root, real_root): (Option<&Path>, Option<&Path>),
    path: Option<&'a Path>,
) -> Option<&'a Path> {
    let path = path?;
    if grants.contains(&Permission::AllFiles)
        || (grants.contains(&Permission::WorkspaceFiles) && inside_roots(path, root, real_root))
    {
        Some(path)
    } else {
        None
    }
}

/// 仅复用与文档内容来源一致的核对结果。
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Identity {
    path: PathBuf,
    inode: Option<(u64, u64)>,
}

/// 将逻辑工作区根下的本机路径换算为真实根下的路径，以兼容符号链接工作区。
fn canonical_under(
    path: &Path,
    (root, real_root): (Option<&Path>, Option<&Path>),
) -> Option<PathBuf> {
    let root = root?;
    if winc_backend::is_remote(root) || winc_backend::is_remote(path) {
        return None;
    }
    let rel = winc_backend::fs::strip_root_relative(path, root)?;
    let real = real_root
        .map(Path::to_path_buf)
        .or_else(|| winc_config::files::canonicalize(root).ok())?;
    Some(real.join(rel))
}

fn paths_match(a: &Path, b: &Path, roots: (Option<&Path>, Option<&Path>)) -> bool {
    winc_backend::fs::same_path(a, b)
        || canonical_under(a, roots).is_some_and(|ca| winc_backend::fs::same_path(&ca, b))
        || canonical_under(b, roots).is_some_and(|cb| winc_backend::fs::same_path(&cb, a))
}

/// 若 `file` 位于工作区逻辑根或已缓存真实根内，返回命中的根目录（有缓存时不回退系统解析）。
pub(in crate::app::plugins) fn match_workspace_root(
    file: &Path,
    (root, real): (Option<&Path>, Option<&Path>),
) -> Option<PathBuf> {
    let root = root?;
    if inside(file, root) {
        return Some(root.to_path_buf());
    }
    if let Some(real) = real {
        return inside(file, real).then(|| real.to_path_buf());
    }
    if !winc_backend::is_remote(root)
        && let Ok(cr) = winc_config::files::canonicalize(root)
        && inside(file, &cr)
    {
        return Some(cr);
    }
    None
}

/// 把 `path` 与 `root` 都解析为真实路径，确认前者位于后者之内，返回真实 `path`。
pub(super) fn canonical_inside(path: &Path, root: &Path) -> Result<PathBuf, super::host::Failure> {
    let (Ok(real_path), Ok(real_root)) = (
        winc_config::files::canonicalize(path),
        winc_config::files::canonicalize(root),
    ) else {
        return Err(super::host::denied());
    };
    if !winc_backend::fs::path_inside(&real_path, &real_root) {
        return Err(super::host::denied());
    }
    Ok(real_path)
}

impl App {
    /// 插件 `plugin` 是否获准了权限 `permission`。
    pub(in crate::app::plugins) fn code_has_permission(
        &self,
        plugin: &str,
        permission: &Permission,
    ) -> bool {
        (self.contributions().and_then(|all| all.code.get(plugin)))
            .is_some_and(|code| code.grants.contains(permission))
    }

    /// 确认目录 `dir` 不含 `..` 且位于已打开的工作区内，返回命中的根目录。
    pub(super) fn code_workspace_dir(&self, dir: &Path) -> Result<PathBuf, super::host::Failure> {
        let Some(root) = self.editor.root() else {
            return Err(super::host::denied());
        };
        if dir
            .components()
            .any(|part| part == std::path::Component::ParentDir)
        {
            return Err(super::host::denied());
        }
        let matched = if winc_backend::is_remote(dir) {
            inside(dir, root).then(|| root.to_path_buf())
        } else {
            self.workspace_root_for(dir)
        };
        matched.ok_or_else(super::host::denied)
    }
}

impl Identity {
    /// 保存时记录的文件来源。
    pub(super) fn saved(doc: &Document) -> Option<Self> {
        let (path, inode) = doc.file_source()?;
        Some(Self {
            path: path.to_owned(),
            inode,
        })
    }

    /// 保留真实路径所需的字节数。
    pub(super) fn bytes(&self) -> usize {
        self.path.as_os_str().len()
    }

    pub(super) fn from_file((path, metadata): (PathBuf, fs::Metadata)) -> Self {
        Self {
            path,
            inode: metadata.unix.map(|u| (u.dev, u.ino)),
        }
    }

    pub(super) fn matches(&self, doc: &Document, roots: (Option<&Path>, Option<&Path>)) -> bool {
        doc.file_source().is_some_and(|(path, inode)| {
            inode == self.inode && paths_match(path, &self.path, roots)
        })
    }

    pub(super) fn same_path(&self, other: &Self, roots: (Option<&Path>, Option<&Path>)) -> bool {
        paths_match(&self.path, &other.path, roots)
    }

    pub(super) fn matches_identity(
        &self,
        other: &Self,
        roots: (Option<&Path>, Option<&Path>),
    ) -> bool {
        self.inode == other.inode && self.same_path(other, roots)
    }
}

/// 仅在核对期间持有位置与进程所属的连接。
#[derive(Debug)]
pub(super) struct Check {
    document: DocumentId,
    stamp: (Option<fs::Stamp>, u64),
    path: PathBuf,
    folder: PathBuf,
    receipt: Receipt,
    result: Arc<OnceLock<Option<Arc<Identity>>>>,
}

impl Check {
    pub(super) fn identity(&self) -> Option<Arc<Identity>> {
        self.result.get()?.clone()
    }

    /// 未命名文档无磁盘位置。工作区内的文件由所在主机核对，等待期间返回空。
    pub(super) fn permitted(
        slot: &mut Option<Box<Self>>,
        grants: &[Permission],
        roots: (Option<&Path>, Option<&Path>),
        doc: &Document,
        receipt: &Receipt,
    ) -> Option<bool> {
        let Some(path) = doc.path.as_deref() else {
            *slot = None;
            return Some(untitled_permitted(grants));
        };
        let stamp = doc.disk_stamp();
        if slot.as_ref().is_some_and(|check| {
            check.receipt.valid()
                && (check.document != doc.id || check.stamp != stamp || check.path != path)
        }) {
            *slot = None;
        }
        Self::permitted_file(
            slot,
            grants,
            roots,
            (doc.id, path, stamp),
            receipt,
            |file| file.matches(doc, roots),
        )
    }

    /// 文档关闭后仍按保存时记录的来源核对权限。
    pub(super) fn permitted_file(
        slot: &mut Option<Box<Self>>,
        grants: &[Permission],
        roots: (Option<&Path>, Option<&Path>),
        (document, path, stamp): (DocumentId, &Path, (Option<fs::Stamp>, u64)),
        receipt: &Receipt,
        matches: impl FnOnce(&Identity) -> bool,
    ) -> Option<bool> {
        let dir = match root(grants, roots.0) {
            Ok(None) => return Some(true),
            Ok(Some(_)) => match match_workspace_root(path, roots) {
                Some(dir) => dir,
                None => return Some(false),
            },
            _ => return Some(false),
        };
        if let Some(check) = slot {
            if check.document != document
                || check.stamp != stamp
                || check.path != path
                || check.folder != dir
                || !check.receipt.valid()
            {
                return Some(false);
            }
            return Some(
                check
                    .result
                    .get()?
                    .as_ref()
                    .is_some_and(|file| matches(file)),
            );
        }
        let receipt = receipt.clone();
        let result = Arc::new(OnceLock::new());
        let done = Arc::downgrade(&result);
        *slot = Some(Box::new(Self {
            document,
            stamp,
            path: path.to_owned(),
            folder: dir.clone(),
            receipt: receipt.clone(),
            result,
        }));
        let (path, folder) = (path.to_owned(), dir);
        let deadline = Instant::now() + host::FILE_TIMEOUT;
        winc_editor::background::spawn_blocking(move || {
            let access = fs::FileAccess {
                root: Some(&folder),
                limit: usize::MAX,
                session: receipt.session.as_ref(),
                deadline,
                cancelled: &|| done.strong_count() == 0 || !receipt.valid(),
            };
            let allowed = access
                .inspect(&path)
                .ok()
                .map(Identity::from_file)
                .map(Arc::new);
            if let Some(done) = done.upgrade() {
                let _ = done.set(allowed);
            }
        });
        None
    }
}

impl App {
    /// 按进程当前的批准记录确定读写范围。
    ///
    /// # Errors
    ///
    /// 没有插件声明或文件权限时拒绝访问。
    pub(super) fn code_file_root(&self, plugin: &str) -> Result<Option<PathBuf>, (i32, String)> {
        let code = self
            .contributions()
            .and_then(|all| all.code.get(plugin))
            .ok_or_else(host::denied)?;
        root(&code.grants, self.editor.root()).map(|root| root.map(Path::to_owned))
    }

    /// 按发起顺序打开经过核对的快照，至多保留两份。
    pub(super) fn code_open_scoped(
        &mut self,
        plugin: &str,
        root: PathBuf,
        path: PathBuf,
        position: (Option<usize>, Option<usize>),
        text: bool,
        receipt: Receipt,
    ) {
        let Some(process) = self
            .plugins
            .as_mut()
            .and_then(|p| p.code.running.get_mut(plugin))
        else {
            return;
        };
        if process.opening.len() >= MAX_OPEN {
            return self.code_log(plugin, &t!("plugin-log-code-busy", count = MAX_OPEN));
        }
        let (sender, result) = std::sync::mpsc::sync_channel(1);
        let done = Arc::downgrade(&process.owner);
        process.opening.push_back(Opening {
            root: root.clone(),
            receipt: receipt.clone(),
            position,
            text,
            result,
        });
        let proxy = self.link.proxy.clone();
        let name = plugin.to_owned();
        let deadline = Instant::now() + host::FILE_TIMEOUT;
        winc_editor::background::spawn_blocking(move || {
            let access = fs::FileAccess {
                root: Some(&root),
                limit: winc_editor::shell::PLUGIN_TEXT_LIMIT,
                session: receipt.session.as_ref(),
                deadline,
                cancelled: &|| done.strong_count() == 0 || !receipt.valid(),
            };
            let result = (|| {
                let file = access.resolve_file(&path)?;
                let mut version = None;
                let bytes = access.transfer_checked(&file, None, &mut version)?;
                let version = version.ok_or(std::io::ErrorKind::InvalidData)?;
                let opened = winc_editor::Opened::from_snapshot(&file, &bytes, version, &access);
                if Instant::now() >= deadline {
                    return Err(std::io::ErrorKind::TimedOut.into());
                }
                Ok((file, opened))
            })();
            if sender.send(result).is_err() {
                return;
            }
            if let Some(proxy) = proxy {
                let _ = proxy.send_event(UserEvent::CodePlugin(name));
            }
        });
    }

    /// 已切换工作区或连接的请求不能打开标签。
    pub(super) fn code_take_openings(&mut self, plugin: &str) {
        for _ in 0..MAX_OPEN {
            let Some(process) = self
                .plugins
                .as_mut()
                .and_then(|p| p.code.running.get_mut(plugin))
            else {
                return;
            };
            if !process.running() {
                return;
            }
            let Some(open) = process.opening.pop_front() else {
                return;
            };
            let result = match open.result.try_recv() {
                Ok(result) => result,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    process.opening.push_front(open);
                    return;
                }
                Err(_) => continue,
            };
            if self.editor.root() != Some(&open.root) || !open.receipt.valid() {
                continue;
            }
            let (path, opened) = match result {
                Ok((path, opened)) => {
                    let logical = self
                        .editor
                        .workspace
                        .as_ref()
                        .and_then(|ws| ws.links().logical(&path));
                    (logical.unwrap_or(path), opened)
                }
                Err(error) => {
                    self.code_log(
                        plugin,
                        &t!(
                            "plugin-log-code-open-unreachable",
                            reason = error.to_string()
                        ),
                    );
                    continue;
                }
            };
            if !open.text
                && self.open_in_file_page(
                    &path,
                    false,
                    super::super::file_pages::OpenOrigin::Checked,
                )
            {
                self.request_redraw();
                continue;
            }
            self.open_checked_text(&path, opened);
            if let (Some(line), column) = open.position {
                self.when_loaded(move |app| app.jump_to(line - 1, column.unwrap_or(1) - 1, 0));
            }
        }
    }
}

const MAX_OPEN: usize = 2;

/// 进程结束时连同未完成的读取一并释放。
pub(super) struct Opening {
    root: PathBuf,
    receipt: Receipt,
    position: (Option<usize>, Option<usize>),
    text: bool,
    result: std::sync::mpsc::Receiver<std::io::Result<(PathBuf, winc_editor::Opened)>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_real_root_rejects_outside_path_without_canonicalizing() {
        let missing = Path::new("/nonexistent-winc-root-for-scope-test");
        let real = Path::new("/real-winc-root-for-scope-test");
        let outside = Path::new("/outside/file.txt");
        let ws = super::super::workspace::Workspace::default();
        let receipt = ws.capture().bind(Some(outside)).unwrap();
        let grants = [Permission::WorkspaceFiles];
        let mut slot = None;
        let allowed = Check::permitted_file(
            &mut slot,
            &grants,
            (Some(missing), Some(real)),
            (DocumentId(1), outside, (None, 0)),
            &receipt,
            |_| true,
        );
        assert_eq!(allowed, Some(false));
        #[cfg(unix)]
        {
            let dir = tempfile::tempdir().unwrap();
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(dir.path(), &link).unwrap();
            let inside_file = dir.path().join("ok.txt");
            std::fs::write(&inside_file, "ok").unwrap();
            let ws2 = super::super::workspace::Workspace::default();
            let r2 = ws2.capture().bind(Some(&inside_file)).unwrap();
            let mut slot2 = None;
            let allowed2 = Check::permitted_file(
                &mut slot2,
                &grants,
                (Some(link.as_path()), Some(real)),
                (DocumentId(2), &inside_file, (None, 0)),
                &r2,
                |_| true,
            );
            assert_eq!(allowed2, Some(false));
        }
    }
}
