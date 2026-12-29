//! 鼠标：悬停、点击、拖动和滚轮。
//!
//! 绘制每帧把可点击的区域记入 `*_hits` 表（标签、文件树、编辑区、按钮等），鼠标事件按当前
//! 焦点和这些表找到目标。拖动包括标签排序、文件树拖动、滚动条和文本选区。

mod canvas;
mod click;
mod cursor;
mod drag;
mod regions;
mod shortcut;
mod target;
mod text_drag;

use target::*;

/// 保留按下时的坐标和动作，页面按钮还要核对文档、标识和地址。
pub(in crate::app) struct DeferredPress {
    pub(in crate::app) at: (f32, f32),
    target: Target,
    page: Option<crate::app::plugins::page_input::PageHit>,
    /// 按在页面的树形列表上时所按的项。
    row: Option<crate::app::plugins::page_input::PageItem>,
}

use std::time::Instant;

use winit::event::{MouseButton, MouseScrollDelta, TouchPhase};
use winit::window::CursorIcon;

use winc_core::{Lines, Selection, movement};

use crate::app::{
    App, Click, DOUBLE_CLICK, Drag, Focus, Hover, MenuCommand, TreeDrag, WindowControl,
    resize_cursor, tree_max_scroll,
};
use winc_layout::{
    RowAction, Scrollbar, SettingControl, SettingsPart, SidebarView, hit, hscrollbar_thumb,
    scroll_for_thumb, scrollbar_thumb, settings_thumb, settings_track,
};
use winc_theme::*;

/// 触控板调整字号时，每调整一档所需的滚动距离（逻辑像素）。
///
/// 取自调参，只影响触控板调整字号的灵敏度。
pub(in crate::app) const ZOOM_WHEEL_PIXELS: f32 = 48.0;

/// 双指捏合调整字号时，每调整一档所需的相对缩放量。
///
/// 取自调参，只影响捏合调整字号的灵敏度。
const FONT_PINCH_STEP: f32 = 0.1;

