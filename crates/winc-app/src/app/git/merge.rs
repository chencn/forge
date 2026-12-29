//! 在文件中解决合并冲突：每段冲突可分别采用当前、采用对方、保留两者，或打开并排对比。
//!
//! 含冲突标记的文件在编辑区打开时，每段冲突按当前、对方、共同祖先三种底色区分，
//! `<<<<<<<` 标记行上有四个按钮。采用一侧是一次普通的编辑，可以用 `⌘Z` 撤销；右上角的卡片显示剩余的
//! 冲突数，提供上一处、下一处和全部采用一侧，全部解决后变为「标记为已解决」（`git add`）。
//!
//! 卡片上的「三栏合并」在文件两侧显示当前与对方的完整版本：中间仍是可编辑的文档，光标不在其中的冲突
//! 折叠为一行；两侧只读并随中间滚动，连接带上有采用该侧的按钮，底部为整个文件的操作。
//!
//! 命令行要求的三路合并（`winc -m`）在同一个界面中解决，见 [`external`]。

mod external;

use crate::app::scroll::set_scroll_line;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use cpui_render::Rect;
use winc_core::Lines;
use winc_editor::diff_view::{BlameSource, BlameVersion, DiffSide, DiffView, InlineMarks};
use winc_editor::git::Change;
use winc_editor::git::merge::{self, Conflict, Pick, SideAlign};
use winc_editor::{Document, DocumentId};
use winc_i18n::t;

use super::changes::replace_lines;
use super::diffs::strip_bom;
use crate::app::NoticeKind;
use crate::app::diff::SelectUnit;
use crate::app::{App, UserEvent};

/// 三栏合并的标题行高度（逻辑像素），等于差异视图的标题栏高度。
pub(crate) const PANE_HEADER: f32 = crate::app::diff::DIFF_HEADER;
/// 三栏合并两侧行号与文字的间距（逻辑像素）。
pub(crate) const PANE_PAD: f32 = 8.0;
/// 三栏合并底部操作栏的高度（逻辑像素）：容纳一排按钮和上下留白。
pub(crate) const PANE_FOOTER: f32 = 44.0;
/// 三栏合并中栏与栏之间连接带的宽度（逻辑像素）：容纳 20 逻辑像素宽的按钮和两侧的曲线。
pub(crate) const PANE_RIBBON: f32 = 40.0;
/// 三栏合并中一侧的最小宽度（逻辑像素），约 30 列代码；窗口容纳不下三栏时不显示两侧。
const PANE_MIN: f32 = 240.0;
/// 三栏合并需要的编辑区宽度（逻辑像素）。
const PANES_WIDTH: f32 = PANE_MIN * 3.0 + PANE_RIBBON * 2.0;

/// 冲突解决界面中可点击的区域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeTarget {
    /// 按某一侧解决指定的冲突（冲突下标，采用的一侧）。
    Pick(usize, Pick),
    /// 并排对比指定冲突的两侧（冲突下标）。
    Compare(usize),
    /// 上一段冲突。
    Previous,
    /// 下一段冲突。
    Next,
    /// 所有冲突都按某一侧解决。
    All(Pick),
    /// 冲突全部解决后运行 `git add`，标记为已解决；命令行要求的三路合并则保存并关闭标签。
    MarkResolved,
    /// 打开或关闭三栏合并。
    ThreePane,
    /// 展开指定的冲突（冲突下标），在结果中手动编辑。
    EditConflict(usize),
    /// 三栏审阅两侧追溯一栏中（第 `part` 栏，第 `line` 行）的一格：悬停提示提交，点击在日志中选中。
    BlameCell(usize, usize),
}

/// 三栏合并显示的是哪一类内容。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanesKind {
    /// 工作区文件里的冲突标记：中间可编辑，两侧取自暂存阶段 `:2:`、`:3:`。
    Conflict,
    /// 日志里审阅合并提交：中间是只读的合并结果，两侧取自两个父提交。
    Review,
}

/// 审阅历史合并时打开的一个文件：合并结果与它的两个父提交版本。
#[derive(Debug, Clone)]
pub(crate) struct MergeReview {
    /// 所在仓库的根目录。
    pub root: PathBuf,
    /// 合并提交的提交号。
    pub oid: String,
    /// 文件在合并结果中的路径（决定标签上的名字和语言）。
    pub path: PathBuf,
    /// 文件在两个父提交中的路径（重命名前后可能不同）。
    pub from: PathBuf,
    /// 两个父提交的完整提交号。
    pub parents: [String; 2],
    /// 第一个、第二个父提交中的文字；合并结果是标签的文字。
    pub texts: [String; 2],
}

/// 三栏合并两侧的内容。
pub(crate) struct MergePanes {
    /// 对应的文档。
    pub doc: DocumentId,
    /// 显示的是冲突的三栏还是历史合并的审阅。
    pub kind: PanesKind,
    /// 当前（下标 0）与对方（下标 1）的完整版本。
    pub sides: [DiffSide; 2],
    /// 三栏（左、结果、右）是否显示逐行追溯；审阅时才有意义，默认全关。
    pub blamed: [bool; 3],
    /// 审阅时结果一栏逐行追溯的来源；冲突的三栏为 `None`。
    pub review: Option<BlameSource>,
    /// 审阅时从标签上取下的两栏差异，三栏放不下时交还（见 [`App::fit_merge_review`]）。
    fallback: Option<Box<DiffView>>,
    /// 两侧与文档的行对应关系，以及计算时的文档版本号。
    pub aligned: Option<(u64, [SideAlign; 2])>,
    /// 与 `aligned` 对应的行内词级差异标记（每侧按段下标索引）。
    pub inline: [Vec<Option<InlineMarks>>; 2],
    /// 文档中的冲突是否已由三栏合并折叠；退出或窗口容纳不下三栏时展开。
    folded: bool,
    /// 正在后台计算对齐的文档版本号。
    pub(in crate::app) aligning: Option<u64>,
    /// 左右两栏各自的横向滚动偏移（逻辑像素）。
    pub scroll_x: [f32; 2],
    /// 左右只读栏中的选区（框选/双击选词/三击选行复制）。
    pub selection: Option<winc_editor::diff_view::ReadSelection>,
    /// 左右两栏按 `tab_width` 缓存的最长行显示宽度（定点单元）。
    widest_units: [std::cell::Cell<Option<(usize, usize)>>; 2],
}

/// 三栏合并单侧（左或右）内部各区域矩形。
#[derive(Debug, Clone, Copy)]
pub(crate) struct MergeSideLayout {
    pub body: Rect,
    pub blame_col: Rect,
    pub gutter: Rect,
    pub text: Rect,
}

impl MergePanes {
    /// 第 `side` 侧（第一个父提交 0、第二个 1）在三栏中的编号：左 0、右 2。
    pub(crate) const fn part_of(side: usize) -> usize {
        side * 2
    }

