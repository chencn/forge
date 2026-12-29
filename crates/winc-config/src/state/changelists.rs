//! 各仓库的自定义本地变更列表（Changelists）与勾选状态，仅保存在本机 `state.json` 中。

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::json::Json;

/// 创建或重命名变更列表时的名称校验错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangelistNameError {
    /// 名称为空或全为空白。
    Empty,
    /// 同仓库内已存在同名列表。
    Duplicate,
}

/// 单个自定义变更列表。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changelist {
    /// 仓库内唯一且跨重命名稳定的编号（从 1 开始）。
    pub id: u32,
    /// 用户设定的列表名称。
    pub name: String,
    /// 归属该列表的文件路径（相对仓库根目录），按路径排序。
    pub files: Vec<PathBuf>,
}

/// 单个仓库的自定义变更列表与勾选式提交下的勾选状态。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RepoChangelists {
    /// 下一个分配的列表编号（始终大于已有列表的最大编号）。
    pub next_id: u32,
    /// 当前活动列表的编号；`None` 表示默认列表（「更改」）。
    pub active: Option<u32>,
    /// 自定义列表，按显示顺序排列。
    pub lists: Vec<Changelist>,
    /// 勾选式下取消勾选的已跟踪文件（相对仓库根目录）。
    pub unchecked: Vec<PathBuf>,
    /// 勾选式下勾上的未跟踪文件（相对仓库根目录）。
    pub checked_untracked: Vec<PathBuf>,
}

impl RepoChangelists {
    /// 是否没有任何自定义列表和持久化勾选记录。
    pub fn is_empty(&self) -> bool {
        self.lists.is_empty() && self.unchecked.is_empty() && self.checked_untracked.is_empty()
    }

    /// 是否有至少一个自定义列表。
    pub fn has_custom(&self) -> bool {
        !self.lists.is_empty()
    }

    /// 按编号查找自定义列表。
    pub fn list(&self, id: u32) -> Option<&Changelist> {
        self.lists.iter().find(|list| list.id == id)
    }

    /// 按编号查找自定义列表（可变）。
    pub fn list_mut(&mut self, id: u32) -> Option<&mut Changelist> {
        self.lists.iter_mut().find(|list| list.id == id)
    }

    /// 返回相对路径 `rel` 所属的自定义列表编号；归属默认列表时返回 `None`。
    pub fn owner(&self, rel: &Path) -> Option<u32> {
        self.lists
            .iter()
            .find(|list| {
                let files = &list.files;
                files
                    .binary_search_by(|path| path.as_path().cmp(rel))
                    .is_ok()
            })
            .map(|list| list.id)
    }

