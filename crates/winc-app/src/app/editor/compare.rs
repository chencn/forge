//! 当前文档与其他内容比较：与剪贴板、与已保存的版本。
//!
//! 在差异标签中打开：左侧是参照的内容，只读；右侧是当前文档。比较整篇有路径的文档时右侧连着
//! 文档，可以直接编辑，随编辑重新比较（见 [`App::sync_diff_source`]）；比较选中部分或未命名的
//! 文档时右侧是发起比较时的快照，只读。读取和比较在后台进行。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

use ropey::Rope;
use winc_editor::diff_view::{BlameSource, DiffSide, DiffView};
use winc_editor::format::Cancel;
use winc_editor::{Document, Encoding, LARGE_FILE, PreviewKind};
use winc_i18n::t;

use super::*;

use crate::app::git::log::{revision_text, worktree_text};
use crate::app::scroll::set_scroll_line;

/// 比较时放在左侧、作为参照的内容。
#[derive(Debug, Clone, PartialEq, Eq)]
enum Reference {
    /// 剪贴板中的文字。
    Clipboard,
    /// 磁盘上已保存的版本。
    Saved,
    /// 指定分支或标签中的版本（参数为显示名称）。
    Branch(String),
}

/// 参照内容的来源：剪贴板中的文字在界面线程上取出，已保存的版本在后台读取。
enum Left {
    /// 剪贴板中的文字。
    Text(String),
    /// 按编码读取的文件。
    File(PathBuf, Encoding),
}

/// 右侧的内容：发起比较时文档的文字，以及连着文档时的路径和版本号。
struct Right {
    /// 右侧的标题。
    title: String,
    /// 比较的文字。
    text: Rope,
    /// 连着的文档（路径，版本号）；右侧是快照时为 `None`。
    source: Option<(PathBuf, u64)>,
}

/// 后台比较好的结果。
struct Compared {
    reference: Reference,
    /// 比较的是否为选中部分。
    selection: bool,
    /// 文档的名字，用于标签标题和提示。
    name: String,
    /// 比较的结果；无法比较时为原因。
    view: Result<DiffView, String>,
}

/// 与其他内容比较的后台任务的结果通道：发送端交给工作线程，接收端由界面线程轮询。
pub(crate) struct Comparing {
    results: (Sender<Compared>, Receiver<Compared>),
}

impl Default for Comparing {
    fn default() -> Self {
        Comparing { results: channel() }
    }
}

/// 文档 `doc` 是否有可以比较的文字：已读取的文本，不是图片、表格工作簿、差异、日志、阅读或
/// 终端标签。
pub(in crate::app) fn comparable(doc: &Document) -> bool {
    let workbook = doc.table.is_some() && doc.preview_kind() != Some(PreviewKind::Table);
    doc.holds_file_text()
        && doc.picture.is_none()
        && !workbook
        && doc.diff.is_none()
        && doc.log.is_none()
        && doc.reading.is_none()
        && !doc.terminal
}

impl App {
    /// 把当前文档与剪贴板中的文字比较；有选区时比较选中部分（多个光标时取主光标的选区）。
    pub(in crate::app) fn compare_with_clipboard(&mut self) {
        if !self.active_comparable() {
            return;
        }
        let Some(text) = self.clipboard.text().filter(|text| !text.is_empty()) else {
            self.flash(t!("editor-compare-clipboard-empty"));
            return;
        };
        if text.len() as u64 > LARGE_FILE {
            self.flash(t!("editor-compare-clipboard-too-large"));
            return;
        }
        self.compare_active(Reference::Clipboard, Left::Text(text));
    }

