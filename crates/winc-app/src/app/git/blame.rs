//! 逐行追溯（`git blame`）：在行号栏左侧增加一栏，显示每一行最后一次修改的作者与时间。
//!
//! 按文档开关（命令「Git：逐行追溯」、编辑区右键菜单）；差异标签中一个开关同时开关两侧，见 `diff`
//! 子模块。开启后在后台运行 `git blame --porcelain --contents -`，将编辑器中的内容（含未保存的
//! 修改）交给 `git`，使行号与编辑器一致，已修改但未提交的行记为「未提交」。输入时不每次运行 `git`，
//! 停止输入 [`BLAME_IDLE`] 后或保存后在后台重新计算。该栏由 `view/editor.rs` 在行号栏中绘制。当前行
//! 追溯（`git.inlineBlame`）用同一份结果，在光标所在行的末尾写出一行说明。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ropey::Rope;

use cpui_render::Rect;
use winc_core::Lines;
use winc_editor::DocumentId;
use winc_editor::diff_view::{BlameSource, BlameVersion, LEFT, RIGHT};
use winc_editor::format::Cancel;
use winc_editor::git::{Blame, BlameCommit};
use winc_i18n::t;

use super::log::{display_at, local_text, short};
use super::unusable;
use crate::app::git::merge::{MergePanes, MergeTarget, PanesKind};
use crate::app::{App, Hover, NoticeKind, UserEvent};

/// 逐行追溯一栏的宽度（逻辑像素）。
///
/// 取自调参：可容纳日期和常见长度的作者名。
pub(crate) const BLAME_W: f32 = 176.0;

/// 三栏审阅里追溯一栏的宽度（逻辑像素），三栏相同。
///
/// 每栏只有编辑区的三分之一宽，用编辑区平时的 [`BLAME_W`] 会把正文挤没；取固定值，排布时
/// 不依赖上一帧的栏宽。
pub(crate) const REVIEW_BLAME_W: f32 = 150.0;

/// 停止输入后重新运行 `git blame` 的等待时长。
///
/// 取自调参：连续输入期间不反复运行 `git`。在此之前按改动原地平移上一次的结果。
const BLAME_IDLE: Duration = Duration::from_secs(1);

/// 缓存的完整提交说明最多涉及的提交数（个），超过时整体清空。
///
/// 有约束：只为使缓存不随运行时间增长；悬停过的提交通常远少于此数，取值不影响显示。
const MESSAGE_CACHE: usize = 128;

/// 一次逐行追溯的结果及其对应的文本。
struct Entry {
    /// 对应的文档版本。
    revision: u64,
    /// 追溯的来源：差异标签换了内容（另一个文件、另一个版本）时不再沿用。
    source: Arc<BlameSource>,
    /// 计算工作区追溯时仓库的 `HEAD` 提交号；`HEAD` 变化（提交、切换分支等）时重新计算。
    head: Option<String>,
    blame: Arc<Blame>,
    /// 计算该结果时的文本，下一次原地平移时与新文本比较。
    text: Rope,
}

/// 正在后台计算中的逐行追溯任务元数据。
struct PendingBlame {
    source: Arc<BlameSource>,
    head: Option<String>,
}

/// 逐行追溯的对象：一个文档，或差异标签中的一侧（左侧 0、右侧 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BlameKey {
    Doc(DocumentId),
    Side(DocumentId, usize),
    /// 「未提交的更改」标签（文档）中编号为第二项的一段（`Section::id`）的一侧。
    Section(DocumentId, u32, usize),
}

/// 后台计算完成的一次逐行追溯。
struct Computed {
    key: BlameKey,
    revision: u64,
    source: Arc<BlameSource>,
    head: Option<String>,
    text: Rope,
    result: Result<Blame, String>,
}

/// 悬停在当前行追溯上时缓存的完整提交说明状态。
enum BlameMessage {
    /// 正在后台读取该提交的完整说明。
    Loading,
    /// 已读取到完整提交说明。
    Ready(String),
    /// 读取失败，不再反复请求。
    Failed,
}

/// 后台读取完整提交说明后送回主线程的结果。
struct BlameMessageLoaded {
    oid: String,
    message: Option<String>,
}

/// 逐行追溯的状态。
pub(crate) struct BlameState {
    /// 开启了逐行追溯的文档；差异两侧的开关记在差异中（`DiffView::blamed`）。
    on: HashSet<DocumentId>,
    /// 各文档、各差异一侧最近一次的结果（后台计算的结果，或按改动原地平移后的结果）。
    data: HashMap<BlameKey, Entry>,
    /// 正在计算的来源与 `HEAD`。每次请求独占一个 `Arc`，关闭、换文件或 `HEAD` 变化后不接收旧任务的结果。
    computing: HashMap<BlameKey, PendingBlame>,
    /// 已原地平移、需要在对应时刻重新运行 `git blame` 的对象；过了时刻的等到再次需要结果时计算。
    due: HashMap<BlameKey, Instant>,
    results: (Sender<Computed>, Receiver<Computed>),
    /// 按完整提交号缓存的完整提交说明，供当前行追溯的悬停提示使用。
    messages: HashMap<String, BlameMessage>,
    message_results: (Sender<BlameMessageLoaded>, Receiver<BlameMessageLoaded>),
    previews: PreviewCache,
}