    /// 校验列表名（去首尾空白，排除 `ignore_id` 对应的列表自身）。
    fn validate_name(
        &self,
        name: &str,
        ignore_id: Option<u32>,
    ) -> Result<String, ChangelistNameError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ChangelistNameError::Empty);
        }
        let dup = self
            .lists
            .iter()
            .any(|list| Some(list.id) != ignore_id && list.name == trimmed);
        if dup {
            return Err(ChangelistNameError::Duplicate);
        }
        Ok(trimmed.to_owned())
    }

    /// 新建自定义变更列表；`set_active` 为真时设为当前活动列表。
    ///
    /// # Errors
    ///
    /// 名称为空或同仓库内已存在同名列表时返回 [`ChangelistNameError`]。
    pub fn create(&mut self, name: &str, set_active: bool) -> Result<u32, ChangelistNameError> {
        let name = self.validate_name(name, None)?;
        let max_id = self.lists.iter().map(|l| l.id).max().unwrap_or(0);
        let id = self.next_id.max(max_id.saturating_add(1)).max(1);
        self.next_id = id.saturating_add(1);
        self.lists.push(Changelist {
            id,
            name,
            files: Vec::new(),
        });
        if set_active {
            self.active = Some(id);
        }
        Ok(id)
    }

    /// 重命名自定义变更列表 `id`。
    ///
    /// # Errors
    ///
    /// 名称为空或同仓库内已存在同名列表时返回 [`ChangelistNameError`]。
    pub fn rename(&mut self, id: u32, name: &str) -> Result<(), ChangelistNameError> {
        let name = self.validate_name(name, Some(id))?;
        if let Some(list) = self.list_mut(id) {
            list.name = name;
        }
        Ok(())
    }

    /// 删除自定义变更列表 `id`：其下文件自然回到默认列表，不丢弃磁盘修改；
    /// 若被删的是活动列表，活动列表回退到默认列表。
    pub fn delete(&mut self, id: u32) -> bool {
        let before = self.lists.len();
        self.lists.retain(|list| list.id != id);
        if self.active == Some(id) {
            self.active = None;
        }
        self.lists.len() != before
    }

    /// 设定活动列表；`None` 表示默认列表，指向不存在的编号时忽略。
    pub fn set_active(&mut self, id: Option<u32>) {
        if id.is_none_or(|id| self.list(id).is_some()) {
            self.active = id;
        }
    }

    /// 将 `rels` 中的文件移动到 `target`（`None` 为默认列表），保证每个文件最多归属一个列表。
    pub fn move_files(&mut self, rels: &[PathBuf], target: Option<u32>) {
        if rels.is_empty() {
            return;
        }
        if let Some(id) = target
            && self.list(id).is_none()
        {
            return;
        }
        let mut moving: HashSet<&Path> = rels.iter().map(PathBuf::as_path).collect();
        for list in &mut self.lists {
            list.files.retain(|path| !moving.contains(path.as_path()));
        }
        if let Some(id) = target
            && let Some(list) = self.list_mut(id)
        {
            for rel in rels {
                if moving.remove(rel.as_path()) {
                    list.files.push(rel.clone());
                }
            }
            list.files.sort_unstable();
        }
    }

    /// 记录文件 `rel`（`untracked` 表示是否未跟踪）的勾选状态 `checked`。
    pub fn set_checked(&mut self, rel: &Path, untracked: bool, checked: bool) {
        self.set_checked_all(&[(rel.to_path_buf(), untracked)], checked);
    }

    /// 同 [`RepoChangelists::set_checked`]，一次记录 `files` 中的各个文件（路径、是否未跟踪）。
    pub fn set_checked_all(&mut self, files: &[(PathBuf, bool)], checked: bool) {
        let given: HashSet<&Path> = files.iter().map(|(rel, _)| rel.as_path()).collect();
        self.unchecked
            .retain(|path| !given.contains(path.as_path()));
        self.checked_untracked
            .retain(|path| !given.contains(path.as_path()));
        for (rel, untracked) in files {
            match (untracked, checked) {
                (false, false) => self.unchecked.push(rel.clone()),
                (true, true) => self.checked_untracked.push(rel.clone()),
                _ => {}
            }
        }
    }

    /// 提交或回滚成功后，从自定义列表和勾选记录中清理已恢复干净的相对路径（保留列表定义本身）。
    pub fn prune_paths(&mut self, rels: &[PathBuf]) {
        if rels.is_empty() {
            return;
        }
        let gone: HashSet<&Path> = rels.iter().map(PathBuf::as_path).collect();
        for list in &mut self.lists {
            list.files.retain(|path| !gone.contains(path.as_path()));
        }
        self.unchecked.retain(|path| !gone.contains(path.as_path()));
        self.checked_untracked
            .retain(|path| !gone.contains(path.as_path()));
    }
}

/// 从 `state.json` 读取 `changelists` 字段；格式无效或损坏的条目被忽略。
pub(super) fn read_changelists(json: Option<&Json>) -> BTreeMap<PathBuf, RepoChangelists> {
    let Some(Json::Object(repos)) = json else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (repo, value) in repos {
        if repo.is_empty() {
            continue;
        }
        let Some(object) = value.as_object() else {
            continue;
        };
        let mut parsed = read_repo_changelists(object);
        if !parsed.is_empty() {
            // 确保 next_id 始终大于已有列表的最大编号。
            let max_id = parsed.lists.iter().map(|l| l.id).max().unwrap_or(0);
            parsed.next_id = parsed.next_id.max(max_id.saturating_add(1)).max(1);
            out.insert(PathBuf::from(repo), parsed);
        }
    }
    out
}

fn json_positive_u32(value: Option<&Json>) -> Option<u32> {
    value.and_then(Json::as_number).and_then(|n| {
        (n >= 1.0 && n.fract() == 0.0 && n <= f64::from(u32::MAX)).then_some(n as u32)
    })
}

fn read_repo_changelists(object: &BTreeMap<String, Json>) -> RepoChangelists {
    let mut seen_ids = HashSet::new();
    let mut seen_names = HashSet::new();
    let mut seen_files = HashSet::new();
    let mut lists = Vec::new();
    if let Some(items) = object.get("lists").and_then(Json::as_array) {
        for item in items {
            let Some(entry) = item.as_object() else {
                continue;
            };
            let Some(id) = json_positive_u32(entry.get("id")) else {
                continue;
            };
            let Some(name) = entry.get("name").and_then(Json::as_str).map(str::trim) else {
                continue;
            };
            if name.is_empty() || !seen_ids.insert(id) || !seen_names.insert(name.to_owned()) {
                continue;
            }
            let mut files = Vec::new();
            if let Some(raw) = entry.get("files").and_then(Json::as_array) {
                for f in raw
                    .iter()
                    .filter_map(Json::as_str)
                    .filter(|s| !s.is_empty())
                {
                    let path = PathBuf::from(f);
                    if seen_files.insert(path.clone()) {
                        files.push(path);
                    }
                }
            }
            files.sort_unstable();
            lists.push(Changelist {
                id,
                name: name.to_owned(),
                files,
            });
        }
    }
    let active = json_positive_u32(object.get("active")).filter(|id| seen_ids.contains(id));
    let next_id = json_positive_u32(object.get("nextId")).unwrap_or(1);
    let read_paths = |key: &str| -> Vec<PathBuf> {
        let mut seen = HashSet::new();
        object
            .get(key)
            .and_then(Json::as_array)
            .into_iter()
            .flatten()
            .filter_map(Json::as_str)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .filter(|p| seen.insert(p.clone()))
            .collect()
    };
    RepoChangelists {
        next_id,
        active,
        lists,
        unchecked: read_paths("unchecked"),
        checked_untracked: read_paths("checkedUntracked"),
    }
}

