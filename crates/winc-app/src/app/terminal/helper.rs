//! 辅助进程 `winc-pty`：启动、重启和停止，同步面板尺寸和配色，收它发来的帧和回滚缓冲。

mod channel;
pub(super) mod host_env;
mod launch;

pub(crate) use launch::TERMINAL_ENV;
pub(super) use launch::{
    Integration, Launch, bytes_path, default_shell_applies, environment, launch, os_bytes,
    posix_dir, remote_command_launch,
};
use launch::{apply_agent, apply_docker, helper_path, integration_dir, local_cwd};
#[cfg(all(test, unix))]
use launch::{remote_launch, windows_launch};
pub(in crate::app) use launch::{reported_path, terminal_path};

use super::*;
use crate::app::NoticeKind;
use crate::app::terminal::python::TermPython;

impl App {
    /// 竖向终端列表的区域，包含新建入口和终端条目；分栏时是正在用的一栏的。
    pub(crate) fn terminal_tab_list(&self) -> Option<Rect> {
        self.terminal_tab_list_in(self.terminal_group_card_in(self.active_terminal_dock_card()))
    }

    /// 一栏在 `card` 时竖向终端列表的区域。
    fn terminal_tab_list_in(&self, card: Rect) -> Option<Rect> {
        if self.terminal_in_editor() {
            return None;
        }
        self.vertical_list_in(card)
    }

    /// 竖向列表中的终端条目区域（纯会话树，顶部不混入「新建终端」行）。
    pub(crate) fn terminal_tab_rows(&self) -> Option<Rect> {
        let list = self.terminal_tab_list()?;
        let top = (list.y + strip::TAB_GAP).min(list.bottom());
        Some(Rect::new(list.x, top, list.w, list.bottom() - top))
    }

    /// 终端内容使用的面板范围，含顶部工具栏的高度，扣除竖向标签列表。
    pub(crate) fn terminal_content_card(&self) -> Rect {
        self.terminal_content_card_in(self.active_terminal_dock_card())
    }

    /// 面板在 `card` 时终端内容使用的范围（见 [`Self::terminal_content_card`]）。
    pub(crate) fn terminal_content_card_in(&self, card: Rect) -> Rect {
        let mut card = self.terminal_whole_card_in(card);
        // 运行工具窗口（底部停靠或编辑区页签）在标题行下还有运行动作条，
        // 内容区从它下面开始。
        let run_pane_tab = self
            .terminal
            .editor_document()
            .and_then(|id| self.editor.document(id))
            .is_some_and(|doc| doc.run_pane);
        if run_pane_tab
            || (self.run.pane_open
                && self.terminal.editor_at(self.terminal.group_at).is_none()
                && self.terminal.group_dock(self.terminal.group_at) == Dock::Primary)
        {
            let lift = RUN_TOOLBAR_H.min(card.h);
            card.y += lift;
            card.h -= lift;
        }
        let Some(split) = self.terminal.tab().and_then(|tab| tab.split.as_ref()) else {
            return card;
        };
        let geometry = split.layout.geometry(card, self.terminal_group_right());
        super::area::lifted(geometry.bodies[split.at])
    }

    /// 面板中除去竖排标签列表的部分，拆分前的整块。
    pub(crate) fn terminal_whole_card(&self) -> Rect {
        self.terminal_whole_card_in(self.active_terminal_dock_card())
    }

    /// 面板在 `card` 时正在用的一栏中除去竖排标签列表的部分。
    fn terminal_whole_card_in(&self, card: Rect) -> Rect {
        let card = self.terminal_group_card_in(card);
        Rect {
            w: (self.terminal_tab_list_in(card)).map_or(card.w, |list| list.x - card.x),
            ..card
        }
    }

    /// 面板里放网格的区域。
    ///
    /// 网格上面还有内容时贴着面板下边（[`grid_rect`]）；没有内容时和备用屏贴着标签栏，零头留在
    /// 下面，此时增减行数不会有历史行进出网格，拖动分隔条时内容也不会跳。网格装满后切换到贴着下边
    /// 时，原来的第一行成为零头处的半行，位置不变。
    pub(crate) fn terminal_grid(&self) -> Rect {
        let card = self.terminal_content_card();
        let grid = grid_rect(card, self.fonts.terminal_line_height);
        let below = |tab: &TermTab| tab.view_top() > 0 && !tab.modes.has(Modes::ALT_SCREEN);
        if self.terminal.tab().is_some_and(below) {
            return grid;
        }
        Rect {
            y: card.y + header_height(card),
            ..grid
        }
    }

    /// 显示终端内容的区域：从标签栏下沿到网格下沿，左右与网格相同。
    pub(crate) fn terminal_view(&self) -> Rect {
        let grid = self.terminal_grid();
        let top = self.terminal_body_top();
        Rect::new(grid.x, top, grid.w, grid.bottom() - top)
    }

    /// 前台终端的终端区上沿：标签栏的下沿；面板在右侧、拆分成上下排时是它那一块的上沿。
    fn terminal_body_top(&self) -> f32 {
        let card = self.terminal_content_card();
        card.y + header_height(card)
    }

    /// 视口最上面露出的显示行和它上沿的窗口坐标（对齐物理像素，文字不因滚动变模糊）。
    pub(crate) fn terminal_origin(&self) -> (u64, f32) {
        let top = self.terminal_body_top();
        let Some((first, cut)) = self.terminal.tab().map(TermTab::viewport) else {
            return (0, top);
        };
        let scale = (self.frame.renderer.as_ref()).map_or(1.0, |renderer| renderer.scale());
        let y = top - cut * self.fonts.terminal_line_height;
        (first, (y * scale).round() / scale)
    }

    /// 吸顶行露出的区域：紧贴标签栏，被下一条命令的提示符顶上去时变矮。
    pub(crate) fn terminal_sticky_band(&self) -> Rect {
        let card = self.terminal_content_card();
        let lh = self.fonts.terminal_line_height;
        let push = self.terminal.tab().map_or(0.0, TermTab::sticky_push);
        Rect::new(
            card.x,
            card.y + header_height(card),
            card.w,
            lh * (1.0 - push),
        )
    }

