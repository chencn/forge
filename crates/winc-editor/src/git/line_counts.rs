//! 有变化的文件的文本增删行数，供提交视图显示。
//!
//! 统计要读取并比较每个改动文件的内容，比读状态慢得多，因此与 [`Git::status`] 分开：调用方
//! 先显示状态，再在后台统计。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use winc_backend::fs::Stamp;

use super::*;

/// 有变化的已跟踪文件、未跟踪文件各自多于该数目时，该类文件不统计增删行数：统计要读取每个文件
/// 的内容，耗时与改动的总量成正比，而这么多文件逐个看行数已没有意义。
const LINE_COUNT_FILES: usize = 1_000;

/// 统计增删行数时，大于该大小（字节）的文件按二进制处理、不计行数：已跟踪文件经
/// `core.bigFileThreshold`，未跟踪文件按文件大小筛选。
const LINE_COUNT_BIG_FILE: u64 = 1 << 20;

/// 工作区与暂存区各文件的文本增删行数，由 [`Git::line_counts`] 统计。
///
/// 按文件绝对路径索引；二进制文件、冲突文件与无文本行变更（`+0 −0`）不记入。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LineCounts {
    /// 已暂存的变更行数：暂存区相对 `HEAD`（尚无提交时相对空树）。
    pub staged: HashMap<PathBuf, (usize, usize)>,
    /// 未暂存的变更行数：工作区相对暂存区；未跟踪文件的每一行都记为新增。
    pub unstaged: HashMap<PathBuf, (usize, usize)>,
    /// 部分暂存文件相对 `HEAD`（尚无提交时相对空树）的净变更行数；仅暂存或仅未暂存的
    /// 文件在勾选式视图下直接取 `staged` 或 `unstaged`。
    pub combined: HashMap<PathBuf, (usize, usize)>,
}

impl LineCounts {
    /// 返回文件 `entry` 在暂存区中的变更行数（`HEAD → 暂存区`）；无文本行变更时为 `None`。
    pub fn staged_of(&self, entry: &Entry) -> Option<(usize, usize)> {
        if entry.conflicted() || entry.staged.is_none() {
            return None;
        }
        self.staged.get(&entry.path).copied()
    }

    /// 返回文件 `entry` 在工作区中未暂存的变更行数（`暂存区 → 工作区`）；冲突或无文本行变更时
    /// 为 `None`。
    pub fn unstaged_of(&self, entry: &Entry) -> Option<(usize, usize)> {
        if entry.conflicted() || entry.unstaged.is_none() {
            return None;
        }
        self.unstaged.get(&entry.path).copied()
    }

    /// 返回文件 `entry` 相对 `HEAD` 的净变更行数（勾选式视图）；冲突或无文本行变更时为 `None`。
    pub fn whole_of(&self, entry: &Entry) -> Option<(usize, usize)> {
        if entry.conflicted() {
            return None;
        }
        match (entry.staged.is_some(), entry.unstaged.is_some()) {
            (true, true) => self.combined.get(&entry.path).copied(),
            (true, false) => self.staged.get(&entry.path).copied(),
            (false, true) => self.unstaged.get(&entry.path).copied(),
            (false, false) => None,
        }
    }
}

/// 未跟踪文件的行数缓存，按绝对路径索引，供 [`Git::line_counts`] 只重新统计有变化的文件。
///
/// 每项记录统计时文件的（修改时间，大小，行数）；行数为 0 表示二进制或没有文本行。修改时间
/// 与大小都相同时沿用记录的行数。可由多个线程共用，各仓库的项互不影响。
#[derive(Debug, Default)]
pub struct UntrackedLines(Mutex<HashMap<PathBuf, (Stamp, u64, usize)>>);

