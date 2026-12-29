//! 查找仓库：目录所在的仓库、目录下面的仓库，以及读状态时夹在未跟踪的文件里的嵌套仓库。
//!
//! 只查文件系统（各目录的 `.git`），不运行 `git`；远端的目录经连接成批查询。

use std::path::{Path, PathBuf};

use super::Entry;
use crate::background::{REMOTE_TOGETHER, together};
use crate::tools::shell::process::Cancel;

/// [`scan_repositories`] 最多查看的目录项数（个）：在后台运行，比 [`SCAN_ENTRIES`] 宽松，又不至于
/// 在放着海量文件的目录里长时间读磁盘。
const SCAN_DEEP_ENTRIES: usize = 65_536;
/// [`scan_repositories`] 不进入的目录：依赖和构建产物，里面不会有用户自己的仓库，文件却很多。
const SCAN_SKIPPED: [&str; 4] = ["node_modules", "target", "vendor", "__pycache__"];
/// [`scan_repositories`] 在远端每次一起读取的目录数（个）：各个目录同时读取，其中各项的 `.git` 合在
/// 一次往返中查询。额度用完时，已经一起读出的目录不再查看。
const SCAN_GROUP: usize = 64;
/// [`find_repositories`] 最多查看的目录项数（个，取自调参）：放着大量文件的目录不拖慢打开。
const SCAN_ENTRIES: usize = 4096;

/// 判断 `candidates` 中的各目录是不是仓库的根目录，结果与 `candidates` 一一对应。
///
/// `.git` 是文件（工作树和子模块）即算；是目录时其中须有 `HEAD` 文件，只有 `info/exclude`
/// 这类残缺的 `.git` 目录不算，`git` 同样跳过它们继续往上找。只查文件信息，远端的目录一次往返。
pub fn are_repositories<P: AsRef<Path>>(candidates: &[P]) -> Vec<bool> {
    repository_presence(candidates)
        .into_iter()
        .map(|present| present == Some(true))
        .collect()
}

/// 按 [`are_repositories`] 的规则检查仓库。无法确定时返回 `None`，以便保留已知仓库。
pub fn repository_presence<P: AsRef<Path>>(candidates: &[P]) -> Vec<Option<bool>> {
    // 每个目录查 `.git/HEAD` 与 `.git` 两项，任一项是文件即为仓库。
    let markers: Vec<PathBuf> = candidates
        .iter()
        .flat_map(|dir| {
            let dot = dir.as_ref().join(".git");
            [dot.join("HEAD"), dot]
        })
        .collect();
    let found = winc_backend::fs::metadata_many(&markers);
    (found.as_chunks::<2>().0.iter())
        .map(|pair| {
            if pair.iter().any(|m| m.as_ref().is_ok_and(|m| m.is_file())) {
                Some(true)
            } else if pair
                .iter()
                .any(|m| m.as_ref().is_err_and(|e| !winc_backend::fs::is_absent(e)))
            {
                None
            } else {
                Some(false)
            }
        })
        .collect()
}

/// 判断 `dir` 是不是仓库的根目录，规则见 [`are_repositories`]。
///
/// 本机的目录查两次文件信息，可以在界面线程上调用；远端的目录需要一次往返。
pub fn is_repository(dir: &Path) -> bool {
    are_repositories(&[dir]) == [true]
}

/// 从 `dir` 往上找仓库的根目录：第一个是仓库根目录的目录（见 [`are_repositories`]）。
///
/// 只查文件系统，不运行 `git`。
pub fn find_root(dir: &Path) -> Option<PathBuf> {
    // 远端的目录只在那台主机的根目录以内向上查找：再往上就是本机的文件系统。
    let remote = winc_backend::is_remote(dir);
    let ancestors: Vec<&Path> = dir
        .ancestors()
        .take_while(|d| !remote || winc_backend::is_remote(d))
        .collect();
    // 各级的 `.git` 一次查完：远端的目录只需一次往返。
    let found = are_repositories(&ancestors);
    (ancestors.into_iter().zip(found))
        .find(|(_, is_repo)| *is_repo)
        .map(|(dir, _)| dir.to_path_buf())
}