    /// 把当前文档与磁盘上已保存的版本比较，右侧是含未保存修改的文档。
    pub(in crate::app) fn compare_with_saved(&mut self) {
        if !self.active_comparable() {
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(path) = doc.path.clone() else {
            let name = doc.name().into_owned();
            self.flash(t!("editor-compare-saved-untitled", name = name));
            return;
        };
        let encoding = doc.encoding;
        self.compare_active(Reference::Saved, Left::File(path, encoding));
    }

    /// 打开分支选择器，将当前标签页对应的文件与选中的分支或标签比较。
    pub(in crate::app) fn git_compare_active_with_branch(&mut self) {
        let Some(path) = self.editor.active().and_then(|d| d.path.clone()) else {
            self.flash(t!("git-no-file-in-tab"));
            return;
        };
        self.open_compare_branch_picker(path);
    }

    /// 将当前标签页对应的文件与上一版本比较：有本地改动时比 `HEAD`，干净时比历史上前一个提交。
    pub(in crate::app) fn git_compare_active_with_previous(&mut self) {
        let Some(path) = self.editor.active().and_then(|d| d.path.clone()) else {
            self.flash(t!("git-no-file-in-tab"));
            return;
        };
        self.git_compare_with_previous(path);
    }

    /// 将仓库中的文件 `path` 与上一版本比较：有本地改动（含未保存修改）时比较 `HEAD`，
    /// 与 `HEAD` 一致时比较该文件历史上前一个提交。
    pub(in crate::app) fn git_compare_with_previous(&mut self, path: PathBuf) {
        let Some((root, path)) = self.repo_of(&path) else {
            self.flash(match self.git.root {
                Some(_) => t!("git-file-outside-repository"),
                None => t!("git-not-a-repository"),
            });
            return;
        };
        let Some((name, right_title, right_buffer, language)) = self.prepare_file_compare(&path)
        else {
            return;
        };
        let sender = self.caches.compares.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_git(UserEvent::Compared, move |tool| {
            let result = tool
                .map_err(|e| crate::app::git::unusable(&e))
                .and_then(|git| {
                    compare_previous(
                        &git,
                        &root,
                        &path,
                        (&name, &right_title),
                        right_buffer,
                        language,
                        indent_heuristic,
                    )
                });
            let (label, view) = match result {
                Ok((label, view)) => (label, Ok(view)),
                Err(e) => (String::new(), Err(e)),
            };
            let _ = sender.send(Compared {
                reference: Reference::Branch(label),
                selection: false,
                name,
                view,
            });
        });
    }

    /// 打开分支选择器，选择要与 `path` 比较的本地分支、远程分支或标签；`path` 是文件时比较该
    /// 文件，是仓库根目录时比较当前分支。
    pub(in crate::app) fn open_compare_branch_picker(&mut self, path: PathBuf) {
        let Some((root, path)) = self.repo_of(&path) else {
            self.flash(match self.git.root {
                Some(_) => t!("git-file-outside-repository"),
                None => t!("git-not-a-repository"),
            });
            return;
        };
        if self.git.root.as_deref() != Some(root.as_path())
            && let Some(index) = self.git.repositories.iter().position(|r| *r == root)
        {
            self.git_switch_repository(index);
        }
        self.overlays.picker.compare_file = Some((root, path));
        self.open_branch_picker(crate::app::GitAnchor::Compare);
    }

    /// 在后台将仓库 `root` 中的文件 `path` 与版本 `rev`（显示名为 `label`）比较。
    ///
    /// 文件已在编辑器中打开时使用缓冲区中的当前内容（含未保存修改），否则从磁盘读取。
    pub(in crate::app) fn compare_file_with_branch(
        &mut self,
        root: PathBuf,
        path: PathBuf,
        rev: String,
        label: String,
    ) {
        let Some((name, right_title, right_buffer, language)) = self.prepare_file_compare(&path)
        else {
            return;
        };
        let sender = self.caches.compares.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_git(UserEvent::Compared, move |tool| {
            let view = tool
                .map_err(|e| crate::app::git::unusable(&e))
                .and_then(|git| {
                    compare_branch(
                        &git,
                        &root,
                        &path,
                        (&rev, &label),
                        (&name, &right_title),
                        right_buffer,
                        language,
                        indent_heuristic,
                    )
                });
            let _ = sender.send(Compared {
                reference: Reference::Branch(label),
                selection: false,
                name,
                view,
            });
        });
    }

    /// 准备单文件版本比较的右侧信息；文件已在编辑器中打开时直接取其缓冲区与语言。
    #[allow(clippy::type_complexity)]
    fn prepare_file_compare(
        &mut self,
        path: &Path,
    ) -> Option<(
        String,
        String,
        Option<(Rope, u64, Encoding)>,
        &'static winc_syntax::Language,
    )> {
        let name = winc_editor::display_name(path).into_owned();
        let right_title = self.relative_path(path).unwrap_or_else(|| name.clone());
        let open = self.editor.documents.iter().find(|d| {
            d.path
                .as_deref()
                .is_some_and(|p| p == path || winc_editor::same_folder(p, path))
                && comparable(d)
        });
        let (right_buffer, language) = match open {
            Some(doc) => match doc.text().rope() {
                Some(rope) => (
                    Some((rope.clone(), doc.revision, doc.encoding)),
                    doc.highlighter.language(),
                ),
                None => {
                    self.flash(t!("editor-large-cannot-compare"));
                    return None;
                }
            },
            None => (None, winc_syntax::detect(&name)),
        };
        Some((name, right_title, right_buffer, language))
    }

    /// 当前标签是否有可以比较的文字；没有时说明原因。
    fn active_comparable(&mut self) -> bool {
        let doc = self.editor.active().filter(|doc| comparable(doc));
        match doc.map(|doc| doc.text().rope().is_some()) {
            Some(true) => true,
            Some(false) => {
                self.flash(t!("editor-large-cannot-compare"));
                false
            }
            None => {
                self.flash(t!("editor-compare-no-text"));
                false
            }
        }
    }

    /// 在后台把当前文档与 `left` 比较，结果由 [`App::poll_compares`] 打开。
    ///
    /// 当前标签须有可以比较的文字（见 [`App::active_comparable`]）。
    fn compare_active(&mut self, reference: Reference, left: Left) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let name = doc.name().into_owned();
        let language = doc.highlighter.language();
        let (from, to) = (doc.selection.from(), doc.selection.to());
        // 与剪贴板比较时有选区就比较选区；与已保存的版本比较总是整篇。
        let selection = reference == Reference::Clipboard && from < to;
        let right = if selection {
            let first = rope.char_to_line(from) + 1;
            let last = rope.char_to_line(to.saturating_sub(1).max(from)) + 1;
            let title = match first == last {
                true => t!(
                    "editor-compare-side-line",
                    name = name.as_str(),
                    line = first
                ),
                false => t!(
                    "editor-compare-side-lines",
                    name = name.as_str(),
                    first = first,
                    last = last
                ),
            };
            Right {
                title,
                text: rope.slice(from..to).into(),
                source: None,
            }
        } else {
            let path = doc.path.clone();
            let title = (path.as_deref().and_then(|p| self.relative_path(p)))
                .unwrap_or_else(|| name.clone());
            Right {
                title,
                text: rope.clone(),
                source: path.map(|path| (path, doc.revision)),
            }
        };
        let sender = self.caches.compares.results.0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_then(UserEvent::Compared, move || {
            let view = compare(left, right, language, &name, indent_heuristic);
            let compared = Compared {
                reference,
                selection,
                name,
                view,
            };
            let _ = sender.send(compared);
        });
    }