impl App {
    /// 处理鼠标按键 `button` 松开：结束拖动，并在需要时关闭标签或执行窗口按钮。
    ///
    /// 左键按在关闭按钮上、或中键按在标签上之后，松开时鼠标仍在同一个标签上才关闭该标签；
    /// 左键按在窗口按钮上之后，松开时鼠标仍在同一个按钮上才执行该按钮。
    pub(in crate::app) fn on_mouse_up(&mut self, button: MouseButton) {
        if self.pointer.drag == Drag::PageCanvas {
            return self.release_canvas(button);
        }
        if button == MouseButton::Left && self.alert_mouse_up() {
            return;
        }
        if self.popup_mouse_up(button) {
            return;
        }
        if button == MouseButton::Left {
            if let Drag::PageText { doc, code: None } = self.pointer.drag {
                self.release_document(doc)
            }
            self.release_button();
            if let Drag::PageSlider { doc, rect, high } = self.pointer.drag {
                self.drag_page_slider(doc, rect, high, true);
            }
        }
        if button == MouseButton::Left && self.release_settings_plugin_button() {
            self.finish_press(button);
            return;
        }
        if button == MouseButton::Left && self.lsp_tip_mouse_up() {
            self.update_cursor_icon();
            return;
        }
        // 「未提交的更改」中按下时交给了某一段：松开也交给它。
        if self.combined_mouse_up(button) {
            self.finish_press(button);
            return;
        }
        // 拖动标签时悬停目标被清除，松开后重新判断鼠标下方的部件。
        let was_tab = self.tab_dragging();
        self.pointer.drag_scrolled_at = None;
        if button == MouseButton::Left {
            self.diagram_view_mouse_up();
        }
        if button == MouseButton::Left {
            self.release_tree_item();
            self.release_commit_item();
            self.release_tab();
        }

        if matches!(button, MouseButton::Left | MouseButton::Middle)
            && let Some(id) = self.pointer.close_pressed.take()
            && let Some((index, _)) = self.tab_at(self.pointer.mouse.0, self.pointer.mouse.1)
            && self.editor.documents.get(index).is_some_and(|d| d.id == id)
        {
            // 固定的标签上左键点图钉是取消固定。
            if button == MouseButton::Left && self.editor.documents[index].is_pinned() {
                self.pin_tabs(&[index], false);
            } else {
                self.tabs.width_lock = self.tabs.widths.get(index).map(|&w| (index, w));
                self.close_tab(index);
            }
        }

        if button == MouseButton::Left
            && let Some(control) = self.pointer.control_pressed.take()
            && self.window_control_at(self.pointer.mouse.0, self.pointer.mouse.1) == Some(control)
        {
            self.press_window_control(control);
        }

        self.terminal_mouse_up();
        self.release_terminal_tab();
        if let Drag::AuxTab { tab, moving, .. } = self.pointer.drag {
            self.pointer.drag = Drag::None;
            let (x, y) = self.pointer.mouse;
            match self.aux_drop_at(tab, x, y).filter(|_| moving) {
                Some((drop, _)) => self.drop_aux_tab(tab, drop),
                // 没有拖动：按在文件树下方大纲的标题行上是展开或收起。
                None if !moving && tab == crate::app::AuxTab::Outline && !self.outline_docked() => {
                    self.toggle_outline_section();
                }
                None => {}
            }
            self.request_redraw();
        }
        // 拖动块时松开左键放下；松开其他按键时取消拖动，不改写原文。
        let was_block = matches!(self.pointer.drag, Drag::MarkdownBlock);
        if was_block && button == MouseButton::Left {
            self.finish_markdown_block_drag();
        } else if was_block {
            self.cancel_markdown_block_drag();
        }
        let was_scrollbar = matches!(self.pointer.drag, Drag::Scrollbar { .. });
        let was_diff_split = matches!(self.pointer.drag, Drag::DiffSplit { .. });
        let was_divider = matches!(
            self.pointer.drag,
            Drag::Splitter { .. }
                | Drag::TerminalDivider { .. }
                | Drag::PluginPanelDivider { .. }
                | Drag::GitPanelDivider { .. }
                | Drag::SplitDivider { .. }
                | Drag::MarkdownTocDivider { .. }
                | Drag::PaneDivider { .. }
                | Drag::TerminalSplit { .. }
                | Drag::TerminalGroupSplit { .. }
                | Drag::TerminalListEdge { .. }
                | Drag::OutlineDivider { .. }
                | Drag::SectionDivider { .. }
                | Drag::CommitDrawerDivider { .. }
                | Drag::MavenDivider { .. }
        );
        if matches!(self.pointer.drag, Drag::TerminalDivider { .. }) {
            self.terminal_dragging(false);
            self.remember_session();
        }
        if matches!(self.pointer.drag, Drag::ImageResize) {
            self.finish_image_resize();
        }
        if button == MouseButton::Left && matches!(self.pointer.drag, Drag::MarkdownText) {
            self.offer_selection_toolbar();
        }
        // 拖动文字时放下的位置按拖动状态计算，在结束拖动之前取得；文档在拖动期间改变时不放下。
        self.end_stale_text_drag();
        let (text_drag, dropped) = (self.pointer.drag, self.text_drop());
        self.end_pointer_drag();
        if let Drag::MoveText { at, .. } = text_drag {
            self.release_text_drag(at, dropped);
        }
        // 拖动分隔条期间不重新断行（`sync_wrap`）；松开后重绘，重绘前的布局按最终宽度断行。
        if was_divider {
            self.request_redraw();
        }
        // 松开连接带后重绘，去掉拖动时的强调色竖线。
        if was_diff_split {
            self.request_redraw();
        }
        if was_scrollbar || was_tab || was_block || was_diff_split {
            self.refresh_pointer_hover();
        }
        self.update_cursor_icon();
        self.finish_press(button);
    }

    /// (`x`, `y`) 处是否盖着浮在编辑区和面板上面的东西：提示框、菜单、表单对话框、设置和命令
    /// 面板。滚轮先交给它们（见 [`App::scroll_target_at`]）。
    fn covered_by_overlay(&self, x: f32, y: f32) -> bool {
        self.overlays.alert.is_some()
            || self.overlays.project_icon_dialog.is_some()
            || self.overlays.plugin_input.is_some()
            || self.popup().is_some()
            || self.overlays.form_dialog.is_some()
            || self.settings.open
            || (self.overlays.picker.open && self.layout.picker.contains(x, y))
    }

