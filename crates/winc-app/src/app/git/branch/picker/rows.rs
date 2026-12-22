//! 分支选择器列表的分组、筛选、排序与目录树构建。

use std::collections::BTreeMap;

use super::*;

/// 排出分支选择器的各行。
pub fn branch_rows(list: &BranchList<'_>) -> Vec<BranchRow> {
    branch_rows_for_base(list, None)
}

/// 排列分支行，提供表单起点时默认展开包含该分支的分组和目录。
pub(super) fn branch_rows_for_base(list: &BranchList<'_>, base: Option<usize>) -> Vec<BranchRow> {
    let (branches, query) = (list.branches, list.query);
    let searching = !query.is_empty();
    let hit = branch_hit(branches, query);
    let mut rows = Vec::new();
    // 本地分支一屏放得下时都看得见，单列最近使用只是重复。
    let many = branches.iter().filter(|b| !b.remote).count() > GIT_PICKER_ROWS;
    let latest = if many && !searching {
        quick_branches(branches, list.recent)
    } else {
        Vec::new()
    };
    // 「最近」「本地」两组默认展开，点标题行收起；搜索时都展开。
    let shown = |recent: bool| searching || !list.toggled.contains(&locals_key(recent));
    if !latest.is_empty() {
        let open = shown(true);
        rows.push(BranchRow::Locals {
            recent: true,
            count: latest.len(),
            open,
        });
        let latest = latest.iter().filter(|_| open);
        rows.extend(latest.map(|&index| BranchRow::Branch {
            index,
            depth: 0,
            label: branches[index].name.clone(),
        }));
    }
    let is_fav = |remote: bool, name: &str| {
        list.favorites
            .iter()
            .any(|(r, n)| *r == remote && n == name)
    };
    // 「收藏」分组：排在「最近」下方、「本地」上方（默认展开），即使收起「本地」「远程」也能一眼看到。
    let local_favs: Vec<(usize, &str)> = branches
        .iter()
        .enumerate()
        .filter(|(_, b)| !b.remote && hit(b) && is_fav(false, &b.name))
        .map(|(i, b)| (i, b.name.as_str()))
        .collect();
    let all_remotes: Vec<(usize, &str)> = branches
        .iter()
        .enumerate()
        .filter(|(_, b)| b.remote)
        .map(|(i, b)| (i, b.name.as_str()))
        .collect();
    let remote_favs: Vec<(usize, &str)> = strip_single_remote(all_remotes)
        .into_iter()
        .filter(|&(i, _)| {
            let b = &branches[i];
            hit(b) && is_fav(true, &b.name)
        })
        .collect();
    let fav_count = local_favs.len() + remote_favs.len();
    if fav_count > 0 {
        let open = searching || !list.toggled.contains(&favorites_key());
        rows.push(BranchRow::Favorites {
            count: fav_count,
            open,
        });
        if open {
            for mut group in [local_favs, remote_favs] {
                group.sort_by(|a, b| a.1.cmp(b.1));
                rows.extend(group.into_iter().map(|(index, label)| BranchRow::Branch {
                    index,
                    depth: 0,
                    label: label.to_owned(),
                }));
            }
        }
    }
    let items = |remote: bool| -> Vec<(usize, &str)> {
        branches
            .iter()
            .enumerate()
            .filter(|(_, b)| b.remote == remote && hit(b))
            .map(|(i, b)| (i, b.name.as_str()))
            .collect()
    };
    let push_favorites =
        |items: &mut Vec<(usize, &str)>, remote: bool, out: &mut Vec<BranchRow>| {
            let mut pinned = Vec::new();
            items.retain(|&(i, display)| {
                if is_fav(remote, &branches[i].name) {
                    pinned.push((i, display));
                    false
                } else {
                    true
                }
            });
            pinned.sort_by(|a, b| a.1.cmp(b.1));
            out.extend(pinned.into_iter().map(|(index, label)| BranchRow::Branch {
                index,
                depth: 0,
                label: label.to_owned(),
            }));
        };
    let tree = |remote| Tree {
        remote,
        searching,
        toggled: list.toggled,
        base,
    };
    // 各组都列全：「最近」「收藏」只是捷径，其中的分支在「本地」「远程」里仍然有；「远程」不因为
    // 已有本地分支而少列，否则看起来像远程上没有这个分支。
    let mut local = items(false);
    if !local.is_empty() {
        let count = local.len();
        let open = shown(false);
        rows.push(BranchRow::Locals {
            recent: false,
            count,
            open,
        });
        if open {
            if let Some(pos) = local.iter().position(|&(i, _)| branches[i].current) {
                let (index, name) = local.remove(pos);
                rows.push(BranchRow::Branch {
                    index,
                    depth: 0,
                    label: name.to_owned(),
                });
            }
            push_favorites(&mut local, false, &mut rows);
            tree(false).push(local, "", 0, &mut rows);
        }
    }
    let remote = items(true);
    if !remote.is_empty() {
        let flipped = list.toggled.contains(&(true, String::new()));
        let open = searching || (base.is_some_and(|i| branches[i].remote) != flipped);
        rows.push(BranchRow::Remotes {
            count: remote.len(),
            open,
        });
        if open {
            // 和本地分支同一层：这一行只是分组标题，名字的列上下对齐。
            let mut remote = strip_single_remote(remote);
            push_favorites(&mut remote, true, &mut rows);
            tree(true).push(remote, "", 0, &mut rows);
        }
    }
    // 标签一组平时收起：标签可以很多，展开或搜索时才列出。
    let tags: Vec<usize> = (list.tags.iter().enumerate())
        .filter(|(_, tag)| !searching || rate(query, tag).is_some_and(|s| s < SCATTERED))
        .map(|(index, _)| index)
        .collect();
    if !tags.is_empty() {
        let open = searching || list.toggled.contains(&(false, String::new()));
        rows.push(BranchRow::Tags {
            count: tags.len(),
            open,
        });
        if open {
            rows.extend(tags.into_iter().map(BranchRow::Tag));
        }
    }
    let name = list.text.trim();
    let exists = branches.iter().any(|b| !b.remote && b.name == name);
    if searching && !exists {
        rows.push(BranchRow::Create(
            name.split_whitespace().collect::<Vec<_>>().join("-"),
        ));
    }
    rows
}