    /// 返回第 `side` 侧最长行的显示宽度（定点单元），按 `tab_width` 缓存。
    pub(crate) fn widest_units(&self, side: usize, tab_width: usize) -> usize {
        if let Some((cached, units)) = self.widest_units[side].get()
            && cached == tab_width
        {
            return units;
        }
        let rule = winc_core::text::CellRule::new(tab_width, false);
        let mut widest = 0;
        let _ = self.sides[side].text.visit_lines(
            0,
            winc_core::text::MAX_LINE_BYTES,
            |_, _, content| {
                widest = widest.max(winc_core::text::text_units(
                    content.chars().take(winc_core::text::MAX_LINE_CHARS),
                    0,
                    rule,
                ));
                std::ops::ControlFlow::<()>::Continue(())
            },
        );
        self.widest_units[side].set(Some((tab_width, widest)));
        widest
    }

    /// 接收文档版本 `revision` 的对齐；比已有的结果旧时丢弃，因为后台任务不保证按提交顺序完成。
    pub(in crate::app) fn accept_alignment(
        &mut self,
        revision: u64,
        aligned: [SideAlign; 2],
        inline: [Vec<Option<InlineMarks>>; 2],
    ) {
        if self.aligning == Some(revision) {
            self.aligning = None;
        }
        if self.aligned.as_ref().is_none_or(|(at, _)| *at < revision) {
            self.aligned = Some((revision, aligned));
            self.inline = inline;
        }
    }
}

/// 后台计算对齐的结果。
struct SidesAligned {
    /// 对应的文档。
    doc: DocumentId,
    /// 计算时的文档版本号。
    revision: u64,
    /// 计算时使用的缩进启发式开关。
    indent_heuristic: bool,
    /// 当前与对方的对齐。
    aligned: [SideAlign; 2],
    /// 当前与对方各修改段的行内词级差异。
    inline: [Vec<Option<InlineMarks>>; 2],
}

/// 后台读取两侧的结果。
struct SidesLoaded {
    /// 对应的文档。
    doc: DocumentId,
    /// 文件的路径。
    path: PathBuf,
    /// 当前与对方的内容；读取失败时为原因。
    sides: Result<[Option<Vec<u8>>; 2], String>,
    /// 冲突三栏左右两侧各自的逐行追溯来源（`HEAD` 与对方合并/变基/拣选提交）。
    blame: [Option<BlameSource>; 2],
}

/// 冲突解决的状态。
#[derive(Default)]
pub(crate) struct MergeState {
    /// 识别出的冲突，按（文档，版本号）缓存，文档不变时无需每帧重新扫描。
    cache: Option<(DocumentId, u64, Arc<Vec<Conflict>>)>,
    /// 三栏合并两侧的内容；没有打开时为 `None`。
    pub panes: Option<MergePanes>,
    /// 三栏合并两侧的位置；不显示时宽度为 0。
    pub pane_rects: [Rect; 2],
    /// 三栏合并中两条连接带的位置。
    pub ribbons: [Rect; 2],
    /// 三栏合并的底部操作栏。
    pub footer: Rect,
    /// 右键落在审阅三栏的哪一栏（左 0、结果 1、右 2）；菜单据此只给出那一栏的「逐行追溯」。
    pub menu_part: Option<usize>,
    /// 后台读取两侧的结果。
    loaded: Option<(Sender<SidesLoaded>, Receiver<SidesLoaded>)>,
    /// 后台计算对齐的结果。
    aligned: Option<(Sender<SidesAligned>, Receiver<SidesAligned>)>,
    /// 命令行要求的三路合并，按开始的顺序排列。
    external: Vec<external::External>,
    /// 后台合并三个版本的结果。
    merged: Option<(Sender<external::Merged>, Receiver<external::Merged>)>,
}

impl MergeState {
    /// 两侧、色带和底栏的位置，随当前标签放置。
    pub(crate) fn geometry(&self) -> ([Rect; 2], [Rect; 2], Rect) {
        (self.pane_rects, self.ribbons, self.footer)
    }

    /// 换回 [`Self::geometry`] 记下的位置。
    pub(crate) fn set_geometry(&mut self, (panes, ribbons, footer): ([Rect; 2], [Rect; 2], Rect)) {
        (self.pane_rects, self.ribbons, self.footer) = (panes, ribbons, footer);
    }
}

impl App {
    /// 返回第 `index` 个标签中的冲突。
    ///
    /// Git 模块关闭、标签不显示文本或文档为大文件时没有冲突。
    pub(crate) fn conflicts(&mut self, index: usize) -> Arc<Vec<Conflict>> {
        let Some(doc) = self.editor.documents.get(index) else {
            return Arc::default();
        };
        let enabled = self.git_enabled() || self.external_merge(doc.id).is_some();
        let key = (doc.id, doc.revision);
        if let Some((id, revision, found)) = &self.git.merge.cache
            && (*id, *revision) == key
        {
            return found.clone();
        }
        let found = match doc.text().rope() {
            Some(rope) if enabled && doc.shows_text() => Arc::new(merge::find_conflicts(rope)),
            _ => Arc::default(),
        };
        self.git.merge.cache = Some((key.0, key.1, found.clone()));
        found
    }

    /// 当前文件在仓库状态中是否仍标记为冲突（冲突标记已全部移除，但尚未 `git add`）；命令行要求
    /// 的三路合并在完成之前同样算作未合并。
    pub(crate) fn active_unmerged(&self) -> bool {
        self.active_external_merge() || self.active_unmerged_path().is_some()
    }

    /// 返回当前标签对应的仓库冲突条目路径；不在冲突条目中时为 `None`。
    fn active_unmerged_path(&self) -> Option<PathBuf> {
        let path = self.editor.active().and_then(|d| d.path.as_deref())?;
        // 换成文档路径要访问磁盘，绘制时也会调用：只处理可能同名的文件。
        self.git.status.as_ref().and_then(|s| {
            s.entries
                .iter()
                .find(|e| {
                    e.shown() == Change::Conflicted
                        && super::diffs::may_share_name(&e.path, path)
                        && self.editor.document_path(&e.path) == path
                })
                .map(|e| e.path.clone())
        })
    }

    /// 当前标签是否为命令行要求的三路合并的结果。
    pub(crate) fn active_external_merge(&self) -> bool {
        (self.editor.active()).is_some_and(|doc| self.external_merge(doc.id).is_some())
    }

    /// 处理对 `target` 的点击。
    pub(in crate::app) fn press_merge(&mut self, target: MergeTarget) {
        match target {
            MergeTarget::Pick(i, pick) => self.pick_conflict(i, pick),
            MergeTarget::Compare(i) => self.compare_conflict(i),
            MergeTarget::Previous => {
                self.jump_conflict(false);
            }
            MergeTarget::Next => {
                self.jump_conflict(true);
            }
            MergeTarget::All(pick) => self.pick_all_conflicts(pick),
            MergeTarget::MarkResolved => self.mark_resolved(),
            MergeTarget::ThreePane => self.toggle_merge_panes(),
            MergeTarget::EditConflict(i) => self.edit_conflict(i),
            MergeTarget::BlameCell(part, line) => self.click_merge_blame(part, line),
        }
        self.request_redraw();
    }

