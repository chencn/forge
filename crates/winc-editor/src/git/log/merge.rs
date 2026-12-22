//! 合并查看按住 `⌘` 单击选中的几个提交：同一个文件在几个提交里的改动合成一项。

use std::path::PathBuf;

use super::{Compare, Details, Part, Span};
use crate::git::{Change, CommitFile};

/// 合并的文件里被几个所选提交改动的，按两个版本（`old`、`new`）重算行数时要看的文件。
///
/// 这些文件的行数不能把各提交的行数相加：反复改动的行会重复计入，中间没有选中的提交的改动
/// 也不在其中。要取 `old` 到 `new` 的真实差异（[`crate::git::Git::files_between`]），与打开文件
/// 的差异一致。对照的两个版本相同的文件归为一组，一组只需运行一次 `git`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recount {
    /// 对照的旧版本，根提交没有父提交时为 `None`。
    pub old: Option<String>,
    /// 对照的新版本。
    pub new: String,
    /// 这一组文件的路径；改名的文件有改名前后两个。
    pub paths: Vec<PathBuf>,
}

/// 合并好、等着重算行数的结果；内容只在合并和重算时用到（[`Compare::apply_counts`]）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Staged {
    files: Vec<CommitFile>,
    spans: Vec<Span>,
    /// 与 `files` 一一对应：是否被几个所选提交改动（行数要重算）。
    multi: Vec<bool>,
    /// 还没有交出去重算的各组；交出去之后为空（[`Compare::take_recounts`]）。
    recount: Vec<Recount>,
}

impl Compare {
    /// 合并查看 `picked`（提交号，新的在前）这几个提交的改动；文件等各提交的改动取回后再列出
    /// （[`Self::add_part`]）。
    pub fn merging(picked: Vec<String>) -> Self {
        Compare {
            from: picked.last().cloned().unwrap_or_default(),
            to: picked.first().cloned().unwrap_or_default(),
            commits: Some(picked.len()),
            picked,
            ..Compare::default()
        }
    }

    /// 记下一个所选提交改动的文件，几个提交都取齐了就合并。不是所选的提交、已经记下的提交，
    /// 以及已经出错之后的都忽略。
    pub fn add_part(&mut self, part: Part) {
        let known = self.parts.iter().any(|p| p.oid == part.oid);
        if known || self.error.is_some() || !self.picked.contains(&part.oid) {
            return;
        }
        self.parts.push(part);
        if self.parts.len() == self.picked.len() {
            self.merge();
        }
    }

    /// 取某个所选提交的改动失败：不再合并，列表为空并说明原因。
    pub fn fail(&mut self, error: String) {
        self.staged = None;
        self.files = Some(Vec::new());
        self.error = Some(error);
    }

    /// 把各提交改动的文件按路径合并，从最早的提交往后，沿着改名接上同一个文件。
    ///
    /// 一个文件对照的是所选提交中最早改动它的提交之前，和最晚改动它的提交：中间没有选中的
    /// 提交若也改了它，那些改动同样看得到。只被一个所选提交改动的文件，行数就是该提交的；
    /// 被几个改动的先按各提交的行数相加，列出之前再按真实差异重算（[`Recount`]）。
    fn merge(&mut self) {
        let mut entries: Vec<Entry> = Vec::new();
        for oid in self.picked.iter().rev() {
            let Some(part) = self.parts.iter().find(|p| &p.oid == oid) else {
                return;
            };
            for file in &part.files {
                let before = file.from.as_ref().unwrap_or(&file.path);
                match entries.iter_mut().find(|e| &e.path == before) {
                    Some(entry) => entry.extend(file, &part.oid),
                    None => entries.push(Entry::new(file, part)),
                }
            }
        }
        let mut merged: Vec<(CommitFile, Span, bool)> =
            entries.into_iter().filter_map(Entry::finish).collect();
        merged.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        let mut staged = Staged {
            files: Vec::with_capacity(merged.len()),
            spans: Vec::with_capacity(merged.len()),
            multi: Vec::with_capacity(merged.len()),
            recount: Vec::new(),
        };
        for (file, (old, new), multi) in merged {
            if multi {
                let at = (staged.recount.iter())
                    .position(|g| g.old == old && g.new == new)
                    .unwrap_or_else(|| {
                        let group = Recount {
                            old: old.clone(),
                            new: new.clone(),
                            paths: Vec::new(),
                        };
                        staged.recount.push(group);
                        staged.recount.len() - 1
                    });
                let paths = &mut staged.recount[at].paths;
                paths.extend(file.from.clone());
                paths.push(file.path.clone());
            }
            staged.files.push(file);
            staged.spans.push((old, new));
            staged.multi.push(multi);
        }
        if staged.recount.is_empty() {
            self.publish(staged);
        } else {
            self.staged = Some(staged);
        }
    }

