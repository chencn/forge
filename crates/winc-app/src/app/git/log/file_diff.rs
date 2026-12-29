//! 一个文件的并排差异：两个版本之间，或某个版本与工作区之间；以及读取各版本文字的公共部分。
//!
//! 这些函数运行 `git` 或读取磁盘，都在后台线程调用。

use winc_editor::Encoding;
use winc_editor::git::VersionContent;

use super::*;
use crate::app::git::diffs::{
    checked_text, optional_worktree_text, submodule_line, submodule_side, worktree_bytes,
};
use crate::app::git::image;
use crate::app::git::merge::MergeReview;

/// 日志里一个文件打开成的视图。
pub(in crate::app) enum Prepared {
    /// 两个版本之间的并排差异。
    Diff(Box<DiffView>),
    /// 合并提交里两个父提交都改过的文件：三栏审阅，以及放不下三栏时显示的两栏差异。
    Review(Box<DiffView>, Box<MergeReview>),
}

/// 在后台准备日志里 `source` 打开的第 `file` 个文件。
///
/// 合并提交里合并结果既不同于第一个父提交、也不同于第二个父提交的文件给出三栏审阅；其余文件
/// （以及读不到、二进制、超大的文件）仍是两栏差异。
pub(in crate::app) fn prepare_log_file(
    git: &Git,
    source: &LogDiffSource,
    file: usize,
    indent_heuristic: bool,
) -> Result<Prepared, String> {
    let (old, new) = source.revs(file);
    let file = &source.files[file];
    if source.worktree {
        let from = file.from.as_deref().unwrap_or(&file.path);
        let view = local_diff(
            git,
            &source.root,
            old.unwrap_or_default(),
            from,
            &file.path,
            indent_heuristic,
        )?;
        return Ok(Prepared::Diff(Box::new(view)));
    }
    let view = commit_diff(git, &source.root, old, new, file, indent_heuristic)?;
    let review = view
        .image
        .is_none()
        .then(|| merge_review(git, source, file))
        .flatten();
    Ok(match review {
        Some(review) => Prepared::Review(Box::new(view), Box::new(review)),
        None => Prepared::Diff(Box::new(view)),
    })
}

/// 合并提交里 `file` 的审阅内容：结果是合并提交中的版本，两侧是两个父提交的版本。
///
/// 不是恰有两个父提交的合并，或者结果与某一侧相同时返回 `None`：那样的文件只被一侧改过，两栏
/// 差异已经说明问题。读不到、二进制、超过 [`LARGE_FILE`] 时同样返回 `None`，由两栏差异给出
/// 原因。
fn merge_review(git: &Git, source: &LogDiffSource, file: &CommitFile) -> Option<MergeReview> {
    if !source.merge {
        return None;
    }
    let cancel = Cancel::default();
    let first = source.old.clone()?;
    let second = git
        .resolve_revision(&source.root, &format!("{}^2", source.new), &cancel)
        .ok()?;
    let from = file.from.clone().unwrap_or_else(|| file.path.clone());
    let wanted = [
        (first.as_str(), from.as_path()),
        (source.new.as_str(), file.path.as_path()),
        (second.as_str(), from.as_path()),
    ];
    let contents = git
        .contents_at(&source.root, &wanted, LARGE_FILE, &cancel)
        .ok()?;
    let name = winc_editor::display_name(&file.path);
    let texts: Vec<String> = contents
        .into_iter()
        .map(|content| stored_text(content, &name).ok().flatten())
        .collect::<Option<Vec<String>>>()?;
    let [first_side, result, second_side] = <[String; 3]>::try_from(texts).ok()?;
    if first_side == result || second_side == result {
        return None;
    }
    Some(MergeReview {
        root: source.root.clone(),
        oid: source.new.clone(),
        path: file.path.clone(),
        from,
        parents: [first, second],
        texts: [first_side, second_side],
    })
}

/// 读取文件 `path` 在版本 `rev` 中的文字；该版本中没有这个文件时为 `None`。
///
/// 读取失败、超过 [`LARGE_FILE`] 或是二进制内容时返回说明原因的文字，`name` 为其中的文件名。
/// 运行 `git`，应在后台线程调用。
pub(in crate::app) fn revision_text(
    git: &Git,
    (root, rev, path): (&Path, &str, &Path),
    name: &str,
    cancel: &Cancel,
) -> Result<Option<String>, String> {
    let bytes = git
        .content_at(root, rev, path, cancel)
        .map_err(|e| t!("git-read-file-failed", name = name, error = e))?;
    bytes
        .map(|b| checked_text(&b, name, None).map(|(text, _)| text))
        .transpose()
}