    /// 打开或关闭当前文件的三栏合并；打开时在后台读取暂存阶段中的两侧。
    fn toggle_merge_panes(&mut self) {
        if self.merge_panes_shown() {
            self.unfold_merge_conflicts();
            self.git.merge.panes = None;
            self.relayout();
            self.clamp_scroll();
            return;
        }
        let Some(doc) = self.editor.active() else {
            return;
        };
        let (id, path) = (doc.id, doc.path.clone());
        if let Some(path) = path.clone().filter(|_| self.external_merge(id).is_some()) {
            return self.load_external_sides(id, path);
        }
        let (Some(path), Some(root)) = (path, self.git.root.clone()) else {
            return;
        };
        let sender = self.git.merge.loaded.get_or_insert_with(channel).0.clone();
        self.spawn_git(UserEvent::GitMergeSides, move |tool| {
            let cancel = winc_editor::format::Cancel::default();
            let mut blame = [None, None];
            let sides = tool.map_err(|e| super::unusable(&e)).and_then(|git| {
                let read = |stage| git.content_at(&root, stage, &path, &cancel);
                let result = [read(":2")?, read(":3")?];
                if let Ok(ours_oid) = git.resolve_revision(&root, "HEAD", &cancel) {
                    blame[0] = Some(BlameSource::commit(&root, &path, &ours_oid));
                }
                let theirs_oid = [
                    "MERGE_HEAD",
                    "CHERRY_PICK_HEAD",
                    "REVERT_HEAD",
                    "REBASE_HEAD",
                ]
                .into_iter()
                .find_map(|rev| git.resolve_revision(&root, rev, &cancel).ok());
                if let Some(theirs_oid) = theirs_oid {
                    blame[1] = Some(BlameSource::commit(&root, &path, &theirs_oid));
                }
                Ok(result)
            });
            let _ = sender.send(SidesLoaded {
                doc: id,
                path,
                sides,
                blame,
            });
        });
    }

    /// 接收后台读取的两侧、计算完成的对齐，以及命令行要求的三路合并的结果。
    pub(in crate::app) fn poll_merge_sides(&mut self) {
        self.take_merged();
        let finished: Vec<SidesAligned> = (self.git.merge.aligned.as_ref())
            .map(|(_, results)| results.try_iter().collect())
            .unwrap_or_default();
        for result in finished {
            if result.indent_heuristic != self.editor.diff_indent_heuristic {
                continue;
            }
            if let Some(panes) = self
                .git
                .merge
                .panes
                .as_mut()
                .filter(|p| p.doc == result.doc)
            {
                panes.accept_alignment(result.revision, result.aligned, result.inline);
            }
        }
        let loaded: Vec<SidesLoaded> = (self.git.merge.loaded.as_ref())
            .map(|(_, results)| results.try_iter().collect())
            .unwrap_or_default();
        if !loaded.is_empty() {
            for sides in loaded {
                self.open_merge_panes(sides);
            }
            self.relayout();
            self.clamp_scroll();
        }
        self.request_redraw();
    }

    /// 用读取到的两侧打开三栏合并；非 UTF-8 文件无法逐行对应，只提示原因。
    fn open_merge_panes(&mut self, loaded: SidesLoaded) {
        let sides = match loaded.sides {
            Ok(sides) => sides,
            Err(reason) => return self.notify(NoticeKind::Error, reason),
        };
        let Some(doc) = self.editor.document(loaded.doc) else {
            return;
        };
        let language = doc.highlighter.language();
        let labels = self.merge_side_titles(loaded.doc);
        let [ours, theirs] = sides;
        // 文件开头的 BOM 不在中间一栏的文字里，两侧同样去掉，否则第一行总是显示为改动。
        let text = |bytes: Option<Vec<u8>>| {
            String::from_utf8(bytes.unwrap_or_default()).map(|mut text| {
                strip_bom(&mut text);
                text
            })
        };
        let (Ok(ours), Ok(theirs)) = (text(ours), text(theirs)) else {
            let name = winc_editor::display_name(&loaded.path);
            return self.notify(
                NoticeKind::Error,
                t!("git-merge-panes-not-utf8", name = name),
            );
        };
        let [ours_title, theirs_title] = labels;
        let [ours_blame, theirs_blame] = loaded.blame;
        let make_side = |title: String, text: &str, blame: Option<BlameSource>| {
            let side = DiffSide::new(title, text, None, language);
            match blame {
                Some(blame) => side.with_blame(blame),
                None => side,
            }
        };
        self.end_merge_review();
        self.git.merge.panes = Some(MergePanes {
            doc: loaded.doc,
            kind: PanesKind::Conflict,
            sides: [
                make_side(ours_title, &ours, ours_blame),
                make_side(theirs_title, &theirs, theirs_blame),
            ],
            blamed: [false; 3],
            review: None,
            fallback: None,
            aligned: None,
            inline: [Vec::new(), Vec::new()],
            folded: false,
            aligning: None,
            scroll_x: [0.0; 2],
            selection: None,
            widest_units: [std::cell::Cell::new(None), std::cell::Cell::new(None)],
        });
    }

    /// 在日志打开的差异标签 `id` 上审阅合并提交里的一个文件：中间是只读的合并结果（即标签的
    /// 文字），两侧是两个父提交。
    ///
    /// 标签上原来的两栏差异（第一个父提交与结果）留作三栏放不下时的显示，见
    /// [`Self::fit_merge_review`]。工作区文件的三栏合并开着时先退出，展开折叠的冲突。
    pub(in crate::app) fn open_merge_review(&mut self, review: MergeReview, id: DocumentId) {
        if self.merge_panes_kind() == Some(PanesKind::Conflict) {
            self.unfold_merge_conflicts();
        }
        let name = winc_editor::display_name(&review.path).into_owned();
        // 差异标签的文字不着色（两栏各自着色）；三栏中间按文件的语言着色。
        let language = self.editor.redetect_document_language(id, &name);
        // 换了文件：上一份的逐行追溯不再适用。
        for part in 0..3 {
            self.git.blame.drop_key(Self::merge_blame_key(id, part));
        }
        // 两侧的逐行追溯按各自父提交中的版本查，路径取父提交中的写法（改名前后可能不同）。
        let side = |rev: &str, text: &str| {
            let title = t!("git-merge-review-parent", commit = super::log::short(rev));
            let blame = BlameSource::commit(&review.root, &review.from, rev);
            let mut side = DiffSide::new(title, text, None, language).with_blame(blame);
            side.highlighter = self.editor.highlighter(language);
            side
        };
        let [first, second] = &review.texts;
        let sides = [
            side(&review.parents[0], first),
            side(&review.parents[1], second),
        ];
        self.git.merge.panes = Some(MergePanes {
            doc: id,
            kind: PanesKind::Review,
            sides,
            blamed: [false; 3],
            review: Some(BlameSource {
                root: review.root,
                path: review.path,
                version: BlameVersion::Commit(review.oid),
            }),
            fallback: None,
            aligned: None,
            inline: [Vec::new(), Vec::new()],
            folded: false,
            aligning: None,
            scroll_x: [0.0; 2],
            selection: None,
            widest_units: [std::cell::Cell::new(None), std::cell::Cell::new(None)],
        });
    }