impl Default for BlameState {
    fn default() -> Self {
        BlameState {
            on: HashSet::new(),
            data: HashMap::new(),
            computing: HashMap::new(),
            due: HashMap::new(),
            results: channel(),
            messages: HashMap::new(),
            message_results: channel(),
            previews: PreviewCache::default(),
        }
    }
}

impl BlameState {
    /// 文档 `id` 是否开启了逐行追溯。
    pub(crate) fn is_on(&self, id: DocumentId) -> bool {
        self.on.contains(&id)
    }

    /// 在文档 `id` 关闭后释放其逐行追溯。
    ///
    /// 正在计算的结果送达时文档已不在 `on` 中，结果被丢弃。
    pub(super) fn forget(&mut self, id: DocumentId) {
        self.on.remove(&id);
        self.drop_key(BlameKey::Doc(id));
        for side in [LEFT, RIGHT] {
            self.drop_key(BlameKey::Side(id, side));
        }
        let section = |key: &BlameKey| matches!(key, BlameKey::Section(doc, ..) if *doc == id);
        self.data.retain(|key, _| !section(key));
        self.computing.retain(|key, _| !section(key));
        self.due.retain(|key, _| !section(key));
    }

    /// 丢掉 `key` 的结果和计算的安排；正在计算的结果送达后同样不用。
    pub(in crate::app::git) fn drop_key(&mut self, key: BlameKey) {
        self.data.remove(&key);
        self.computing.remove(&key);
        self.due.remove(&key);
    }

    /// 关闭所有文档的逐行追溯（模块关闭或仓库更换时）。
    pub(super) fn clear(&mut self) {
        self.on.clear();
        self.data.clear();
        self.computing.clear();
        self.due.clear();
        self.messages.clear();
        self.previews.clear();
    }
}

impl App {
    /// 文档 `id` 正在显示三栏合并或三栏审阅时返回三栏。
    pub(in crate::app) fn merge_panes_for(
        &self,
        id: DocumentId,
    ) -> Option<&crate::app::git::merge::MergePanes> {
        let shown = self.editor.document(id).is_some_and(|d| d.diff.is_none());
        (self.git.merge.panes.as_ref()).filter(|p| shown && p.doc == id)
    }

    /// 文档 `id` 正以三栏审阅合并提交时返回三栏；放不下三栏、显示两栏差异时为 `None`。
    pub(in crate::app) fn review_panes(
        &self,
        id: DocumentId,
    ) -> Option<&crate::app::git::merge::MergePanes> {
        self.merge_panes_for(id)
            .filter(|p| p.kind == PanesKind::Review)
    }

    /// 三栏中第 `part` 栏（左 0、结果 1、右 2）逐行追溯的键。
    ///
    /// 结果的追溯与普通文档共用 [`BlameKey::Doc`]，两侧与并排差异共用 [`BlameKey::Side`]：
    /// 只按来源和开关区分，缓存、翻译、重算都沿用原来的逻辑。
    pub(in crate::app) fn merge_blame_key(id: DocumentId, part: usize) -> BlameKey {
        match part {
            1 => BlameKey::Doc(id),
            _ => BlameKey::Side(id, part / 2),
        }
    }

    /// 文档 `id` 是否正在显示逐行追溯一栏：普通文档看自己的开关，审阅三栏看结果一栏的开关。
    fn doc_blame_shown(&self, id: DocumentId) -> bool {
        match self.review_panes(id) {
            Some(panes) => panes.blamed[1],
            None => self.git.blame.is_on(id),
        }
    }

    /// 返回当前文档的逐行追溯一栏的宽度（逻辑像素）；未开启时为 0。
    ///
    /// 行号栏的宽度随之增加。审阅三栏里结果一栏只有窗口的三分之一宽，追溯一栏用更窄的
    /// [`REVIEW_BLAME_W`]，给正文留出位置。
    pub(crate) fn blame_width(&self) -> f32 {
        let Some(doc) = self.editor.active() else {
            return 0.0;
        };
        if !self.doc_blame_shown(doc.id) || !doc.shows_text() {
            return 0.0;
        }
        match self.review_panes(doc.id) {
            Some(_) => REVIEW_BLAME_W,
            None => BLAME_W,
        }
    }

    /// 当前行追溯是否作用于文档 `id`：设置开着、Git 模块开着，并且它是当前文档。
    fn inline_blame_on(&self, id: DocumentId) -> bool {
        self.config.git_inline_blame != Some(false)
            && self.git_enabled()
            && self.editor.active().is_some_and(|doc| doc.id == id)
    }

    /// `key` 是否需要逐行追溯的结果：文档开着追溯一栏或用于当前行追溯，差异的一侧开着追溯。
    fn blame_wanted(&self, key: BlameKey) -> bool {
        match key {
            // 审阅的结果一栏由三栏的开关决定；普通文档还可能是只为当前行追溯取结果。
            BlameKey::Doc(id) => match self.review_panes(id) {
                Some(panes) => panes.blamed[1],
                None => self.git.blame.is_on(id) || self.inline_blame_on(id),
            },
            BlameKey::Side(..) | BlameKey::Section(..) => self.blame_side(key).is_some(),
        }
    }

    /// `key` 是否仅用于当前行尾追溯（未打开逐行追溯一栏）：此时未跟踪文件跳过运行，失败也静默。
    fn is_inline_only_blame(&self, key: BlameKey) -> bool {
        match key {
            BlameKey::Doc(id) => !self.git.blame.is_on(id),
            BlameKey::Side(id, side) => self
                .editor
                .document(id)
                .and_then(|d| d.diff.as_deref())
                .is_some_and(|v| !v.blamed[side]),
            BlameKey::Section(..) => false,
        }
    }

