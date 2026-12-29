//! 调试面板：辅助栏中的一个标签，上方是工具栏，下方是调用栈、变量和输出三个列表。
//!
//! 面板在开始调试时打开，关闭它不会结束会话。面板不接受键盘焦点，单步执行时焦点留在编辑区。

use cpui_render::Rect;

use super::*;
use crate::app::input::context_menu::{MenuButton, MenuTarget, menu_below};
use crate::app::workspace::aux_tabs::AuxTab;
use winc_layout::DebugPane;
use winc_theme::{BAR_HEIGHT, TREE_ROW};

/// 面板中可以点击的位置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DebugHit {
    /// 配置的名字，按下时打开选择配置的菜单。
    Choose,
    /// 开始或继续。
    Start,
    Pause,
    Step(Step),
    Restart,
    Stop,
    /// 第几个会话。
    Session(usize),
    /// 第几个线程。
    Thread(usize),
    /// 第几个栈帧。
    Frame(usize),
    /// 变量列表中的第几行。
    Variable(usize),
    /// 悬停在变量行上时右端的复制按钮。
    CopyVariable(usize),
    /// 纵向布局下各子栏的标题行（点击折叠/展开）。
    PaneHeader(DebugPane),
    /// 子栏之间的可拖动分隔条（0 或 1）。
    Splitter(usize),
    /// 复制全部输出。
    CopyOutput,
    /// 清空全部输出。
    ClearOutput,
}

/// 面板的状态。
pub(crate) struct DebugPanel {
    /// 辅助栏中有调试标签。
    open: bool,
    /// 标签是所在面板正在显示的一个。
    pub in_panel: bool,
    /// 用户移到右侧（`true`）或下方的辅助栏，没有移动过时在默认面板。
    pub right: Option<bool>,
    /// 各列表的滚动位置（逻辑像素），顺序同 [`DebugPane::ALL`]。
    scroll: [f32; 3],
    /// 输出停在末尾，有新的输出时跟着滚动。
    follow: bool,
    /// 两条分隔条的位置比例（0..1），顺序为 [调用栈|变量, 变量|输出]。
    splits: [f32; 2],
    /// 纵向布局下各子栏是否折叠，顺序同 [`DebugPane::ALL`]。
    collapsed: [bool; 3],
}

impl Default for DebugPanel {
    fn default() -> Self {
        Self {
            open: false,
            in_panel: false,
            right: None,
            scroll: [0.0; 3],
            follow: true,
            splits: DEFAULT_SPLITS,
            collapsed: [false; 3],
        }
    }
}

/// 变量的提示中值的最大字符数。
const TIP_CHARS: usize = 400;
/// 列表中文字离两边的距离（逻辑像素）。
pub(crate) const PANE_PAD: f32 = 12.0;
/// 列表标题的高度（逻辑像素）。
pub(crate) const PANE_TITLE: f32 = 26.0;
/// 输出区上下留白（逻辑像素）。
pub(crate) const CONSOLE_PAD: f32 = 4.0;
/// 默认的三栏分割比例（调用栈 28%、变量 36%、输出 36%）。
const DEFAULT_SPLITS: [f32; 2] = [0.28, 0.64];
/// 每个展开子栏的最小尺寸（逻辑像素）。
const MIN_PANE: f32 = 84.0;
/// 分隔条可拖动命中区域的宽度/高度（逻辑像素）。
const SPLITTER_HIT: f32 = 6.0;

/// 面板各部分的位置。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DebugParts {
    /// 标签栏以下的整个面板。
    pub body: Rect,
    pub toolbar: Rect,
    /// 各列表连同标题，顺序同 [`DebugPane::ALL`]。
    pub panes: [Rect; 3],
    /// 两条可拖动分隔条的命中区域；纵向布局下相邻任一栏折叠时为 `None`。
    pub splitters: [Option<Rect>; 2],
    /// 三个列表并排，面板的高大于宽时上下排列。
    pub wide: bool,
}

impl DebugParts {
    /// 返回列表 `pane` 中各行所在的区域。
    pub fn list(&self, pane: DebugPane) -> Rect {
        let pane = self.panes[pane as usize];
        Rect::new(
            pane.x,
            pane.y + PANE_TITLE,
            pane.w,
            (pane.h - PANE_TITLE).max(0.0),
        )
    }
}