    /// 按编辑区的宽度在三栏审阅与两栏差异之间切换：放得下三栏时从标签上取下两栏差异，放不下
    /// 时交还，不会只剩下合并结果。
    pub(in crate::app) fn fit_merge_review(&mut self) {
        if self.editor_covered() {
            return;
        }
        let fits = self.layout.editor.w >= PANES_WIDTH;
        let active = self.editor.active().map(|d| d.id);
        let Some(panes) = (self.git.merge.panes.as_mut())
            .filter(|p| p.kind == PanesKind::Review && Some(p.doc) == active)
        else {
            return;
        };
        let (unified, aligned) = (self.editor.diff_unified, self.editor.diff_aligned);
        let Some(doc) = self.editor.documents.iter_mut().find(|d| d.id == panes.doc) else {
            return;
        };
        if fits && panes.fallback.is_none() {
            panes.fallback = doc.diff.take();
        } else if !fits && doc.diff.is_none() {
            doc.diff = panes
                .fallback
                .take()
                .map(|v| sync_review_fallback(v, unified, aligned));
        }
    }

    /// 结束日志里的三栏审阅，把两栏差异交还给标签；标签换成别的文件之前调用。
    pub(in crate::app) fn end_merge_review(&mut self) {
        let Some(panes) = (self.git.merge.panes).take_if(|p| p.kind == PanesKind::Review) else {
            return;
        };
        let (unified, aligned) = (self.editor.diff_unified, self.editor.diff_aligned);
        if let Some(view) = panes.fallback
            && let Some(doc) = self.editor.documents.iter_mut().find(|d| d.id == panes.doc)
        {
            doc.diff
                .get_or_insert_with(|| sync_review_fallback(view, unified, aligned));
        }
    }

    /// 返回两侧的标题；冲突标记中带有名字时包含该名字。
    fn merge_side_titles(&mut self, doc: DocumentId) -> [String; 2] {
        let index = self.editor.documents.iter().position(|d| d.id == doc);
        let conflicts = index.map(|i| self.conflicts(i)).unwrap_or_default();
        let first = conflicts.first();
        let title = |who: &str, label: Option<&String>| match label {
            Some(label) if !label.is_empty() => format!("{who} · {label}"),
            _ => who.to_owned(),
        };
        [
            title(t!("git-merge-side-current"), first.map(|c| &c.ours_label)),
            title(
                t!("git-merge-side-incoming"),
                first.map(|c| &c.theirs_label),
            ),
        ]
    }

    /// 当前标签是否正在显示三栏合并。
    ///
    /// 文件不再是冲突状态（已标记为已解决）时两侧没有意义，不再显示。
    pub(crate) fn merge_panes_shown(&self) -> bool {
        let Some(panes) = self.git.merge.panes.as_ref() else {
            return false;
        };
        // 冲突的三栏随「文件仍是冲突状态」消失；审阅的三栏只随标签关闭消失。
        Some(panes.doc) == self.editor.active().map(|d| d.id)
            && match panes.kind {
                PanesKind::Conflict => self.active_unmerged(),
                PanesKind::Review => true,
            }
    }

    /// 当前打开的三栏合并是哪一类；没有打开时为 `None`。
    pub(crate) fn merge_panes_kind(&self) -> Option<PanesKind> {
        self.git.merge.panes.as_ref().map(|p| p.kind)
    }

    /// 将编辑区分为三栏，栏之间留出连接带，底部留出操作栏；窗口容纳不下时不显示两侧。
    pub(in crate::app) fn place_merge_panes(&mut self) {
        self.git.merge.pane_rects = [Rect::default(); 2];
        self.git.merge.ribbons = [Rect::default(); 2];
        self.git.merge.footer = Rect::default();
        if !self.merge_panes_shown() || self.layout.editor.w < PANES_WIDTH {
            return;
        }
        // 审阅是只读的，没有「采用一侧」「标记为已解决」之类整个文件的操作，底部不留操作栏。
        let footer = match self.merge_panes_kind() {
            Some(PanesKind::Review) => 0.0,
            _ => PANE_FOOTER,
        };
        let l = &mut self.layout;
        let whole = l.editor;
        let side = ((whole.w - PANE_RIBBON * 2.0) / 3.0).round();
        let height = (whole.h - footer).max(0.0);
        let at = |x: f32, w: f32| Rect::new(x, whole.y, w, height);
        let left = at(whole.x, side);
        let right = at(whole.right() - side, side);
        self.git.merge.pane_rects = [left, right];
        self.git.merge.ribbons = [
            at(left.right(), PANE_RIBBON),
            at(right.x - PANE_RIBBON, PANE_RIBBON),
        ];
        if footer > 0.0 {
            self.git.merge.footer = Rect::new(whole.x, left.bottom(), whole.w, footer);
        }

        let shift = side + PANE_RIBBON;
        l.editor = at(left.right() + PANE_RIBBON, whole.w - shift * 2.0);
        l.gutter.x += shift;
        l.gutter.y += PANE_HEADER;
        l.gutter.h = (l.gutter.h - PANE_HEADER - footer).max(0.0);
        l.text.x += shift;
        l.text.y += PANE_HEADER;
        l.text.w = (l.text.w - shift * 2.0).max(0.0);
        l.text.h = (l.text.h - PANE_HEADER - footer).max(0.0);
        // 查找条紧贴结果一栏的右边。
        l.search.x -= shift;
    }

    /// 三栏合并是否正在显示两侧。
    pub(crate) fn merge_panes_placed(&self) -> bool {
        self.git.merge.pane_rects[0].w > 0.0
    }

    /// 计算三栏合并第 `side` 侧内部正文、追溯栏、行号栏与文字区的矩形。
    pub(crate) fn merge_side_layout_of(&self, panes: &MergePanes, side: usize) -> MergeSideLayout {
        self.merge_side_layout(
            side,
            panes.sides[side].text.len_lines(),
            panes.blamed[MergePanes::part_of(side)],
        )
    }

