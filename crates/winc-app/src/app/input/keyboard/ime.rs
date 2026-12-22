//! 输入法组字、提交及候选窗的定位。

use winit::dpi::{LogicalPosition, LogicalSize};
use winit::event::Ime;

use super::*;

impl App {
    /// 处理输入法事件 `ime`。
    ///
    /// 组字中的文本（`Preedit`）和其中的光标暂存起来用于显示。提交的文本（`Commit`）插入焦点
    /// 所在的编辑区或输入框。
    pub(in crate::app) fn on_ime(&mut self, ime: Ime) {
        // 输入法每次启用时清除此前告知的候选窗位置（Wayland 上窗口获得键盘焦点即重新启用），
        // 下一帧重新告知。
        if matches!(ime, Ime::Enabled) {
            self.ime.last_area = None;
        }
        // 窗口内的提示框拦截按键时，输入法的文字同样不交给它下面的编辑区和输入框。
        if self.overlays.alert.is_some() {
            return;
        }
        if matches!(ime, Ime::Preedit(..) | Ime::Commit(_)) {
            self.dismiss_hover_card();
            self.dismiss_lsp_hover();
        }
        match ime {
            // 组字文字只属于焦点所在的一处，另一处的清空。
            Ime::Preedit(text, cursor) => {
                self.ime.preedit_cursor = cursor.map(|(_, end)| end);
                if self.focus.is_field() {
                    self.ime.field_preedit = text;
                    self.ime.preedit.clear();
                } else {
                    // 尚未在预览上点击就开始组字时，预览同样显示光标和组字文字。
                    if !text.is_empty() && self.focus == Focus::Editor && self.markdown_live() {
                        self.start_live_editing();
                    }
                    let starting = self.ime.preedit.is_empty() && !text.is_empty();
                    self.ime.preedit = text;
                    self.ime.field_preedit.clear();
                    // 全选后光标可能在文末，首帧就要让组字起点和候选窗可见。
                    if starting
                        && let Some(doc) = self.editor.active()
                        && let Some(sel) = self.preedit_selection(doc)
                    {
                        self.scroll.glide = None;
                        self.reveal_position(Some(sel.from()));
                    }
                }
            }
            Ime::Commit(text) => {
                self.ime.clear_preedit();
                self.scroll.keyed = true;

                if self.table_filter_commit(&text) {
                    self.request_redraw();
                    return;
                }
                let focus = self.focus;
                match focus {
                    focus if focus.is_field() => self.edit_field(|field| field.insert(&text)),
                    Focus::Editor if self.diff_edit_text(&text) => {}
                    Focus::Editor => self.insert_typed_text(text),
                    Focus::Terminal => self.terminal_commit(&text),
                    _ => {}
                }
            }
            Ime::Disabled => self.ime.clear_preedit(),
            Ime::Enabled => {}
        }

        self.request_redraw();
    }

    /// 普通文本区中由组字暂时覆盖的选区，绘制和滚动共用同一起点。
    pub(crate) fn preedit_selection(&self, doc: &winc_editor::Document) -> Option<Selection> {
        (!self.preedit_at(Focus::Editor).is_empty()
            && !doc.selection.is_empty()
            && doc.shows_text()
            && doc.readonly_reason().is_none()
            && doc
                .current_columns(doc.tab_width(self.editor.tab_width))
                .is_none())
        .then_some(doc.selection)
    }

    /// 返回输入法在组字文字 `text` 中的光标（字节偏移）。输入法要求隐藏光标，或位置不在 `text`
    /// 的字符边界上时为 `None`。
    pub(crate) fn preedit_cursor(&self, text: &str) -> Option<usize> {
        self.ime
            .preedit_cursor
            .filter(|&at| text.is_char_boundary(at))
    }

    /// 输入法正在组字的文字，只在焦点位于 `focus` 时返回。
    ///
    /// 组字文字显示在焦点所在的一处：编辑区、可编辑的预览和终端都读取同一份文字，各自只在
    /// 持有焦点时显示。
    pub(crate) fn preedit_at(&self, focus: Focus) -> &str {
        if self.focus == focus {
            &self.ime.preedit
        } else {
            ""
        }
    }

    /// 焦点所在的位置是否可以输入文字：输入框、未结束的终端，或者可以编辑文字的文档（含光标
    /// 位于差异中）。输入法只在这些位置生效。
    ///
    /// Vim 模式下只有插入模式可以输入文字：其余模式停用输入法，按键以字符送达。查找对话框处于
    /// 普通模式时同样如此。
    pub(in crate::app) fn takes_text(&self) -> bool {
        // 提示框接管按键，底下的输入位置保留到关闭后再恢复。
        if self.overlays.alert.is_some() {
            return false;
        }
        if self.table_filter_open() {
            return true;
        }
        match self.focus {
            Focus::SearchDialog | Focus::SearchMask if self.search_dialog_normal() => false,
            Focus::Terminal => self.terminal.tab().is_some_and(|t| t.ended.is_none()),
            Focus::Editor
                if self
                    .vim_mode()
                    .is_some_and(|mode| mode != winc_vim::Mode::Insert) =>
            {
                false
            }
            Focus::Editor => self.editor.active().is_some_and(|doc| {
                let diff = doc.diff.as_deref();
                doc.edits_text()
                    || diff.is_some_and(|v| v.editing.is_some() || v.read_caret().is_some())
            }),
            focus => focus.is_field(),
        }
    }