impl Git {
    /// 统计 `status` 中各文件的文本增删行数，应在后台线程调用。
    ///
    /// 已跟踪文件比较内容（`git diff --numstat`），未跟踪文件的每一行都记为新增；大于 1 MiB 的
    /// 文件不计。有变化的已跟踪文件、未跟踪文件各自多于 1000 个时，该类不统计。失败或取消时返回
    /// 已统计的部分。未跟踪文件只重新统计 `cache` 中没有或已变化的部分。
    pub fn line_counts(
        &self,
        root: &Path,
        status: &Status,
        cache: &UntrackedLines,
        cancel: &Cancel,
    ) -> LineCounts {
        let mut staged_paths = Vec::new();
        let mut unstaged_paths = Vec::new();
        let mut partial = Vec::new();
        // 各类只收集到第一个超限的文件，超限时仍跳过整类。
        let mut tracked: Vec<_> = (status.entries.iter())
            .filter(|e| !e.conflicted() && !e.untracked())
            .take(LINE_COUNT_FILES + 1)
            .collect();
        if tracked.len() > LINE_COUNT_FILES {
            tracked.clear();
        }
        for entry in tracked {
            // 改名的两个路径都要列出，`git` 才能把两者配成一对。
            let paths = std::iter::once(&entry.path).chain(&entry.from);
            if entry.staged.is_some() {
                staged_paths.extend(paths.clone().cloned());
            }
            if entry.unstaged.is_some() {
                unstaged_paths.push(entry.path.clone());
            }
            if entry.staged.is_some() && entry.unstaged.is_some() {
                partial.extend(paths.cloned());
            }
        }
        let mut untracked: Vec<_> = (status.entries.iter())
            .filter(|e| e.untracked() && !e.is_dir)
            .take(LINE_COUNT_FILES + 1)
            .map(|e| e.path.clone())
            .collect();
        if untracked.len() > LINE_COUNT_FILES {
            untracked.clear();
        }
        let head = status.oid.is_some();
        let (staged, mut unstaged, mut combined, added) = std::thread::scope(|scope| {
            let staged = (!staged_paths.is_empty()).then(|| {
                let paths = &staged_paths;
                scope.spawn(move || self.numstat(root, &["--cached", "-M"], paths, cancel))
            });
            let unstaged = (!unstaged_paths.is_empty()).then(|| {
                let paths = &unstaged_paths;
                scope.spawn(move || self.numstat(root, &[], paths, cancel))
            });
            let combined = (!partial.is_empty()).then(|| {
                let paths = &partial;
                scope.spawn(move || self.numstat_against_head(root, head, paths, cancel))
            });
            let added = (!untracked.is_empty()).then(|| {
                let paths = &untracked;
                scope.spawn(move || self.untracked_line_counts(root, paths, cache, cancel))
            });
            let take = |h: Option<
                std::thread::ScopedJoinHandle<'_, HashMap<PathBuf, (usize, usize)>>,
            >| { h.and_then(|h| h.join().ok()).unwrap_or_default() };
            (take(staged), take(unstaged), take(combined), take(added))
        });
        unstaged.extend(added);
        // 暂存区改名并在工作区删除（RD）时，`git diff HEAD` 报旧路径的删除行数；映射到条目路径。
        for entry in &status.entries {
            if entry.staged == Some(Change::Renamed)
                && entry.unstaged == Some(Change::Deleted)
                && !combined.contains_key(&entry.path)
                && let Some(from) = &entry.from
                && !status.entries.iter().any(|e| &e.path == from)
                && let Some(&counts) = combined.get(from)
            {
                combined.insert(entry.path.clone(), counts);
            }
        }
        LineCounts {
            staged,
            unstaged,
            combined,
        }
    }

