//! Git 差异标签：比较哪两份内容（[`DiffKind`]）、在后台准备差异、打开与预览、状态刷新后重新
//! 比较，以及收下后台准备好的结果。

use winc_editor::FolderLinks;
use winc_editor::git::Entry;

use super::*;

/// 把文件内容 `bytes` 解码为文字；超过 [`LARGE_FILE`] 或是二进制内容时返回说明原因的文字。
pub(super) fn checked_text(
    bytes: &[u8],
    name: &str,
    known: Option<Encoding>,
) -> Result<(String, Encoding), String> {
    if bytes.len() as u64 > LARGE_FILE {
        return Err(t!("git-diff-too-large", name = name));
    }
    if looks_binary(bytes) {
        return Err(t!("git-diff-binary", name = name));
    }
    Ok(match known {
        Some(encoding) => (decode_known(bytes, encoding), encoding),
        None => decode_unknown(bytes),
    })
}

/// 去掉 `text` 开头的 BOM，返回原来是否有 BOM。
pub(super) fn strip_bom(text: &mut String) -> bool {
    let bom = text.starts_with('\u{feff}');
    if bom {
        text.remove(0);
    }
    bom
}

/// Git 记录符号链接的目标路径，比较时不读取所指文件的内容。
pub(super) fn worktree_bytes(path: &Path, link: bool) -> std::io::Result<Vec<u8>> {
    if link {
        winc_backend::fs::read_link(path).map(|target| target.into_os_string().into_encoded_bytes())
    } else {
        winc_backend::fs::read(path)
    }
}

/// 读取工作区中的文件 `path` 的文字；文件不存在时为 `None`。
pub(super) fn optional_worktree_text(
    path: &Path,
    name: &str,
    link: bool,
) -> Result<Option<(String, Encoding)>, String> {
    match worktree_bytes(path, link) {
        Ok(bytes) => checked_text(&bytes, name, None).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(t!(
            "git-read-file-failed",
            name = name,
            error = e.to_string()
        )),
    }
}

/// 提交视图打开的差异比较哪两份内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) enum DiffKind {
    /// 上次提交 ↔ 工作区：勾选式，以及暂存区视图中未跟踪、有冲突的文件。
    #[default]
    Whole,
    /// 暂存区 ↔ 工作区：暂存区视图「更改」一组中的文件。
    Unstaged,
    /// 上次提交 ↔ 暂存区：暂存区视图「暂存的更改」一组中的文件，右侧只读。
    Staged,
}

/// 差异的打开方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Target {
    /// 新建差异标签（或替换同名的差异标签）并切换到该标签。
    Open,
    /// 提交视图的预览标签，参数为请求序号。只采用最新的请求，快速切换选择时，
    /// 先发出而后送达的结果被丢弃。
    Preview(u64),
    /// 原地更新已打开的差异标签，不切换标签，不改变滚动位置。
    Refresh(DocumentId),
}

/// 后台准备好的差异。
pub(super) struct Prepared {
    /// 进行比较的仓库；之后更换了目录时丢弃结果。
    root: PathBuf,
    /// 比较的文件。
    path: PathBuf,
    /// 比较时 `HEAD` 的提交号，左侧内容取自该提交。
    oid: Option<String>,
    /// 比较的两份内容。
    kind: DiffKind,
    target: Target,
    /// 比较的是子模块（gitlink）；刷新时状态条目可能已经消失，仍按子模块读取。
    submodule: bool,
    /// 比较结果；无法比较时为原因（二进制、过大、无法读取）。
    view: Result<DiffView, String>,
}

/// 发起比较时编辑器中该文件的快照。
pub(super) struct Snapshot {
    /// 发起比较时的文本。
    text: Rope,
    /// 发起比较时的文档版本号，记进差异视图（`DiffView::source`）。
    pub(super) revision: u64,
    /// 文档的编码，左侧内容按该编码解码。
    encoding: Encoding,
    /// 发起比较时文档是否有未保存的修改。
    dirty: bool,
    /// 文档的语言，左右两侧都按该语言着色。
    language: &'static winc_syntax::Language,
}