    /// 启动辅助进程（已经在跑时什么也不做）。
    ///
    /// 终端标签在握手以后、知道面板尺寸时再建
    /// （[`App::sync_terminal`]）。
    pub(super) fn start_terminal(&mut self) {
        self.detect_terminal_shells();
        if self.terminal.client.is_some() {
            return;
        }
        #[cfg(windows)]
        if !crate::windows::has_conpty() {
            self.terminal.error = Some(winc_i18n::t!("terminal-needs-conpty").into());
            return;
        }
        let Some(path) = helper_path() else {
            eprintln!("winc: 未找到 winc-pty（开发环境下请先运行 cargo build -p winc-pty）");
            self.terminal.error = Some(winc_i18n::t!("terminal-helper-missing").into());
            return;
        };
        let proxy = self.link.proxy.clone();
        let wake = move || {
            if let Some(proxy) = &proxy {
                let _ = proxy.send_event(UserEvent::Terminal);
            }
        };
        match Client::start(&path, wake) {
            Ok(client) => {
                client.send(&ToHelper::Theme(theme_colors(&self.terminal_palette())));
                self.terminal.client = Some(client);
                // 与辅助进程握手并行，不阻塞界面。ssh 必须在进程启动前拿到代理套接字。
                if self.waiting_for_agent() {
                    let shell = self.format.formatter.shell().clone();
                    self.spawn_blocking_then(UserEvent::TerminalEnvironment, move || {
                        shell.resolve()
                    });
                }
                self.terminal.error = None;
            }
            Err(error) => {
                let error = error.to_string();
                self.terminal.error =
                    Some(winc_i18n::t!("terminal-helper-start-failed", error = error));
            }
        }
    }

