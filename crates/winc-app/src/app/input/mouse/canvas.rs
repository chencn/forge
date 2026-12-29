//! 画布节点的按键、拖动、滚轮和捏合：先判断指针下的画布没有被遮住，再把输入交给它。

use super::*;
use winc_editor::DocumentId;

/// 滚轮转动一档的缩放比例。
const ZOOM_STEP: f32 = 1.25;

impl App {
    /// 指针下没有被其他部件遮住的画布及其所在的页面。
    fn canvas_here(&self) -> Option<(DocumentId, u64)> {
        if !self.has_canvases() {
            return None;
        }
        let (x, y) = self.pointer.mouse;
        let doc = self.page_at(x, y).or_else(|| self.docked_page_at(x, y))?;
        let view = self.canvas_at(doc, (x, y))?;
        let open = !self.overlay_covers(x, y)
            && !self.panel_covers(x, y)
            && !self.on_diagram_view(x, y)
            && matches!(
                self.target_at(x, y),
                Target::None | Target::Editor | Target::Tree(_)
            );
        open.then_some((doc, view))
    }

    /// 触摸拖动是否交给指针下的画布，否则滚动页面。
    pub(in crate::app) fn canvas_takes_touch(&self) -> bool {
        self.canvas_here()
            .is_some_and(|(_, view)| self.canvas_scrolls(view))
    }

    /// 按键落在画布上时开始拖动，返回是否已处理。
    pub(super) fn press_canvas(&mut self, button: MouseButton) -> bool {
        let Some((doc, view)) = self.canvas_here() else {
            return false;
        };
        let (x, y) = self.pointer.mouse;
        let l = self.layout;
        if self.preview_page().is_some() && (l.editor.contains(x, y) || l.split.contains(x, y)) {
            self.focus_preview(self.preview_page_area().contains(x, y));
        }
        self.page_interaction(Some(doc));
        self.settle_outside_press(&Target::Editor);
        let clicks = if button == MouseButton::Left {
            self.click_count(x, y)
        } else {
            1
        };
        self.canvas_down(view, button, clicks);
        true
    }

    /// 全部按键松开后结束拖动。
    pub(super) fn release_canvas(&mut self, button: MouseButton) {
        if self.canvas_up(button) {
            self.pointer.drag = Drag::None;
            self.refresh_pointer_hover();
            self.update_cursor_icon();
        }
        self.finish_press(button);
    }

    /// 没有拖动时把指针的移动交给声明了 `hover` 的画布。
    pub(super) fn hover_canvas(&mut self) {
        if self.pointer.drag != Drag::None || !self.has_canvases() {
            return;
        }
        self.in_hovered_pane(|app| {
            if let Some((_, view)) = app.canvas_here()
                && app.canvas_hovers(view)
            {
                app.canvas_hover(view);
            }
        });
    }

    /// 把滚轮事件交给指针下的画布，按住 `Ctrl` 或 `⌘` 时改为缩放，返回是否已处理。
    ///
    /// 触控板的一次手势归画布还是页面、滚动还是缩放，都在手势开始时确定。
    pub(super) fn wheel_canvas(
        &mut self,
        delta: MouseScrollDelta,
        continuous: bool,
        fresh: bool,
    ) -> bool {
        if !self.has_canvases() {
            return false;
        }
        if !continuous || fresh {
            let keys = self.pointer.modifiers;
            let zoom = keys.control_key() || keys.super_key();
            let here = (self.canvas_here())
                .filter(|&(_, view)| zoom || self.canvas_scrolls(view))
                .map(|(doc, view)| (doc, view, zoom));
            self.set_canvas_gesture(here);
        }
        let Some((doc, view, zoom)) = self.canvas_gesture() else {
            return false;
        };
        let (x, y) = self.pointer.mouse;
        if !self.canvas_alive(view)
            || self.overlay_covers(x, y)
            || self.panel_covers(x, y)
            || self.on_diagram_view(x, y)
        {
            self.set_canvas_gesture(None);
            return false;
        }
        self.dismiss_hint();
        self.dismiss_lsp_hover();
        self.page_interaction(Some(doc));
        let (dx, dy) = self.wheel_distance(delta, continuous);
        if !zoom {
            self.canvas_scroll(view, (-dx, -dy));
            return true;
        }
        // 触控板缩放手势的惯性尾段期间已松开 `Ctrl`/`⌘` 时不再继续缩放。
        let keys = self.pointer.modifiers;
        if continuous && !fresh && !(keys.control_key() || keys.super_key()) {
            return true;
        }
        let steps = match delta {
            MouseScrollDelta::LineDelta(_, 0.0) => 0.0,
            // macOS 按滚动速度给出不足一格的量，每个事件按一格计。
            MouseScrollDelta::LineDelta(_, y) if cfg!(target_os = "macos") => y.signum(),
            MouseScrollDelta::LineDelta(_, y) => y,
            MouseScrollDelta::PixelDelta(_) => dy / ZOOM_WHEEL_PIXELS,
        };
        self.canvas_zoom(view, ZOOM_STEP.powf(steps));
        true
    }

    /// 把双指捏合交给指针下的画布，返回是否已处理。
    pub(super) fn pinch_canvas(&mut self, delta: f32) -> bool {
        let Some((doc, view)) = self.canvas_here() else {
            return false;
        };
        self.page_interaction(Some(doc));
        self.canvas_zoom(view, 1.0 + delta);
        true
    }
}