use super::combined::{FileStamp, file_stamp};

type EntryStatus = (Option<Change>, Option<Change>);
type DiffFingerprint = (Option<String>, Option<EntryStatus>, Option<FileStamp>);

/// 已打开的 Git 差异标签。
pub(super) struct DiffTab {
    /// 比较的文件。
    pub(super) path: PathBuf,
    /// 左侧内容对应的 `HEAD` 提交号；`HEAD` 变化时才重新读取左侧内容。
    oid: Option<String>,
    /// 比较的两份内容。
    pub(super) kind: DiffKind,
    /// 比较的是子模块；刷新时状态条目可能已经消失，仍按子模块读取。
    pub(super) submodule: bool,
    /// 打开或上次刷新时该文件在 `git status` 中的状态；用于跳过无关刷新。
    entry: Option<EntryStatus>,
    /// 本地磁盘文件的轻量指纹（未在编辑器打开时用于检测磁盘变化）。
    disk_stamp: Option<FileStamp>,
    /// 本地仓库 `.git/index` 的轻量指纹（暂存/未暂存差异用于检测暂存区变化）。
    index_stamp: Option<FileStamp>,
}

impl DiffTab {
    /// 文件 `path` 的差异标签：左侧取自提交 `oid`，比较 `kind`。
    pub(super) fn new(
        path: PathBuf,
        oid: Option<String>,
        kind: DiffKind,
        submodule: bool,
    ) -> DiffTab {
        let disk_stamp = file_stamp(&path);
        DiffTab {
            path,
            oid,
            kind,
            submodule,
            entry: None,
            disk_stamp,
            index_stamp: None,
        }
    }
}

/// 在后台准备一个文件的差异 `kind`：左侧是 `HEAD`（「更改」时是暂存区）中的版本，右侧是编辑器
/// 中的快照，未打开时读取磁盘（「暂存的更改」时是暂存区中的版本，只读）。
///
/// 右侧可编辑时记下的文件路径按 `links` 换成文档路径的写法（见 [`FolderLinks::document_path`]）。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    git: &Git,
    root: &Path,
    (path, entry): (&Path, Option<&Entry>),
    submodule: bool,
    snapshot: Option<Snapshot>,
    oid: Option<&str>,
    kind: DiffKind,
    links: &FolderLinks,
    indent_heuristic: bool,
) -> Result<DiffView, String> {
    let name = winc_editor::display_name(path).into_owned();
    if submodule {
        return prepare_submodule(git, root, path, oid, kind);
    }
    let metadata = winc_backend::fs::symlink_metadata(path);
    if entry.is_some_and(|entry| entry.is_dir) || metadata.as_ref().is_ok_and(|m| m.is_dir()) {
        return Err(t!("git-diff-directory", name = name));
    }
    // 改名的文件左侧取改名前的路径。
    let from = entry.and_then(|entry| {
        if kind == DiffKind::Unstaged {
            entry.unstaged_from()
        } else {
            entry.from.as_ref()
        }
    });
    let old_path = from.map_or(path, PathBuf::as_path);
    let link = kind != DiffKind::Staged && metadata.is_ok_and(|m| m.is_symlink());
    if !link && (winc_preview::image::is_image(path) || winc_preview::image::is_image(old_path)) {
        return Ok(prepare_image(git, root, (path, old_path), oid, kind));
    }
    let staged = |target: &Path| {
        git.index_content(root, target, &Cancel::default())
            .map_err(|e| t!("git-diff-index-unreadable", name = name.as_str(), error = e))
    };
    let left = match kind {
        DiffKind::Unstaged => staged(old_path)?,
        DiffKind::Whole | DiffKind::Staged => git
            .head_content(root, old_path, &Cancel::default())
            .map_err(|e| t!("git-diff-head-unreadable", name = name.as_str(), error = e))?,
    };

    // 右侧：文件已在编辑器中打开时使用编辑器中的内容（含未保存的修改），否则读取磁盘；「暂存的
    // 更改」取暂存区中的版本。左侧按右侧的编码解码；右侧不存在（文件已删除）时左侧自行识别编码。
    let snapshot = snapshot.filter(|_| !link);
    let revision = snapshot.as_ref().map(|s| s.revision);
    let (new, encoding, title, language) = match (kind, snapshot) {
        (DiffKind::Staged, snapshot) => {
            let bytes = staged(path)?;
            let language = snapshot
                .as_ref()
                .map_or_else(|| winc_syntax::detect(&name), |s| s.language);
            let known = snapshot.map(|s| s.encoding);
            let decoded = bytes.map(|b| checked_text(&b, &name, known)).transpose()?;
            let title = index_title(decoded.is_some());
            let (text, encoding) = decoded.unzip();
            (text, encoding.or(known), title, language)
        }
        (_, Some(s)) => (
            Some(s.text.to_string()),
            Some(s.encoding),
            worktree_title(s.dirty),
            s.language,
        ),
        (_, None) => {
            let (text, encoding) = optional_worktree_text(path, &name, link)?.unzip();
            let title = if text.is_some() {
                worktree_title(false)
            } else {
                t!("git-diff-side-worktree-deleted")
            };
            (text, encoding, title, winc_syntax::detect(&name))
        }
    };
    let old = left
        .map(|bytes| checked_text(&bytes, &name, encoding).map(|(text, _)| text))
        .transpose()?;
    let old_title = left_title(kind, oid, old.is_some());
    // 右侧是工作区且文件存在时才可编辑。路径换成文档路径的写法，以便与已打开的标签匹配。
    let worktree = kind != DiffKind::Staged && !link;
    let editable = (worktree && new.is_some()).then(|| links.document_path(path));
    // 暂存区中的内容没有对应的提交，这一侧不提供逐行追溯。
    let mut left = DiffSide::new(old_title, old.as_deref().unwrap_or(""), None, language)
        .with_missing(old.is_none());
    if kind != DiffKind::Unstaged {
        left = left.with_blame(BlameSource::commit(root, old_path, oid.unwrap_or("HEAD")));
    }
    let mut right = DiffSide::new(title, new.as_deref().unwrap_or(""), editable, language)
        .with_missing(new.is_none());
    if worktree && let Some(encoding) = encoding {
        right = right.with_blame(BlameSource::worktree(root, path, encoding));
    }
    let mut view = DiffView::new_with(left, right, indent_heuristic);
    view.source = revision.filter(|_| worktree);
    view.repo_path = Some(path.to_path_buf());
    Ok(view)
}