/// 读取工作区中的文件 `path` 的文字；限制同 [`revision_text`]。读取磁盘，应在后台线程调用。
pub(in crate::app) fn worktree_text(
    path: &Path,
    name: &str,
    link: bool,
) -> Result<(String, Encoding), String> {
    let bytes = worktree_bytes(path, link)
        .map_err(|e| t!("git-read-file-failed", name = name, error = e.to_string()))?;
    checked_text(&bytes, name, None)
}

/// 在后台准备一个文件在两个版本之间的差异，见 [`commit_diffs`]。
pub(in crate::app) fn commit_diff(
    git: &Git,
    root: &Path,
    old_rev: Option<&str>,
    new_rev: &str,
    file: &CommitFile,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let mut view = Err(t!("git-run-failed").to_owned());
    let files = std::slice::from_ref(file);
    commit_diffs(
        git,
        root,
        (old_rev, new_rev),
        files,
        indent_heuristic,
        &Cancel::default(),
        |_, v| view = v,
    );
    view
}

/// 在后台准备 `files` 中各文件在两个版本之间的差异，按顺序每准备好一个交给 `each`。
///
/// 左侧为 `old` 中的版本（重命名的文件取旧路径；`None` 表示根提交之前，内容为空），右侧为
/// `new` 中的版本。两侧都取仓库中保存的内容（[`Git::contents_at`]），不套用检出时的转换，同
/// `git show`；全部文件的读取只启动少数几个 `git`。读取失败时每个文件都得到失败的原因；
/// 超过 [`LARGE_FILE`] 或是二进制内容的文件得到说明原因的文字。运行 `git`，应在后台线程调用。
pub(in crate::app) fn commit_diffs(
    git: &Git,
    root: &Path,
    (old, new): (Option<&str>, &str),
    files: &[CommitFile],
    indent_heuristic: bool,
    cancel: &Cancel,
    mut each: impl FnMut(&CommitFile, Result<DiffView, String>),
) {
    // 每次只读一张图片的两个版本；连续的文本文件仍按批读取。
    for group in files.chunk_by(|a, b| !is_image(a) && !is_image(b)) {
        if is_image(&group[0]) {
            let file = &group[0];
            each(file, image_commit_diff(git, root, (old, new), file, cancel));
        } else {
            text_commit_diffs(
                git,
                root,
                (old, new),
                group,
                indent_heuristic,
                cancel,
                &mut each,
            );
        }
    }
}

fn is_image(file: &CommitFile) -> bool {
    winc_preview::image::is_image(&file.path)
        || file
            .from
            .as_deref()
            .is_some_and(winc_preview::image::is_image)
}

fn text_commit_diffs(
    git: &Git,
    root: &Path,
    (old, new): (Option<&str>, &str),
    files: &[CommitFile],
    indent_heuristic: bool,
    cancel: &Cancel,
    mut each: impl FnMut(&CommitFile, Result<DiffView, String>),
) {
    let mut wanted: Vec<(&str, &Path)> = Vec::with_capacity(files.len() * 2);
    for file in files {
        if let Some(old) = old {
            wanted.push((old, file.from.as_deref().unwrap_or(&file.path)));
        }
        wanted.push((new, file.path.as_path()));
    }
    let read = git.contents_at(root, &wanted, LARGE_FILE, cancel);
    let mut contents = match read {
        Ok(contents) => contents.into_iter(),
        Err(e) => {
            for file in files {
                let name = winc_editor::display_name(&file.path);
                each(
                    file,
                    Err(t!("git-read-file-failed", name = &*name, error = &*e)),
                );
            }
            return;
        }
    };
    for file in files {
        let from = file.from.as_deref().unwrap_or(&file.path);
        let name = winc_editor::display_name(&file.path).into_owned();
        let old_text = match old {
            Some(_) => stored_text(contents.next().unwrap_or_default(), &name),
            None => Ok(None),
        };
        let new_text = stored_text(contents.next().unwrap_or_default(), &name);
        let view = old_text.and_then(|old_text| {
            let mut texts = (old_text, new_text?);
            // 两个版本中都没有内容的文件是子模块。
            let submodule = texts == (None, None);
            if submodule {
                let text = |rev, path| submodule_text(git, root, (rev, path), &name, cancel);
                texts = (
                    old.map_or(Ok(None), |old| text(old, from))?,
                    text(new, &file.path)?,
                );
            }
            Ok(revisions_view(
                root,
                (old, new),
                (from, file),
                texts,
                submodule,
                indent_heuristic,
            ))
        });
        each(file, view);
    }
}