    /// 差异一侧 `key` 开着追溯时它的文字、版本号和追溯来源；没有开着时为 `None`。
    fn blame_side(&self, key: BlameKey) -> Option<(&Rope, u64, &BlameSource)> {
        let (view, side) = match key {
            BlameKey::Side(id, side) => {
                // 三栏合并/审阅没有差异视图：两侧的开关记在三栏上，版本号取文档的（换文件时递增）。
                if let Some(panes) = self.merge_panes_for(id) {
                    let half = panes.sides.get(side)?;
                    let on = *panes.blamed.get(MergePanes::part_of(side))?;
                    let source = half.blame.as_ref().filter(|_| on)?;
                    return Some((&half.text, self.editor.document(id)?.revision, source));
                }
                (self.editor.document(id)?.diff.as_deref()?, side)
            }
            BlameKey::Section(id, section, side) => (self.combined_view(id, section)?, side),
            BlameKey::Doc(_) => return None,
        };
        let half = view.side(side);
        let inline = matches!(key, BlameKey::Side(id, s) if self.diff_inline_blame_cursor(id).is_some_and(|(cs, _)| cs == s));
        let source = half
            .blame
            .as_ref()
            .filter(|_| view.blamed[side] || inline)?;
        Some((&half.text, half.revision(), source))
    }

    /// 差异标签 `id` 启用行尾追溯时返回当前单光标所在的 `(side, line)`；未启用、有选区、多光标
    /// 或该侧没有 Git 追溯来源（如未暂存差异的左侧暂存区）时返回 `None`。
    pub(crate) fn diff_inline_blame_cursor(&self, id: DocumentId) -> Option<(usize, usize)> {
        if !self.inline_blame_on(id) {
            return None;
        }
        let view = self.editor.document(id)?.diff.as_deref()?;
        let (side, line) = if let Some(side) = view.editing
            && let Some(source) = self.diff_editing_doc(view)
        {
            if !source.selection.is_empty() || !source.extra_selections().is_empty() {
                return None;
            }
            (side, source.text().line_of(source.selection.head))
        } else {
            let (side, pos) = self
                .vim_diff_caret(view)
                .map(|(side, pos, _)| (side, pos))
                .or_else(|| {
                    view.read_selection
                        .is_some_and(|selection| selection.range.0 == selection.range.1)
                        .then(|| view.read_caret())
                        .flatten()
                })?;
            let text = &view.side(side).text;
            (side, text.char_to_line(pos.min(text.len_chars())))
        };
        view.side(side).blame.is_some().then_some((side, line))
    }

    /// 返回当前活动文档（普通编辑器或差异视图）行尾追溯对应的 `(BlameKey, line)`。
    pub(in crate::app::git) fn active_inline_blame_key(&self) -> Option<(BlameKey, usize)> {
        let doc = self.editor.active()?;
        if doc.diff.is_some() {
            let (side, line) = self.diff_inline_blame_cursor(doc.id)?;
            return Some((self.diff_blame_key(doc.id, side), line));
        }
        let single = doc.selection.is_empty() && doc.extra_selections().is_empty();
        if !single || !self.inline_blame_on(doc.id) {
            return None;
        }
        Some((
            BlameKey::Doc(doc.id),
            doc.text().line_of(doc.selection.head),
        ))
    }

    /// 将 `key` 第 `line` 行的追溯结果格式化为行尾标注文字。
    fn inline_blame_text(&self, key: BlameKey, line: usize, now: i64) -> Option<String> {
        let blame = self.blame_of_key(key)?;
        let index = *blame.lines.get(line)?;
        let commit = blame.commits.get(index as usize)?;
        if commit.uncommitted {
            return Some(t!("git-blame-uncommitted").to_owned());
        }
        let time = blame_time(commit, now);
        Some(format!("{}, {time} · {}", commit.author, commit.summary))
    }

    /// 当前行追溯的内容：光标所在的行和「作者, 时间 · 提交说明」，尚未提交的行是「尚未提交的
    /// 更改」。
    ///
    /// 有选区、有多个光标或还没有追溯结果时为 `None`。
    pub(crate) fn inline_blame(&self, now: i64) -> Option<(usize, String)> {
        let doc = self.editor.active()?;
        if doc.diff.is_some() {
            return None;
        }
        let (key, line) = self.active_inline_blame_key()?;
        Some((line, self.inline_blame_text(key, line, now)?))
    }

    /// 差异视图 `id` 的行尾追溯内容：`(所在侧, 行号, 标注文字)`。
    pub(crate) fn diff_inline_blame(
        &self,
        id: DocumentId,
        now: i64,
    ) -> Option<(usize, usize, String)> {
        let (side, line) = self.diff_inline_blame_cursor(id)?;
        let key = self.diff_blame_key(id, side);
        Some((side, line, self.inline_blame_text(key, line, now)?))
    }