fn index_title(present: bool) -> &'static str {
    if present {
        t!("git-diff-side-index")
    } else {
        t!("git-diff-side-index-missing")
    }
}

fn left_title(kind: DiffKind, oid: Option<&str>, present: bool) -> String {
    match (kind, present, oid) {
        (DiffKind::Unstaged, _, _) => index_title(present).to_owned(),
        (_, false, _) => t!("git-diff-side-head-missing").to_owned(),
        (_, true, Some(oid)) => format!("HEAD · {}", super::log::short(oid)),
        (_, true, None) => "HEAD".to_owned(),
    }
}

/// 子模块在差异视图中显示的一行提交号文字。
pub(super) fn submodule_line(oid: &str) -> String {
    format!("Subproject commit {oid}\n")
}

/// 子模块差异的一侧：固定为纯文本只读，没有子模块时标为缺失。
pub(super) fn submodule_side(title: impl Into<String>, text: Option<&str>) -> DiffSide {
    DiffSide::new(title, text.unwrap_or(""), None, winc_syntax::detect(""))
        .with_missing(text.is_none())
}

/// 子模块差异：比较父仓库中两侧的 gitlink 提交号，各显示一行 `Subproject commit <提交号>`。
///
/// 两侧都不是磁盘文件，右侧只读，不读取快照、逐行追溯或图片。
fn prepare_submodule(
    git: &Git,
    root: &Path,
    path: &Path,
    oid: Option<&str>,
    kind: DiffKind,
) -> Result<DiffView, String> {
    let name = winc_editor::display_name(path).into_owned();
    let commits = git
        .submodule_commits(root, path, &Cancel::default())
        .map_err(|e| t!("git-read-file-failed", name = name.as_str(), error = e))?;
    let (old, new) = match kind {
        DiffKind::Whole => (commits.head, commits.worktree),
        DiffKind::Unstaged => (commits.index, commits.worktree),
        DiffKind::Staged => (commits.head, commits.index),
    };
    let (old, new) = (
        old.as_deref().map(submodule_line),
        new.as_deref().map(submodule_line),
    );
    let left_title = left_title(kind, oid, old.is_some());
    let right_title = match (kind, new.is_some()) {
        (DiffKind::Staged, present) => index_title(present).to_owned(),
        (_, true) => worktree_title(false).to_owned(),
        (_, false) => t!("git-diff-side-worktree-missing").to_owned(),
    };
    // 两侧内容固定为 `Subproject commit <oid>` 纯文本，不按子模块目录名猜测语法高亮。
    let left = submodule_side(left_title, old.as_deref());
    let right = submodule_side(right_title, new.as_deref());
    let mut view = DiffView::new(left, right);
    view.repo_path = Some(path.to_path_buf());
    Ok(view)
}