impl App {
    /// 辅助栏中是否有调试标签。
    pub(crate) fn debug_tab_open(&self) -> bool {
        self.debug.panel.open && self.debug_enabled()
    }

    /// 调试标签正在显示。
    pub(crate) fn debug_tab_shown(&self) -> bool {
        self.debug.panel.in_panel
            && self.debug_tab_open()
            && (self.terminal).dock_visible(self.aux_tab_dock(AuxTab::Debug))
    }

    /// 在辅助栏中显示调试面板，焦点不进入面板。
    pub(in crate::app) fn show_debug_tab(&mut self) {
        if !self.debug_enabled() {
            return;
        }
        self.debug.panel.open = true;
        if !self.debug_tab_shown() {
            self.show_passive_tab(AuxTab::Debug);
        }
    }

    /// 工具栏右端的调试面板开关：面板显示着时关闭，否则显示。
    pub(in crate::app) fn click_debug_button(&mut self) {
        if self.debug_tab_shown() {
            self.close_debug_tab();
        } else {
            self.show_debug_tab();
        }
    }

    /// 关闭调试标签，会话继续进行。
    pub(in crate::app) fn close_debug_tab(&mut self) {
        let shown = self.debug_tab_shown();
        let dock = self.aux_tab_dock(AuxTab::Debug);
        let open = std::mem::take(&mut self.debug.panel.open);
        self.debug.panel.in_panel = false;
        if shown || open && !self.terminal.dock_has_tabs(dock) {
            self.after_aux_tab_closed(dock);
        }
    }

    /// 返回调试面板各部分的位置。
    pub(crate) fn debug_parts(&self) -> DebugParts {
        let card = self.terminal_dock_card(self.aux_tab_dock(AuxTab::Debug));
        let top = card.y + crate::app::terminal::header_height(card);
        let body = Rect::new(card.x, top, card.w, (card.bottom() - top).max(0.0));
        let toolbar = Rect::new(body.x, body.y, body.w, BAR_HEIGHT);
        let rest = Rect::new(
            body.x,
            toolbar.bottom(),
            body.w,
            (body.h - BAR_HEIGHT).max(0.0),
        );
        let wide = rest.w > rest.h;
        let splits = self.debug.panel.splits;
        let (panes, splitters) = if wide {
            let length = rest.w;
            let min = MIN_PANE.min(length / 3.0);
            let c0 = (length * splits[0])
                .round()
                .clamp(min, (length - 2.0 * min).max(min));
            // 上界不小于下界，三等分的舍入误差不会使两者颠倒。
            let low = (c0 + min).min(length);
            let c1 = (length * splits[1])
                .round()
                .clamp(low, (length - min).max(low));
            let cuts = [0.0, c0, c1, length];
            let panes = std::array::from_fn(|i| {
                Rect::new(
                    rest.x + cuts[i],
                    rest.y,
                    (cuts[i + 1] - cuts[i]).max(0.0),
                    rest.h,
                )
            });
            let splitters = std::array::from_fn(|i| {
                Some(Rect::new(
                    rest.x + cuts[i + 1] - SPLITTER_HIT / 2.0,
                    rest.y,
                    SPLITTER_HIT,
                    rest.h,
                ))
            });
            (panes, splitters)
        } else {
            let collapsed = self.debug.panel.collapsed;
            let weights = [
                splits[0].max(0.05),
                (splits[1] - splits[0]).max(0.05),
                (1.0 - splits[1]).max(0.05),
            ];
            let collapsed_h = collapsed.iter().filter(|&&c| c).count() as f32 * PANE_TITLE;
            let free = (rest.h - collapsed_h).max(0.0);
            let total_w: f32 = (0..3).filter(|&i| !collapsed[i]).map(|i| weights[i]).sum();
            let mut heights = [PANE_TITLE; 3];
            let mut used = 0.0;
            let last_open = (0..3).rfind(|&i| !collapsed[i]);
            for i in 0..3 {
                if collapsed[i] {
                    heights[i] = PANE_TITLE;
                } else if Some(i) == last_open {
                    heights[i] = (free - used).max(0.0);
                } else {
                    let h = if total_w > 0.0 {
                        (free * (weights[i] / total_w)).round()
                    } else {
                        0.0
                    };
                    heights[i] = h;
                    used += h;
                }
            }
            let mut y = rest.y;
            let panes = std::array::from_fn(|i| {
                let rect = Rect::new(rest.x, y, rest.w, heights[i]);
                y += heights[i];
                rect
            });
            let splitters = std::array::from_fn(|i| {
                (!collapsed[i] && !collapsed[i + 1]).then(|| {
                    Rect::new(
                        rest.x,
                        panes[i + 1].y - SPLITTER_HIT / 2.0,
                        rest.w,
                        SPLITTER_HIT,
                    )
                })
            });
            (panes, splitters)
        };
        DebugParts {
            body,
            toolbar,
            panes,
            splitters,
            wide,
        }
    }

