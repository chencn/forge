//! 行尾追溯的悬停卡片：停住后按历史文件读取差异（同一文件的多行共享一次查询），指针可以移入
//! 卡片查看提交。

use std::collections::VecDeque;

use super::*;
use crate::theme::BLAME_HOVER_DELAY;
use winc_editor::git::{BlameFile, BlamePatch, BlamePreview};

/// 行尾追溯标注上过滤点击/切行后微抖的最小移动距离（逻辑像素）。
const BLAME_HOVER_MOVE: f32 = 4.0;

/// 本帧画出的行尾追溯卡片，供指针命中测试使用。
#[derive(Debug, Clone, Copy)]
pub(crate) struct BlameCardHit {
    /// 卡片所属的行。
    pub(crate) line: usize,
    /// 卡片。
    pub(crate) card: Rect,
    /// 卡片与标注所在行之间的空隙；指针经过时卡片保持显示。
    pub(crate) bridge: Rect,
    /// 卡片中的「查看提交」。
    pub(crate) open: Rect,
}

impl BlameCardHit {
    /// (`x`, `y`) 是否在卡片或它与标注之间的空隙上。
    pub(crate) fn holds(&self, x: f32, y: f32) -> bool {
        self.card.contains(x, y) || self.bridge.contains(x, y)
    }
}

/// 每份差异在编辑器层已有大小限制，这里限制缓存的文件数。
const PATCH_CACHE: usize = 16;

#[derive(PartialEq, Eq)]
struct PatchKey {
    root: PathBuf,
    oid: String,
    file: BlameFile,
}

enum PatchState {
    Loading,
    Finished(Option<BlamePatch>),
}

type PatchResult = (Arc<PatchKey>, Option<BlamePatch>);

pub(super) struct PreviewCache {
    patches: VecDeque<(Arc<PatchKey>, PatchState)>,
    results: (Sender<PatchResult>, Receiver<PatchResult>),
}

impl Default for PreviewCache {
    fn default() -> Self {
        Self {
            patches: VecDeque::new(),
            results: channel(),
        }
    }
}

impl PreviewCache {
    pub(super) fn clear(&mut self) {
        self.patches.clear();
    }

    pub(super) fn poll(&mut self) {
        while let Ok((key, patch)) = self.results.1.try_recv() {
            // 仓库切换后，同一个键可能对应新请求；旧结果不替换它。
            if let Some((_, state)) = self.patches.iter_mut().find(|(k, _)| Arc::ptr_eq(k, &key)) {
                *state = PatchState::Finished(patch);
            }
        }
    }

    fn find(&self, root: &Path, oid: &str, file: &BlameFile) -> Option<usize> {
        self.patches
            .iter()
            .position(|(key, _)| key.root == root && key.oid == oid && key.file == *file)
    }

    fn reserve(&mut self, key: PatchKey) -> Option<Arc<PatchKey>> {
        if let Some(index) = self.find(&key.root, &key.oid, &key.file) {
            if let Some(entry) = self.patches.remove(index) {
                self.patches.push_back(entry);
            }
            return None;
        }
        if self.patches.len() >= PATCH_CACHE {
            let index = self
                .patches
                .iter()
                .position(|(_, s)| matches!(s, PatchState::Finished(_)))?;
            self.patches.remove(index);
        }
        let key = Arc::new(key);
        self.patches
            .push_back((Arc::clone(&key), PatchState::Loading));
        Some(key)
    }
}

impl App {
    fn inline_blame_preview_location(&self, line: usize) -> Option<(&Path, &str, &BlameFile, u32)> {
        let doc = self.editor.active()?;
        if !self.inline_blame_on(doc.id)
            || self.hits.inline_blame?.1 != line
            || doc.text().line_of(doc.selection.head) != line
            || !doc.selection.is_empty()
            || !doc.extra_selections().is_empty()
        {
            return None;
        }
        let entry = self.git.blame.data.get(&BlameKey::Doc(doc.id))?;
        let commit = entry
            .blame
            .commits
            .get(*entry.blame.lines.get(line)? as usize)?;
        let (file, original) = entry.blame.origin(line)?;
        (!commit.uncommitted).then_some((&entry.source.root, &commit.oid, file, original))
    }

    /// 鼠标在行尾追溯标注上移动：主动移入标注时立即开始计时；标注在静止鼠标下出现或刚被关闭后，
    /// 须移动超过 [`BLAME_HOVER_MOVE`] 才开始计时，过滤点击后的微抖。
    pub(in crate::app) fn restart_blame_hover(&mut self, entered: bool) {
        if !matches!(self.pointer.hover, Hover::InlineBlame(_)) {
            return;
        }
        let (x, y) = self.mouse();
        let tip = &mut self.overlays.tooltip;
        if tip
            .since
            .is_some_and(|since| since.elapsed() >= BLAME_HOVER_DELAY)
        {
            return;
        }
        if tip.since.is_none()
            && !entered
            && let Some((ax, ay)) = tip.blame_anchor
            && (x - ax).hypot(y - ay) < BLAME_HOVER_MOVE
        {
            return;
        }
        tip.blame_anchor = None;
        tip.since = Some(Instant::now());
        tip.shown = false;
    }

    /// 鼠标在当前行标注上停留满延迟后才开始读取差异。
    pub(in crate::app) fn request_inline_blame_preview(&mut self, now: Instant) {
        let Hover::InlineBlame(line) = self.pointer.hover else {
            return;
        };
        if !self
            .overlays
            .tooltip
            .since
            .is_some_and(|since| now >= since + BLAME_HOVER_DELAY)
        {
            return;
        }
        let Some((root, oid, file, _)) = self.inline_blame_preview_location(line) else {
            return;
        };
        let key = PatchKey {
            root: root.into(),
            oid: oid.into(),
            file: file.clone(),
        };
        let Some(key) = self.git.blame.previews.reserve(key) else {
            return;
        };
        let sender = self.git.blame.previews.results.0.clone();
        self.spawn_git(UserEvent::GitBlame, move |tool| {
            let patch = tool.ok().and_then(|git| {
                git.blame_patch(&key.root, &key.oid, &key.file, &Cancel::default())
                    .ok()
                    .flatten()
            });
            let _ = sender.send((key, patch));
        });
    }

    /// 返回这行在历史文件中的预览，查询失败时仍可显示提交说明。
    pub(crate) fn inline_blame_preview(&self, line: usize) -> Option<BlamePreview<'_>> {
        let (root, oid, file, original) = self.inline_blame_preview_location(line)?;
        let cache = &self.git.blame.previews;
        let (_, PatchState::Finished(Some(patch))) =
            cache.patches.get(cache.find(root, oid, file)?)?
        else {
            return None;
        };
        patch.preview(original)
    }
}