    /// 把等着发出去的新尺寸发出去（上一个尺寸的帧回来了，或者等待时间已到）；返回下一次
    /// 需要唤醒的时刻。
    pub(crate) fn terminal_resize_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.terminal.resize_due?;
        if now < due {
            return Some(due);
        }
        // 先清掉：面板收起了、辅助进程退出了时 `sync_terminal` 什么也不做就返回，过了点的时刻
        // 如果保留，每次都会返回它，使事件循环一直空转；需要继续等待时 `sync_terminal` 会重新
        // 记上。
        self.terminal.resize_due = None;
        self.sync_terminal();
        self.terminal.resize_due
    }

    /// 光标在空行行首藏够了（见 [`TermTab::settle`]）：画出来；返回下一次要醒来的时刻。
    pub(crate) fn terminal_settle_tick(&mut self, now: Instant) -> Option<Instant> {
        let mut due = None;
        let mut redraw = false;
        let t = &mut self.terminal;
        for at in 0..t.group_count() {
            if !t.group_shown(at) {
                continue;
            }
            let tab = if at == t.group_at {
                t.tabs.get_mut(t.active)
            } else {
                let group = &mut t.groups[at];
                group.tabs.get_mut(group.active)
            };
            let Some(tab) = tab else { continue };
            let mut settle = |tab: &mut TermTab| {
                if let Some(at) = tab.settle.map(|at| at + SETTLE) {
                    if now < at {
                        due = earliest(due, Some(at));
                    } else {
                        tab.settle = None;
                        redraw = true;
                    }
                }
            };
            settle(tab);
            if let Some(split) = &mut tab.split {
                split.others.iter_mut().for_each(settle);
            }
        }
        if redraw {
            self.request_redraw();
        }
        due
    }

    /// 开始、停止拖分隔条：拖的时候正在看的标签先把网格上面一屏的历史行取来（`TermTab::ahead`）。
    pub(crate) fn terminal_dragging(&mut self, dragging: bool) {
        if let Some(tab) = self.terminal.tab_mut() {
            tab.ahead = dragging;
        }
        if dragging {
            self.fetch_terminal_history();
        }
    }

    /// 辅助进程意外退出了：标签和主程序这边的最后一屏留着，标签栏上写「终端组件已退出」，按 ↩
    /// 或点「重新启动」重来（[`App::restart_terminal_tab`]）。
    pub(in crate::app) fn terminal_helper_gone(&mut self) {
        let t = &mut self.terminal;
        t.client = None;
        t.ready = false;
        t.find = None;
        t.errors = None;
        t.link = None;
        t.pointed = None;
        t.requests.clear();
        t.resize_due = None;
        t.held_input = None;
        self.code_terminals_lost();
        if self.focus == Focus::TerminalFind {
            self.set_focus(Focus::Terminal);
        }
        let t = &mut self.terminal;
        t.crashed = t.tab_count() > 0;
        if !t.crashed {
            t.error = Some(winc_i18n::t!("terminal-helper-exited").into());
        }
        self.drop_lost_debug_build();
    }

    /// 重新开始正在看的标签需不需要先确认：伪终端断开时里面的程序可能还在运行，重新开始会结束
    /// 它们；是否正在运行不一定查得到（Windows 上没有前台进程），所以一律确认。
    pub(in crate::app) fn terminal_restart_needs_confirm(&self) -> bool {
        let t = &self.terminal;
        self.window.handle.is_some()
            && !t.crashed
            && self.config.terminal_confirm_close != Some(false)
            && t.tab()
                .is_some_and(|tab| tab.ended == Some(TabEnd::Disconnected))
    }

    /// 用户要重新开始（点按钮、按 ↩）：需要时先确认（[`App::terminal_restart_needs_confirm`]）。
    pub(in crate::app) fn request_terminal_restart(&mut self) {
        let Some(id) = (self.terminal_restart_needs_confirm())
            .then(|| self.terminal.tab().map(|tab| tab.id))
            .flatten()
        else {
            self.restart_terminal_tab();
            return;
        };
        let message = winc_i18n::t!("terminal-restart-confirm");
        let detail = winc_i18n::t!("terminal-restart-confirm-detail");
        let action = winc_i18n::t!("terminal-restart-confirm-action");
        self.show_confirm(message, detail, action, move |ok| {
            ok.then_some(UserEvent::TerminalRestart(id))
        });
    }

    /// 确认框上确认了重新开始编号是 `id` 的标签。
    pub(crate) fn confirmed_terminal_restart(&mut self, id: u16) {
        let Some(at) = self.terminal.group_of(id) else {
            return;
        };
        self.with_terminal_group(at, |app| {
            if let Some(index) = app.terminal.index_of(id) {
                app.activate_terminal_tab(index);
                app.restart_terminal_tab();
            }
        });
    }

    /// 重新开始：辅助进程退出了时所有标签在各自最后的目录里重开；shell 退出了或者伪终端断开了时
    /// 只重开正在看的这一个，还在原来的位置。
    pub(in crate::app) fn restart_terminal_tab(&mut self) {
        // 正在改的名字先定下来：重开以后标签换了编号，输入框找不到它了。
        self.finish_terminal_rename(true);
        // 重开以后标签换了编号，原来的诊断没有归属。
        if self.terminal.crashed {
            self.clear_run_problems();
        }
        let t = &mut self.terminal;
        if t.crashed {
            t.crashed = false;
            // 重开以后还看着原来看的那一个，各标签回到原来的那一栏。运行配置的标签不重开，
            // 程序由用户决定是否再次运行。
            let focused = t.tab().map(|tab| tab.id);
            let (mut wanted, mut columns, mut active) = (Vec::new(), Vec::new(), 0);
            for at in 0..t.group_count() {
                let tabs = match t.groups.get_mut(at) {
                    Some(group) if at != t.group_at => {
                        group.active = 0;
                        std::mem::take(&mut group.tabs)
                    }
                    _ => std::mem::take(&mut t.tabs),
                };
                // 拆分出的终端各自重开成一个标签，按原来的排列顺序。
                let shells = tabs.into_iter().flat_map(|mut tab| {
                    let split = tab.split.take();
                    let (mut panes, at) =
                        split.map_or((Vec::new(), 0), |split| (split.others, split.at));
                    panes.insert(at, tab);
                    panes
                });
                for tab in shells.filter(|tab| tab.run.is_none()) {
                    if Some(tab.id) == focused {
                        active = wanted.len();
                    }
                    columns.push(at);
                    wanted.push(tab);
                }
            }
            t.want_active = Some(active);
            t.want_names = wanted.iter().map(|tab| tab.name.clone()).collect();
            t.want_shells = wanted.iter().map(|tab| tab.shell.clone()).collect();
            // 辅助进程意外退出时没来得及保存：重开的终端另起文件名，不写回旧的输出。
            t.want_outputs.clear();
            t.want_into.clear();
            t.want_editor.clear();
            t.want_groups = if t.groups.is_empty() {
                Vec::new()
            } else {
                columns
            };
            t.want = wanted.into_iter().map(|tab| tab.cwd).collect();
            if t.want.is_empty() {
                t.want.push(Vec::new());
            }
            t.active = 0;
            self.start_terminal();
            self.relayout();
            self.request_redraw();
            return;
        }
        let index = t.active;
        let count = t.tabs.len();
        let Some(tab) = t.tabs.get(index) else {
            return;
        };
        if let Some(config) = tab.run.clone() {
            // 代码插件打开的程序由插件重新打开，标签留着供插件读取输出。
            if !config.code {
                self.start_run(config);
            }
            return;
        }
        let (cwd, name, old, shell) =
            (tab.cwd.clone(), tab.name.clone(), tab.id, tab.shell.clone());
        // 拆分过的标签里新终端排在旧终端旁边，不另起一个标签。
        let layout = tab.split.as_ref().map(|split| split.layout.clone());
        let split = layout.is_some();
        if split || t.editor_document().is_some() {
            t.split_into = Some((old, None));
        }
        // 先建新的再关旧的：关掉最后一个标签时辅助进程跟着退出（见 `close_terminal_tab_now`），
        // 只有这一个标签时不必为了重开换一个辅助进程。
        self.new_terminal_tab_with(cwd, shell);
        self.close_terminal_now(old);
        let t = &mut self.terminal;
        // 新标签排在最后，挪回原来的位置，名字不变（辅助进程还没准备好、标签还没建出来时名字
        // 跟着等着建的标签走，位置不挪）。
        if split && t.want.is_empty() {
            if let Some(tab) = t.tabs.get_mut(index) {
                tab.name = name;
                // 新终端接替旧终端的位置，各终端的份额不变。
                if let (Some(split), Some(mut layout)) = (&mut tab.split, layout) {
                    layout.replace(old, tab.id);
                    split.layout = layout;
                }
            }
            self.relayout();
        } else if !split && t.tabs.len() == count {
            let mut tab = t.tabs.pop().expect("刚建的");
            tab.name = name;
            t.tabs.insert(index, tab);
            t.active = index;
        } else if let Some(at) = t.want.len().checked_sub(1) {
            t.want_names.resize(at, String::new());
            t.want_names.push(name);
            // 旧终端已关闭，等着建的终端改为排在同一标签的前台终端旁边。
            if split {
                t.want_into[at] = t.tabs.get(index).map(|tab| (tab.id, None));
            }
        }
    }

    /// 关掉终端模块：辅助进程连同里面的 shell 一起结束，面板收起。
    ///
    /// 保留面板大小和检测到的 shell。后者与面板无关，设置中的「默认 Shell」菜单仍需列出。
    pub(crate) fn stop_terminal(&mut self) {
        self.code_terminals_lost();
        self.clear_run_problems();
        let documents: Vec<_> = self
            .terminal
            .groups
            .iter()
            .filter_map(|group| group.editor)
            .collect();
        self.terminal = TerminalPanel {
            height: self.terminal.height,
            width: self.terminal.width,
            list_width: self.terminal.list_width,
            shells: std::mem::take(&mut self.terminal.shells),
            shells_detected: self.terminal.shells_detected,
            next_id: self.terminal.next_id,
            next_instance: self.terminal.next_instance,
            ..TerminalPanel::default()
        };
        self.drop_lost_debug_build();
        for document in documents {
            self.detach_terminal_editor_document(document);
        }
        if self.focus.in_terminal() {
            self.set_focus(Focus::Editor);
        }
        self.relayout();
        self.request_redraw();
    }

    /// 主题变了：告诉辅助进程，程序再来问颜色时答新的。
    pub(crate) fn terminal_theme_changed(&mut self) {
        if let Some(client) = &self.terminal.client {
            client.send(&ToHelper::Theme(theme_colors(&self.terminal_palette())));
        }
    }

    /// 终端的大小是否正随拖动分隔条或侧栏、面板的动画持续变化。
    fn terminal_layout_moving(&self) -> bool {
        self.text_width_changing()
            || matches!(
                self.pointer.drag,
                crate::app::Drag::TerminalSplit { .. }
                    | crate::app::Drag::TerminalGroupSplit { .. }
                    | crate::app::Drag::TerminalListEdge { .. }
            )
    }

    /// 按正在用的一栏的大小记下各标签显示几行，并把新尺寸告诉正在看的标签；返回下一次要补发
    /// 尺寸的时刻（见 `TerminalPanel::resize_due`）。
    ///
    /// 布局在动或大小连续变化时先不发，稳定满 `RESIZE_SETTLE` 后发一次，静止后的单次变化立即发；
    /// 每个标签同时只有一个尺寸在路上。只改正在看的标签：改宽度要重排整个回滚缓冲（一万行约
    /// 11 ms）。
    fn size_terminal_group(&mut self, now: Instant) -> Option<Instant> {
        let whole = self.terminal_whole_card();
        let metrics = |card| {
            (
                self.grid_size(card),
                grid_slack(card, self.fonts.terminal_line_height),
            )
        };
        let (whole_size, whole_slack) = metrics(whole);
        let sizes: Vec<_> = self
            .terminal_pane_geometry()
            .bodies
            .into_iter()
            .map(|body| metrics(super::area::lifted(body)))
            .collect();
        let at = self.terminal.tab()?.pane_at();
        let size_at = |i: usize| sizes.get(i).copied().unwrap_or((whole_size, whole_slack));
        let (size, slack) = size_at(at);
        let moving = self.terminal_layout_moving();
        let t = &mut self.terminal;
        for tab in &mut t.tabs {
            tab.set_view_size(usize::from(size.rows), slack);
        }
        if !t.ready {
            return None;
        }
        let client = t.client.as_ref()?;
        let tab = t.tabs.get_mut(t.active)?;
        let mut due = None;
        let mut resize = |at: usize, tab: &mut TermTab| {
            let (size, slack) = size_at(at);
            tab.set_view_size(usize::from(size.rows), slack);
            let last = tab.settling;
            let changed = last.is_none_or(|(seen, _)| seen != size);
            if changed {
                tab.settling = Some((size, now));
            }
            if tab.size == size || tab.ended.is_some() {
                return;
            }
            // 静止之后的单次变化（例如收起侧栏）立即发；仍在变化、或刚变化过时等它稳定。
            let quiet = last.is_none_or(|(_, at)| now >= at + RESIZE_SETTLE);
            let settled = tab
                .settling
                .is_some_and(|(_, at)| now >= at + RESIZE_SETTLE);
            if moving || !(changed && quiet || settled) {
                let at = if moving {
                    now
                } else {
                    tab.settling.map_or(now, |(_, at)| at)
                };
                due = earliest(due, Some(at + RESIZE_SETTLE));
                return;
            }
            match tab.resizing {
                Some(sent) if now < sent + RESIZE_WAIT => {
                    due = earliest(due, Some(sent + RESIZE_WAIT));
                }
                _ => {
                    tab.size = size;
                    tab.resizing = Some(now);
                    client.send(&ToHelper::Resize { tab: tab.id, size });
                }
            }
        };
        resize(at, tab);
        if let Some(split) = &mut tab.split {
            for (i, pane) in split.others.iter_mut().enumerate() {
                resize(i + usize::from(i >= at), pane);
            }
        }
        due
    }

    fn size_terminal_groups(&mut self) {
        // 各栏按自己的大小，正在用的一栏最后排。
        let now = Instant::now();
        let focused = self.terminal.group_at;
        let mut due = None;
        for at in (0..self.terminal.group_count()).filter(|&at| at != focused) {
            if !self.terminal_group_laid_out(at) {
                continue;
            }
            let next = self.with_terminal_group(at, |app| app.size_terminal_group(now));
            due = earliest(due, next);
        }
        if self.terminal_group_laid_out(focused) {
            due = earliest(due, self.size_terminal_group(now));
        }
        self.terminal.resize_due = due;
    }

    /// 排版之后：要新建标签时建；尺寸变了告诉每个标签；往上翻着缺历史行时取回来。
    pub(in crate::app) fn sync_terminal(&mut self) {
        let shown = (0..self.terminal.group_count()).any(|at| self.terminal_group_laid_out(at));
        // 编辑区有终端、或要在编辑区新建终端时，面板收起也要建标签。
        let t = &self.terminal;
        let rerun_in_editor = (t.run_queue.iter())
            .filter_map(|start| t.group_of(start.replaces?))
            .any(|at| t.editor_at(at).is_some());
        let editor_waiting = !self.terminal.want.is_empty()
            && (self
                .terminal
                .groups
                .iter()
                .any(|group| group.editor.is_some())
                || self.terminal.want_editor.iter().any(Option::is_some))
            || rerun_in_editor;
        // 不抢占面板的插件终端在面板收起时也要建标签。
        let hidden_waiting = self.terminal.run_queue.iter().any(|start| start.quiet);
        if !shown && !editor_waiting && !hidden_waiting {
            return;
        }
        // 临时换进了别的栏：标签要建在正在用的一栏里，换回来以后再排。
        if self.terminal.borrowed {
            self.terminal.resync = true;
            return;
        }
        let waiting = !self.terminal.want.is_empty() || !self.terminal.run_queue.is_empty();
        let revealing = !self.terminal.want.is_empty()
            || self.terminal.run_queue.iter().any(|start| !start.quiet);
        if !self.terminal.ready
            || self.terminal.client.is_none()
            || (waiting && self.waiting_for_agent())
        {
            self.size_terminal_groups();
            return;
        }
        // 要替换的终端已关闭的运行配置改放默认面板。
        let t = &self.terminal;
        if (t.run_queue.iter())
            .any(|start| start.replaces.and_then(|old| t.group_of(old)).is_none())
        {
            self.ensure_terminal_panel_group();
        }
        let (size, slack) = self.terminal_spawn_size(shown);
        // 要建新标签并切过去时：原来那个先失去焦点（1004）。
        if self.terminal.error.is_none() && revealing {
            self.blur_terminal_tab();
        }
        let geometry = if waiting {
            self.terminal_spawn_geometry()
        } else {
            Vec::new()
        };
        if !self.terminal.want.is_empty() && self.config.terminal_shell_integration != Some(false) {
            self.prepare_terminal_scripts();
        }
        // 待建标签的目录中有尚未询问过的 Python 环境时先询问，回答之后再建。
        let python = (!self.terminal.want.is_empty() && self.terminal_awaited_host().is_none())
            .then(|| self.python_choices())
            .flatten();
        let spawn = python.map(|python| {
            (
                self.terminal_start_dir(),
                self.config.terminal_shell.clone(),
                integration_dir(&self.config),
                python,
            )
        });
        let scrollback = self.config.terminal_scrollback.unwrap_or(SCROLLBACK);
        let prompt = self.config.terminal_prompt != Some(false);
        let git_editor = self.config.terminal_git_editor == Some(true);
        let outputs_dir = self.terminal_outputs_dir();
        // 运行工具窗口在编辑区页签里时，新启动的运行会话放进那个页签的栏。
        let run_tab_document = self.run_pane_tab_document();
        let run_tab_group = self.run_pane_tab_group();
        let open_host = self.open_folder_host();
        let right = self.terminal_right();
        let docker_vars = self.format.formatter.shell().vars_now();
        let docker_env = docker_vars.as_deref().map(Vec::as_slice);
        let t = &mut self.terminal;
        // 先拿出来：建标签时要改各栏，最后放回去。
        let Some(owned) = t.client.take() else {
            return;
        };
        let client = &owned;
        // 在编辑区新建的终端：先建在面板的栏里，客户端放回后移到编辑区。
        let mut to_editor = Vec::new();
        if let Some((cwd, shell, integration, python)) = spawn.filter(|_| t.error.is_none()) {
            let names = std::mem::take(&mut t.want_names);
            let shells = std::mem::take(&mut t.want_shells);
            let intos = std::mem::take(&mut t.want_into);
            let editors = std::mem::take(&mut t.want_editor);
            let columns = std::mem::take(&mut t.want_groups);
            let outputs = std::mem::take(&mut t.want_outputs);
            // 等着送的输入给建好以后要看的那个标签：新建的（排在最后），或者重开时原来看的那个。
            let target = t
                .want_active
                .unwrap_or(t.tab_count() + t.want.len().saturating_sub(1));
            // 同时新建的标签共用一次读取的结果。
            let base = winc_backend::local::environment();
            for (i, want) in std::mem::take(&mut t.want).into_iter().enumerate() {
                t.next_id = t.next_id.wrapping_add(1);
                let id = t.next_id;
                let dir = if want.is_empty() {
                    cwd.clone()
                } else {
                    let path = bytes_path(&want);
                    if winc_backend::locate(&path).is_none() && !winc_backend::fs::is_dir(path) {
                        cwd.clone()
                    } else {
                        want
                    }
                };
                let chosen = shells.get(i).cloned().flatten();
                // 远端的目录只接受在那台主机上检测到的 shell：本机的命令（设置里的、恢复现场
                // 时记下的）对远端不适用，不传过去，也不再记到标签上。
                let host = winc_backend::locate(&bytes_path(&dir)).map(|at| at.target);
                let chosen = match &host {
                    Some(host) => chosen.filter(|command| {
                        let known = crate::app::remote::shells(host);
                        known.iter().any(|shell| shell.command == *command)
                    }),
                    None => chosen,
                };
                // 设置中的默认 shell 是本机的命令：目录在远端主机上或 WSL 发行版中时不适用，
                // 新终端进入那台主机或发行版。
                let shell = match default_shell_applies(&dir, cfg!(windows)) {
                    true => shell.clone(),
                    false => None,
                };
                let python = python.get(i).cloned().unwrap_or(TermPython::Off);
                let integrated = match &integration {
                    Some(_) => Integration::On {
                        prompt,
                        python: python.clone(),
                    },
                    None => Integration::Off,
                };
                let shell = chosen.as_deref().or(shell.as_deref());
                let group = columns.get(i).copied().unwrap_or(t.group_at);
                let (size, slack) = geometry
                    .get(group)
                    .copied()
                    .flatten()
                    .unwrap_or((size, slack));
                let size = editors
                    .get(i)
                    .copied()
                    .flatten()
                    .map_or(size, |(_, size)| size);
                let launch = launch(shell, dir.clone(), cfg!(windows), integrated);
                let output = outputs_dir.as_deref().map(|outputs_dir| {
                    let saved = outputs.get(i).filter(|name| !name.is_empty());
                    output::start_output(outputs_dir, saved.map(String::as_str))
                });
                let (output, replay, record) = output.map_or((None, Vec::new(), None), |o| {
                    (Some(o.name), o.replay, Some(o.record))
                });
                let mut env = environment(base.clone(), prompt, &python, git_editor);
                apply_agent(&mut env);
                apply_docker(&mut env, host.as_ref(), docker_env);
                let spawn = ToHelper::Spawn {
                    tab: id,
                    program: launch.program,
                    args: launch.args,
                    login: launch.login,
                    cwd: launch.cwd,
                    env,
                    scrollback,
                    size,
                    integration: integration.clone(),
                    banner: Vec::new(),
                    replay,
                    record,
                };
                channel::start(client, launch.remote, spawn);
                let mut typed = false;
                if t.tab_count() == target
                    && let Some(bytes) = t.pending_input.take()
                {
                    typed = true;
                    client.send(&ToHelper::Input {
                        tab: id,
                        bytes,
                        rest: 0,
                    });
                }
                let mut tab = TermTab::new(id, size);
                tab.instance = t.reserve_instance();
                tab.slack = slack;
                tab.name = names.get(i).cloned().unwrap_or_default();
                tab.shell = chosen;
                tab.typed = typed;
                tab.output = output;
                tab.remote_target = host;
                // shell 报告当前目录之前先记下启动目录：此时重启标签或保存现场仍回到这里，
                // 远端的终端不会因目录为空而换成本机的 shell。
                tab.cwd = dir;
                // 拆分出的终端加进原来的标签，排在前台终端的后面并成为前台。
                let into = intos
                    .get(i)
                    .copied()
                    .flatten()
                    .and_then(|(id, axis)| t.group_of(id).map(|at| (at, id, axis)));
                match into {
                    Some((at, into, axis)) => {
                        let dock_column = right ^ (t.group_dock(at) == Dock::Other);
                        let (tabs, active) = if at == t.group_at {
                            (&mut t.tabs, &mut t.active)
                        } else {
                            let group = &mut t.groups[at];
                            (&mut group.tabs, &mut group.active)
                        };
                        if let Some((index, pane)) = tabs
                            .iter()
                            .enumerate()
                            .find_map(|(i, tab)| tab.pane_index(into).map(|pane| (i, pane)))
                        {
                            tabs[index].rotate_pane(pane);
                            tabs[index].insert_pane(tab, axis);
                            tabs[index].even_panes(dock_column);
                            *active = index;
                        }
                    }
                    // 恢复现场时放进它原来的那一栏。
                    None => match columns.get(i) {
                        Some(&at) => t.place_tab(at, tab, None),
                        None => {
                            t.tabs.push(tab);
                            t.active = t.tabs.len() - 1;
                        }
                    },
                }
                t.focus_sent = false;
                if let Some((drop, _)) = editors.get(i).copied().flatten() {
                    to_editor.push((id, drop));
                }
            }
            if let Some(active) = t.want_active.take() {
                t.focus_shell(active);
            }
            t.drop_empty_groups();
        }
        let mut replaced = Vec::new();
        if t.error.is_none() {
            // 分组索引在启动普通标签时可能因空栏整理而移动，运行页签按文档重新定位。
            let run_tab_group = run_tab_document
                .and_then(|document| {
                    t.groups
                        .iter()
                        .position(|group| group.editor == Some(document))
                })
                .or(run_tab_group);
            let group =
                run_tab_group.unwrap_or_else(|| t.last_dock_group(Dock::Primary).unwrap_or(0));
            let (size, slack) = geometry
                .get(group)
                .copied()
                .flatten()
                .unwrap_or((size, slack));
            for mut start in std::mem::take(&mut t.run_queue) {
                // 旧终端还在时在它的位置上重新运行。
                let old = (start.replaces).and_then(|old| Some((t.group_of(old)?, old)));
                let (size, slack) = old
                    .and_then(|(at, _)| geometry.get(at).copied().flatten())
                    .unwrap_or((size, slack));
                // 本地配置里的显式设置优先，远端配置只影响远端的命令。
                let vars = &start.entry.config.env;
                if !vars.iter().any(|(key, _)| key == "SSH_AUTH_SOCK")
                    || winc_backend::is_remote(&start.entry.folder)
                {
                    apply_agent(&mut start.env);
                }
                let dir = start.entry.working_directory();
                let host = winc_backend::locate(&dir).map(|at| at.target);
                apply_docker(&mut start.env, host.as_ref(), docker_env);
                let id = start.reserved.unwrap_or_else(|| t.reserve_id());
                let instance = start.instance.unwrap_or_else(|| t.reserve_instance());
                let spawn = ToHelper::Spawn {
                    tab: id,
                    program: start.launch.program,
                    args: start.launch.args,
                    login: start.launch.login,
                    cwd: start.launch.cwd,
                    env: start.env,
                    scrollback,
                    size,
                    integration: None,
                    banner: start.banner,
                    replay: Vec::new(),
                    record: None,
                };
                channel::start(client, start.launch.remote, spawn);
                let mut tab = TermTab::new(id, size);
                tab.instance = instance;
                tab.slack = slack;
                tab.name = start.label;
                tab.set_host_shown(host.is_some() && host != open_host);
                tab.remote_target = host;
                tab.refresh_remote_label();
                tab.cwd = os_bytes(dir.as_os_str());
                tab.run = Some(start.entry);
                // 已有旧终端时在它的位置上换下它（运行页签里同样是独立子标签，不并入拆分窗格）；
                // 静默启动（代码插件）不切换正在看的标签；运行页签里每条配置各占一个子标签。
                match old {
                    Some((at, old)) => {
                        t.replace_terminal(at, old, tab);
                        replaced.push(old);
                    }
                    None if start.quiet => t.place_tab_quietly(group, tab),
                    None if run_tab_group.is_some() => t.place_run_tab(group, tab, None),
                    None => t.place_tab(group, tab, None),
                }
                if !start.quiet {
                    t.focus_sent = false;
                }
            }
        }
        t.client = Some(owned);
        self.ensure_open_aux_dock_groups();
        for (id, drop) in to_editor {
            self.move_terminal_tab_to_editor(id, drop);
        }
        self.retire_run_tabs(replaced);
        self.size_terminal_groups();
        if waiting {
            self.note_active_terminal_tab();
        }
        self.drop_other_tab_state();
        self.fetch_terminal_history();
    }

    /// 往上翻着、缺历史行时向辅助进程要，正在看的标签里拆分出的终端也一样。
    pub(super) fn fetch_terminal_history(&mut self) {
        let t = &mut self.terminal;
        let Some(tab) = t.tabs.get_mut(t.active) else {
            return;
        };
        let mut wanted = Vec::new();
        let mut want = |pane: &mut TermTab| {
            if let Some(range) = pane.missing()
                && pane.requested != Some(range)
            {
                pane.requested = Some(range);
                wanted.push((pane.id, range));
            }
        };
        want(tab);
        if let Some(split) = &mut tab.split {
            split.others.iter_mut().for_each(want);
        }
        for (id, range) in wanted {
            t.request(id, range, Request::View);
        }
    }

    /// 读线程叫醒了事件循环：把收到的消息取完。
    ///
    /// 只有消息改变了界面上的内容时才重绘：后台标签和收起的面板持续发送标题、进程、命令块时不重绘
    /// 窗口。提示通过 `notify`、`flash` 显示，它们自行请求重绘。
    pub(in crate::app) fn poll_terminal(&mut self) {
        let before = self.terminal.visible_state();
        let mut shown = false;
        loop {
            let Some(client) = &self.terminal.client else {
                self.request_redraw();
                return;
            };
            match client.poll() {
                Poll::Message(message) => {
                    shown |= self.terminal.message_is_shown(&message);
                    self.terminal_message(message);
                }
                Poll::Empty => break,
                Poll::Closed => {
                    self.terminal_helper_gone();
                    shown = true;
                    break;
                }
            }
        }
        // 标题和前台进程随消息变化，编辑区中的终端标签跟着改名。
        shown |= self.sync_terminal_editor_titles();
        if shown || self.terminal.visible_state() != before {
            self.request_redraw();
        }
    }

    /// 处理辅助进程发来的一条消息。
    pub(in crate::app) fn terminal_message(&mut self, message: FromHelper) {
        // 不在用的一栏的标签：把那一栏临时换进来处理，处理完它可能空了。
        if let Some(at) = message_tab(&message).and_then(|id| self.terminal.group_of(id))
            && at != self.terminal.group_at
        {
            self.with_terminal_group(at, |app| app.terminal_message(message));
            self.tidy_terminal_groups();
            return;
        }
        let t = &mut self.terminal;
        match message {
            FromHelper::Hello { magic, version, .. } => {
                if magic == MAGIC && version == VERSION {
                    t.ready = true;
                    self.relayout();
                } else {
                    t.client = None;
                    t.error = Some(winc_i18n::t!("terminal-helper-version-mismatch").into());
                    self.code_terminals_lost();
                }
            }
            FromHelper::Frame { tab: id, frame } => {
                let full = frame.full;
                let mut resized = false;
                if let Some(tab) = t.by_id(id) {
                    // 等的那个尺寸的帧回来了：如果面板在这期间又变了，下一个尺寸马上发。
                    if tab.resizing.is_some()
                        && (frame.cols, frame.rows) == (tab.size.cols, tab.size.rows)
                    {
                        tab.resizing = None;
                        resized = true;
                    }
                    tab.apply(frame);
                    // 按这一帧的行号算的块先到了：现在换上。
                    if let Some(blocks) = tab.early_blocks.take() {
                        tab.set_blocks(blocks);
                    }
                    tab.credit_due = true;
                }
                self.terminal_find_output(id);
                let t = &mut self.terminal;
                if resized {
                    t.resize_due = Some(Instant::now());
                }
                if full {
                    self.terminal_renumbered(id);
                }
                self.fetch_terminal_history();
            }
            FromHelper::History {
                tab: id,
                id: request,
                start,
                lines,
                more,
            } => {
                let Some(at) = t.requests.iter().position(|r| r.0 == request) else {
                    return;
                };
                // 分几条回来的：最后一条才算这个请求结束。
                let purpose = if more {
                    t.requests[at].2
                } else {
                    t.requests.remove(at).2
                };
                match purpose {
                    Request::Find => {
                        let done = !t.waiting(id, Request::Find);
                        self.terminal_find_loaded(id, start, lines, done);
                    }
                    Request::Errors => {
                        // 分几段要的：都回来了才一起认，否则只认了第一段。
                        let Some(nav) = t.errors.as_mut().filter(|n| n.tab == id) else {
                            return;
                        };
                        nav.got.push((start, lines));
                        if !t.waiting(id, Request::Errors) {
                            let got = t.errors.as_mut().map(|n| std::mem::take(&mut n.got));
                            let got = got.unwrap_or_default();
                            let from = got.first().map_or(start, |g| g.0);
                            let lines = got.into_iter().flat_map(|g| g.1).collect();
                            self.terminal_errors_loaded(id, from, lines);
                        }
                    }
                    Request::Problems => self.run_output_arrived(id, lines),
                    Request::Plugin => self.code_terminal_lines(request, start, lines, !more),
                    Request::View | Request::Copy => {
                        if let Some(tab) = t.by_id(id) {
                            tab.store_history(start, lines);
                        }
                        // 选区要的行都回来了：复制这个标签的选区。还缺的是辅助进程那边已经
                        // 不再保留的，跳过即可。
                        if purpose == Request::Copy && !t.waiting(id, Request::Copy) {
                            let text = t.by_id(id).and_then(|tab| {
                                let text = tab.selected_text_lossy();
                                if std::mem::take(&mut tab.clear_after_copy) {
                                    tab.selection = None;
                                }
                                text
                            });
                            if let Some(text) = text {
                                self.set_clipboard(text, false);
                                self.flash(winc_i18n::t!("terminal-selection-copied"));
                            }
                        }
                    }
                }
            }
            FromHelper::Event { tab: id, event } => match event {
                Event::Title(title) => {
                    if let Some(tab) = t.by_id(id) {
                        tab.set_title(normalize_terminal_title(&title));
                    }
                }
                // 只接受正在看的标签写剪贴板：看不见的标签里的输出不能在用户不知情时改写它。
                Event::Clipboard(text) => {
                    if t.group_shown(t.group_at) && t.index_of(id) == Some(t.active) {
                        self.set_clipboard(text, false);
                    }
                }
                Event::Link(link, uri) => {
                    if let Some(tab) = t.by_id(id) {
                        tab.set_link(link, uri);
                    }
                }
                Event::Graphics(gfx) => {
                    if let Some(tab) = t.by_id(id) {
                        tab.images.apply(gfx);
                    }
                }
                Event::Cwd(path) => {
                    if let Some(path) = local_cwd(self.editor.root(), path)
                        && let Some(tab) = t.by_id(id)
                    {
                        tab.cwd = path;
                    }
                }
                Event::Bell => self.terminal_alert(id, None),
                Event::Status(status) => self.terminal_status(id, status),
                Event::Notify { title, body } => {
                    let message = match (title.is_empty(), body.is_empty()) {
                        (false, false) => {
                            winc_i18n::t!("terminal-notification", title = title, body = body)
                        }
                        (true, _) => body,
                        (false, true) => title,
                    };
                    self.terminal_alert(id, Some(message));
                }
                Event::Open {
                    path,
                    directory,
                    line,
                    col,
                } => self.terminal_open(id, &path, directory, line, col),
                // 命令边界由辅助进程切成块再发（`Blocks`）。
                Event::Command(_) => {}
            },
            FromHelper::Blocks {
                tab: id,
                blocks,
                early,
            } => self.terminal_blocks(id, blocks, early),
            FromHelper::Process { tab: id, name } => {
                if let Some(tab) = t.by_id(id) {
                    tab.process = name;
                }
            }
            FromHelper::Exited {
                tab: id,
                code,
                signal,
            } => {
                let mut again = None;
                self.run_tab_exited(id, code, signal);
                let t = &mut self.terminal;
                if let Some(tab) = t.by_id(id) {
                    tab.ended = Some(TabEnd::Exited(code));
                    if std::mem::take(&mut tab.rerun) {
                        again.clone_from(&tab.run);
                    }
                }
                if let Some(config) = again {
                    self.start_run_as(config, false);
                    return;
                }
                self.advance_compound_run(id, code);
                // shell 正常退出（`exit`、⌃D）时关掉标签，不留一个等回车的空标签：POSIX shell
                // 在无参 `exit` 或 ⌃D（EOF）时会沿用上一条命令（或启动脚本）的退出码，因此用户
                // 已交互过的普通 shell 标签无论退出码如何都关闭；尚未输入就非零退出的（启动崩溃、
                // 远端连接失败）和运行配置的标签留着，便于查看退出码和输出。
                // 拆分出的终端也一样，只关它自己。
                let close = (self.terminal.tabs.iter().flat_map(TermTab::panes))
                    .any(|tab| tab.id == id && tab.run.is_none() && (code == 0 || tab.typed));
                if close {
                    self.close_terminal_now(id);
                }
            }
            FromHelper::Disconnected { tab: id } => {
                // 面板保存、在看别的标签时看不到标签栏上的说明：提示一声，标签上留红点。
                let seen = t.group_shown(t.group_at) && t.index_of(id) == Some(t.active);
                let mut instance = None;
                if let Some(tab) = t.by_id(id) {
                    instance = Some(tab.instance);
                    tab.ended = Some(TabEnd::Disconnected);
                    if !seen {
                        tab.unseen = Some(true);
                    }
                }
                let message = (!seen).then(|| winc_i18n::t!("terminal-disconnected").to_string());
                self.code_terminal_exited(id, instance, None, None);
                self.terminal_alert(id, message);
                self.drop_lost_debug_build();
            }
            FromHelper::Failed {
                tab: id,
                reason,
                program,
                error,
            } => {
                let message = match reason {
                    winc_pty::protocol::StartFailure::NotFound => {
                        winc_i18n::t!("terminal-start-not-found", program = program)
                    }
                    winc_pty::protocol::StartFailure::Refused => {
                        winc_i18n::t!("terminal-start-failed", program = program, error = error)
                    }
                };
                self.advance_compound_run(id, 1);
                // 只是这个终端起不来（shell 不存在等）：说一声，其他标签和新开的终端不受影响。
                if let Some((index, gone)) = self.terminal.remove_terminal(id) {
                    self.forget_terminal_tab(id);
                    let t = &mut self.terminal;
                    if gone && (t.active > index || t.active >= t.tabs.len()) {
                        t.active = t.active.saturating_sub(1);
                    }
                    self.tidy_terminal_groups();
                    if self.terminal.tab_count() == 0 && self.focus.in_terminal() {
                        self.set_focus(Focus::Editor);
                    }
                    self.relayout();
                }
                self.notify(NoticeKind::Error, message);
            }
            // 读线程已交给 `channel` 处理。
            FromHelper::Remote { .. } => {}
        }
    }
}