    /// 处理窗口的滚轮事件：按住主修饰键时调整字号（见 [`Self::wheel_zoom`]），否则滚动。
    ///
    /// 触控板的手势阶段 `phase` 用于区分两次手势：调整字号与滚动的方向都在手势开始时确定。
    pub(in crate::app) fn on_wheel_event(&mut self, delta: MouseScrollDelta, phase: TouchPhase) {
        if self.plugins.is_some() {
            self.page_interaction(None);
        }
        let (continuous, fresh) = self.note_wheel_gesture(delta, phase);
        // 按住修饰键转动滚轮不算单按修饰键。触控板的惯性事件在手指离开后仍会到达，不计入。
        if !continuous {
            self.input.taps = Default::default();
        }
        let (x, y) = self.pointer.mouse;
        // 可以滚动的语言提示卡片在鼠标下：滚动卡片，卡片保持显示。触控板的手势只在开始于卡片上时
        // 滚动卡片：开始于别处的手势（含惯性滚动）途中，卡片可能出现在指针下。
        let covered = self.covered_by_overlay(x, y);
        let tip = if covered { None } else { self.lsp_tip_at(x, y) };
        let scrollable = tip.is_some_and(|i| self.hits.lsp_tips[i].max_scroll() > 0.0);
        if fresh {
            self.scroll.wheel.on_tip = scrollable;
        }
        if let Some(i) = tip {
            if scrollable && (!continuous || self.scroll.wheel.on_tip) {
                self.lsp_tip_wheel(i, delta, continuous);
            }
            return;
        }
        // 诊断卡片和追溯卡片也接收滚轮，避免滚动下方的编辑区。
        if !covered
            && ((self.hits.lsp_diagnostic_card).is_some_and(|card| card.zone.contains(x, y))
                || (self.hits.blame_card).is_some_and(|card| card.card.contains(x, y)))
        {
            return;
        }
        self.dismiss_hover_card();
        if self.git.log.refs_popover.is_some() && !covered {
            let dy = match delta {
                MouseScrollDelta::LineDelta(_, lines) => {
                    lines * 3.0 * crate::app::PICKER_ROW * self.wheel_sensitivity(continuous)
                }
                MouseScrollDelta::PixelDelta(p) => {
                    let scale =
                        (self.frame.renderer.as_ref()).map_or(1.0, |renderer| renderer.scale());
                    p.y as f32 / scale
                }
            };
            if self.scroll_log_refs_popover(x, y, dy) {
                return;
            }
        }
        // 在文件中查找的对话框（或辅助栏的「搜索」）在鼠标下、上面没有盖着别的东西时才交给它：
        // 设置、对话框、提示框、菜单和命令面板都在它上面。
        let search =
            self.search_dialog_part_at(x, y).is_some() || self.docked_part_at(x, y).is_some();
        if search && !covered {
            let (dx, dy) = match delta {
                MouseScrollDelta::LineDelta(cols, lines) => {
                    let line = 3.0 * crate::app::PICKER_ROW * self.wheel_sensitivity(continuous);
                    (cols * line, -lines * line)
                }
                MouseScrollDelta::PixelDelta(p) => {
                    let scale =
                        (self.frame.renderer.as_ref()).map_or(1.0, |renderer| renderer.scale());
                    (p.x as f32 / scale, -(p.y as f32) / scale)
                }
            };
            // 预览的代码上横向滚动（鼠标滚轮按住 `Shift`）滚动代码，其余滚动结果列表。
            let on_code = (self.hits.search_preview).is_some_and(|p| p.area.contains(x, y));
            let shifted = on_code && self.pointer.modifiers.shift_key() && !continuous && dx == 0.0;
            let (dx, dy) = if shifted { (-dy, 0.0) } else { (dx, dy) };
            if !(on_code && dx.abs() > dy.abs() && self.scroll_search_preview(dx)) {
                self.scroll_search_dialog(dy);
            }
            return;
        }
        let wheel = move |app: &mut App| {
            if !app.wheel_canvas(delta, continuous, fresh) && !app.wheel_zoom(delta, fresh) {
                app.scroll_by_wheel(delta, true);
            }
        };
        // 在前台以外的窗格上滚动：滚动或缩放那个窗格，前台不变。
        let (x, y) = self.pointer.mouse;
        if let Some(pane) = self.background_pane_at(x, y) {
            self.with_pane(pane, wheel);
            self.refresh_pointer_hover();
            self.request_redraw();
            self.pace_wheel_frame();
        } else if let Some(group) = self.terminal_group_at(x, y) {
            self.with_terminal_group(group, |app| {
                if let Some(at) = app.terminal_pane_at(x, y) {
                    app.with_terminal_pane(at, wheel);
                } else {
                    wheel(app);
                }
            });
            self.request_redraw();
            self.pace_wheel_frame();
        } else {
            wheel(self);
        }
    }