    /// 纵向布局下子栏 `pane` 是否处于折叠状态。
    pub(crate) fn debug_pane_collapsed(&self, pane: DebugPane) -> bool {
        !self.debug_parts().wide && self.debug.panel.collapsed[pane as usize]
    }

    /// 第 `index` 条分隔条是否正在被拖动。
    pub(crate) fn debug_splitter_dragging(&self, index: usize) -> bool {
        matches!(self.pointer.drag, crate::app::Drag::DebugSplitter(i) if i == index)
    }

    /// 拖动第 `index` 条分隔条（0 或 1），按当前指针位置更新三栏比例。
    pub(in crate::app) fn drag_debug_splitter(&mut self, index: usize, x: f32, y: f32) {
        if index > 1 {
            return;
        }
        let parts = self.debug_parts();
        let rest_top = parts.toolbar.bottom();
        let (origin, length, pos) = if parts.wide {
            (parts.body.x, parts.body.w, x)
        } else {
            let collapsed = self.debug.panel.collapsed;
            if collapsed[index] || collapsed[index + 1] {
                return;
            }
            let collapsed_before =
                (0..=index).filter(|&i| collapsed[i]).count() as f32 * PANE_TITLE;
            let collapsed_total = collapsed.iter().filter(|&&c| c).count() as f32 * PANE_TITLE;
            (
                rest_top + collapsed_before,
                (parts.body.bottom() - rest_top - collapsed_total).max(0.0),
                y,
            )
        };
        if length <= 1.0 {
            return;
        }
        let min_frac = (MIN_PANE / length).min(0.28);
        let mut target = ((pos - origin) / length).clamp(min_frac, 1.0 - min_frac);
        // 纵向布局只在展开的子栏之间分配高度，指针的比例换算为三栏总高中的比例。
        if !parts.wide {
            let [first, second] = self.debug.panel.splits;
            let collapsed = self.debug.panel.collapsed;
            if index == 0 && collapsed[2] {
                target *= second;
            } else if index == 1 && collapsed[0] {
                target = first + target * (1.0 - first);
            }
        }
        if index == 0 {
            let max = (self.debug.panel.splits[1] - min_frac).max(min_frac);
            self.debug.panel.splits[0] = target.min(max);
        } else {
            let min = (self.debug.panel.splits[0] + min_frac).min(1.0 - min_frac);
            self.debug.panel.splits[1] = target.max(min);
        }
        self.request_redraw();
    }

    /// 双击分隔条时还原默认的三栏比例。
    pub(in crate::app) fn reset_debug_splits(&mut self) {
        self.debug.panel.splits = DEFAULT_SPLITS;
        self.request_redraw();
    }

    /// 返回 (`x`, `y`) 所在的列表，不在面板的列表上时返回 `None`。
    pub(crate) fn debug_pane_at(&self, x: f32, y: f32) -> Option<DebugPane> {
        if !self.debug_tab_shown() {
            return None;
        }
        let parts = self.debug_parts();
        (DebugPane::ALL.into_iter()).find(|&pane| parts.list(pane).contains(x, y))
    }

    /// 返回输出中一行的高度。
    pub(crate) fn console_row(&self) -> f32 {
        self.fonts.line_height
    }

    /// 返回输出中一行能显示的格数。
    pub(crate) fn console_columns(&self) -> usize {
        let width = self.debug_parts().list(DebugPane::Console).w - 2.0 * PANE_PAD;
        ((width / self.metrics.cell).floor() as usize).max(1)
    }