    /// 计算三栏合并第 `side` 侧在 `widest_units` 与文字区宽度 `text_w` 下的最大横向滚动量。
    pub(crate) fn merge_side_max_x(&self, widest_units: usize, text_w: f32) -> f32 {
        let cell = self.metrics.cell;
        (widest_units as f32 * (cell / winc_core::text::SUB as f32) - text_w
            + PANE_PAD
            + cell * 8.0)
            .max(0.0)
    }

    /// 计算三栏合并第 `side` 侧内部正文、追溯栏、行号栏与文字区的矩形。
    pub(crate) fn merge_side_layout(
        &self,
        side: usize,
        total: usize,
        blamed: bool,
    ) -> MergeSideLayout {
        let rect = self.git.merge.pane_rects[side];
        let body_y = rect.y + PANE_HEADER;
        let body = Rect::new(rect.x, body_y, rect.w, (rect.h - PANE_HEADER).max(0.0));
        let digits = total.to_string().len().max(2) as f32;
        let gutter_w = (digits * self.metrics.cell + PANE_PAD * 2.0).round();
        let blame_w = if blamed {
            crate::app::git::blame::REVIEW_BLAME_W
        } else {
            0.0
        };
        let (blame_col, gutter, text) = if side == 0 {
            let blame_col = Rect::new(rect.right() - blame_w, body.y, blame_w, body.h);
            let gutter = Rect::new(blame_col.x - gutter_w, body.y, gutter_w, body.h);
            (
                blame_col,
                gutter,
                Rect::new(rect.x, body.y, (gutter.x - rect.x).max(0.0), body.h),
            )
        } else {
            let blame_col = Rect::new(rect.x, body.y, blame_w, body.h);
            let gutter = Rect::new(blame_col.right(), body.y, gutter_w, body.h);
            (
                blame_col,
                gutter,
                Rect::new(
                    gutter.right(),
                    body.y,
                    (rect.right() - gutter.right()).max(0.0),
                    body.h,
                ),
            )
        };
        MergeSideLayout {
            body,
            blame_col,
            gutter,
            text,
        }
    }

    /// 返回三栏合并第 `side` 侧横向滚动条的轨道、当前偏移和最大滚动量；不可滚动时最大量为 0。
    pub(crate) fn merge_side_hscroll(&self, side: usize) -> Option<(Rect, f32, f32)> {
        if !self.merge_panes_placed() {
            return None;
        }
        let panes = self.git.merge.panes.as_ref()?;
        let layout = self.merge_side_layout_of(panes, side);
        let widest = panes.widest_units(side, self.editor.active_tab_width());
        let max_x = self.merge_side_max_x(widest, layout.text.w);
        let scroll_x = panes.scroll_x[side].clamp(0.0, max_x);
        Some((layout.text, scroll_x, max_x))
    }

    /// 按像素增量 `dx`（向右滚动为负）横向滚动三栏合并第 `side` 侧。
    pub(in crate::app) fn scroll_merge_side_x(&mut self, side: usize, dx: f32) {
        let Some((_, _, max_x)) = self.merge_side_hscroll(side) else {
            return;
        };
        if let Some(panes) = self.git.merge.panes.as_mut() {
            panes.scroll_x[side] = (panes.scroll_x[side] - dx).clamp(0.0, max_x);
        }
    }

    /// 返回三栏合并第 `side` 侧正文顶部的行号（可为小数），与绘制时的行号映射一致。
    pub(crate) fn merge_side_top(&self, side: usize) -> Option<f64> {
        let doc = self.editor.active()?;
        let panes = self.git.merge.panes.as_ref()?;
        let (_, aligned) = panes.aligned.as_ref()?;
        let scroll = doc.scroll_line.max(0.0);
        let top = scroll.floor() as usize;
        let line = doc.line_of_row(top);
        let next = doc.line_of_row(top + 1);
        let fraction = scroll.fract();
        let (start, end) = (aligned[side].side_line(line), aligned[side].side_line(next));
        Some(start as f64 + fraction * (end as f64 - start as f64))
    }

    /// 鼠标是否位于三栏合并左右只读栏的文字区域内。
    pub(in crate::app) fn over_merge_side_text(&self, x: f32, y: f32) -> bool {
        if !self.merge_panes_placed() {
            return false;
        }
        let Some(panes) = self.git.merge.panes.as_ref() else {
            return false;
        };
        (0..2).any(|side| self.merge_side_layout_of(panes, side).text.contains(x, y))
    }

    /// 返回窗口坐标 `(x, y)` 在三栏合并第 `side` 侧文本中的字符偏移。
    fn merge_side_pos_at(&self, side: usize, x: f32, y: f32) -> Option<usize> {
        let panes = self.git.merge.panes.as_ref()?;
        let top = self.merge_side_top(side)?;
        let text = &panes.sides[side].text;
        let total = text.len_lines();
        if total == 0 {
            return Some(0);
        }
        let layout = self.merge_side_layout_of(panes, side);
        let lh = self.fonts.line_height;
        let row = (top + f64::from((y - layout.body.y) / lh)).floor();
        let line = if row < 0.0 {
            0
        } else {
            (row as usize).min(total - 1)
        };
        let slice = text.line(line);
        let content = slice.len_chars()
            - slice
                .chars_at(slice.len_chars())
                .reversed()
                .take_while(|c| matches!(c, '\n' | '\r'))
                .count();
        let units = self
            .metrics
            .text_x(layout.text.x + PANE_PAD - panes.scroll_x[side])
            .units(x);
        let rule = winc_core::text::CellRule::new(self.editor.active_tab_width(), false);
        use winc_core::text::{CellLayout, Gaps, Units};
        let col = Units {
            rule,
            gaps: Gaps::NONE,
        }
        .cell_to_col(slice, units);
        let pos = text.line_to_char(line) + col.min(content);
        Some(winc_core::movement::snap_to_grapheme(text, pos))
    }

    /// 处理三栏合并左右只读栏上的左键点击：落点、双击选词、三击或点行号选行并启动拖选。
    pub(in crate::app) fn click_merge_side(&mut self, x: f32, y: f32) -> bool {
        if !self.merge_panes_placed() {
            return false;
        }
        let hit = {
            let Some(panes) = self.git.merge.panes.as_ref() else {
                return false;
            };
            (0..2).find_map(|side| {
                let layout = self.merge_side_layout_of(panes, side);
                if layout.text.contains(x, y) {
                    Some((side, false))
                } else if layout.gutter.contains(x, y) {
                    Some((side, true))
                } else {
                    None
                }
            })
        };
        let Some((side, on_gutter)) = hit else {
            return false;
        };
        let count = self.click_count(x, y);
        let shift = self.pointer.modifiers.shift_key();
        let unit = if on_gutter {
            SelectUnit::Line
        } else {
            SelectUnit::of(count)
        };
        let Some(pos) = self.merge_side_pos_at(side, x, y) else {
            return true;
        };
        self.set_focus(crate::app::Focus::Editor);
        self.ime.preedit.clear();
        if let Some(panes) = self.git.merge.panes.as_mut() {
            let text = &panes.sides[side].text;
            let held = panes.selection.filter(|s| s.side == side);
            let origin = match held {
                Some(held) if shift && unit == SelectUnit::Char => (held.range.0, held.range.0),
                _ => unit.around(text, pos),
            };
            let range = unit.extend(text, origin, pos);
            panes.selection = Some(winc_editor::diff_view::ReadSelection { side, range });
            self.pointer.drag = crate::app::Drag::MergeSelectSide { side, unit, origin };
        }
        self.request_redraw();
        true
    }