/// 图片使用与文本差异相同的版本来源；重命名时左侧沿用该版本中的路径。
fn prepare_image(
    git: &Git,
    root: &Path,
    (path, old_path): (&Path, &Path),
    oid: Option<&str>,
    kind: DiffKind,
) -> DiffView {
    let cancel = Cancel::default();
    let old = match kind {
        DiffKind::Unstaged => git.index_content(root, old_path, &cancel),
        _ => git.content_at(root, oid.unwrap_or("HEAD"), old_path, &cancel),
    }
    .map(image::from_bytes);
    let new = match kind {
        DiffKind::Staged => git
            .index_content(root, path, &cancel)
            .map(image::from_bytes),
        _ => image::worktree(path),
    };
    let mut view = image::diff(path, [old, new], |[old_present, new_present]| {
        let right = match (kind, new_present) {
            (DiffKind::Staged, _) => index_title(new_present),
            (_, true) => worktree_title(false),
            (_, false) => t!("git-diff-side-worktree-deleted"),
        };
        [left_title(kind, oid, old_present), right.to_owned()]
    });
    view.repo_path = Some(path.to_path_buf());
    view
}

/// 返回差异标签的标题：分开显示的两种差异按所在的组注明，与侧栏的组名相同。
pub(super) fn diff_title(path: &Path, kind: DiffKind) -> String {
    let name = winc_editor::display_name(path);
    match kind {
        DiffKind::Whole => t!("git-diff-title", name = name),
        DiffKind::Unstaged => t!("git-diff-title-changes", name = name),
        DiffKind::Staged => t!("git-diff-title-staged", name = name),
    }
}

/// 单击冲突文件后等待双击确认的差异请求及其预览标签。
pub(super) struct ConflictPreview {
    path: PathBuf,
    seq: u64,
    tab: Option<DocumentId>,
}

impl App {
    /// 记录冲突文件单击发起的比较，双击时可以撤销这一次预览。
    pub(super) fn remember_conflict_preview(&mut self, path: PathBuf) {
        self.git.conflict_preview = Some(ConflictPreview {
            path,
            seq: self.git.preview_seq + 1,
            tab: None,
        });
    }

    /// 取消尚未完成的比较，或关闭这次单击占用的预览标签。
    pub(super) fn cancel_conflict_preview(&mut self, path: &Path) {
        let Some(preview) = self.git.conflict_preview.take() else {
            return;
        };
        if preview.path != path || preview.seq != self.git.preview_seq {
            return;
        }
        self.git.preview_seq += 1;
        if let Some(id) = preview.tab
            && self.git.commit.preview == Some(id)
            && self
                .git
                .diff_tabs
                .get(&id)
                .is_some_and(|tab| tab.path == path)
            && let Some(index) = self.editor.documents.iter().position(|doc| doc.id == id)
        {
            self.close_tab(index);
            self.git.commit.preview = None;
        }
    }