    /// 收下后台比较好的结果：内容相同时提示，否则在差异标签中打开并定位到第一处改动。
    pub(in crate::app) fn poll_compares(&mut self) {
        while let Ok(compared) = self.caches.compares.results.1.try_recv() {
            let name = compared.name.as_str();
            let view = match compared.view {
                Ok(view) => view,
                Err(e) => {
                    self.flash(e);
                    continue;
                }
            };
            if view.is_identical() {
                self.flash(match (&compared.reference, compared.selection) {
                    (Reference::Clipboard, true) => {
                        t!("editor-compare-clipboard-identical-selection").to_owned()
                    }
                    (Reference::Clipboard, false) => {
                        t!("editor-compare-clipboard-identical", name = name)
                    }
                    (Reference::Saved, _) => t!("editor-compare-saved-identical", name = name),
                    (Reference::Branch(branch), _) => {
                        t!("git-compare-branch-identical", name = name, branch = branch)
                    }
                });
                continue;
            }
            let title = match &compared.reference {
                Reference::Clipboard => t!("editor-compare-clipboard-title", name = name),
                Reference::Saved => t!("editor-compare-saved-title", name = name),
                Reference::Branch(branch) => {
                    t!("git-compare-branch-title", name = name, branch = branch)
                }
            };
            let index = self.show_compare(&title, view);
            // 比较期间文档又改了：右侧换成文档现在的内容。
            self.sync_diff_source(index);
        }
    }

    /// 在标题为 `title` 的差异标签中打开 `view`（已有同名的标签时替换它），定位到第一处改动，
    /// 返回该标签的序号。
    pub(in crate::app) fn show_compare(&mut self, title: &str, view: DiffView) -> usize {
        let index = self.editor.show_diff(title, view);
        self.set_focus(Focus::Editor);
        self.relayout();
        // 固定在顶部的行按刚排好的版面计算。
        if let Some(top) = self.diff_hunk_scroll(index, 0) {
            set_scroll_line(&mut self.editor.documents[index], top);
        }
        self.clamp_scroll();
        self.request_redraw();
        index
    }
}

