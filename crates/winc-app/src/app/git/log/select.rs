//! 日志筛选的多选草稿。搜索与勾选只修改草稿，确认后一次更新查询。

use super::*;
use crate::app::input::palette::{needle, rate};

/// Git 很快返回时直接展开完整列表，超过这段时间就先显示搜索框和读取提示。
const CHOICES_DELAY: Duration = Duration::from_millis(50);

/// 范围与实际引用分开保存，避免分支名和菜单文字相同时选错。
pub(crate) enum LogChoice {
    AllRepositories,
    Repository {
        name: String,
        root: PathBuf,
        checked: bool,
    },
    CustomPath(String),
    Me(String),
    Scope(BranchScope),
    Favorites(Vec<String>),
    Value(String),
}

impl LogChoice {
    pub(crate) fn label(&self, pill: LogPill) -> &str {
        match self {
            Self::Repository { name, .. } | Self::CustomPath(name) => name,
            Self::Me(_) => t!("menu-log-author-me"),
            Self::AllRepositories => t!("git-log-repositories-all"),
            Self::Scope(BranchScope::All) => t!("git-log-all-branches"),
            Self::Scope(BranchScope::Local) => t!("git-log-local-branches"),
            Self::Scope(BranchScope::Remote) => t!("git-log-remote-branches"),
            Self::Favorites(_) => t!("git-log-favorite-branches"),
            Self::Value(value) => pill.label(value),
        }
    }
}

pub(crate) struct LogChoices {
    pub(crate) pill: LogPill,
    pub(crate) items: Vec<LogChoice>,
    selected: Vec<String>,
    scope: BranchScope,
    pub(crate) loading: bool,
    pub(in crate::app) reveal_at: Option<Instant>,
    doc: DocumentId,
    roots: Arc<[PathBuf]>,
    path: Option<PathBuf>,
    lines: Option<(usize, usize)>,
    cancel: Cancel,
}

impl LogChoices {
    pub(crate) fn can_apply(&self) -> bool {
        self.pill != LogPill::Repo || self.can_clear()
    }

    pub(crate) fn can_clear(&self) -> bool {
        if self.pill == LogPill::Repo {
            self.items
                .iter()
                .any(|item| matches!(item, LogChoice::Repository { checked: true, .. }))
        } else {
            !self.selected.is_empty() || self.scope != BranchScope::All
        }
    }

    pub(in crate::app) fn clear(&mut self) {
        self.selected.clear();
        if self.pill == LogPill::Repo {
            self.check_repositories(false);
        }
        self.scope = BranchScope::All;
    }

    fn check_repositories(&mut self, value: bool) {
        for item in &mut self.items {
            if let LogChoice::Repository { checked, .. } = item {
                *checked = value;
            }
        }
    }

    pub(crate) fn checked(&self, item: &LogChoice) -> Option<bool> {
        match item {
            LogChoice::AllRepositories => self.can_clear().then(|| {
                !self
                    .items
                    .iter()
                    .any(|item| matches!(item, LogChoice::Repository { checked: false, .. }))
            }),
            LogChoice::Scope(scope) => {
                (self.selected.is_empty() && self.scope == *scope).then_some(true)
            }
            LogChoice::Favorites(refs) => (self.selected.len() == refs.len()
                && refs.iter().all(|r| self.selected.contains(r)))
            .then_some(true),
            LogChoice::Repository { checked, .. } => checked.then_some(true),
            LogChoice::Value(value) | LogChoice::Me(value) => {
                self.selected.contains(value).then_some(true)
            }
            LogChoice::CustomPath(_) => None,
        }
    }
}

impl Drop for LogChoices {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

pub(super) fn toggle_value(values: &mut Vec<String>, value: &str) {
    if let Some(at) = values.iter().position(|s| s == value) {
        values.remove(at);
    } else {
        values.push(value.to_owned());
    }
}

fn branch_refs<'a>(
    branches: &'a [winc_editor::git::Branch],
    tags: &'a [String],
) -> impl Iterator<Item = String> + 'a {
    branches
        .iter()
        .map(|b| b.full_ref())
        .chain(tags.iter().map(|tag| format!("refs/tags/{tag}")))
}