    /// 切换当前文档的逐行追溯（命令「Git：逐行追溯」）。
    pub(in crate::app) fn toggle_blame(&mut self) {
        let Some(doc) = self.editor.active() else {
            return;
        };
        let id = doc.id;
        if self.combined_active() {
            self.toggle_combined_blame();
            return;
        }
        if doc.diff.is_some() {
            self.toggle_diff_blame();
            return;
        }
        // 三栏审阅：开关结果一栏，它说明每一行来自哪个父提交；两侧在各自的右键菜单中开关。
        if self.review_panes(id).is_some() {
            self.toggle_merge_blame(1);
            return;
        }
        if self.git.blame.on.remove(&id) {
            self.git.blame.drop_key(BlameKey::Doc(id));
            self.relayout();
            self.request_redraw();
            return;
        }
        if self.blame_path(id).is_none() {
            self.flash(t!("git-blame-not-in-repository"));
            return;
        }
        self.git.blame.on.insert(id);
        self.relayout();
        self.update_blame(id);
        self.request_redraw();
    }

    /// 切换三栏审阅第 `part` 栏（左 0、结果 1、右 2）的逐行追溯。
    pub(in crate::app) fn toggle_merge_blame(&mut self, part: usize) {
        let Some(id) = self.editor.active().map(|d| d.id) else {
            return;
        };
        let Some(panes) = self.git.merge.panes.as_mut().filter(|p| p.doc == id) else {
            return;
        };
        let Some(slot) = panes.blamed.get_mut(part) else {
            return;
        };
        let on = !*slot;
        *slot = on;
        self.update_merge_blame(id, part, on);
        self.relayout();
        self.request_redraw();
    }

    /// 按开关收起或开始计算三栏审阅第 `part` 栏的逐行追溯。
    fn update_merge_blame(&mut self, id: DocumentId, part: usize, on: bool) {
        let key = Self::merge_blame_key(id, part);
        if !on {
            self.git.blame.drop_key(key);
        }
        self.update_blame_of(key);
    }

    /// 返回三栏审阅第 `part` 栏（左 0、结果 1、右 2）第 `line` 行的提交。
    pub(crate) fn merge_blame_commit(&self, part: usize, line: usize) -> Option<BlameCommit> {
        let id = self.editor.active()?.id;
        let blame = self.blame_of_key(Self::merge_blame_key(id, part))?;
        let index = *blame.lines.get(line)?;
        blame.commits.get(index as usize).cloned()
    }

    /// 悬停在三栏审阅两侧的追溯一栏第 `line` 行时的提示：锚点矩形与提交说明。
    pub(crate) fn merge_blame_tip(&self, part: usize, line: usize) -> Option<(Rect, String)> {
        let target = MergeTarget::BlameCell(part, line);
        let rect = (self.hits.merge.iter()).find(|(_, t)| *t == target)?.0;
        let commit = self.merge_blame_commit(part, line)?;
        Some((rect, blame_label(&commit)))
    }

    /// 点击三栏审阅两侧的追溯一栏第 `line` 行：在日志里选中对应的提交。
    pub(in crate::app) fn click_merge_blame(&mut self, part: usize, line: usize) {
        let Some(commit) = self.merge_blame_commit(part, line) else {
            return;
        };
        let root = self.merge_review_root();
        self.show_blamed_commit(&commit, root);
    }

    /// 审阅三栏所在仓库的根目录。
    fn merge_review_root(&self) -> Option<PathBuf> {
        let id = self.editor.active()?.id;
        (self.review_panes(id)?.review.as_ref()).map(|source| source.root.clone())
    }

    /// 返回文档 `id` 所在的仓库与文件路径；不是仓库中的文本文件时返回 `None`。
    fn blame_path(&self, id: DocumentId) -> Option<(PathBuf, PathBuf)> {
        let doc = self.editor.document(id)?;
        if !doc.shows_text() || doc.is_large() {
            return None;
        }
        self.repo_of_document(doc.path.as_deref()?)
    }

    /// 仓库 `root` 里的文件 `path` 是否未跟踪或被忽略：`git blame` 对它总是失败。仓库的状态还
    /// 没读到时按已跟踪算。
    fn blame_untracked(&self, root: &Path, path: &Path) -> bool {
        let untracked = self.status_in(root, |status| {
            let mut untracked = status.entries.iter().filter(|e| e.untracked());
            untracked.any(|e| path.starts_with(&e.path))
        });
        // 绘制时调用：被忽略的路径可能有上万个，按集合查找。
        untracked.unwrap_or(false) || self.git.is_ignored(path)
    }

    /// 在绘制前更新文档 `id` 的逐行追溯；未开启或结果已是最新时不做处理。
    pub(crate) fn update_blame(&mut self, id: DocumentId) {
        self.update_blame_of(BlameKey::Doc(id));
    }