    /// 以工作区路径找到持有文件正文的文档，跳过同路径的差异等视图。
    pub(super) fn worktree_document(&self, path: &Path) -> Option<&winc_editor::Document> {
        // 换成文档路径要访问磁盘：没有同名的文档时不换。
        if !(self.editor.documents.iter())
            .filter_map(|d| d.path.as_deref())
            .any(|at| may_share_name(path, at))
        {
            return None;
        }
        let canonical = self.editor.document_path(path);
        self.editor
            .documents
            .iter()
            .find(|d| d.path.as_deref() == Some(canonical.as_path()) && d.holds_file_text())
    }

    /// 编辑器中打开着的 `path` 的快照，比较时右侧用它（含未保存的修改）；没有打开时为
    /// `Ok(None)`，读磁盘。
    ///
    /// 打开的是大文件时为 `Err`：不比较，整体读入字符串会超出内存预算。
    pub(super) fn editor_snapshot(&self, path: &Path) -> Result<Option<Snapshot>, ()> {
        let doc = self.worktree_document(path);
        if doc.is_some_and(|d| d.is_large()) {
            return Err(());
        }
        Ok(doc.and_then(|d| {
            Some(Snapshot {
                text: d.text().rope()?.clone(),
                revision: d.revision,
                encoding: d.encoding,
                dirty: d.is_dirty(),
                language: d.highlighter.language(),
            })
        }))
    }

    /// 读取状态中该文件的条目，供后台比较时选择正确的版本、判断子模块差异。
    pub(super) fn status_entry(&self, root: &Path, path: &Path) -> Option<Entry> {
        self.status_in(root, |status| {
            status
                .entries
                .iter()
                .find(|entry| entry.path == path)
                .cloned()
        })
        .flatten()
    }

    /// 当前标签是 Git 差异时比较的两份内容，「未提交的更改」标签中换进来的一段取这一段的，其他
    /// 标签为 [`DiffKind::Whole`]。
    pub(crate) fn active_diff_kind(&self) -> DiffKind {
        if let Some(section) = (self.combined_tab()).and_then(|t| t.sections.get(t.inside?)) {
            return section.kind;
        }
        let tab = (self.editor.active()).and_then(|d| self.git.diff_tabs.get(&d.id));
        tab.map_or(DiffKind::Whole, |tab| tab.kind)
    }

    /// 打开当前文件的改动（命令「Git：显示当前文件的改动」）。
    pub(in crate::app) fn git_show_changes(&mut self) {
        let Some(path) = self.editor.active().and_then(|d| d.path.clone()) else {
            self.flash(t!("git-no-file-in-tab"));
            return;
        };
        self.fetch_changes(&path, Target::Open);
    }

    /// 在提交视图的预览标签中打开 `path` 的改动；依次查看多个文件时只占用一个标签。开着「合并
    /// 差异视图」时改为滚到「未提交的更改」标签中这个文件那一段。
    ///
    /// 暂存区视图中按选中的一行所在的组，分别显示暂存的更改和未暂存的更改（见 [`DiffKind`]）。
    pub(in crate::app) fn git_preview_changes(&mut self, path: &Path) {
        let kind = self.commit_diff_kind(path);
        // 合并差异视图（`git.combinedDiff`）：滚到这个文件那一段，焦点留在列表里。
        if self.config.git_combined_diff == Some(true) {
            let focus = self.focus;
            self.open_combined(Some((path.to_path_buf(), kind)));
            self.set_focus(focus);
            return;
        }
        self.git.preview_seq += 1;
        self.fetch_diff(path, Target::Preview(self.git.preview_seq), kind);
    }

    /// 提交视图选中的 `path` 是未跟踪的文件时，在预览标签中打开文件本身，焦点留在列表里。返回
    /// 是否已打开。
    ///
    /// 目录、已不存在的文件和上次提交中有旧版本的文件不在这里打开，由调用方打开差异。
    pub(super) fn preview_untracked(&mut self, path: &Path) -> bool {
        // 仅取消了跟踪的文件有两项，已暂存的删除在前。
        let untracked = self
            .commit_selection_root()
            .and_then(|root| {
                self.status_in(root, |status| {
                    let entry = status.entries.iter().find(|e| e.path == path);
                    entry.is_some_and(|e| e.untracked() && !e.is_dir)
                })
            })
            .unwrap_or(false);
        if !untracked || !self.may_be_file(path) {
            return false;
        }
        // 尚未完成的比较作废，其结果不再换下这个文件。
        self.git.preview_seq += 1;
        let focus = self.focus;
        self.preview_path(path);
        self.set_focus(focus);
        true
    }