    /// 拖选三栏合并左右只读栏中的文本。
    pub(in crate::app) fn drag_merge_side(
        &mut self,
        side: usize,
        unit: SelectUnit,
        origin: (usize, usize),
        x: f32,
        y: f32,
    ) {
        if let Some((track, _, _)) = self.merge_side_hscroll(side) {
            if x < track.x {
                self.scroll_merge_side_x(side, (track.x - x).min(24.0));
            } else if x > track.right() {
                self.scroll_merge_side_x(side, -(x - track.right()).min(24.0));
            }
        }
        let Some(pos) = self.merge_side_pos_at(side, x, y) else {
            return;
        };
        if let Some(panes) = self.git.merge.panes.as_mut() {
            let range = unit.extend(&panes.sides[side].text, origin, pos);
            panes.selection = Some(winc_editor::diff_view::ReadSelection { side, range });
            self.request_redraw();
        }
    }

    /// 清除三栏合并左右只读栏的选区（点击回到中间结果栏时调用）。
    pub(in crate::app) fn clear_merge_side_selection(&mut self) {
        if let Some(panes) = self.git.merge.panes.as_mut()
            && panes.selection.take().is_some()
        {
            self.request_redraw();
        }
    }

    /// 三栏合并第 `side` 侧是否存在非空选区。
    pub(in crate::app) fn merge_side_has_selection(&self, side: usize) -> bool {
        self.git.merge.panes.as_ref().is_some_and(|panes| {
            panes
                .selection
                .is_some_and(|sel| sel.side == side && sel.range.0 != sel.range.1)
        })
    }

    /// 若三栏合并左右只读栏存在非空选区则复制并返回 `true`。
    ///
    /// 当右键菜单来自侧栏，或中间结果栏没有选区时优先复制侧栏选区；若用户在中间结果栏
    /// 通过键盘新拉出了选区，则仍复制中间结果栏。
    pub(in crate::app) fn copy_merge_side(&mut self) -> bool {
        if !self.merge_panes_placed() {
            return false;
        }
        let from_side_menu = self.git.merge.menu_part.is_some_and(|p| p != 1);
        if !from_side_menu
            && self
                .editor
                .active()
                .is_some_and(|doc| !doc.selection.is_empty())
        {
            return false;
        }
        let copied = self.git.merge.panes.as_ref().and_then(|panes| {
            let sel = panes.selection?;
            let (a, b) = (sel.range.0.min(sel.range.1), sel.range.0.max(sel.range.1));
            (a < b).then(|| panes.sides[sel.side].text.slice(a..b).to_string())
        });
        let Some(text) = copied else {
            return false;
        };
        self.set_clipboard(text, false);
        self.flash(t!("editor-selection-copied"));
        true
    }

    /// 在绘制前同步三栏合并：收起已解决的文件，将光标不在其中的冲突折叠为一行，按需重新计算对齐。
    ///
    /// 只折叠选区两端都不在其中的冲突：折叠行的文字被提示条遮挡，光标停留其上时键入的文字会
    /// 修改不可见的冲突标记，因此光标进入时立即展开。不再显示两侧时展开已折叠的冲突。
    pub(crate) fn sync_merge_panes(&mut self) {
        self.drop_finished_merge_panes();
        // 被遮住时放不下三栏是暂时的，不因此展开折叠的冲突。
        if self.editor_covered() {
            return;
        }
        if !self.merge_panes_placed() {
            self.unfold_merge_conflicts();
            return;
        }
        let Some(index) = self.editor.active else {
            return;
        };
        if self.merge_panes_kind() == Some(PanesKind::Review) {
            // 审阅的中间是只读的合并结果，没有冲突可折叠，只需按需重新对齐。
            self.align_merge_panes(index);
            return;
        }
        let Some(panes) = self.git.merge.panes.as_mut() else {
            return;
        };
        panes.folded = true;
        let conflicts = self.conflicts(index);
        self.keep_view_while_folding(index, |doc| {
            let selection = doc.selection;
            let lines =
                [selection.anchor, selection.head].map(|pos| doc.text().pos_to_line_col(pos).0);
            for conflict in conflicts.iter() {
                if lines.iter().any(|line| conflict.lines().contains(line)) {
                    doc.unfold_at(conflict.start);
                } else {
                    doc.fold_lines(conflict.start, conflict.end);
                }
            }
        });
        self.align_merge_panes(index);
    }

    /// 对第 `index` 个文档执行 `fold`（折叠或展开冲突），保持屏幕上的内容位置不变。
    ///
    /// 折叠改变某一行之上的显示行数，滚动位置需要随之调整。
    /// 光标所在行可见时固定该行，否则固定最上方的一行。
    fn keep_view_while_folding(&mut self, index: usize, fold: impl FnOnce(&mut Document)) {
        let shown = (self.layout.text.h / self.fonts.line_height).ceil() as usize;
        let doc = &mut self.editor.documents[index];
        let first = doc.scroll_line.max(0.0) as usize;
        let caret = doc.text().pos_to_line_col(doc.selection.head).0;
        let anchor = if (first..first + shown).contains(&doc.row_of(caret)) {
            caret
        } else {
            doc.line_of_row(first)
        };
        let (before, rows) = (doc.row_of(anchor), doc.row_count());
        fold(doc);
        let after = doc.row_of(anchor);
        if after == before && doc.row_count() == rows {
            return;
        }
        set_scroll_line(
            doc,
            (doc.scroll_line + after as f64 - before as f64).max(0.0),
        );
        if self.editor.active == Some(index) {
            self.clamp_scroll();
        }
    }

    /// 文件不再是冲突状态（已解决、已中止）或文档已关闭时丢弃两侧的内容。
    ///
    /// 同一文件之后再次冲突时，两侧需要重新从暂存阶段读取，不能显示上一次合并的版本。
    fn drop_finished_merge_panes(&mut self) {
        let Some(panes) = self.git.merge.panes.as_ref() else {
            return;
        };
        let (doc, kind) = (panes.doc, panes.kind);
        let open = self.editor.documents.iter().any(|d| d.id == doc);
        let active = self.editor.active().map(|d| d.id) == Some(doc);
        let drop = match kind {
            // 审阅的两侧只对那一个文档有意义，标签关掉后不能留给下一个文件。
            PanesKind::Review => !open,
            PanesKind::Conflict => {
                !open || (active && self.git.status.is_some() && !self.active_unmerged())
            }
        };
        if drop {
            self.unfold_merge_conflicts();
            self.git.merge.panes = None;
        }
    }