    /// 在绘制前更新 `key` 的逐行追溯；未开启或结果已是最新时不做处理。
    ///
    /// 尚无结果或到达重新计算的时刻时，在后台运行 `git blame`（同一对象同一时刻只计算一次）。
    /// 文本刚变化时先按改动平移上一次的结果，停止输入 [`BLAME_IDLE`] 后再重新计算。
    pub(crate) fn update_blame_of(&mut self, key: BlameKey) {
        if !self.blame_wanted(key) {
            return;
        }
        // 更换编码时文字版本号可能不变，旧字节的追溯结果和后台任务都不再适用。
        if let Some(previous) = self
            .git
            .blame
            .computing
            .get(&key)
            .map(|pending| &pending.source)
            .or_else(|| self.git.blame.data.get(&key).map(|entry| &entry.source))
            && !self.blame_source_matches(key, previous)
        {
            self.git.blame.drop_key(key);
        }
        // 工作区追溯依赖仓库 `HEAD`：`HEAD` 变化（提交、撤销提交、变基、切换分支等）时丢弃过时的
        // 后台任务，并立即安排重算（保留旧结果直到新结果到达，避免界面闪烁）。
        if let Some(pending) = self.git.blame.computing.get(&key)
            && self.blame_head_stale(&pending.source, &pending.head)
        {
            self.git.blame.computing.remove(&key);
        }
        if let Some(entry) = self.git.blame.data.get(&key)
            && self.blame_head_stale(&entry.source, &entry.head)
        {
            self.git.blame.due.insert(key, Instant::now());
        }
        let Some((rope, revision)) = self.blame_text(key) else {
            if let BlameKey::Doc(id) = key {
                self.git.blame.on.remove(&id);
            }
            return;
        };
        if let Some(entry) = self.git.blame.data.get_mut(&key)
            && entry.revision != revision
        {
            shift_blame(Arc::make_mut(&mut entry.blame), &entry.text, &rope);
            entry.text = rope.clone();
            entry.revision = revision;
            self.git.blame.due.insert(key, Instant::now() + BLAME_IDLE);
        }
        let due = match self.git.blame.due.get(&key) {
            Some(at) => Instant::now() >= *at,
            None => !self.git.blame.data.contains_key(&key),
        };
        if !due || self.git.blame.computing.contains_key(&key) {
            return;
        }
        let Some(source) = self.blame_source(key) else {
            return;
        };
        // 只为当前行追溯时，未跟踪、被忽略的工作区文件不跑：`git blame` 必然失败，停止输入后又跑一次。
        // 开着追溯一栏时仍然跑，失败了说明原因。
        if self.is_inline_only_blame(key)
            && matches!(source.version, BlameVersion::Worktree(_))
            && self.blame_untracked(&source.root, &source.path)
        {
            return;
        }
        self.git.blame.due.remove(&key);
        let origin = if matches!(
            source.version,
            BlameVersion::Worktree(winc_editor::Encoding::UnicodeEscapes { .. })
        ) {
            let doc = match key {
                BlameKey::Doc(id) => self.editor.document(id),
                _ => self.worktree_document(&source.path),
            };
            doc.and_then(winc_editor::Document::escape_origin)
        } else {
            None
        };
        let head = matches!(source.version, BlameVersion::Worktree(_))
            .then(|| self.blame_head(&source.root))
            .flatten();
        let source = Arc::new(source);
        self.git.blame.computing.insert(
            key,
            PendingBlame {
                source: source.clone(),
                head: head.clone(),
            },
        );
        let sender = self.git.blame.results.0.clone();
        self.spawn_git(UserEvent::GitBlame, move |tool| {
            let cancel = Cancel::default();
            let result = tool
                .map_err(|e| unusable(&e))
                .and_then(|git| source.blame(&git, &rope, origin.as_deref(), &cancel));
            let _ = sender.send(Computed {
                key,
                revision,
                source,
                head,
                text: rope,
                result,
            });
        });
    }

    /// 返回仓库 `root` 当前已知的 `HEAD` 提交号；尚未读到状态或空仓库时为 `None`。
    fn blame_head(&self, root: &Path) -> Option<String> {
        self.status_in(root, |s| s.oid.clone()).flatten()
    }

    /// 工作区追溯对应的仓库 `HEAD` 是否已与缓存/任务记录的不同。
    fn blame_head_stale(&self, source: &BlameSource, head: &Option<String>) -> bool {
        matches!(source.version, BlameVersion::Worktree(_))
            && self.blame_head(&source.root) != *head
    }

    /// 仓库状态刷新后，重新计算 `HEAD` 已变化的工作区追溯（含当前行追溯与逐行追溯栏）。
    pub(super) fn refresh_git_blame(&mut self) {
        let mut stale = Vec::new();
        for (&key, pending) in &self.git.blame.computing {
            if self.blame_head_stale(&pending.source, &pending.head) {
                stale.push(key);
            }
        }
        for (&key, entry) in &self.git.blame.data {
            if self.blame_head_stale(&entry.source, &entry.head) && !stale.contains(&key) {
                stale.push(key);
            }
        }
        let now = Instant::now();
        for key in stale {
            self.git.blame.computing.remove(&key);
            self.git.blame.due.insert(key, now);
            if self.blame_wanted(key) {
                self.update_blame_of(key);
            }
        }
    }

    /// `key` 现在的文字和版本号：文档的文字，或差异那一侧的文字。
    fn blame_text(&self, key: BlameKey) -> Option<(Rope, u64)> {
        match key {
            BlameKey::Doc(id) => {
                let doc = self.editor.document(id)?;
                Some((doc.text().rope()?.clone(), doc.revision))
            }
            BlameKey::Side(..) | BlameKey::Section(..) => {
                let (text, revision, _) = self.blame_side(key)?;
                Some((text.clone(), revision))
            }
        }
    }

    /// 只核对文档的编码或差异记录的来源，避免每帧解析仓库路径。
    fn blame_source_matches(&self, key: BlameKey, source: &BlameSource) -> bool {
        match key {
            BlameKey::Doc(id) => match source.version {
                BlameVersion::Worktree(encoding) => self
                    .editor
                    .document(id)
                    .is_some_and(|d| d.encoding == encoding),
                BlameVersion::Commit(_) => {
                    self.review_panes(id).and_then(|p| p.review.as_ref()) == Some(source)
                }
            },
            _ => self
                .blame_side(key)
                .is_some_and(|(_, _, current)| current == source),
        }
    }