/// 辅助进程的路径：环境变量 `WINC_PTY` 指定的，否则是和主程序放在一起的 `winc-pty`（Windows 上
/// 是 `winc-pty.exe`；安装包中是 `Contents/MacOS/winc-pty`，开发时是 `target/debug/winc-pty`）。
#[allow(
    clippy::disallowed_methods,
    reason = "只访问本机：辅助进程与主程序在同一目录"
)]
// 测试用 sh 脚本冒充辅助进程。
#[cfg(all(test, unix))]
mod tests;

/// 两个时刻中较早的；有一个为 `None` 时取另一个。
fn earliest(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// 消息需要换到哪个终端所在的栏；打开请求在窗口层处理，不切换终端栏。
fn message_tab(message: &FromHelper) -> Option<u16> {
    match message {
        FromHelper::Hello { .. }
        | FromHelper::Event {
            event: Event::Open { .. },
            ..
        } => None,
        FromHelper::Frame { tab, .. }
        | FromHelper::History { tab, .. }
        | FromHelper::Event { tab, .. }
        | FromHelper::Blocks { tab, .. }
        | FromHelper::Process { tab, .. }
        | FromHelper::Exited { tab, .. }
        | FromHelper::Disconnected { tab }
        | FromHelper::Failed { tab, .. }
        | FromHelper::Remote { tab, .. } => Some(*tab),
    }
}

/// 清洗程序上报的终端标题：
/// 去掉控制字符、把开头的 exe 全路径缩成程序名；不可用或过长的标题返回空串，让标签退回进程名。
fn normalize_terminal_title(raw: &str) -> String {
    let mut title = raw.trim();
    if title.is_empty()
        || title.contains('\u{FFFD}')
        || title
            .chars()
            .any(|c| (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)))
    {
        return String::new();
    }

    let lower = title.to_ascii_lowercase();
    let mut owned = None;
    if let Some(exe_at) = lower.find(".exe") {
        let prefix = &title[..exe_at];
        let looks_path = prefix.as_bytes().get(1) == Some(&b':')
            || prefix.starts_with('\\')
            || prefix.starts_with('/');
        if looks_path && !prefix.contains(['?', '[', ']']) {
            let exe = prefix.rsplit(['\\', '/']).next().unwrap_or("");
            let rest = title[exe_at + 4..].trim_start();
            let joined = if rest.is_empty() {
                exe.to_owned()
            } else {
                format!("{exe} {rest}")
            };
            owned = Some(joined);
        }
    }
    if let Some(joined) = &owned {
        title = joined.as_str();
    }

    if title.chars().count() > 32 || title.contains(['@', '\\', '/']) {
        return String::new();
    }
    title.to_owned()
}