    /// 文档的版本变化后在后台重新计算对齐。
    ///
    /// 比较两侧与整个文件的耗时随文件增大而增加，因此不在界面线程上执行；结果送达之前继续使用
    /// 上一次的对齐，每个版本只计算一次。
    fn align_merge_panes(&mut self, index: usize) {
        let conflicts = self.conflicts(index);
        let doc = &self.editor.documents[index];
        let (id, revision) = (doc.id, doc.revision);
        let Some(rope) = doc.text().rope().cloned() else {
            return;
        };
        let Some(panes) = self.git.merge.panes.as_mut() else {
            return;
        };
        let current = panes
            .aligned
            .as_ref()
            .is_some_and(|(at, _)| *at == revision);
        if current || panes.aligning == Some(revision) {
            return;
        }
        let review = panes.kind == PanesKind::Review;
        panes.aligning = Some(revision);
        let sides = [panes.sides[0].text.clone(), panes.sides[1].text.clone()];
        let sender = self.git.merge.aligned.get_or_insert_with(channel).0.clone();
        let indent_heuristic = self.editor.diff_indent_heuristic;
        self.spawn_then(UserEvent::GitMergeSides, move || {
            let [ours, theirs] = sides;
            let aligned = if review {
                // 没有冲突标记可依据：两侧各按与结果的逐行差异对齐，再把落在同一处的改动标成
                // 手工解决的冲突。
                let mut first = SideAlign::between(&rope, &ours.to_string(), indent_heuristic);
                let mut second = SideAlign::between(&rope, &theirs.to_string(), indent_heuristic);
                first.mark_resolved(&second);
                second.mark_resolved(&first);
                [first, second]
            } else {
                [
                    SideAlign::new(
                        &rope,
                        &conflicts,
                        &ours.to_string(),
                        Pick::Ours,
                        indent_heuristic,
                    ),
                    SideAlign::new(
                        &rope,
                        &conflicts,
                        &theirs.to_string(),
                        Pick::Theirs,
                        indent_heuristic,
                    ),
                ]
            };
            let inline_for = |side_rope: &ropey::Rope,
                              align: &SideAlign|
             -> Vec<Option<InlineMarks>> {
                align
                    .segments()
                    .iter()
                    .map(|seg| {
                        if seg.conflict.is_some() || seg.side.is_empty() || seg.file.is_empty() {
                            return None;
                        }
                        let hunk = winc_core::diff::LineHunk {
                            old: seg.side.clone(),
                            new: seg.file.clone(),
                        };
                        winc_editor::diff_view::inline_marks(side_rope, &rope, &hunk)
                    })
                    .collect()
            };
            let inline = [
                inline_for(&ours, &aligned[0]),
                inline_for(&theirs, &aligned[1]),
            ];
            let _ = sender.send(SidesAligned {
                doc: id,
                revision,
                indent_heuristic,
                aligned,
                inline,
            });
        });
    }

    /// 展开三栏合并折叠的冲突。
    pub(in crate::app::git) fn unfold_merge_conflicts(&mut self) {
        let Some(panes) = self.git.merge.panes.as_mut().filter(|p| p.folded) else {
            return;
        };
        panes.folded = false;
        let doc = panes.doc;
        let Some(index) = self.editor.documents.iter().position(|d| d.id == doc) else {
            return;
        };
        let conflicts = self.conflicts(index);
        self.keep_view_while_folding(index, |doc| {
            for conflict in conflicts.iter() {
                doc.unfold_at(conflict.start);
            }
        });
    }

    /// 展开第 `i` 段冲突并将光标移入其中，以便在结果中手动编辑。
    fn edit_conflict(&mut self, i: usize) {
        let Some(index) = self.editor.active else {
            return;
        };
        let conflicts = self.conflicts(index);
        let Some(conflict) = conflicts.get(i) else {
            return;
        };
        let doc = &mut self.editor.documents[index];
        doc.unfold_at(conflict.start);
        let pos = doc.text().line_start(conflict.start + 1);
        self.select(pos, pos);
        self.set_focus(crate::app::Focus::Editor);
    }

    /// 三栏合并/审阅中 (`x`, `y`) 落在哪一栏：左 0、结果 1、右 2。
    ///
    /// 审阅模式三栏均支持独立追溯；冲突模式仅左右两栏在有追溯来源时返回 `0` 或 `2`（中间栏沿用
    /// 编辑区自身的「逐行追溯」）。连接带算离它最近的那一侧。
    pub(in crate::app) fn merge_review_part_at(&self, x: f32, y: f32) -> Option<usize> {
        if !self.merge_panes_placed() {
            return None;
        }
        let panes = self.git.merge.panes.as_ref()?;
        if !self.in_merge_pane(x, y) && !self.layout.editor.contains(x, y) {
            return None;
        }
        let [left, right] = self.git.merge.pane_rects;
        let [left_ribbon, right_ribbon] = self.git.merge.ribbons;
        let part = if left.contains(x, y) || left_ribbon.contains(x, y) {
            0
        } else if right.contains(x, y) || right_ribbon.contains(x, y) {
            2
        } else {
            1
        };
        match panes.kind {
            PanesKind::Review => Some(part),
            PanesKind::Conflict => (part != 1).then_some(part),
        }
    }

    /// 窗口坐标 (`x`, `y`)（逻辑像素）是否位于三栏合并的两侧或连接带上。
    pub(in crate::app) fn in_merge_pane(&self, x: f32, y: f32) -> bool {
        (self
            .git
            .merge
            .pane_rects
            .iter()
            .chain(&self.git.merge.ribbons))
        .any(|r| r.contains(x, y))
    }

    /// 按 `pick` 解决第 `i` 段冲突，将整段替换为所选的一侧。
    fn pick_conflict(&mut self, i: usize, pick: Pick) {
        let Some(index) = self.editor.active else {
            return;
        };
        let conflicts = self.conflicts(index);
        let Some(conflict) = conflicts.get(i) else {
            return;
        };
        let doc = &mut self.editor.documents[index];
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let text = merge::resolution(rope, conflict, pick);
        if let Err(reason) = replace_lines(doc, conflict.lines(), text) {
            self.flash(reason);
            return;
        }
        let left = self.conflicts(index).len();
        let external = self.active_external_merge();
        self.flash(match (left, pick) {
            (0, _) if external => t!("git-merge-ready").to_owned(),
            (0, _) => t!("git-merge-all-resolved").to_owned(),
            (n, Pick::Ours) => t!("git-merge-picked-current", count = n),
            (n, Pick::Theirs) => t!("git-merge-picked-incoming", count = n),
            (n, Pick::Both) => t!("git-merge-picked-both", count = n),
        });
    }

