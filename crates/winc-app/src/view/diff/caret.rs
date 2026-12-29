//! 差异视图中光标的移动动画。

use winc_config::SmoothCaret;
use winc_editor::DocumentId;

use super::*;
use crate::app::animation::CaretTarget;

/// 返回播放移动动画的光标的位置标识（所在侧和字符偏移），光标直接画在目标处时返回 `None`。
///
/// 有选区、多个光标、输入法正在组字、使用块状光标或正在播放折叠动画时不播放。
pub(super) fn slide_key(app: &App, view: &DiffView, edit: &EditState) -> Option<usize> {
    let animated = app.focus == Focus::Editor
        && !app.panes.drawing_background
        && app.smooth_caret() != SmoothCaret::Off
        && app.animations_on()
        && app.motion.diff_fold.is_none()
        && edit.modal.is_none()
        && edit.read.is_none()
        && edit.selections.is_empty();
    if !animated {
        return None;
    }
    let (side, pos) = view.read_caret().or_else(|| {
        let source = app.diff_editing_doc(view)?;
        let single = source.extra_selections().is_empty()
            && app.styled_caret().is_none()
            && app.preedit_at(Focus::Editor).is_empty();
        view.editing
            .filter(|_| single)
            .map(|side| (side, source.selection.head))
    })?;
    Some(pos * 2 + side)
}

/// 播放移动动画的光标在本帧的目标。
pub(super) struct Sliding {
    /// 位置标识，见 [`slide_key`]。
    pos: usize,
    /// 所在的一段和一侧：换到另一处时直接跳到目标。
    pane: usize,
    /// 目标矩形和所在一侧的文字区域。
    rect: Rect,
    clip: Rect,
}

impl Sliding {
    /// 返回 `caret`（所在侧，矩形）处光标的目标，`section` 区分同一标签中的多段差异。
    pub(super) fn new(
        view: &DiffView,
        parts: &DiffParts,
        section: usize,
        pos: Option<usize>,
        caret: Option<(usize, Rect)>,
    ) -> Option<Self> {
        let (pos, (side, rect)) = pos.zip(caret)?;
        let column = if view.is_unified() { 0 } else { side };
        Some(Self {
            pos,
            pane: section * 2 + column,
            rect,
            clip: parts.panes[side].text,
        })
    }
}

/// 绘制文档 `doc` 中播放移动动画的光标。`caret` 在光标不在屏幕上时为 `None`，`animated` 表示
/// 光标此时播放动画。
pub(super) fn draw_sliding(
    app: &mut App,
    frame: &mut Frame<'_>,
    doc: DocumentId,
    caret: Option<Sliding>,
    animated: bool,
) {
    if app.panes.drawing_background {
        return;
    }
    if let Some(caret) = caret {
        let target = CaretTarget::new(doc, caret.pos, caret.rect, app.caret_scrolls());
        let rect = app.advance_caret(target.in_pane(caret.pane));
        caret_bar(app, frame, rect.x, rect.y, caret.clip);
    } else if !animated || !app.caret_scrolls() {
        // 视口正随跳转滚向光标时保留动画状态，滚到目标时从原来的位置滑过去。
        app.caret_hidden();
    }
}
