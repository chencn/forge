//! 增量重绘：光标闪烁局部脏区（`damage_next_frame`）。
//!
//! 所有常规 [`App::request_redraw`] 均默认触发整帧重绘（[`FrameDamage::Full`]）；只有明确仅改变
//! 光标闪烁可见性的路径才会标记局部脏区，且同帧内任何额外重绘请求都会自动升级为整帧重绘，
//! 避免遗漏侧栏、顶栏、状态栏或浮层更新。

use std::cell::RefCell;

use cpui_render::Rect;

use super::*;
use crate::app::Focus;

/// 下一帧所需的重绘范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum FrameDamage {
    /// 整窗重绘（所有普通 `request_redraw` 的默认行为）。
    #[default]
    Full,
    /// 自上一帧绘制以来仅光标闪烁可见性翻转。
    Blink,
}

/// 增量重绘的帧间状态，保存在 [`FrameState`] 中。
#[derive(Default)]
pub(crate) struct IncrementalRedraw {
    /// 下一帧待应用的重绘范围。
    pub(in crate::app) damage: FrameDamage,
    /// 当前帧是否正在执行局部重绘（`view::draw` 据此保留既有命中表并跳过未受损区域）。
    pub(crate) partial: bool,
    /// 上一次完整帧记录的所有闪烁光标逻辑矩形（含 1px 抗锯齿外扩）。
    blink_rects: RefCell<Vec<Rect>>,
    /// 上一帧是否实际命中了局部重绘路径（供回归测试断言）。
    #[cfg(test)]
    last_partial: bool,
}

impl App {
    /// 仅因光标闪烁相位翻转请求重绘；若本帧已有其他重绘请求，保持整窗重绘。
    pub(in crate::app) fn request_blink_redraw(&mut self) {
        if !self.frame.dirty {
            self.frame.incremental.damage = FrameDamage::Blink;
        }
        self.frame.dirty = true;
    }

    /// 记录一处参与闪烁的光标矩形（完整帧期间调用，不论当前 `blink.visible` 为真或假）。
    pub(crate) fn note_blink_rect(&self, rect: Rect) {
        if !self.frame.incremental.partial && rect.w > 0.0 && rect.h > 0.0 {
            self.frame
                .incremental
                .blink_rects
                .borrow_mut()
                .push(rect.inset(-1.0, -1.0));
        }
    }

    /// 当前是否处于无浮层/动画干扰、可直接局部重绘闪烁光标的状态。
    fn can_partial_blink(&self) -> bool {
        if self.animating()
            || self.spinning()
            || self.settings.open
            || self.settings.motion.is_some()
            || self.overlays.has_dialog()
            || self.overlays.alert.is_some()
            || self.caches.highlight_pending
        {
            return false;
        }
        match self.focus {
            Focus::Editor => {
                self.panes.card.is_none()
                    && self.editor.active().is_some_and(|doc| {
                        !doc.terminal
                            && doc.diff.is_none()
                            && doc.log.is_none()
                            && doc.hex.is_none()
                            && doc.shows_text()
                            && doc.preview_mode() == winc_editor::PreviewMode::Source
                            && self.preview.markdown.area.h <= 0.0
                            && self.preview.pdf.area.h <= 0.0
                    })
            }
            Focus::Picker => self.overlays.picker.places().is_none(),
            Focus::Search
            | Focus::Replace
            | Focus::Prompt
            | Focus::GlobalQuery
            | Focus::GlobalReplace
            | Focus::GlobalInclude
            | Focus::GlobalExclude
            | Focus::CommitMessage
            | Focus::TabRename
            | Focus::TreeFilter => true,
            _ => false,
        }
    }

    /// 在 `renderer.draw` 前声明本帧的增量脏区；返回是否启用局部绘制路径。
    pub(in crate::app) fn begin_frame_damage(
        &mut self,
        renderer: &mut cpui_render::Renderer,
        damage: FrameDamage,
    ) -> bool {
        if damage == FrameDamage::Blink && self.can_partial_blink() {
            let rects = self.frame.incremental.blink_rects.borrow();
            if rects.is_empty() {
                renderer.damage_next_frame(Rect::new(0.0, 0.0, 0.0, 0.0));
            } else {
                for &rect in rects.iter() {
                    renderer.damage_next_frame(rect);
                }
            }
            return true;
        }
        self.frame.incremental.blink_rects.borrow_mut().clear();
        false
    }

    /// `renderer.draw` 结束后清除局部绘制标记。
    pub(in crate::app) fn end_frame_damage(&mut self) {
        #[cfg(test)]
        {
            self.frame.incremental.last_partial = self.frame.incremental.partial;
        }
        self.frame.incremental.partial = false;
    }

    #[cfg(test)]
    pub(in crate::app) fn has_recorded_blink_rects(&self) -> bool {
        !self.frame.incremental.blink_rects.borrow().is_empty()
    }

    #[cfg(test)]
    pub(in crate::app) fn last_frame_was_partial(&self) -> bool {
        self.frame.incremental.last_partial
    }
}