    /// 按 `pick` 解决所有冲突。
    ///
    /// 从后向前替换，使前面的行号不受影响；每段是一次编辑，可以逐段撤销。
    fn pick_all_conflicts(&mut self, pick: Pick) {
        let Some(index) = self.editor.active else {
            return;
        };
        let conflicts = self.conflicts(index);
        if conflicts.is_empty() {
            return;
        }
        let doc = &mut self.editor.documents[index];
        let Some(rope) = doc.text().rope().cloned() else {
            return;
        };
        for conflict in conflicts.iter().rev() {
            let text = merge::resolution(&rope, conflict, pick);
            if let Err(reason) = replace_lines(doc, conflict.lines(), text) {
                self.flash(reason);
                return;
            }
        }
        let count = conflicts.len();
        self.flash(match pick {
            Pick::Ours => t!("git-merge-picked-all-current", count = count),
            Pick::Theirs => t!("git-merge-picked-all-incoming", count = count),
            Pick::Both => t!("git-merge-picked-all-both", count = count),
        });
    }

    /// 并排对比第 `i` 段冲突的两侧：左侧为当前，右侧为对方。
    fn compare_conflict(&mut self, i: usize) {
        let Some(index) = self.editor.active else {
            return;
        };
        let conflicts = self.conflicts(index);
        let Some(conflict) = conflicts.get(i) else {
            return;
        };
        let doc = &self.editor.documents[index];
        let Some(rope) = doc.text().rope() else {
            return;
        };
        let lines = |range: std::ops::Range<usize>| -> String {
            range.flat_map(|l| rope.line(l).chunks()).collect()
        };
        let language = doc.highlighter.language();
        let name = doc.name().into_owned();
        let side = |label: &str, who: &str| {
            if label.is_empty() {
                who.to_owned()
            } else {
                format!("{who} · {label}")
            }
        };
        let view = DiffView::new_with(
            DiffSide::new(
                side(&conflict.ours_label, t!("git-merge-side-current")),
                &lines(conflict.ours()),
                None,
                language,
            ),
            DiffSide::new(
                side(&conflict.theirs_label, t!("git-merge-side-incoming")),
                &lines(conflict.theirs()),
                None,
                language,
            ),
            self.editor.diff_indent_heuristic,
        );
        let title = t!("git-merge-compare-title", name = name, index = i + 1);
        self.editor.show_diff(&title, view);
        self.relayout();
        self.clamp_scroll();
    }

    /// 跳转到下一段（`forward`）或上一段冲突，使其位于距顶部三行处。
    ///
    /// 当前文件没有冲突时返回 `false`。
    pub(in crate::app) fn jump_conflict(&mut self, forward: bool) -> bool {
        let Some(index) = self.editor.active else {
            return false;
        };
        let conflicts = self.conflicts(index);
        if conflicts.is_empty() {
            return false;
        }
        if self.merge_panes_placed() {
            self.scroll_to_conflict(index, &conflicts, forward);
            return true;
        }
        let doc = &self.editor.documents[index];
        let caret = doc.text().pos_to_line_col(doc.selection.head).0;
        let target = if forward {
            conflicts.iter().find(|c| c.start > caret)
        } else {
            conflicts.iter().rev().find(|c| c.end < caret)
        };
        match target {
            Some(conflict) => {
                let pos = doc.text().line_start(conflict.start);
                self.select(pos, pos);
                let doc = &mut self.editor.documents[index];
                let row = doc.row_of(conflict.start);
                set_scroll_line(doc, row.saturating_sub(3) as f64);
                self.clamp_scroll();
            }
            None if forward => self.flash(t!("git-merge-no-next")),
            None => self.flash(t!("git-merge-no-previous")),
        }
        true
    }

    /// 在三栏合并中滚动到下一段（`forward`）或上一段冲突，光标不变。
    ///
    /// 移动光标会使其落在折叠行上并展开冲突，因此只滚动。
    fn scroll_to_conflict(&mut self, index: usize, conflicts: &[Conflict], forward: bool) {
        // 冲突位于距顶部三行处，单栏跳转使用同一位置。
        const ABOVE: usize = 3;
        // 靠近文件两端的冲突无法滚动到该位置，只能停在滚动范围的端点，因此按实际可达的位置比较：
        // 相差不到半行视为没有移动，即该方向上已没有更多冲突。
        let max = self.max_scroll_line();
        let doc = &self.editor.documents[index];
        let current = doc.scroll_line;
        let stop = |c: &Conflict| (doc.row_of(c.start).saturating_sub(ABOVE) as f64).min(max);
        let target = if forward {
            conflicts.iter().map(stop).find(|s| *s > current + 0.5)
        } else {
            conflicts
                .iter()
                .rev()
                .map(stop)
                .find(|s| *s < current - 0.5)
        };
        match target {
            Some(target) => {
                set_scroll_line(&mut self.editor.documents[index], target);
                self.clamp_scroll();
            }
            None if forward => self.flash(t!("git-merge-no-next")),
            None => self.flash(t!("git-merge-no-previous")),
        }
    }

    /// 在冲突全部解决后保存文件，再运行 `git add` 将其标记为已解决；命令行要求的三路合并则保存
    /// 并关闭标签。
    fn mark_resolved(&mut self) {
        let Some(index) = self.editor.active else {
            return;
        };
        if !self.conflicts(index).is_empty() {
            self.flash(t!("git-merge-unresolved-left"));
            return;
        }
        let id = self.editor.documents[index].id;
        if self.external_merge(id).is_some() {
            return self.complete_external_merge(id);
        }
        if let (Some(root), Some(path)) = (self.git.root.clone(), self.active_unmerged_path()) {
            self.mark_conflicts_resolved(root, vec![path]);
        }
    }
}

/// 冲突中一行所属的部分。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// 标记行。
    Marker,
    /// 当前一侧。
    Ours,
    /// 共同祖先。
    Base,
    /// 对方。
    Theirs,
}

/// 返回 `line` 在 `conflict` 中所属的部分；不在该冲突中时返回 `None`。
pub(crate) fn part_of(conflict: &Conflict, line: usize) -> Option<Part> {
    if !conflict.lines().contains(&line) {
        None
    } else if conflict.is_marker(line) {
        Some(Part::Marker)
    } else if conflict.ours().contains(&line) {
        Some(Part::Ours)
    } else if conflict.theirs().contains(&line) {
        Some(Part::Theirs)
    } else {
        Some(Part::Base)
    }
}

/// 三栏审阅期间可能切换过单栏或对齐设置，把暂存的两栏差异交还给标签前同步到最新设置。
fn sync_review_fallback(mut view: Box<DiffView>, unified: bool, aligned: bool) -> Box<DiffView> {
    view.set_unified(unified);
    view.aligned = aligned;
    view
}