    /// 只按住主修饰键滚动时，调整鼠标所在的编辑区或终端的字号，或缩放 PDF、图片，
    /// 返回事件是否已处理。
    ///
    /// 触控板的一次手势是否调整字号在手势开始时确定：滚动途中按下修饰键仍是滚动，调整途中
    /// 松开修饰键后余下的滚动量丢弃。每个事件至多调整一档。`fresh` 表示触控板开始了新的手势。
    fn wheel_zoom(&mut self, delta: MouseScrollDelta, fresh: bool) -> bool {
        let keys = self.pointer.modifiers;
        let held = self.config.wheel_zoom != Some(false)
            && self.command_held()
            && keys.control_key() != keys.super_key()
            && !keys.shift_key()
            && !keys.alt_key();
        let (x, y) = self.pointer.mouse;
        // 全屏查看的图自行缩放，浮层下面的内容不缩放：都交给滚动处理。
        let zoomed = match self.target_at(x, y) {
            _ if self.on_diagram_view(x, y) || self.overlay_covers(x, y) => None,
            Target::Editor if self.on_pdf_body() => Some(Zoomed::Pdf),
            Target::Picture => Some(Zoomed::Picture),
            Target::MarkdownText(_) => Some(Zoomed::Markdown),
            Target::Editor | Target::Gutter | Target::Breakpoint(_) => Some(Zoomed::Editor),
            Target::Terminal | Target::TerminalBlock(_) => Some(Zoomed::Terminal),
            _ => None,
        };
        let amount = match delta {
            MouseScrollDelta::LineDelta(_, y) => {
                if !held || zoomed.is_none() {
                    self.scroll.wheel.zoom = 0.0;
                    return false;
                }
                // macOS 按滚动速度给出不足一格的量，每个事件按一格计。
                if cfg!(target_os = "macos") {
                    y.signum()
                } else {
                    y
                }
            }
            MouseScrollDelta::PixelDelta(delta) => {
                if fresh {
                    self.scroll.wheel.zooming = held && zoomed.is_some();
                    self.scroll.wheel.zoom = 0.0;
                }
                if !self.scroll.wheel.zooming {
                    return false;
                }
                if !held {
                    return true;
                }
                let scale = self
                    .frame
                    .renderer
                    .as_ref()
                    .map_or(1.0, |renderer| renderer.scale());
                delta.y as f32 / scale / ZOOM_WHEEL_PIXELS
            }
        };
        let Some(zoomed) = zoomed else {
            return true;
        };
        self.scroll.wheel.zoom += amount;
        if self.scroll.wheel.zoom.abs() >= 1.0 {
            let up = self.scroll.wheel.zoom > 0.0;
            self.scroll.wheel.zoom = 0.0;
            self.dismiss_hint();
            if zoomed == Zoomed::Editor
                && self.plugins.is_some()
                && self.document_zoom(None, Some(if up { 0.25 } else { -0.2 }))
            {
                return true;
            }
            self.zoom_target(zoomed, up);
        }
        true
    }