/// 子模块 `path` 在版本 `rev` 中显示的文字，写明它的提交号，该版本中没有这个子模块时为 `None`。
/// 读取失败时返回说明原因的文字，`name` 为其中的文件名。
fn submodule_text(
    git: &Git,
    root: &Path,
    (rev, path): (&str, &Path),
    name: &str,
    cancel: &Cancel,
) -> Result<Option<String>, String> {
    let oid = git
        .submodule_at(root, rev, path, cancel)
        .map_err(|e| t!("git-read-file-failed", name = name, error = e))?;
    Ok(oid.as_deref().map(submodule_line))
}

/// 把批量读到的一个版本解码为文字：没有该文件时为 `None`；超过 [`LARGE_FILE`] 或是二进制
/// 内容时返回说明原因的文字。
fn stored_text(content: VersionContent, name: &str) -> Result<Option<String>, String> {
    match content {
        VersionContent::Absent => Ok(None),
        VersionContent::TooLarge(_) => Err(t!("git-diff-too-large", name = name)),
        VersionContent::Bytes(bytes) => {
            checked_text(&bytes, name, None).map(|(text, _)| Some(text))
        }
    }
}

/// 两个版本之间的差异：左侧为 `old` 中的 `from`（`None` 表示根提交之前），右侧为 `new` 中的
/// 文件 `file.path`；`texts` 是两侧的文字，该版本中没有这个文件时为 `None`。
///
/// `submodule` 为真时两侧是子模块的提交号，不按名称选择语言，也不提供逐行追溯。
fn revisions_view(
    root: &Path,
    (old, new): (Option<&str>, &str),
    (from, file): (&Path, &CommitFile),
    (old_text, new_text): (Option<String>, Option<String>),
    submodule: bool,
    indent_heuristic: bool,
) -> DiffView {
    let name = winc_editor::display_name(&file.path);
    let language = winc_syntax::detect(if submodule { "" } else { &name });
    let mut old_side = DiffSide::new(
        revision_title(old, old_text.is_some()),
        old_text.as_deref().unwrap_or(""),
        None,
        language,
    )
    .with_missing(old.is_some() && old_text.is_none());
    let mut new_side = DiffSide::new(
        revision_title(Some(new), new_text.is_some()),
        new_text.as_deref().unwrap_or(""),
        None,
        language,
    )
    .with_missing(new_text.is_none());
    if !submodule {
        if let Some(rev) = old {
            old_side = old_side.with_blame(BlameSource::commit(root, from, rev));
        }
        new_side = new_side.with_blame(BlameSource::commit(root, &file.path, new));
    }
    let mut view = DiffView::new_with(old_side, new_side, indent_heuristic);
    view.snapshot_path = Some(file.path.clone());
    view
}

/// 文件 `path` 在版本 `rev` 里（重命名时为 `from`）与工作区里的并排差异：左边是该版本，右边是
/// 磁盘上的内容（文件存在时可直接编辑）。子模块的两侧是版本中记录的和工作区检出的提交号。
pub(super) fn local_diff(
    git: &Git,
    root: &Path,
    rev: &str,
    from: &Path,
    path: &Path,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let metadata = winc_backend::fs::symlink_metadata(path);
    let link = metadata.as_ref().is_ok_and(|m| m.is_symlink());
    if !link && (winc_preview::image::is_image(path) || winc_preview::image::is_image(from)) {
        return Ok(image_local_diff(git, root, rev, from, path));
    }
    let name = winc_editor::display_name(path).into_owned();
    let old = revision_text(git, (root, rev, from), &name, &Cancel::default());
    if !matches!(old, Ok(Some(_)))
        && (old.is_err() || metadata.is_ok_and(|m| m.is_dir()))
        && let Some(view) = local_submodule_diff(git, root, (rev, from), path, &name)?
    {
        return Ok(view);
    }
    let old = old?;
    let (new, encoding) = optional_worktree_text(path, &name, link)?.unzip();
    let language = winc_syntax::detect(&name);
    let old_title = revision_title(Some(rev), old.is_some());
    let (new_title, editable) = match &new {
        Some(_) => (
            t!("git-diff-side-worktree"),
            (!link).then(|| path.to_path_buf()),
        ),
        None => (t!("git-diff-side-worktree-deleted"), None),
    };
    let mut right = DiffSide::new(new_title, new.as_deref().unwrap_or(""), editable, language)
        .with_missing(new.is_none());
    if !link && let Some(encoding) = encoding {
        right = right.with_blame(BlameSource::worktree(root, path, encoding));
    }
    let mut view = DiffView::new_with(
        DiffSide::new(old_title, old.as_deref().unwrap_or(""), None, language)
            .with_missing(old.is_none())
            .with_blame(BlameSource::commit(root, from, rev)),
        right,
        indent_heuristic,
    );
    view.snapshot_path = Some(path.to_path_buf());
    Ok(view)
}