/// 读取参照内容并与 `right` 比较；参照内容无法读取时返回原因。在后台线程调用。
fn compare(
    left: Left,
    right: Right,
    language: &'static winc_syntax::Language,
    name: &str,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let (title, text) = match left {
        Left::Text(text) => (t!("editor-compare-side-clipboard"), text),
        Left::File(path, encoding) => {
            let text = winc_editor::saved_text(&path, encoding).map_err(|e| {
                let error = e.to_string();
                t!("editor-compare-saved-failed", name = name, error = error)
            })?;
            (t!("editor-compare-side-saved"), text)
        }
    };
    let old = DiffSide::new(title, &text, None, language);
    let path = right.source.as_ref().map(|(path, _)| path.clone());
    let new = DiffSide::new(right.title, &right.text.to_string(), path, language);
    let mut view = DiffView::new_with(old, new, indent_heuristic);
    view.source = right.source.map(|(_, revision)| revision);
    Ok(view)
}

/// 取比较右侧的文字、缓冲区版本和编码，逐行追溯沿用同一次读取的编码。
fn comparison_text(
    path: &Path,
    name: &str,
    buffer: Option<(Rope, u64, Encoding)>,
) -> Result<(String, Option<u64>, Encoding), String> {
    match buffer {
        Some((rope, revision, encoding)) => Ok((rope.to_string(), Some(revision), encoding)),
        None => worktree_text(path, name).map(|(text, encoding)| (text, None, encoding)),
    }
}

/// 在后台读取文件在指定分支中的内容并与当前内容构造并排差异。
#[allow(clippy::too_many_arguments)]
fn compare_branch(
    git: &winc_editor::git::Git,
    root: &Path,
    path: &Path,
    (rev, label): (&str, &str),
    (name, right_title): (&str, &str),
    right_buffer: Option<(Rope, u64, Encoding)>,
    language: &'static winc_syntax::Language,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let cancel = Cancel::default();
    let old_text = revision_text(git, (root, rev, path), name, &cancel)?
        .ok_or_else(|| t!("git-compare-branch-missing", name = name, branch = label))?;
    let (new_text, revision, encoding) = comparison_text(path, name, right_buffer)?;
    Ok(build_revision_diff(
        root,
        path,
        (rev, label, &old_text),
        (right_title, &new_text, revision, encoding),
        language,
        indent_heuristic,
    ))
}

/// 在后台读取文件上一版本的内容并与当前内容构造并排差异，返回 `(左侧显示名, DiffView)`。
#[allow(clippy::too_many_arguments)]
fn compare_previous(
    git: &winc_editor::git::Git,
    root: &Path,
    path: &Path,
    (name, right_title): (&str, &str),
    right_buffer: Option<(Rope, u64, Encoding)>,
    language: &'static winc_syntax::Language,
    indent_heuristic: bool,
) -> Result<(String, DiffView), String> {
    let cancel = Cancel::default();
    let (new_text, revision, encoding) = comparison_text(path, name, right_buffer)?;
    let head_text = revision_text(git, (root, "HEAD", path), name, &cancel)?
        .ok_or_else(|| t!("git-compare-previous-missing", name = name))?;
    let head_view = build_revision_diff(
        root,
        path,
        ("HEAD", "HEAD", &head_text),
        (right_title, &new_text, revision, encoding),
        language,
        indent_heuristic,
    );
    // 用 `DiffView::is_identical` 判断是否与 `HEAD` 一致，避免 Windows CRLF/LF 差异误判干净文件。
    if !head_view.is_identical() {
        return Ok(("HEAD".to_owned(), head_view));
    }
    let prev = git
        .previous_revision(root, path, &cancel)?
        .ok_or_else(|| t!("git-compare-previous-missing", name = name))?;
    let prev_text = revision_text(git, (root, &prev, path), name, &cancel)?
        .ok_or_else(|| t!("git-compare-previous-missing", name = name))?;
    let short: String = prev.chars().take(7).collect();
    let view = build_revision_diff(
        root,
        path,
        (&prev, &short, &prev_text),
        (right_title, &new_text, revision, encoding),
        language,
        indent_heuristic,
    );
    Ok((short, view))
}

fn build_revision_diff(
    root: &Path,
    path: &Path,
    (rev, label, old_text): (&str, &str, &str),
    (right_title, new_text, revision, encoding): (&str, &str, Option<u64>, Encoding),
    language: &'static winc_syntax::Language,
    indent_heuristic: bool,
) -> DiffView {
    let old_side = DiffSide::new(label.to_owned(), old_text, None, language)
        .with_blame(BlameSource::commit(root, path, rev));
    let right_path = revision.map(|_| path.to_path_buf());
    let new_side = DiffSide::new(right_title.to_owned(), new_text, right_path, language)
        .with_blame(BlameSource::worktree(root, path, encoding));
    let mut view = DiffView::new_with(old_side, new_side, indent_heuristic);
    view.source = revision;
    if revision.is_none() {
        view.snapshot_path = Some(path.to_path_buf());
    }
    view
}