    /// 统计未跟踪文件 `paths` 的行数（`git grep -c`，分批），每一行都记为新增。
    ///
    /// 在仓库所在的系统上读取内容，按 Git 的规则（含 `diff` 属性）跳过二进制文件。空文件和大于
    /// [`LINE_COUNT_BIG_FILE`] 的文件不记入：`git grep` 不受 `core.bigFileThreshold` 限制，先按
    /// 文件大小筛选。修改时间和大小与 `cache` 中记录相同的文件不再读取；仓库 `root` 中不在
    /// `paths` 里的记录随之移除。
    fn untracked_line_counts(
        &self,
        root: &Path,
        paths: &[PathBuf],
        cache: &UntrackedLines,
        cancel: &Cancel,
    ) -> HashMap<PathBuf, (usize, usize)> {
        let counted = |m: &winc_backend::fs::Metadata| {
            m.is_file() && (1..=LINE_COUNT_BIG_FILE).contains(&m.len)
        };
        let sizes = winc_backend::fs::metadata_many(paths);
        let files: Vec<_> = (paths.iter().zip(sizes))
            .filter_map(|(path, m)| Some((path, m.ok().filter(counted)?)))
            .map(|(path, m)| (path.clone(), m.modified.map(|at| (at, m.len))))
            .collect();
        let mut stats = HashMap::new();
        let mut fresh = HashMap::new();
        let mut stale = Vec::new();
        {
            let known = cache.0.lock().unwrap_or_else(PoisonError::into_inner);
            for (path, stamp) in &files {
                match known
                    .get(path)
                    .filter(|(at, len, _)| Some((*at, *len)) == *stamp)
                {
                    Some(&(at, len, lines)) => {
                        if lines > 0 {
                            stats.insert(path.clone(), (lines, 0));
                        }
                        fresh.insert(path.clone(), (at, len, lines));
                    }
                    None => stale.push((path.clone(), *stamp)),
                }
            }
        }
        // 各批都成功时，输出中没有的文件才能记为 0 行；否则只记录输出中有的文件。
        let mut complete = true;
        let stale_paths: Vec<PathBuf> = stale.iter().map(|(path, _)| path.clone()).collect();
        // 没有路径时 `git grep` 会搜索整个仓库。
        let batches = if stale.is_empty() {
            Vec::new()
        } else {
            path_batches(root, &stale_paths)
        };
        for batch in batches {
            if cancel.is_cancelled() {
                complete = false;
                break;
            }
            // `^` 匹配每一行，包括末尾没有换行符的一行；`-G` 使其不受 `grep.patternType` 影响。
            // 没有一个文件有文本行时 `git grep` 以 1 退出，与出错一样不记入。
            let mut command = self.command(root);
            command.args([
                "grep",
                "--untracked",
                "--no-recurse-submodules",
                "--no-textconv",
            ]);
            command.args(["--no-color", "-I", "-H", "-c", "-z", "-G", "-e", "^", "--"]);
            command.args(batch);
            match self.run(&mut command, STATUS_TIMEOUT, cancel) {
                Ok(stdout) => stats.extend(parse_grep_counts(&stdout, root)),
                Err(_) => complete = false,
            }
        }
        // 取不到修改时间的文件不记录，每次重新统计。
        for (path, stamp) in stale {
            let lines = stats.get(&path).map(|&(added, _)| added);
            if let (Some((at, len)), Some(lines)) = (stamp, lines.or(complete.then_some(0))) {
                fresh.insert(path, (at, len, lines));
            }
        }
        let mut known = cache.0.lock().unwrap_or_else(PoisonError::into_inner);
        known.retain(|path, _| !path.starts_with(root));
        known.extend(fresh);
        stats
    }

    /// 运行 `git diff <extra> --numstat -z -- <paths>`（分批）并解析各文件的增删行数。
    fn numstat(
        &self,
        root: &Path,
        extra: &[&str],
        paths: &[PathBuf],
        cancel: &Cancel,
    ) -> HashMap<PathBuf, (usize, usize)> {
        let mut stats = HashMap::new();
        let threshold = format!("core.bigFileThreshold={LINE_COUNT_BIG_FILE}");
        for batch in path_batches(root, paths) {
            if cancel.is_cancelled() {
                break;
            }
            let mut command = self.command(root);
            command.args([
                "-c",
                &threshold,
                "diff",
                "--numstat",
                "-z",
                "--no-textconv",
                "--no-ext-diff",
                "--ignore-submodules=dirty",
            ]);
            command.args(extra).arg("--").args(batch);
            if let Ok(stdout) = self.run(&mut command, STATUS_TIMEOUT, cancel) {
                stats.extend(parse_numstat(&stdout, root));
            }
        }
        stats
    }

    /// 读取 `paths` 相对 `HEAD`（尚无提交时相对空树）的文本增删行数。
    fn numstat_against_head(
        &self,
        root: &Path,
        has_head: bool,
        paths: &[PathBuf],
        cancel: &Cancel,
    ) -> HashMap<PathBuf, (usize, usize)> {
        if has_head {
            return self.numstat(root, &["-M", "HEAD"], paths, cancel);
        }
        let Ok(empty) = self.empty_tree(root, cancel) else {
            return HashMap::new();
        };
        self.numstat(root, &["-M", empty.as_str()], paths, cancel)
    }
}