impl App {
    pub(super) fn open_log_choices(&mut self, pill: LogPill) {
        let Some(doc) = self.log_doc() else { return };
        let Some(view) = doc.log.as_deref() else {
            return;
        };
        let roots: Arc<[PathBuf]> = view.roots().into();
        if roots.is_empty() {
            return;
        }
        let mut items = Vec::new();
        let mut scope = BranchScope::All;
        let current = view.repositories.is_empty() && self.git.root == view.root;
        let selected = match pill {
            LogPill::Repo => {
                let repositories = &self.git.repositories;
                let names: Vec<_> = (0..repositories.len())
                    .map(|i| self.git_repository_name(i))
                    .collect();
                let mut counts = HashMap::new();
                for name in &names {
                    *counts.entry(name.as_str()).or_insert(0) += 1;
                }
                items.push(LogChoice::AllRepositories);
                for (name, root) in names.iter().zip(repositories) {
                    let label = if counts[name.as_str()] > 1 {
                        root.display().to_string()
                    } else {
                        name.clone()
                    };
                    items.push(LogChoice::Repository {
                        name: label,
                        root: root.clone(),
                        checked: roots.contains(root),
                    });
                }
                Vec::new()
            }
            LogPill::Branch if view.query.lines.is_none() => {
                scope = view.query.branch_scope;
                items.extend(
                    [BranchScope::All, BranchScope::Local, BranchScope::Remote]
                        .map(LogChoice::Scope),
                );
                if current {
                    let favorites: Vec<_> = self
                        .git
                        .branches
                        .iter()
                        .filter(|b| self.is_favorite_branch(b))
                        .map(|b| b.full_ref())
                        .collect();
                    if !favorites.is_empty() {
                        items.push(LogChoice::Favorites(favorites));
                    }
                }
                items.push(LogChoice::Value("HEAD".to_owned()));
                view.query.branches.clone()
            }
            LogPill::Author => {
                if !self.git.my_email.is_empty() {
                    items.push(LogChoice::Me(self.git.my_email.clone()));
                }
                view.query.authors.clone()
            }
            LogPill::Path => view.query.paths.clone(),
            _ => return,
        };
        let cancel = Cancel::default();
        let mut seen = HashSet::new();
        if pill != LogPill::Repo {
            for item in &items {
                if let LogChoice::Value(value) | LogChoice::Me(value) = item {
                    seen.insert(value.clone());
                }
            }
            items.extend(
                selected
                    .iter()
                    .filter(|s| seen.insert((*s).clone()))
                    .cloned()
                    .map(LogChoice::Value),
            );
        }
        // 只有当前仓库的引用受可靠监视、且没有待刷新的变化时，才复用分支面板的数据。
        let cached = pill == LogPill::Branch
            && current
            && self.git_watched()
            && self.git.running.is_none()
            && !self.git.refs_wanted
            && !self.git.branches.is_empty();
        if cached {
            items.extend(
                branch_refs(&self.git.branches, &self.git.tags)
                    .filter(|s| !seen.contains(s))
                    .map(LogChoice::Value),
            );
        }
        let loading = pill != LogPill::Repo && !cached;
        let list = LogChoices {
            pill,
            doc: doc.id,
            roots: Arc::clone(&roots),
            path: view.query.path.clone(),
            lines: view.query.lines,
            cancel: cancel.clone(),
            items,
            scope,
            selected,
            loading,
            reveal_at: loading.then(|| Instant::now() + CHOICES_DELAY),
        };
        self.open_git_picker(crate::app::GitAnchor::Log, Some(list));
        if !loading {
            return;
        }
        let sender = self.git.log.results.0.clone();
        self.spawn_git(UserEvent::GitLog, move |tool| {
            let result = tool.map_err(|e| unusable(&e)).and_then(|git| {
                let mut items = Vec::new();
                for root in roots.iter() {
                    match pill {
                        LogPill::Branch => items.extend(branch_refs(
                            &git.branches(root, &cancel)?,
                            &git.tags(root, &cancel)?,
                        )),
                        LogPill::Author => items.extend(git.log_authors(root, &cancel)?),
                        _ => items.extend(
                            git.log_paths(root, &cancel)?
                                .into_iter()
                                .map(filter::log_path_spec),
                        ),
                    }
                }
                // 单仓的候选本身不重复，大目录无需再复制整棵树的路径。
                if roots.len() > 1 {
                    items.retain(|s| seen.insert(s.clone()));
                } else if !seen.is_empty() {
                    items.retain(|s| !seen.contains(s));
                }
                Ok(items)
            });
            let _ = sender.send(Loaded::Choices { cancel, result });
        });
    }