    /// 列出合并的结果。
    fn publish(&mut self, staged: Staged) {
        self.files = Some(staged.files);
        self.spans = staged.spans;
    }

    /// 取出要按真实差异重算行数的各组文件（[`Recount`]）；没有，或者已经取出过时为空。
    ///
    /// 合并好之后调用，对每一组取回两个版本的差异，把结果交给 [`Compare::apply_counts`]；
    /// 在那之前文件不列出。
    pub fn take_recounts(&mut self) -> Vec<Recount> {
        self.staged
            .as_mut()
            .map(|staged| std::mem::take(&mut staged.recount))
            .unwrap_or_default()
    }

    /// 用重算得到的差异 `counted`（各组取回的文件合在一起）更新行数，列出合并的结果。
    ///
    /// 两个版本之间没有改动的文件（改了又改回去）不再列出。`counted` 里认不出对应的文件
    /// （改名没有配上）时保留相加的行数；取回失败（`Err`）时所有文件都保留。没有等着重算的合并
    /// 时忽略。
    pub fn apply_counts(&mut self, counted: Result<Vec<CommitFile>, String>) {
        let Some(mut staged) = self.staged.take() else {
            return;
        };
        if let Ok(counted) = counted {
            let rows = std::mem::take(&mut staged.files).into_iter();
            let rows = rows.zip(std::mem::take(&mut staged.spans));
            for ((mut file, span), multi) in rows.zip(std::mem::take(&mut staged.multi)) {
                if multi {
                    let origin = file.from.as_ref().unwrap_or(&file.path);
                    let found = counted.iter().find(|c| c.path == file.path);
                    match found {
                        Some(real) if real.change == file.change => file.lines = real.lines,
                        Some(_) => {}
                        // 路径两头都没有改动：所选提交的改动互相抵消了。
                        None if !counted.iter().any(|c| &c.path == origin) => continue,
                        None => {}
                    }
                }
                staged.files.push(file);
                staged.spans.push(span);
            }
        }
        self.publish(staged);
    }
}

impl Part {
    /// 提交详情里改动的文件；详情还没有取齐时返回 `None`。
    pub fn of(details: &Details) -> Option<Part> {
        Some(Part {
            oid: details.oid.clone(),
            base: details.base.clone(),
            files: details.files.clone()?,
        })
    }
}

/// 合并过程中的一个文件。
struct Entry {
    /// 第一次被改动之前的路径。
    origin: PathBuf,
    /// 最后一次改动之后的路径。
    path: PathBuf,
    /// 第一次、最后一次改动的类型。
    first: Change,
    last: Change,
    lines: Option<(usize, usize)>,
    /// 对照的两个版本。
    old: Option<String>,
    new: String,
    /// 改动它的所选提交的个数。
    parts: usize,
}

impl Entry {
    fn new(file: &CommitFile, part: &Part) -> Self {
        Entry {
            origin: file.from.clone().unwrap_or_else(|| file.path.clone()),
            path: file.path.clone(),
            first: file.change,
            last: file.change,
            lines: file.lines,
            old: part.base.clone(),
            new: part.oid.clone(),
            parts: 1,
        }
    }

    /// 接上之后的提交 `oid` 对这个文件的改动。
    fn extend(&mut self, file: &CommitFile, oid: &str) {
        self.path = file.path.clone();
        self.last = file.change;
        self.parts += 1;
        // 有一次是二进制文件就没有行数。
        self.lines = match (self.lines, file.lines) {
            (Some((a, b)), Some((c, d))) => Some((a + c, b + d)),
            _ => None,
        };
        oid.clone_into(&mut self.new);
    }

    /// 合并后的文件；先加入又删除的文件没有留下改动，返回 `None`。
    fn finish(self) -> Option<(CommitFile, Span, bool)> {
        let change = match (self.first, self.last) {
            (Change::Added, Change::Deleted) => return None,
            (Change::Added, _) => Change::Added,
            (_, Change::Deleted) => Change::Deleted,
            _ if self.origin != self.path => Change::Renamed,
            _ => Change::Modified,
        };
        // 新加入的文件在对照的旧版本里没有，改名前的路径无从谈起。
        let from = (change != Change::Added && self.origin != self.path).then_some(self.origin);
        let file = CommitFile {
            path: self.path,
            from,
            change,
            lines: self.lines,
        };
        Some((file, (self.old, self.new), self.parts > 1))
    }
}