    /// 只向当前窗口的输入法提供正文；输入框、预览和模态提示框均不公开底下的文字。
    #[cfg(target_os = "macos")]
    pub(in crate::app) fn update_input_context(&self) {
        let Some(context) = &self.ime.context else {
            return;
        };
        let editor = if self.window.focused
            && !self.window.hidden
            && self.focus == Focus::Editor
            && !self.settings.open
            && !self.overlays.has_dialog()
            && self.input.pending_chord.is_none()
            && self.takes_text()
            && !self.markdown_focused()
            && !self.table_filter_open()
        {
            self.editor
                .active()
                .filter(|doc| doc.edits_text() && doc.text_editable())
                .and_then(|doc| Some((doc.text().rope()?, doc.selection)))
        } else {
            None
        };
        context.update(editor);
    }

    /// 让输入法的状态与焦点一致，并把候选窗的位置（`ImeState::cursor`，逻辑像素）同步给窗口。
    ///
    /// 焦点不在可以输入文字的位置时停用输入法：按键按原样送达，不进入组字，候选窗也不会出现在
    /// 上一次输入的位置。位置没有变化时不重复设置。窗口按系统的逻辑坐标接收位置，界面的逻辑
    /// 像素乘以界面缩放倍数后传入。
    pub(in crate::app) fn update_ime_area(&mut self) {
        // 等待两段组合键的第二段时同样停用：第二段的字母键不进入组字。
        let allowed = self.takes_text() && self.input.pending_chord.is_none();
        #[cfg(all(unix, not(target_os = "macos")))]
        let xim_handled = if let Some(window) = &self.window.handle {
            let switched = self.ime.last_focus != Some(self.focus);
            self.ime.last_focus = Some(self.focus);
            let zoom = self.zoom();
            let area = allowed.then_some(self.ime.cursor).flatten().map(|area| {
                cpui_render::Rect::new(area.x * zoom, area.y * zoom, area.w * zoom, area.h * zoom)
            });
            crate::x11::xim::sync(window, allowed, area, switched)
        } else {
            false
        };
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let xim_handled = false;

        if !allowed {
            if !self.ime.preedit.is_empty() || !self.ime.field_preedit.is_empty() {
                self.request_redraw();
            }
            self.ime.clear_preedit();
        }
        if xim_handled {
            // 保持 winit 侧缓存为空：若 XIM 连接中途断开并回退到 winit，下一帧会重新启用并定位。
            self.ime.allowed = None;
            self.ime.last_area = None;
            return;
        }

        if self.ime.allowed != Some(allowed)
            && let Some(window) = &self.window.handle
        {
            window.set_ime_allowed(allowed);
            self.ime.allowed = Some(allowed);
            // 重新启用后再告知一次候选窗的位置。
            self.ime.last_area = None;
        }
        if !allowed {
            return;
        }
        if let (Some(area), Some(window)) = (self.ime.cursor, &self.window.handle)
            && self.ime.last_area != Some(area)
        {
            self.ime.last_area = Some(area);
            let zoom = f64::from(self.zoom());
            let position = LogicalPosition::new(f64::from(area.x) * zoom, f64::from(area.y) * zoom);
            window.set_ime_cursor_area(
                position,
                LogicalSize::new(f64::from(area.w) * zoom, f64::from(area.h) * zoom),
            );
            #[cfg(windows)]
            crate::windows::set_ime_composition_position(window, position);
        }
    }

    /// 收取 X11 XIM 产生的输入法事件（组字、提交与未被输入法消费的按键）并分发。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(in crate::app) fn poll_xim(&mut self) {
        let Some(window) = self.window.handle.clone() else {
            return;
        };
        for event in crate::x11::xim::take_events(&window) {
            match event {
                crate::x11::xim::XimEvent::Ime(ime) => self.on_ime(ime),
                crate::x11::xim::XimEvent::Key(key) => self.on_key(&key),
            }
        }
    }

    /// 轮询 X11 XIM 连接以接收输入法回包（未消费按键、组字、鼠标点击候选词提交）。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(in crate::app) fn xim_tick(&mut self, now: Instant) -> Option<Instant> {
        if crate::x11::xim::poll() {
            self.poll_xim();
        }
        crate::x11::xim::poll_interval().map(|delay| now + delay)
    }
}

/// 输入法的状态：正在组字的文字，以及候选框的定位。
#[derive(Default)]
pub struct ImeState {
    /// 供当前窗口的输入法查询的文档快照。
    #[cfg(target_os = "macos")]
    pub(in crate::app) context: Option<std::rc::Rc<crate::macos::InputContext>>,
    /// 上一次同步 X11 XIM 时的焦点区域，用于切换输入框时重置组字。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(in crate::app) last_focus: Option<Focus>,
    /// 编辑区中输入法正在组字的文字。
    pub preedit: String,
    /// 输入框中输入法正在组字的文字。
    pub field_preedit: String,
    /// 输入法在组字文字中的光标（字节偏移）。报告的是一段范围时取其终点，要求隐藏光标时
    /// 为 `None`。
    pub(crate) preedit_cursor: Option<usize>,
    /// 输入法候选框应出现的位置。
    pub(crate) cursor: Option<cpui_render::Rect>,
    /// 上一次告知窗口的候选区域。
    pub(in crate::app) last_area: Option<cpui_render::Rect>,
    /// 上一次告知窗口的输入法是否启用，尚未告知时为 `None`。
    pub(in crate::app) allowed: Option<bool>,
}

impl ImeState {
    fn clear_preedit(&mut self) {
        self.preedit.clear();
        self.field_preedit.clear();
        self.preedit_cursor = None;
    }
}
