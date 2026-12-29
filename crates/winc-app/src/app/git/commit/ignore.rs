//! 把未跟踪的文件或目录加入 `.gitignore` 或 `.git/info/exclude`，以及储藏选中的文件。

use winc_editor::git::{Change, IgnoreFile};

use super::*;
use crate::app::git::branch::Then;

/// 忽略规则覆盖的范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IgnoreKind {
    /// 这一个文件。
    File,
    /// 这一个目录：未跟踪的目录，或文件树中含有未跟踪文件的目录。
    Directory,
    /// 与该文件扩展名相同的全部文件。
    Extension,
    /// 该文件所在的目录。
    Folder,
}

impl IgnoreKind {
    /// 返回菜单项上的文字。
    pub fn label(self) -> &'static str {
        match self {
            IgnoreKind::File => t!("menu-git-ignore-file"),
            IgnoreKind::Directory => t!("menu-git-ignore-directory"),
            IgnoreKind::Extension => t!("menu-git-ignore-extension"),
            IgnoreKind::Folder => t!("menu-git-ignore-folder"),
        }
    }
}

impl App {
    /// 返回 `path` 可以加入忽略规则的各种范围；不是所属仓库中未跟踪的文件或目录时为空。
    ///
    /// 没有扩展名的文件没有「此扩展名」，仓库根目录下的文件没有「所在目录」；目录只能整个忽略。
    /// 文件树中的目录按其状态判断：含有未跟踪的文件、没有更显眼的更改时可以忽略。
    pub(in crate::app) fn ignore_kinds(&self, path: &Path) -> Vec<IgnoreKind> {
        let Some((root, _)) = self.repo_of(path) else {
            return Vec::new();
        };
        let entry = self
            .status_in(&root, |s| {
                s.entries
                    .iter()
                    .find(|e| e.path == path)
                    .map(|e| (e.untracked(), e.is_dir))
            })
            .flatten();
        match entry {
            Some((true, true)) => return vec![IgnoreKind::Directory],
            Some((true, false)) => {}
            None if path != root && self.git.change_of(path) == Some(Change::Untracked) => {
                return vec![IgnoreKind::Directory];
            }
            _ => return Vec::new(),
        }
        let mut kinds = vec![IgnoreKind::File];
        if path.extension().is_some() {
            kinds.push(IgnoreKind::Extension);
        }
        if path.parent().is_some_and(|dir| dir != root) {
            kinds.push(IgnoreKind::Folder);
        }
        kinds
    }

    /// 把 `path` 按范围 `kind` 写入所属仓库的忽略文件 `file`，完成后重新读取状态。
    ///
    /// 在后台写入，已有相同的一行时不重复写入；完成或失败时提示。忽略整个目录时，目录中有
    /// 已跟踪的文件则不写入并提示原因。
    pub(in crate::app) fn git_ignore(&mut self, path: &Path, file: IgnoreFile, kind: IgnoreKind) {
        let Some((root, _)) = self.repo_of(path) else {
            return;
        };
        // 名字不是 UTF-8 时写不出规则。
        let Some(line) = winc_backend::relative_lossy(path, &root)
            .filter(|p| !p.contains(char::REPLACEMENT_CHARACTER))
            .and_then(|p| ignore_line(Path::new(&p), kind))
        else {
            return;
        };
        let what = match file {
            IgnoreFile::Gitignore => t!("git-op-ignore", pattern = line.as_str()),
            IgnoreFile::Exclude => t!("git-op-exclude", pattern = line.as_str()),
        };
        // 整个目录写入规则前确认其中没有已跟踪的文件：文件树中目录的状态取自其中有更改的文件，
        // 已跟踪且未修改的文件不计入。
        let dir = match kind {
            IgnoreKind::Directory => Some(path.to_path_buf()),
            IgnoreKind::Folder => path.parent().map(Path::to_path_buf),
            IgnoreKind::File | IgnoreKind::Extension => None,
        };
        self.git_operate_in(root, what, move |git, root| {
            if let Some(dir) = dir
                && git.tracks_files_in(root, &dir)?
            {
                return Err(t!("git-ignore-tracked-folder").to_owned());
            }
            winc_editor::git::add_ignore_rule(root, file, &line)
                .map(|()| (String::new(), Then::Nothing))
        });
    }

    /// 打开储藏的输入条，储藏 `paths` 中的文件（连同改名文件原来的路径）；说明可以为空。
    pub(super) fn ask_stash_files(&mut self, root: PathBuf, paths: Vec<PathBuf>) {
        let mut all = Vec::new();
        let wanted: HashSet<&PathBuf> = paths.iter().collect();
        self.status_in(&root, |status| {
            for entry in status.entries.iter().filter(|e| wanted.contains(&e.path)) {
                all.push(entry.path.clone());
                // 新加入暂存区的文件没有原来的路径。
                all.extend(
                    entry
                        .from
                        .clone()
                        .filter(|_| entry.staged != Some(Change::Added)),
                );
            }
        });
        if all.is_empty() {
            return;
        }
        let field = crate::field::TextField::default();
        self.open_prompt(
            crate::app::PromptKind::StashFiles { root, paths: all },
            field,
        );
    }

    /// 储藏 `paths` 中的文件（含未跟踪的文件），其余的更改留在工作区；说明是 `message`。
    pub(in crate::app) fn git_stash_files(
        &mut self,
        root: PathBuf,
        message: &str,
        paths: Vec<PathBuf>,
    ) {
        if self.git_root_at(&root).is_none() {
            return;
        }
        let message = message.trim().to_owned();
        self.git_operate_in(root, t!("git-op-stash").into(), move |git, root| {
            git.stash_paths(root, &message, &paths)
                .map(|summary| (summary, Then::Nothing))
        });
    }
}

/// 返回把仓库内相对路径 `relative` 按范围 `kind` 写入忽略文件的一行；无法表示时为 `None`。
///
/// 文件和目录的路径以 `/` 开头，只匹配这一个位置；目录以 `/` 结尾。路径中在忽略文件里有特殊
/// 含义的字符前加反斜杠，按字面匹配。含换行符的名称无法写成一行，返回 `None`。
fn ignore_line(relative: &Path, kind: IgnoreKind) -> Option<String> {
    let slashed = |path: &Path| -> Option<String> {
        let parts = path
            .components()
            .map(|c| c.as_os_str().to_str().map(escaped));
        Some(parts.collect::<Option<Vec<_>>>()?.join("/"))
    };
    let line = match kind {
        IgnoreKind::File => format!("/{}", slashed(relative)?),
        IgnoreKind::Directory => format!("/{}/", slashed(relative)?),
        IgnoreKind::Extension => format!("*.{}", escaped(relative.extension()?.to_str()?)),
        IgnoreKind::Folder => {
            let dir = relative.parent().filter(|d| !d.as_os_str().is_empty())?;
            format!("/{}/", slashed(dir)?)
        }
    };
    (!line.contains(['\r', '\n'])).then_some(line)
}

/// 返回 `name` 在 `.gitignore` 中按字面匹配的写法：通配符、反斜杠和末尾的空格前加反斜杠。
fn escaped(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let last = name.len().saturating_sub(1);
    for (i, c) in name.char_indices() {
        let special = matches!(c, '\\' | '*' | '?' | '[' | ']') || (c == ' ' && i == last);
        if special {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests;