    /// `key` 的追溯来源：文档按文件所在的仓库追溯编辑器中的内容，差异的一侧按它记下的来源。
    fn blame_source(&self, key: BlameKey) -> Option<BlameSource> {
        match key {
            BlameKey::Doc(id) => {
                // 审阅的结果一栏按合并提交追溯，不按工作区里的文件。
                if let Some(source) = self.review_panes(id).and_then(|p| p.review.as_ref()) {
                    return Some(source.clone());
                }
                let (root, path) = self.blame_path(id)?;
                Some(BlameSource {
                    root,
                    path,
                    version: BlameVersion::Worktree(self.editor.document(id)?.encoding),
                })
            }
            BlameKey::Side(..) | BlameKey::Section(..) => Some(self.blame_side(key)?.2.clone()),
        }
    }

    /// 在文档 `id` 保存后立即重新计算逐行追溯，不等待停止输入；未开启时不做处理。
    pub(in crate::app) fn blame_saved(&mut self, id: DocumentId) {
        if self.blame_wanted(BlameKey::Doc(id)) {
            self.git.blame.due.insert(BlameKey::Doc(id), Instant::now());
            self.update_blame(id);
        }
    }

    /// 在后台重新计算已到时刻的文档，返回下一个重新计算的时刻；事件循环每一轮调用。
    pub(in crate::app) fn blame_tick(&mut self, now: Instant) -> Option<Instant> {
        let ready: Vec<_> = (self.git.blame.due.iter())
            .filter(|&(_, &at)| now >= at)
            .map(|(&key, _)| key)
            .collect();
        for &key in &ready {
            self.update_blame_of(key);
        }
        // 需要结果却没有开始计算的到期项不再保留，暂时不需要结果的留到再次需要时计算。
        for key in ready {
            let expired = self.git.blame.due.get(&key).is_some_and(|&at| at <= now);
            if expired && self.blame_wanted(key) {
                self.git.blame.due.remove(&key);
            }
        }
        let due = self.git.blame.due.values();
        due.filter(|&&at| at > now).min().copied()
    }

    /// 接收后台计算完成的逐行追溯。
    ///
    /// 开着追溯一栏时，失败（文件尚未被跟踪）提示原因并关闭逐行追溯。只用于当前行追溯时不提示，
    /// 记下一份空结果：这一行不显示说明，文本不变时也不反复运行 `git`。
    pub(in crate::app) fn poll_blame(&mut self) {
        while let Ok(done) = self.git.blame.results.1.try_recv() {
            if self
                .git
                .blame
                .computing
                .get(&done.key)
                .is_none_or(|pending| !Arc::ptr_eq(&pending.source, &done.source))
            {
                continue;
            }
            self.git.blame.computing.remove(&done.key);
            if !self.blame_wanted(done.key) || !self.blame_source_matches(done.key, &done.source) {
                continue;
            }
            let inline_only = self.is_inline_only_blame(done.key);
            let done = match done.result {
                Err(_) if inline_only => Computed {
                    result: Ok(Blame::default()),
                    ..done
                },
                _ => done,
            };
            match done.result {
                Ok(blame) => {
                    let entry = Entry {
                        revision: done.revision,
                        source: done.source,
                        head: done.head,
                        blame: Arc::new(blame),
                        text: done.text,
                    };
                    self.git.blame.data.insert(done.key, entry);
                }
                Err(e) => {
                    match done.key {
                        BlameKey::Doc(id) => self.git.blame.forget(id),
                        BlameKey::Side(..) => self.close_diff_blame(done.key),
                        BlameKey::Section(..) => self.close_combined_blame(done.key),
                    }
                    self.relayout();
                    self.notify(NoticeKind::Error, t!("git-blame-failed", error = e));
                }
            }
        }
        while let Ok(loaded) = self.git.blame.message_results.1.try_recv() {
            let state = match loaded.message {
                Some(text) => BlameMessage::Ready(text),
                None => BlameMessage::Failed,
            };
            self.git.blame.messages.insert(loaded.oid, state);
        }
        self.git.blame.previews.poll();
        // 悬停期间追溯结果更新时，补读悬停中的提交说明和差异。
        if let Hover::InlineBlame(line) = self.pointer.hover {
            self.request_inline_blame_message(line);
            self.request_inline_blame_preview(Instant::now());
        }
        self.request_redraw();
    }

    /// 返回文档 `id` 最近一次计算的逐行追溯；可能落后于当前文本。
    pub(crate) fn blame_of(&self, id: DocumentId) -> Option<Arc<Blame>> {
        self.blame_of_key(BlameKey::Doc(id))
    }

    /// 返回 `key` 最近一次计算的逐行追溯；可能落后于当前文本。
    pub(crate) fn blame_of_key(&self, key: BlameKey) -> Option<Arc<Blame>> {
        self.git.blame.data.get(&key).map(|e| e.blame.clone())
    }

    /// 返回窗口坐标 `(x, y)`（逻辑像素）处逐行追溯一栏对应的行号（从 0 起）。
    pub(crate) fn blame_at(&self, x: f32, y: f32) -> Option<usize> {
        let width = self.blame_width();
        let l = self.layout;
        if width == 0.0 || !(l.gutter.x..l.gutter.x + width).contains(&x) {
            return None;
        }
        self.gutter_line_at(y)
    }