    pub(super) fn log_choices_arrived(&mut self, result: Result<Vec<String>, String>) {
        let Some(list) = &mut self.overlays.picker.log_choices else {
            return;
        };
        list.loading = false;
        list.reveal_at = None;
        match result {
            Ok(items) => list.items.extend(items.into_iter().map(LogChoice::Value)),
            Err(error) => self.flash(error),
        }
        // 只补候选，保留等待读取时键入的查询和键盘选中的行。
        let picker = &self.overlays.picker;
        let selected = picker.hits.get(picker.selected).copied();
        self.refresh_log_choices();
        let picker = &mut self.overlays.picker;
        if let Some(i) = selected {
            picker.selected = picker.hits.iter().position(|&hit| hit == i).unwrap_or(0);
        }
        self.relayout();
        self.picker_reveal();
    }

    pub(in crate::app) fn refresh_log_choices(&mut self) {
        let picker = &mut self.overlays.picker;
        let Some(list) = &mut picker.log_choices else {
            return;
        };
        // 末尾的自定义路径只有勾选后才进入候选列表。
        if matches!(list.items.last(), Some(LogChoice::CustomPath(_))) {
            list.items.pop();
        }
        let mut text = picker.input.text().trim();
        if list.pill == LogPill::Path {
            text = text.trim_start_matches("./").trim_matches('/');
        }
        let search = needle(text);
        if search.is_empty() {
            picker.hits = (0..list.items.len()).collect();
            return;
        }
        let mut exact = false;
        let mut matches: Vec<_> = list
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| {
                let label = item.label(list.pill);
                exact |= label == text;
                Some((label != text, rate(&search, label)?, i))
            })
            .collect();
        matches.sort_unstable();
        picker.hits = matches.into_iter().map(|(_, _, i)| i).collect();
        // 已存在的同名路径按字面匹配，其他路径和通配符允许直接添加。
        if list.pill == LogPill::Path && !list.loading && !exact {
            picker.hits.push(list.items.len());
            list.items.push(LogChoice::CustomPath(text.to_owned()));
        }
    }

    pub(in crate::app) fn toggle_log_choice(&mut self) {
        let picker = &mut self.overlays.picker;
        let Some(list) = &mut picker.log_choices else {
            return;
        };
        let Some(&i) = picker.hits.get(picker.selected) else {
            return;
        };
        let Some(item) = list.items.get(i) else {
            return;
        };
        let checked = matches!(
            item,
            LogChoice::AllRepositories | LogChoice::Scope(_) | LogChoice::Favorites(_)
        ) && list.checked(item) == Some(true);
        list.scope = BranchScope::All;
        match &mut list.items[i] {
            LogChoice::AllRepositories => list.check_repositories(!checked),
            LogChoice::Repository { checked, .. } => *checked = !*checked,
            LogChoice::Scope(scope) => {
                list.selected.clear();
                if !checked {
                    list.scope = *scope;
                }
            }
            LogChoice::Favorites(refs) => {
                list.selected.clear();
                if !checked {
                    list.selected.clone_from(refs);
                }
            }
            LogChoice::Value(value) | LogChoice::Me(value) => {
                toggle_value(&mut list.selected, value);
            }
            LogChoice::CustomPath(value) => {
                list.selected.push(value.clone());
                list.items[i] = LogChoice::Value(std::mem::take(value));
            }
        }
        self.request_redraw();
    }

    pub(in crate::app) fn apply_log_choices(&mut self) {
        let Some(mut list) = self
            .overlays
            .picker
            .log_choices
            .take_if(|list| list.can_apply())
        else {
            return;
        };
        self.close_picker();
        // 自动刷新只改变读取批次。切换标签、仓库或文件历史时才丢弃原草稿。
        let Some(view) = self
            .log_doc()
            .filter(|doc| doc.id == list.doc)
            .and_then(|doc| doc.log.as_deref())
        else {
            return;
        };
        if view.roots() != list.roots.as_ref()
            || view.query.path != list.path
            || view.query.lines != list.lines
        {
            return;
        }
        if list.pill == LogPill::Repo {
            let roots: Vec<_> = list
                .items
                .drain(..)
                .filter_map(|item| match item {
                    LogChoice::Repository {
                        root,
                        checked: true,
                        ..
                    } if self.git.repositories.contains(&root) => Some(root),
                    _ => None,
                })
                .collect();
            if roots != view.roots() {
                self.set_log_repositories(roots);
            }
            return;
        }
        let selected = std::mem::take(&mut list.selected);
        self.change_log_query(|q| match list.pill {
            LogPill::Branch => {
                q.branch_scope = list.scope;
                q.branches = selected;
            }
            LogPill::Author => q.authors = selected,
            LogPill::Path => q.paths = selected,
            _ => {}
        });
    }
}