    /// 状态刷新后重新比较已过时的 Git 差异标签，并原地更新内容。
    ///
    /// `HEAD` 变化（提交、切换分支）时重新读取左侧。右侧为磁盘内容（文件未在编辑器中打开）时，
    /// 文件可能已变化，同样重新比较；其余标签的右侧由 [`App::sync_diff_source`] 随编辑器中的
    /// 文档更新，无需再运行 `git`。有一侧是暂存区的差异总是重新比较：暂存区可能在别处改变。
    pub(super) fn refresh_git_diffs(&mut self) {
        self.refresh_diff_tabs(false);
    }

    /// 其他仓库的状态读到了新的一版：按 [`App::refresh_git_diffs`] 的规则重新比较这些仓库中文件
    /// 的差异标签；没有变化时不做处理。
    pub(super) fn refresh_other_diffs(&mut self) {
        let version = self.git.summaries_version();
        if version != self.git.diffs_seen {
            self.git.diffs_seen = version;
            self.refresh_diff_tabs(true);
            self.refresh_git_blame();
        }
    }

    /// 读取文件 `path` 在仓库 `root` 当前状态中的 `(HEAD OID, 条目状态, .git/index 指纹)`。
    fn diff_status_fingerprint(&self, root: &Path, path: &Path) -> DiffFingerprint {
        self.status_in(root, |s| {
            let entry = s
                .entries
                .iter()
                .find(|e| e.path == path)
                .map(|e| (e.staged, e.unstaged));
            let index_stamp = s
                .git_dir
                .as_deref()
                .and_then(|dir| file_stamp(&dir.join("index")));
            (s.oid.clone(), entry, index_stamp)
        })
        .unwrap_or((None, None, None))
    }

    /// 重新比较已过时的差异标签：`others` 为真时只看其他仓库中的文件，否则只看当前仓库中的文件。
    fn refresh_diff_tabs(&mut self, others: bool) {
        let editor = &self.editor;
        self.git
            .diff_tabs
            .retain(|id, _| editor.document(*id).is_some_and(|d| d.diff.is_some()));
        // 各标签按文件所在仓库的提交号、文件状态与本地文件/索引指纹判断是否真正过期，
        // 避免其他工作树或无关文件的状态刷新导致已打开的差异标签反复 `git show` 与重算。
        let current = self.git.root.clone();
        type TabMeta = (
            DocumentId,
            Option<PathBuf>,
            Option<String>,
            Option<EntryStatus>,
            Option<FileStamp>,
        );
        let heads: Vec<TabMeta> = (self.git.diff_tabs.iter())
            .map(|(id, tab)| {
                let root = self.repo_of(&tab.path).map(|(root, _)| root);
                let (oid, entry, index_stamp) = root.as_deref().map_or((None, None, None), |r| {
                    self.diff_status_fingerprint(r, &tab.path)
                });
                (*id, root, oid, entry, index_stamp)
            })
            .collect();
        let head_of = |id: &DocumentId| heads.iter().find(|(i, ..)| i == id);
        let editor = &self.editor;
        let follows_editor = |id: DocumentId| {
            editor
                .document(id)
                .and_then(|d| d.diff.as_deref())
                .and_then(|v| v.new.path.as_deref())
                .is_some_and(|path| {
                    editor
                        .documents
                        .iter()
                        .any(|d| d.path.as_deref() == Some(path))
                })
        };
        let stale: Vec<(DocumentId, PathBuf, DiffKind)> = self
            .git
            .diff_tabs
            .iter()
            .filter(|(id, tab)| {
                let Some((_, root, oid, entry, index_stamp)) = head_of(id) else {
                    return false;
                };
                if root.is_none() || (*root != current) != others {
                    return false;
                }
                if tab.oid != *oid || tab.entry != *entry {
                    return true;
                }
                if winc_backend::is_remote(&tab.path) {
                    return tab.kind != DiffKind::Whole || !follows_editor(**id);
                }
                let index_changed = tab.kind != DiffKind::Whole && tab.index_stamp != *index_stamp;
                let disk_changed = tab.kind != DiffKind::Staged
                    && !follows_editor(**id)
                    && tab.disk_stamp != file_stamp(&tab.path);
                index_changed || disk_changed
            })
            .map(|(id, tab)| (*id, tab.path.clone(), tab.kind))
            .collect();
        for (id, path, kind) in stale {
            self.fetch_diff(&path, Target::Refresh(id), kind);
        }
    }