    /// 返回列表 `pane` 全部内容的高度（逻辑像素）。
    pub(crate) fn debug_content(&self, pane: DebugPane) -> f32 {
        match pane {
            DebugPane::Stack => self.debug_rows().len() as f32 * TREE_ROW,
            DebugPane::Variables => self.debug_nodes().len() as f32 * TREE_ROW,
            DebugPane::Console => {
                if self.debug.console.is_empty() {
                    return 0.0;
                }
                let columns = self.console_columns();
                let rows: usize = (self.debug.console.iter())
                    .map(|line| line.rows(columns))
                    .sum();
                rows as f32 * self.console_row() + 2.0 * CONSOLE_PAD
            }
        }
    }

    /// 返回列表 `pane` 的最大滚动位置。
    pub(crate) fn debug_max_scroll(&self, pane: DebugPane) -> f32 {
        (self.debug_content(pane) - self.debug_parts().list(pane).h).max(0.0)
    }

    /// 返回列表 `pane` 的滚动位置，不超过内容的末尾。
    pub(crate) fn debug_scroll(&self, pane: DebugPane) -> f32 {
        let max = self.debug_max_scroll(pane);
        if pane == DebugPane::Console && self.debug.panel.follow {
            return max;
        }
        self.debug.panel.scroll[pane as usize].min(max)
    }

    /// 设置列表 `pane` 的滚动位置。
    pub(crate) fn set_debug_scroll(&mut self, pane: DebugPane, scroll: f32) {
        self.debug.panel.scroll[pane as usize] = scroll;
        if pane == DebugPane::Console {
            self.debug.panel.follow = scroll >= self.debug_max_scroll(pane) - 1.0;
        }
    }

    /// 返回调用栈列表的各行。
    pub(crate) fn debug_rows(&self) -> Vec<Row> {
        self.debug.rows()
    }

    /// 返回变量列表的各行。
    pub(crate) fn debug_nodes(&self) -> &[Node] {
        (self.debug.focused()).map_or(&[], |session| &session.nodes)
    }

    /// 列表 `pane` 的内容是否是上一次停下时的。
    pub(crate) fn debug_stale(&self, pane: DebugPane) -> bool {
        (self.debug.focused()).is_some_and(|session| match pane {
            DebugPane::Stack => session.stack_stale,
            DebugPane::Variables => session.variables_stale(),
            DebugPane::Console => false,
        })
    }

    /// 返回第 `index` 个会话的名字，以及它是否正在显示。
    pub(crate) fn debug_session(&self, index: usize) -> Option<(&str, bool)> {
        let session = self.debug.sessions.get(index)?;
        Some((&session.entry.config.name, self.debug.focus == index))
    }

    /// 第 `index` 个会话的程序是否停下。
    pub(crate) fn debug_session_stopped(&self, index: usize) -> bool {
        (self.debug.sessions.get(index)).is_some_and(|session| session.stopped())
    }

    /// 程序在终端中运行时，返回终端标签的名字。
    pub(crate) fn debug_terminal(&self) -> Option<String> {
        let session = self.debug.sessions.first()?;
        session.terminal.then(|| debuggee_tab(&session.entry))
    }

    /// 返回第 `index` 个线程的名字，以及它是否选中。
    pub(crate) fn debug_thread(&self, index: usize) -> Option<(&str, bool)> {
        let session = self.debug.focused()?;
        let thread = session.threads.get(index)?;
        Some((&thread.name, session.thread() == Some(thread.id)))
    }

    /// 返回第 `index` 个栈帧，以及它是否选中。
    pub(crate) fn debug_frame(&self, index: usize) -> Option<(&dap::Frame, bool)> {
        let session = self.debug.focused()?;
        Some((session.frames.get(index)?, session.frame == index))
    }

    /// 返回工具栏上配置的名字：会话进行中时是会话的配置，否则是选中的配置。
    pub(crate) fn debug_name(&self) -> Option<String> {
        if let Some(session) = self.debug.sessions.first() {
            return Some(session.entry.config.name.clone());
        }
        let mut choices = self.debug_choices();
        let index = self.debug_choice(&choices)?;
        Some(choices.swap_remove(index).config.name)
    }