    /// 返回行号栏中纵坐标 `y` 处的行，不在正文范围内或在最后一行之下时返回 `None`。
    pub(in crate::app) fn gutter_line_at(&self, y: f32) -> Option<usize> {
        let l = self.layout;
        if y < l.text.y || y > l.text.bottom() {
            return None;
        }
        let doc = self.editor.active()?;
        let row =
            (f64::from((y - l.text.y) / self.fonts.line_height) + doc.scroll_line).floor() as usize;
        (row < doc.row_count()).then(|| doc.line_of_row(row))
    }

    /// 返回最后修改第 `line` 行的提交。
    pub(crate) fn blame_commit(&self, line: usize) -> Option<BlameCommit> {
        let doc = self.editor.active()?;
        let blame = self.blame_of(doc.id)?;
        let index = *blame.lines.get(line)?;
        blame.commits.get(index as usize).cloned()
    }

    /// 返回鼠标悬停在逐行追溯第 `line` 行时的提示：锚点矩形，以及「a1b2c3d 说明 · 作者 · 时间」。
    pub(crate) fn blame_tip(&self, line: usize) -> Option<(Rect, String)> {
        let commit = self.blame_commit(line)?;
        let doc = self.editor.active()?;
        let l = self.layout;
        let lh = self.fonts.line_height;
        let y = l.text.y + (doc.row_of(line) as f64 - doc.scroll_line) as f32 * lh;
        let rect = Rect::new(l.gutter.x + 8.0, y, BLAME_W - 16.0, lh);
        Some((rect, blame_label(&commit)))
    }

    /// 返回当前活动文档（普通编辑器或差异视图）行尾追溯第 `line` 行的提交与所在仓库根目录。
    fn inline_blame_commit(&self, line: usize) -> Option<(BlameCommit, PathBuf)> {
        let (key, cursor_line) = self.active_inline_blame_key()?;
        if cursor_line != line {
            return None;
        }
        let entry = self.git.blame.data.get(&key)?;
        let index = *entry.blame.lines.get(line)?;
        let commit = entry.blame.commits.get(index as usize)?.clone();
        Some((commit, entry.source.root.clone()))
    }

    /// 处理对逐行追溯一栏或行尾标注中第 `line` 行的点击：在日志标签中选中对应的提交。
    ///
    /// 文件在另一个仓库里时（打开的目录里有几个仓库）先切换到那个仓库：提交在它的日志里。
    pub(in crate::app) fn click_blame(&mut self, line: usize) {
        if self.editor.active().is_some_and(|doc| doc.diff.is_some()) {
            if let Some((commit, root)) = self.inline_blame_commit(line) {
                self.show_blamed_commit(&commit, Some(root));
            }
            return;
        }
        let Some(commit) = self.blame_commit(line) else {
            return;
        };
        let root = (self.editor.active())
            .and_then(|doc| self.blame_path(doc.id))
            .map(|(root, _)| root)
            .or_else(|| self.merge_review_root());
        self.show_blamed_commit(&commit, root);
    }

    /// 悬停在当前行追溯第 `line` 行时在后台读取该提交的完整说明并缓存。
    ///
    /// 尚未提交的行或已有缓存时不发起请求。
    pub(crate) fn request_inline_blame_message(&mut self, line: usize) {
        let Some((commit, root)) = self
            .inline_blame_commit(line)
            .filter(|(c, _)| !c.uncommitted)
        else {
            return;
        };
        if self.git.blame.messages.contains_key(&commit.oid) {
            return;
        }
        if self.git.blame.messages.len() >= MESSAGE_CACHE {
            self.git.blame.messages.clear();
        }
        let oid = commit.oid;
        self.git
            .blame
            .messages
            .insert(oid.clone(), BlameMessage::Loading);
        let sender = self.git.blame.message_results.0.clone();
        self.spawn_git(UserEvent::GitBlame, move |tool| {
            let cancel = Cancel::default();
            let message = match tool {
                Ok(git) => git.commit_message(&root, &oid, &cancel).ok(),
                Err(_) => None,
            };
            let _ = sender.send(BlameMessageLoaded { oid, message });
        });
    }

    /// 返回鼠标悬停在行尾当前行追溯第 `line` 行时的提示：锚点矩形和完整提交详情。
    ///
    /// 包含完整提交说明、作者、绝对和相对时间以及完整提交号。尚未提交的行返回 `None`。
    pub(crate) fn inline_blame_tip(&self, line: usize) -> Option<(Rect, String)> {
        let (rect, hit_line) = self.hits.inline_blame?;
        if hit_line != line {
            return None;
        }
        let (commit, _) = self
            .inline_blame_commit(line)
            .filter(|(c, _)| !c.uncommitted)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        Some((rect, self.inline_blame_tip_text(&commit, now)))
    }

    /// 构造行尾当前行追溯悬停提示的正文：完整提交说明、作者与时间（绝对和相对）以及完整提交号。
    pub(crate) fn inline_blame_tip_text(&self, commit: &BlameCommit, now: i64) -> String {
        let message = match self.git.blame.messages.get(&commit.oid) {
            Some(BlameMessage::Ready(text)) if !text.trim().is_empty() => {
                text.trim().replace("\r\n", "\n")
            }
            _ => commit.summary.clone(),
        };
        let abs = local_text(commit.time, commit.offset);
        let rel = blame_time(commit, now);
        format!(
            "{message}\n{} · {abs} ({rel})\n{}",
            commit.author, commit.oid
        )
    }

