//! 各 Git 测试共用的本地仓库模板。

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// 可在测试间复用的仓库初始状态。
#[derive(Clone, PartialEq, Eq, Hash)]
pub(in crate::git) enum Template {
    Empty,
    Bare,
    Rebase(Vec<&'static str>),
    Sync(bool),
    SyncPeer(bool),
    ManyFiles(usize),
    FirstCommit,
}

struct Tree(Vec<(OsString, Entry)>);

enum Entry {
    Dir(Tree),
    File(Vec<u8>, Permissions),
}

impl Tree {
    /// 读取 `root` 下的全部条目；出错时写明是哪个条目。
    fn read(root: &Path) -> io::Result<Self> {
        let at = |path: &Path| {
            let path = path.display().to_string();
            move |error: io::Error| io::Error::new(error.kind(), format!("{path}: {error}"))
        };
        let mut entries = Vec::new();
        for entry in fs::read_dir(root).map_err(at(root))? {
            let entry = entry.map_err(at(root))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(at(&path))?;
            let contents = if kind.is_dir() {
                Entry::Dir(Self::read(&path)?)
            } else if kind.is_file() {
                let bytes = fs::read(&path).map_err(at(&path))?;
                Entry::File(bytes, entry.metadata().map_err(at(&path))?.permissions())
            } else {
                return Err(io::ErrorKind::Unsupported.into());
            };
            entries.push((entry.file_name(), contents));
        }
        Ok(Self(entries))
    }

    fn write(&self, root: &Path) -> io::Result<()> {
        for (name, entry) in &self.0 {
            let path = root.join(name);
            match entry {
                Entry::Dir(tree) => {
                    fs::create_dir(&path)?;
                    tree.write(&path)?;
                }
                Entry::File(bytes, permissions) => {
                    fs::write(&path, bytes)?;
                    fs::set_permissions(path, permissions.clone())?;
                }
            }
        }
        Ok(())
    }
}

struct BuildDir(PathBuf);

impl Drop for BuildDir {
    fn drop(&mut self) {
        let result = remove_repo(&self.0);
        if !std::thread::panicking() {
            result.unwrap();
        }
    }
}

/// 将指定的仓库初始状态复制到 `root`。相同模板只构建一次，测试独立修改各自的副本。
///
/// # Panics
///
/// 无法构建或复制模板时 panic。
pub(in crate::git) fn copy_template(root: &Path, template: Template, build: impl FnOnce(&Path)) {
    type Templates = HashMap<Template, Arc<OnceLock<Tree>>>;
    static TEMPLATES: LazyLock<Mutex<Templates>> = LazyLock::new(Mutex::default);
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    let slot = TEMPLATES
        .lock()
        .unwrap()
        .entry(template)
        .or_default()
        .clone();
    let tree = slot.get_or_init(|| {
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = BuildDir(crate::test_util::scratch(&format!("template-{number}")));
        build(&dir.0);
        Tree::read(&dir.0).unwrap()
    });
    tree.write(root).unwrap();
}

/// 构造模板用的本地 Git 命令。关闭自动维护，使子进程退出后仓库不再被后台任务改写。
pub(in crate::git) fn fixture_command(root: &Path) -> Command {
    static PROGRAM: LazyLock<(PathBuf, bool)> = LazyLock::new(|| {
        super::real_git().map_or_else(
            || (PathBuf::from("git"), false),
            |git| (git.program, git.msys),
        )
    });
    let (program, msys) = &*PROGRAM;
    let mut command = Command::new(program);
    command
        .arg("-C")
        .arg(root)
        .args(["-c", "maintenance.auto=false", "-c", "gc.auto=0"]);
    // 和被测的命令一样：依赖 MSYS2 运行时的 `git` 关掉参数展开。
    if *msys {
        let inherited = std::env::var_os("MSYS");
        command.env("MSYS", super::super::msys::options(inherited.as_deref()));
    }
    command
}

/// 复制尚无提交的 `main` 仓库。
///
/// # Panics
///
/// 无法初始化或复制仓库时 panic。
pub(in crate::git) fn init_repo(root: &Path) {
    copy_template(root, Template::Empty, |dir| {
        let out = fixture_command(dir)
            .args(["init", "-q", "-b", "main"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    });
}

/// 给测试仓库追加本地 Git 配置。
///
/// # Panics
///
/// 无法写入仓库的配置文件时 panic。
pub(in crate::git) fn append_config(root: &Path, contents: &str) {
    OpenOptions::new()
        .append(true)
        .open(root.join(".git/config"))
        .unwrap()
        .write_all(contents.as_bytes())
        .unwrap();
}

/// 配置提交身份并关掉提交签名。
///
/// # Panics
///
/// 无法写入仓库的配置文件时 panic。
pub(in crate::git) fn set_identity(root: &Path, name: &str, email: &str) {
    append_config(
        root,
        &format!("[user]\n\tname = {name}\n\temail = {email}\n[commit]\n\tgpgsign = false\n"),
    );
}

/// 删除测试仓库及其目录。Windows 上先解除普通文件的只读属性。
///
/// # Errors
///
/// 无法读取目录、修改权限或删除条目时返回错误。
pub(in crate::git) fn remove_repo(root: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        for entry in fs::read_dir(root)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_dir() {
                remove_repo(&path)?;
            } else if kind.is_file() {
                let mut permissions = entry.metadata()?.permissions();
                if permissions.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    permissions.set_readonly(false);
                    fs::set_permissions(path, permissions)?;
                }
            }
        }
    }
    fs::remove_dir_all(root)
}