    /// 返回鼠标停在 `hit` 上时的提示：按钮的名字和快捷键，或变量完整的值和类型。
    pub(crate) fn debug_tip(&self, hit: DebugHit) -> Option<String> {
        use winc_keymap::Action;
        let action = match hit {
            DebugHit::Start => Action::StartDebugging,
            DebugHit::Pause => Action::PauseDebugging,
            DebugHit::Step(Step::Over) => Action::StepOver,
            DebugHit::Step(Step::Into) => Action::StepInto,
            DebugHit::Step(Step::Out) => Action::StepOut,
            DebugHit::Restart => Action::RestartDebugging,
            DebugHit::Stop => Action::StopDebugging,
            DebugHit::Variable(index) => {
                let node = self
                    .debug_nodes()
                    .get(index)
                    .filter(|node| node.depth > 0)?;
                let mut value: String = node.value.chars().take(TIP_CHARS).collect();
                if value.len() < node.value.len() {
                    value.push('…');
                }
                return Some(match &node.kind {
                    Some(kind) => format!("{}: {kind} = {value}", node.name),
                    None => format!("{} = {value}", node.name),
                });
            }
            DebugHit::CopyVariable(_) => return Some(Action::Copy.title().to_owned()),
            DebugHit::CopyOutput => return Some(t!("debug-copy-output").to_owned()),
            DebugHit::ClearOutput => return Some(t!("debug-clear-output").to_owned()),
            DebugHit::Choose
            | DebugHit::Session(_)
            | DebugHit::Thread(_)
            | DebugHit::Frame(_)
            | DebugHit::PaneHeader(_)
            | DebugHit::Splitter(_) => {
                return None;
            }
        };
        Some(winc_layout::with_key(action.title(), Some(action)))
    }

    /// 按下面板中的一处。
    pub(in crate::app) fn press_debug(&mut self, x: f32, y: f32) {
        let Some(&(rect, hit)) = (self.hits.debug.iter()).find(|(rect, _)| rect.contains(x, y))
        else {
            return;
        };
        match hit {
            DebugHit::Choose => self.reload_run_configs_then(move |app| {
                let (button, target) = (MenuButton::DebugConfigs, MenuTarget::DebugConfigs);
                app.open_button_menu(button, target, menu_below(rect));
            }),
            DebugHit::Start => self.start_debugging(),
            DebugHit::Pause => self.pause_debugging(),
            DebugHit::Step(step) => self.step_debugging(step),
            DebugHit::Restart => self.restart_debugging(),
            DebugHit::Stop => self.stop_debugging(),
            DebugHit::Session(index) => self.select_session(index),
            DebugHit::Thread(index) => self.select_thread(index),
            DebugHit::Frame(index) => {
                if self.debug_stopped() {
                    self.select_frame(index);
                }
            }
            DebugHit::Variable(index) => self.toggle_variable(index),
            DebugHit::CopyVariable(index) => {
                if let Some(node) = self.debug_nodes().get(index) {
                    self.set_clipboard(node.value.clone(), false);
                }
            }
            DebugHit::PaneHeader(pane) => {
                if !self.debug_parts().wide {
                    let slot = &mut self.debug.panel.collapsed[pane as usize];
                    *slot = !*slot;
                }
            }
            DebugHit::Splitter(index) => {
                if self.click_count(x, y) == 2 {
                    self.reset_debug_splits();
                } else {
                    self.pointer.drag = crate::app::Drag::DebugSplitter(index);
                }
            }
            DebugHit::CopyOutput => self.set_clipboard(self.debug.console_text(), false),
            DebugHit::ClearOutput => {
                self.debug.console.clear();
                self.set_debug_scroll(DebugPane::Console, 0.0);
            }
        }
        self.request_redraw();
    }

    /// 右键点在变量列表中的一项时，返回该变量的值（分组行和省略提示行返回 `None`）。
    pub(in crate::app) fn debug_variable_at(&self, x: f32, y: f32) -> Option<String> {
        if !self.debug_tab_shown() {
            return None;
        }
        let &(_, DebugHit::Variable(index)) = (self.hits.debug.iter())
            .find(|(rect, hit)| matches!(hit, DebugHit::Variable(_)) && rect.contains(x, y))?
        else {
            return None;
        };
        let node = self
            .debug_nodes()
            .get(index)
            .filter(|node| node.depth > 0 && !node.more)?;
        Some(node.value.clone())
    }
}