    /// 鼠标所在的编辑区、终端或 Markdown 预览，用于双指捏合调整字号；其他位置返回 `None`。
    fn pinch_text_target(&self) -> Option<Zoomed> {
        match self.target_at(self.pointer.mouse.0, self.pointer.mouse.1) {
            Target::MarkdownText(_) => Some(Zoomed::Markdown),
            Target::Editor if self.on_pdf_body() => None,
            Target::Editor | Target::Gutter | Target::Breakpoint(_) => Some(Zoomed::Editor),
            Target::Terminal | Target::TerminalBlock(_) => Some(Zoomed::Terminal),
            _ => None,
        }
    }

    /// 处理双指捏合 `delta`（放大为正，相对变化）：交给鼠标所在的图、PDF、图片，或调整编辑区、
    /// 终端、Markdown 预览的字号。被浮层遮住时不处理。
    pub(in crate::app) fn pinch(&mut self, delta: f32) {
        if self.diagram_view_pinch(delta) {
            return;
        }
        let (x, y) = self.pointer.mouse;
        if self.overlay_covers(x, y) {
            return;
        }
        if let Some(pane) = self.background_pane_at(x, y) {
            self.with_pane(pane, |app| app.pinch_in_pane(delta));
            self.refresh_pointer_hover();
            self.request_redraw();
        } else {
            self.pinch_in_pane(delta);
        }
    }

    fn pinch_in_pane(&mut self, delta: f32) {
        if self.plugins.is_some()
            && (self.pinch_canvas(delta) || self.document_zoom(None, Some(delta)))
        {
            return;
        }
        self.pdf_pinch(delta);
        self.picture_pinch(delta);
        self.pinch_text(delta);
    }

    /// 鼠标在编辑区、终端或 Markdown 预览上时，累计满 [`FONT_PINCH_STEP`] 调整一档字号；
    /// 返回事件是否已处理。
    fn pinch_text(&mut self, delta: f32) -> bool {
        let Some(zoomed) = self.pinch_text_target() else {
            self.scroll.wheel.pinch = 0.0;
            return false;
        };
        self.scroll.wheel.pinch += delta;
        if self.scroll.wheel.pinch.abs() >= FONT_PINCH_STEP {
            let up = self.scroll.wheel.pinch > 0.0;
            self.scroll.wheel.pinch = 0.0;
            self.dismiss_hint();
            self.zoom_target(zoomed, up);
        }
        true
    }

    /// 把 `zoomed` 放大（`up`）或缩小一档。
    fn zoom_target(&mut self, zoomed: Zoomed, up: bool) {
        // PDF 和图片缩放时鼠标处的内容保持在原位。
        match zoomed {
            Zoomed::Pdf => drop(self.zoom_pdf(Some(up), Some(self.pointer.mouse))),
            Zoomed::Picture => drop(self.zoom_picture(Some(up), Some(self.pointer.mouse))),
            Zoomed::Editor | Zoomed::Terminal | Zoomed::Markdown => {}
        }
        if zoomed == Zoomed::Markdown {
            self.settings_adjust(winc_layout::Setting::MarkdownSize, up);
            return;
        }
        if matches!(zoomed, Zoomed::Pdf | Zoomed::Picture) {
            return;
        }
        // 调整字号会把光标滚入视野；这里保持编辑区顶部的行不变。
        let top = self.editor.active().map(|doc| doc.scroll_line);
        self.step_font_size_in(zoomed == Zoomed::Terminal, Some(up));
        if let Some(top) = top {
            self.set_active_scroll(top);
            self.clamp_scroll();
        }
    }

    /// 同时结束指针和页面上的滑钮拖动。
    pub(in crate::app) fn end_pointer_drag(&mut self) {
        self.remember_dragged_size();
        if let Drag::PageSlider { doc, .. } = self.pointer.drag
            && let Some(page) = self.plugin_page_mut(doc)
        {
            page.controls.drag = None;
        }
        self.pointer.drag = Drag::None;
        self.apply_due_panel_sizes();
    }
}

/// 按住主修饰键滚动时调整的对象。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Zoomed {
    Editor,
    Terminal,
    Markdown,
    Pdf,
    Picture,
}