    /// 重新比较 Git 差异标签 `id` 并原地更新。`id` 不是 Git 差异标签，或者文件不在已知的仓库中时
    /// 返回 `false`。
    pub(in crate::app) fn refetch_diff_tab(&mut self, id: DocumentId) -> bool {
        let tab = self.git.diff_tabs.get(&id);
        let Some(tab) = tab.filter(|tab| self.repo_of(&tab.path).is_some()) else {
            return false;
        };
        let (path, kind) = (tab.path.clone(), tab.kind);
        self.fetch_diff(&path, Target::Refresh(id), kind);
        true
    }

    /// 在后台读取 `path` 的 Git 改动（上次提交 ↔ 工作区），完成后按 `target` 交给界面线程。
    pub(in crate::app) fn fetch_changes(&mut self, path: &Path, target: Target) {
        self.fetch_diff(path, target, DiffKind::Whole);
    }

    /// 在后台准备 `path` 的差异 `kind`，完成后按 `target` 交给界面线程。
    ///
    /// 文件在所在的已知仓库中比较（见 [`App::repo_of`]），可以不是当前仓库。
    pub(in crate::app) fn fetch_diff(&mut self, path: &Path, target: Target, kind: DiffKind) {
        let Some((root, path)) = self.repo_of(path) else {
            self.flash(match self.git.root {
                Some(_) => t!("git-file-outside-repository"),
                None => t!("git-not-a-repository"),
            });
            return;
        };

        let Ok(snapshot) = self.editor_snapshot(&path) else {
            if !matches!(target, Target::Refresh(_)) {
                let name = winc_editor::display_name(&path).into_owned();
                self.flash(t!("git-diff-too-large", name = name));
            }
            return;
        };

        let entry = self.status_entry(&root, &path);
        let submodule = entry.as_ref().is_some_and(|entry| entry.is_submodule)
            || match target {
                Target::Refresh(id) => self.git.diff_tabs.get(&id).is_some_and(|tab| tab.submodule),
                _ => false,
            };
        let oid = self.status_in(&root, |s| s.oid.clone()).flatten();
        let sender = self.git.prepared.0.clone();
        let links = self.editor.folder_links();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_git(UserEvent::GitContent, move |tool| {
            let view = match &tool {
                Ok(git) => prepare(
                    git,
                    &root,
                    (&path, entry.as_ref()),
                    submodule,
                    snapshot,
                    oid.as_deref(),
                    kind,
                    &links,
                    indent_heuristic,
                ),
                Err(e) => Err(unusable(e)),
            };
            let _ = sender.send(Prepared {
                root,
                path,
                oid,
                kind,
                target,
                submodule,
                view,
            });
        });
    }