/// 返回打开目录 `dir` 时可用的仓库：`dir` 所在的仓库（如果有，排在最前面），之后是第一层子目录里的
/// 仓库，按名字排序。
///
/// 只查文件系统，不运行 `git`。目录项很多时只看前一部分（`SCAN_ENTRIES`）。
pub fn find_repositories(dir: &Path) -> Vec<PathBuf> {
    // 只有目录（和可能指向目录的符号链接）才可能是仓库；各项的 `.git` 一次查完。
    let candidates: Vec<PathBuf> = winc_backend::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .take(SCAN_ENTRIES)
        .filter(|entry| entry.kind.is_dir() || entry.kind.is_symlink())
        .map(|entry| entry.path())
        .collect();
    let found = are_repositories(&candidates);
    let mut children: Vec<PathBuf> = (candidates.into_iter().zip(found))
        .filter(|(_, is_repo)| *is_repo)
        .map(|(path, _)| path)
        .collect();
    children.sort_by_cached_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    });
    find_root(dir).into_iter().chain(children).collect()
}

/// 在 `dir` 下面最多 `depth` 层里查找仓库，按路径排序，不含 `dir` 本身。
///
/// 按层往下找，较浅的目录优先用完额度（`SCAN_DEEP_ENTRIES`）。找到仓库后继续查找其中的目录，
/// 嵌套的仓库（不论是否为子模块）同样找到；跳过隐藏目录（含 `.git`）、依赖和构建产物目录
/// （`SCAN_SKIPPED`），不跟随符号链接。取消时返回已找到的部分。
pub fn scan_repositories(dir: &Path, depth: usize, cancel: &Cancel) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut level = vec![dir.to_path_buf()];
    let mut budget = SCAN_DEEP_ENTRIES;
    let size = match winc_backend::is_remote(dir) {
        true => SCAN_GROUP,
        false => 1,
    };
    for _ in 0..depth {
        let mut next = Vec::new();
        for group in level.chunks(size) {
            if cancel.is_cancelled() || budget == 0 {
                found.sort();
                return found;
            }
            let read = |index: usize| {
                (!cancel.is_cancelled())
                    .then(|| winc_backend::fs::read_dir(&group[index]).ok())
                    .flatten()
            };
            let listed = together(group.len(), REMOTE_TOGETHER, read);
            if cancel.is_cancelled() {
                found.sort();
                return found;
            }
            let mut candidates = Vec::new();
            for entries in listed.into_iter().flatten() {
                for entry in entries.flatten().take(budget) {
                    budget -= 1;
                    let name = entry.name.to_string_lossy();
                    let skipped = name.starts_with('.') || SCAN_SKIPPED.contains(&name.as_ref());
                    if !skipped && entry.kind.is_dir() {
                        candidates.push(entry.path());
                    }
                }
            }
            // 这一组目录下各项的 `.git` 一次查完。
            let repositories = are_repositories(&candidates);
            for (path, is_repo) in candidates.into_iter().zip(repositories) {
                if is_repo {
                    found.push(path.clone());
                }
                next.push(path);
            }
        }
        level = next;
    }
    found.sort();
    found
}

/// 从 `entries` 中挑出嵌套的仓库并移除：未跟踪的目录中有 `.git` 时，`git status` 把该仓库当作
/// 一个未跟踪的目录列出（不进入其中）。返回这些仓库的根目录，按原来的顺序。
///
/// 只查未跟踪的目录，各项的 `.git` 一次查完：远端的仓库只需一次往返。在后台读取状态时调用。
pub fn nested_repositories(entries: &mut Vec<Entry>) -> Vec<PathBuf> {
    let dirs: Vec<usize> = (entries.iter().enumerate())
        .filter(|(_, e)| e.is_dir && e.untracked())
        .map(|(i, _)| i)
        .collect();
    if dirs.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<&Path> = dirs.iter().map(|&i| entries[i].path.as_path()).collect();
    let found = are_repositories(&candidates);
    let nested: Vec<usize> = (dirs.into_iter().zip(found))
        .filter(|(_, is_repo)| *is_repo)
        .map(|(i, _)| i)
        .collect();
    let roots = nested.iter().map(|&i| entries[i].path.clone()).collect();
    let mut index = 0;
    entries.retain(|_| {
        let keep = !nested.contains(&index);
        index += 1;
        keep
    });
    roots
}