/// 子模块在版本 `rev` 中（路径为 `from`）记录的提交号与工作区检出的提交号的差异，两侧都只读。
/// `path` 在两处都不是子模块时为 `None`。
fn local_submodule_diff(
    git: &Git,
    root: &Path,
    (rev, from): (&str, &Path),
    path: &Path,
    name: &str,
) -> Result<Option<DiffView>, String> {
    let cancel = Cancel::default();
    let old = submodule_text(git, root, (rev, from), name, &cancel)?;
    let new = git
        .submodule_commits(root, path, &cancel)
        .map_err(|e| t!("git-read-file-failed", name = name, error = e))?
        .worktree
        .as_deref()
        .map(submodule_line);
    if old.is_none() && new.is_none() {
        return Ok(None);
    }
    let new_title = match new {
        Some(_) => t!("git-diff-side-worktree"),
        None => t!("git-diff-side-worktree-missing"),
    };
    let old_title = revision_title(Some(rev), old.is_some());
    let mut view = DiffView::new(
        submodule_side(old_title, old.as_deref()),
        submodule_side(new_title, new.as_deref()),
    );
    view.snapshot_path = Some(path.to_path_buf());
    Ok(Some(view))
}

/// 返回版本一侧的标题，区分根提交之前与版本里没有这个文件。
fn revision_title(rev: Option<&str>, present: bool) -> String {
    match (rev, present) {
        (Some(rev), true) => short(rev).to_owned(),
        (Some(rev), false) => t!("git-diff-side-commit-missing", commit = short(rev)),
        (None, _) => t!("git-diff-side-before-root").to_owned(),
    }
}

/// 读取一个文件在两个提交中的原始内容，保留重命名前的路径。
fn image_commit_diff(
    git: &Git,
    root: &Path,
    (old, new): (Option<&str>, &str),
    file: &CommitFile,
    cancel: &Cancel,
) -> Result<DiffView, String> {
    let path = &file.path;
    let mut wanted = Vec::with_capacity(2);
    if let Some(old) = old {
        wanted.push((old, file.from.as_deref().unwrap_or(path)));
    }
    wanted.push((new, path.as_path()));
    let name = winc_editor::display_name(path);
    let mut versions = git
        .contents_at(root, &wanted, image::IMAGE_LIMIT, cancel)
        .map_err(|error| t!("git-read-file-failed", name = &*name, error = error))?
        .into_iter();
    let before = old.and_then(|_| versions.next()).unwrap_or_default();
    let after = versions.next().unwrap_or_default();
    let mut view = image::diff(
        path,
        [Ok(before), Ok(after)],
        |[old_present, new_present]| {
            [
                revision_title(old, old_present),
                revision_title(Some(new), new_present),
            ]
        },
    );
    view.snapshot_path = Some(path.clone());
    Ok(view)
}

/// 用检出时的内容与磁盘上的图片比较。
fn image_local_diff(git: &Git, root: &Path, rev: &str, from: &Path, path: &Path) -> DiffView {
    let old = git
        .content_at(root, rev, from, &Cancel::default())
        .map(image::from_bytes);
    let new = image::worktree(path);
    let mut view = image::diff(path, [old, new], |[old_present, new_present]| {
        [
            revision_title(Some(rev), old_present),
            if new_present {
                t!("git-diff-side-worktree")
            } else {
                t!("git-diff-side-worktree-deleted")
            }
            .to_owned(),
        ]
    });
    view.snapshot_path = Some(path.to_path_buf());
    view
}