    /// 在日志标签中选中逐行追溯里的提交 `commit`；尚未提交的行说明原因。
    ///
    /// 提交在另一个仓库 `root` 里时（打开的目录里有几个仓库）先切换到那个仓库：提交在它的日志里。
    pub(in crate::app::git) fn show_blamed_commit(
        &mut self,
        commit: &BlameCommit,
        root: Option<PathBuf>,
    ) {
        if commit.uncommitted {
            self.flash(t!("git-blame-line-uncommitted"));
            return;
        }
        let owner = root.filter(|root| self.git.root.as_ref() != Some(root));
        let index = owner.and_then(|root| self.git.repositories.iter().position(|r| *r == root));
        if let Some(index) = index {
            self.git_switch_repository(index);
        }
        self.git_show_log_at(&commit.oid);
    }
}

/// 悬停在逐行追溯一行上时的提示：「a1b2c3d 说明 · 作者 · 时间」，尚未提交的行说明这一点。
pub(in crate::app::git) fn blame_label(commit: &BlameCommit) -> String {
    if commit.uncommitted {
        return t!("git-blame-uncommitted").to_owned();
    }
    format!(
        "{} {} · {} · {}",
        short(&commit.oid),
        commit.summary,
        commit.author,
        local_text(commit.time, commit.offset)
    )
}

/// 返回逐行追溯一栏显示的时间：今天、昨天、若干分钟前，或日期（按作者所在时区）。
pub(crate) fn blame_time(commit: &BlameCommit, now: i64) -> String {
    display_at(commit.time + commit.offset, commit.time, now)
}

/// 文本从 `old` 变为 `new` 后同步移动逐行追溯记录。
///
/// 首尾未变的行沿用 `blame` 中的提交，中间修改过的行记为「未提交」。只按整行比较首尾相同的
/// 部分，不运行 `git`；行数随改动增减。`git` 不追溯末尾换行符之后的空行，此处同样不补。
fn shift_blame(blame: &mut Blame, old: &Rope, new: &Rope) {
    let (old_n, new_n) = (old.len_lines(), new.len_lines());
    let (old_len, new_len) = (old.len_bytes(), new.len_bytes());
    let same = same_bytes(old, new, false);
    let head = if same == old_len && same == new_len {
        old_n
    } else {
        // 相同的部分止于 `\r\n` 中间的一侧，该行尚未结束。
        old.byte_to_line(same).min(new.byte_to_line(same))
    };
    let same = same_bytes(old, new, true);
    // 末尾相同的部分中从行首开始的行数，两侧取较少的一个。
    let lines_from = |rope: &Rope, at: usize| {
        let line = rope.byte_to_line(at);
        rope.len_lines() - line - usize::from(rope.line_to_byte(line) < at)
    };
    let tail = lines_from(old, old_len - same)
        .min(lines_from(new, new_len - same))
        .min(old_n.min(new_n) - head);
    let uncommitted = match blame.commits.iter().position(|c| c.uncommitted) {
        Some(i) => i,
        None => {
            blame.commits.push(BlameCommit {
                uncommitted: true,
                ..BlameCommit::default()
            });
            blame.commits.len() - 1
        }
    } as u32;

    // 末尾没有追溯记录的行数保持不变，提交编号和历史位置同步替换。
    let missing = old_n.saturating_sub(blame.lines.len());
    let len = new_n.saturating_sub(missing);
    let start = head.min(blame.lines.len()).min(len);
    let changed = start..(old_n - tail).min(blame.lines.len());
    let count = (new_n - tail).min(len) - start;
    blame
        .lines
        .splice(changed.clone(), std::iter::repeat_n(uncommitted, count));
    blame
        .origins
        .splice(changed, std::iter::repeat_n(Default::default(), count));
    blame.lines.truncate(len);
    blame.origins.truncate(len);
}

/// 返回两份文本开头（`back` 为真时是末尾）相同的字节数，按块比较。
fn same_bytes(a: &Rope, b: &Rope, back: bool) -> usize {
    let [mut a, mut b] = [a, b].map(|rope| match back {
        true => rope.chunks_at_byte(rope.len_bytes()).0.reversed(),
        false => rope.chunks(),
    });
    let (mut x, mut y): (&[u8], &[u8]) = (&[], &[]);
    let mut same = 0;
    loop {
        if x.is_empty() {
            match a.next() {
                Some(chunk) => x = chunk.as_bytes(),
                None => return same,
            }
        }
        if y.is_empty() {
            match b.next() {
                Some(chunk) => y = chunk.as_bytes(),
                None => return same,
            }
        }
        let n = x.len().min(y.len());
        let (p, q);
        if back {
            (x, p) = x.split_at(x.len() - n);
            (y, q) = y.split_at(y.len() - n);
        } else {
            (p, x) = x.split_at(n);
            (q, y) = y.split_at(n);
        }
        if p != q {
            let pairs = p.iter().zip(q);
            let equal = |(a, b): &(&u8, &u8)| a == b;
            return same
                + if back {
                    pairs.rev().take_while(equal).count()
                } else {
                    pairs.take_while(equal).count()
                };
        }
        same += n;
    }
}

mod diff;
mod menu;
mod preview;

pub use menu::BlamedLine;
pub(crate) use preview::BlameCardHit;
use preview::PreviewCache;