    /// 接收后台准备好的差异，按 [`Target`] 新建标签、替换预览标签的内容或原地更新已打开的标签。
    ///
    /// 仓库已更换、预览请求不是最新的一次或原地更新失败时丢弃结果。
    pub(in crate::app) fn poll_git_content(&mut self) {
        while let Ok(prepared) = self.git.prepared.1.try_recv() {
            // 等待结果期间更换了目录：文件属于旧目录中的仓库，不在新目录或开始页中打开标签。
            let known = self.git.root.as_ref() == Some(&prepared.root)
                || self.git.repositories.contains(&prepared.root);
            if !known {
                continue;
            }
            // 预览只采用最新的一次请求。
            if let Target::Preview(seq) = prepared.target
                && seq != self.git.preview_seq
            {
                continue;
            }
            let (_, entry, index_stamp) =
                self.diff_status_fingerprint(&prepared.root, &prepared.path);
            let disk_stamp = file_stamp(&prepared.path);
            let tab = DiffTab {
                path: prepared.path,
                oid: prepared.oid,
                kind: prepared.kind,
                submodule: prepared.submodule,
                entry,
                disk_stamp,
                index_stamp,
            };
            let view = match prepared.view {
                Ok(view) => view,
                // 原地更新失败（文件变为二进制、无法读取）时不提示，标签保留上一次的内容。
                Err(_) if matches!(prepared.target, Target::Refresh(_)) => continue,
                Err(e) => {
                    self.diff.land = None;
                    self.flash(e);
                    continue;
                }
            };
            // 比较期间右侧的文档已关闭：结果可能含有放弃的修改，按磁盘上的内容重新比较。
            if view.source.is_some()
                && (view.new.path.as_deref())
                    .is_some_and(|path| self.file_compare_document(path).is_none())
            {
                self.fetch_diff(&tab.path, prepared.target, tab.kind);
                continue;
            }
            let name = winc_editor::display_name(&tab.path).into_owned();
            let title = diff_title(&tab.path, tab.kind);
            // 合并差异标签的标题随正在查看的段变化，可能与单独的文件差异同名。
            let combined = self.combined_tab().map(|tab| tab.doc);
            let index = match prepared.target {
                Target::Refresh(id) => {
                    // 标签在读取期间换成了别的差异：结果不再属于它。
                    if (self.git.diff_tabs.get(&id))
                        .is_none_or(|shown| shown.path != tab.path || shown.kind != tab.kind)
                    {
                        continue;
                    }
                    // 替换内容，保留滚动位置。
                    if let Some(index) = self.editor.replace_diff(id, &title, view) {
                        self.git.diff_tabs.insert(id, tab);
                        if self.editor.active == Some(index) {
                            self.clamp_scroll();
                        }
                    }
                    self.request_redraw();
                    continue;
                }
                _ if view.is_identical() => {
                    self.diff.land = None;
                    // 逐行比较不计换行符的写法，没有改动时两侧的内容仍可能只差换行符。这类差别
                    // 是否算作修改由 `git` 按 `core.autocrlf` 和文件属性判定，提示只说明差别所在。
                    let text = if view.old.text == view.new.text {
                        t!("git-diff-identical", name = name.as_str())
                    } else {
                        t!("git-diff-line-endings-only", name = name.as_str())
                    };
                    self.flash(text);
                    continue;
                }
                Target::Preview(seq) => {
                    let slot = self.git.commit.preview;
                    let count = self.editor.documents.len();
                    let index = self.editor.show_diff_in(slot, &title, view, combined);
                    let id = self.editor.documents[index].id;
                    if let Some(preview) = &mut self.git.conflict_preview
                        && preview.seq == seq
                    {
                        // 按标题找到的已有差异标签不属于这次预览。
                        if Some(id) == slot || self.editor.documents.len() > count {
                            preview.tab = Some(id);
                            self.git.commit.preview = Some(id);
                        }
                    } else {
                        self.git.commit.preview = Some(id);
                    }
                    index
                }
                Target::Open => self.editor.show_diff_in(None, &title, view, combined),
            };
            let id = self.editor.documents[index].id;
            self.git.diff_tabs.insert(id, tab);
            self.relayout();
            self.show_first_hunk(index);
            self.land_diff_file();
            self.sync_index_texts();
            self.request_redraw();
        }
    }
}

/// 两个路径的文件名是否可能指同一个文件。不区分大小写的文件系统上写法可以不同，非 ASCII 的
/// 名字还可能是另一种规范化形式，后者不按名字排除。
pub(super) fn may_share_name(a: &Path, b: &Path) -> bool {
    (a.file_name().zip(b.file_name()))
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b) || !(a.is_ascii() || b.is_ascii()))
}

// 仅在 Unix 上编译测试：Git 的测试只在该平台上运行。
#[cfg(all(test, unix))]
mod tests;