/// 只有一个远程时去掉分支名里的远程名：少一层没有信息量的目录。
fn strip_single_remote(items: Vec<(usize, &str)>) -> Vec<(usize, &str)> {
    let first = items
        .first()
        .and_then(|(_, n)| n.split_once('/'))
        .map(|(r, _)| r);
    let single = first.is_some_and(|remote| {
        (items.iter()).all(|(_, n)| n.split_once('/').is_some_and(|(r, _)| r == remote))
    });
    if !single {
        return items;
    }
    items
        .into_iter()
        .map(|(i, name)| (i, name.split_once('/').map_or(name, |(_, n)| n)))
        .collect()
}

/// 「最近使用」里的本地分支：默认分支（`main`，没有时 `master`）排最前，之后是最近切换到过的；
/// 不含当前分支。
fn quick_branches(branches: &[Branch], recent: &[String]) -> Vec<usize> {
    let default = ["main", "master"]
        .into_iter()
        .find(|name| branches.iter().any(|b| !b.remote && b.name == *name));
    let names = default.into_iter().chain(recent.iter().map(String::as_str));
    let mut out = Vec::new();
    for name in names {
        let found = branches
            .iter()
            .position(|b| !b.remote && !b.current && b.name == name);
        if let Some(index) = found
            && !out.contains(&index)
        {
            out.push(index);
        }
    }
    out.truncate(RECENT_BRANCHES);
    out
}

/// 排一组分支的树时不变的条件。
struct Tree<'a> {
    remote: bool,
    searching: bool,
    toggled: &'a HashSet<(bool, String)>,
    /// 表单起点在分支列表中的下标，用于决定默认展开的目录。
    base: Option<usize>,
}

impl Tree<'_> {
    /// 把 `items`（下标、去掉 `prefix` 的分支名）排成一层：目录在前、分支在后，同层按名称排序。
    fn push(
        &self,
        items: Vec<(usize, &str)>,
        prefix: &str,
        depth: usize,
        rows: &mut Vec<BranchRow>,
    ) {
        let mut folders: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
        let mut leaves = Vec::new();
        for (index, name) in items {
            match name.split_once('/') {
                Some((folder, rest)) => folders.entry(folder).or_default().push((index, rest)),
                None => leaves.push((index, name)),
            }
        }
        leaves.sort_by(|a, b| a.1.cmp(b.1));
        for (folder, mut sub) in folders {
            // 只有一个子目录、没有分支：和子目录合成一行。
            let mut label = folder.to_owned();
            while let Some(next) = only_folder(&sub) {
                label.push('/');
                label.push_str(next);
                for (_, rest) in &mut sub {
                    *rest = &rest[next.len() + 1..];
                }
            }
            let path = format!("{prefix}{label}");
            let inside = self
                .base
                .is_some_and(|base| sub.iter().any(|&(index, _)| index == base));
            let flipped = self.toggled.contains(&(self.remote, path.clone()));
            let open = self.searching || inside != flipped;
            rows.push(BranchRow::Folder {
                remote: self.remote,
                path: path.clone(),
                label,
                depth,
                count: sub.len(),
                open,
            });
            if open {
                self.push(sub, &format!("{path}/"), depth + 1, rows);
            }
        }
        for (index, name) in leaves {
            rows.push(BranchRow::Branch {
                index,
                depth,
                label: name.to_owned(),
            });
        }
    }
}

/// 这些分支都在同一个子目录里时返回它的名字。
fn only_folder<'a>(items: &[(usize, &'a str)]) -> Option<&'a str> {
    let (first, _) = items.first()?.1.split_once('/')?;
    items
        .iter()
        .all(|(_, name)| {
            name.split_once('/')
                .is_some_and(|(folder, _)| folder == first)
        })
        .then_some(first)
}

/// 已跟踪文件上未提交的更改数：切换分支时只有它们需要考虑，未跟踪的文件不受影响。
pub(super) fn tracked_changes(status: &Status) -> usize {
    status.entries.iter().filter(|e| !e.untracked()).count()
}