/// 将 `changelists` 编码为写入 `state.json` 的 JSON；全为空时返回 `None`。
pub(super) fn changelists_json(changelists: &BTreeMap<PathBuf, RepoChangelists>) -> Option<Json> {
    let mut repos = BTreeMap::new();
    for (repo, data) in changelists {
        if data.is_empty() {
            continue;
        }
        let mut fields = Vec::new();
        if !data.lists.is_empty() {
            fields.push(("nextId", Json::Number(f64::from(data.next_id.max(1)))));
            if let Some(active) = data.active {
                fields.push(("active", Json::Number(f64::from(active))));
            }
            let lists = data
                .lists
                .iter()
                .map(|list| {
                    let mut entry = vec![
                        ("id", Json::Number(f64::from(list.id))),
                        ("name", Json::String(list.name.clone())),
                    ];
                    if !list.files.is_empty() {
                        entry.push(("files", paths_json(&list.files)));
                    }
                    Json::object(entry)
                })
                .collect();
            fields.push(("lists", Json::Array(lists)));
        }
        if !data.unchecked.is_empty() {
            fields.push(("unchecked", paths_json(&data.unchecked)));
        }
        if !data.checked_untracked.is_empty() {
            fields.push(("checkedUntracked", paths_json(&data.checked_untracked)));
        }
        if !fields.is_empty() {
            repos.insert(repo.to_string_lossy().into_owned(), Json::object(fields));
        }
    }
    (!repos.is_empty()).then_some(Json::Object(repos))
}

fn paths_json(paths: &[PathBuf]) -> Json {
    Json::Array(
        paths
            .iter()
            .map(|p| Json::String(p.to_string_lossy().into_owned()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changelist_lifecycle_and_unique_ownership() {
        let mut repo = RepoChangelists::default();
        assert!(repo.is_empty());

        let local = repo.create(" 本地环境 ", false).unwrap();
        let debug = repo.create("临时调试", true).unwrap();
        assert_eq!(repo.active, Some(debug));
        assert_eq!(repo.create("  ", false), Err(ChangelistNameError::Empty));
        assert_eq!(
            repo.create("本地环境", false),
            Err(ChangelistNameError::Duplicate)
        );

        let a = PathBuf::from("src/config.ts");
        let b = PathBuf::from("src/auth.ts");
        repo.move_files(&[a.clone(), b.clone()], Some(local));
        assert_eq!(repo.owner(&a), Some(local));
        assert_eq!(repo.owner(&b), Some(local));

        // 移动到另一列表时自动从原列表移除，保持唯一归属。
        repo.move_files(std::slice::from_ref(&b), Some(debug));
        assert_eq!(repo.owner(&a), Some(local));
        assert_eq!(repo.owner(&b), Some(debug));
        assert_eq!(repo.list(local).unwrap().files, vec![a.clone()]);

        // 删除活动列表时回退到默认列表，文件回到默认列表。
        assert!(repo.delete(debug));
        assert_eq!(repo.active, None);
        assert_eq!(repo.owner(&b), None);
        assert_eq!(repo.owner(&a), Some(local));

        // 未勾选与清理路径。
        repo.set_checked(&a, false, false);
        assert_eq!(repo.unchecked, vec![a.clone()]);
        repo.prune_paths(std::slice::from_ref(&a));
        assert!(repo.unchecked.is_empty());
        assert!(repo.list(local).unwrap().files.is_empty());
    }

    #[test]
    fn changelists_json_roundtrip_and_sanitization() {
        let mut map = BTreeMap::new();
        let mut repo = RepoChangelists::default();
        let id = repo.create("Local", true).unwrap();
        repo.move_files(&[PathBuf::from("a.rs")], Some(id));
        repo.set_checked(Path::new("a.rs"), false, false);
        repo.set_checked(Path::new("u.rs"), true, true);
        map.insert(PathBuf::from("/repo"), repo.clone());

        let encoded = changelists_json(&map).unwrap();
        let decoded = read_changelists(Some(&encoded));
        assert_eq!(decoded.get(Path::new("/repo")), Some(&repo));
    }
}
