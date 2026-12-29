//! 动画共用的时钟。
//!
//! 侧栏开关、目录展开收起、代码折叠展开、`⌘P` 面板高度变化和标签滑动都用 [`Clock`] 计算进度；
//! 设置浮层、`⌘P` 面板和跳转条等输入条的出现、消失使用同一条曲线（[`dialog_curve`]、
//! [`CardFx`]）。动画结束后由 [`App::settle_animations`] 统一清除。
//! 文件树工具栏的收起动画目标随宽度连续变化，不使用时钟，见 `tool_fold.rs`；
//! 开关 Git、终端模块时随之出现、消失的界面元素见 `presence.rs`。

use std::time::{Duration, Instant};

use super::*;

/// 只有加载图标在转动时两帧的最短间隔，约每秒 30 帧。
///
/// 每帧重绘整个窗口，而操作可能持续数分钟：低于刷新率可以减少占用，转动仍然连贯。
const SPIN_INTERVAL: Duration = Duration::from_millis(33);
/// 侧栏展开、收起的动画时长（取自调参）。
pub(super) const SIDEBAR_ANIMATION: Duration = Duration::from_millis(200);
/// 目录展开、收起的动画时长（取自调参）。
pub(super) const TREE_ANIMATION: Duration = Duration::from_millis(160);
/// 编辑区跳转式滚动（翻页、跳到行、查找跳转）的平滑滚动时长。
///
/// 取自调参：该时长足以看清滚动方向，连续翻页时也不会明显滞后于按键。
pub(super) const SCROLL_GLIDE: Duration = Duration::from_millis(125);
/// 差异跳转到一处改动时该段改动的高亮时长。
///
/// 长于 [`SCROLL_GLIDE`]：滚动结束后高亮仍持续约 475 ms，跳转距离很近时同样能看清落点。
pub(super) const DIFF_PULSE: Duration = Duration::from_millis(600);
/// 代码折叠、展开的动画时长，取 [`TREE_ANIMATION`]，使两种展开收起的节奏统一。
pub(super) const FOLD_ANIMATION: Duration = TREE_ANIMATION;
/// `⌘P` 面板高度变化的动画时长，取 [`TREE_ANIMATION`]。
pub(super) const PICKER_ANIMATION: Duration = TREE_ANIMATION;
/// 标签滑动的动画时长（取自调参）：用于为拖动中的标签让位，以及松开后标签移到目标位置。
pub(super) const TAB_SLIDE: Duration = Duration::from_millis(150);
/// 元素消失时内容淡出的时长。
///
/// 取自调参：内容先在原宽度内淡出，之后宽度收起，收起途中不显示被部分裁去的文字或图标。
pub(super) const EXIT_FADE: Duration = Duration::from_millis(70);
/// 元素出现时内容开始淡入的显示比例（0 到 1）。
///
/// 取自调参：宽度按缓出曲线展开，达到该比例时约经过三分之一的时长，此后被裁去的内容很少。
const REVEAL_FROM: f32 = 0.7;
/// 日志详情切换到另一个提交时内容淡入的时长。
///
/// 取自调参：该淡入仅用于缓和内容的突然替换，因此短于视图切换的动画。
pub(super) const DETAILS_FADE: Duration = Duration::from_millis(120);
/// Markdown 预览的标题列表展开的时长，取 [`TREE_ANIMATION`]。
///
/// 展开时卡片从指示条处展开并淡入，横线从指示条移到各行；收起时相反，时长相同。
pub(super) const TOC_FADE: Duration = TREE_ANIMATION;
/// 鼠标进入、离开 Markdown 预览的标题指示条时指示条加深、变淡的时长，取 [`DETAILS_FADE`]：
/// 只改变颜色深浅，短于展开标题列表的动画。
pub(super) const TOC_GLOW: Duration = DETAILS_FADE;
/// 提交历史的详情卡片换到另一个提交时滑动的时长，取 [`DETAILS_FADE`]：卡片跟随鼠标所在的行，
/// 短于展开类的动画，连续移过几行时不落后于鼠标。
pub(super) const HISTORY_CARD_SLIDE: Duration = DETAILS_FADE;
/// Markdown 预览的标题列表钉住、取消钉住的过渡时长，取 [`TREE_ANIMATION`]。
///
/// 列表在指示条处与正文左侧之间滑动，卡片的底色和边框随之淡出、淡入。
pub(super) const TOC_PIN: Duration = TREE_ANIMATION;
/// 在 Markdown 预览的标题列表中点击标题后，正文中该标题底色淡出的时长。
///
/// 取自调参：取 1.2 秒时，滚动结束后仍能看清被标出的标题，底色也不会长时间停留。
pub(super) const TOC_FLASH: Duration = Duration::from_millis(1200);
/// 切换侧栏视图时，视图切换中选中段滑到新位置的时长，取 [`TAB_SLIDE`]。
pub(super) const VIEW_SLIDE: Duration = TAB_SLIDE;
/// 设置中开关切换时圆钮滑动、底色渐变的时长，取 [`TAB_SLIDE`]。
///
/// macOS 系统开关的动画约为 0.2 秒；此处的开关更小，滑动距离更短，因此时长略短。
pub(super) const SWITCH_SLIDE: Duration = TAB_SLIDE;
/// 位置浮窗（定义、用法、书签）出现的动画时长（取自调参）：浮窗从名字一侧滑出并淡入。
pub(super) const POPUP_IN: Duration = Duration::from_millis(150);
/// 位置浮窗消失的动画时长（取自调参）：短于 [`POPUP_IN`]，浮窗在原位置淡出。
pub(super) const POPUP_OUT: Duration = Duration::from_millis(110);
/// 拖动预览中的块时浮层抬起（阴影加深、上移）的时长（取自调参）：短于 [`TREE_ANIMATION`]，
/// 按下后浮层立即与原位置分开，不推迟拖动的反馈。
pub(crate) const BLOCK_LIFT: Duration = Duration::from_millis(120);
/// 拖动放下后各块、各列表项滑到新位置的时长（取自调参）：长于 [`MARKDOWN_MOTION`]，
/// 移动距离可达数屏，过短时难以分辨被移动的内容去了哪里。
pub(crate) const DROP_SLIDE: Duration = Duration::from_millis(200);
/// 可编辑的预览重排后各块滑到新位置、新显示的标记淡入的时长，取 [`TREE_ANIMATION`]。
pub(crate) const MARKDOWN_MOTION: Duration = TREE_ANIMATION;
/// PDF 预览与图片预览缩放、PDF 缩略图栏滑入滑出的时长，取 [`TREE_ANIMATION`]。
pub(crate) const PDF_MOTION: Duration = TREE_ANIMATION;
/// LaTeX 预览右上角编译状态随文字变宽、变窄的时长，取 [`TREE_ANIMATION`]。
pub(crate) const LATEX_STATUS_MOTION: Duration = TREE_ANIMATION;
/// 对话框主按钮随文字（例如连接的进度）变宽、变窄的时长，取 [`TREE_ANIMATION`]。
pub(crate) const CONFIRM_MOTION: Duration = TREE_ANIMATION;
/// 设置浮层出现的时长（取自调参）：卡片面积远大于小浮窗，时长相应加长。
pub(super) const DIALOG_IN: Duration = Duration::from_millis(220);
/// 设置浮层消失的时长（取自调参），短于 [`DIALOG_IN`]。
pub(super) const DIALOG_OUT: Duration = Duration::from_millis(150);

/// 返回浮层卡片（设置、`⌘P` 面板、输入条）出现、消失途中的（不透明度，缩放）。
///
/// 出现时整体淡入并从 95% 放大到原大，消失时整体淡出并略微缩小。
pub fn dialog_curve(opening: bool, clock: Clock) -> (f32, f32) {
    let t = clock.progress();
    if opening {
        (t, 0.95 + 0.05 * t)
    } else {
        (1.0 - t, 1.0 - 0.02 * t)
    }
}

/// `⌘P` 面板、输入条（跳转到行、新建分支等）出现和消失的动画，使用 [`dialog_curve`]。
///
/// 关闭的途径较多（`Esc`、回车、点击外部、焦点移走），因此不在各处记录，而由
/// [`App::track_card`] 每帧绘制时与上一帧比较：打开时淡入，关闭时用最后一帧保存的卡片淡出。
#[derive(Debug, Default)]
pub struct CardFx {
    /// 上一帧绘制时是否处于打开状态。
    shown: bool,
    /// 出现（`true`）或消失的动画；不在动画中时为 `None`。
    pub motion: Option<(bool, Clock)>,
    /// 最近一帧绘制的卡片（位置为逻辑像素，不含阴影），用于关闭后的淡出。
    pub shot: Option<(cpui_render::Rect, cpui_render::Capture)>,
    /// 淡入途中存放卡片下方内容（连同阴影）的缓冲，每帧复用；淡入结束后释放。
    pub base: Option<cpui_render::Capture>,
    /// 卡片开着换了一页（见 [`App::turn_card`]）时，换页之前的画面及其淡出的时钟；保留到新
    /// 的一页淡入结束。
    pub turning: Option<(Clock, cpui_render::Rect, cpui_render::Capture)>,
}

impl CardFx {
    /// 卡片已关闭且正在淡出时，返回动画时钟、卡片位置和最后一帧的卡片画面。
    pub fn closing(&self) -> Option<(Clock, cpui_render::Rect, &cpui_render::Capture)> {
        match (self.motion, &self.shot) {
            (Some((false, clock)), Some((rect, shot))) if !self.shown => Some((clock, *rect, shot)),
            _ => None,
        }
    }

    fn settle(&mut self) {
        if self.motion.is_some_and(|(_, clock)| clock.done()) {
            self.motion = None;
        }
        if self.motion.is_none() {
            self.base = None;
            self.turning = None;
        }
        if !self.shown && self.motion.is_none() {
            self.shot = None;
        }
    }
}

/// 浮层卡片的种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// `⌘P` 面板（文件、命令、符号）。
    ///
    /// 不含位置浮窗，位置浮窗使用单独的动画。
    Picker,
    /// 编辑区顶部的输入条（跳转到行、新建分支、储藏等）。
    Bar,
    /// 窗口正中的功能对话框（新建工作树）。
    Dialog,
    /// 窗口内绘制的提示框（平台没有系统提示框时使用）。
    Alert,
    /// 在文件中查找的对话框。
    Search,
    /// 窗口内绘制的菜单（平台没有系统菜单时使用）：只有出现的动画，关闭时直接消失。
    Menu,
    /// 插件的输入对话框和声明式对话框：只有出现的动画，关闭时直接消失。
    Plugin,
}

impl Card {
    /// 返回卡片的圆角半径：输入条和面板用较小的 `RADIUS_BAR`，对话框和提示框用 `RADIUS_CARD`。
    pub fn radius(self) -> f32 {
        match self {
            Card::Picker | Card::Bar => winc_theme::RADIUS_BAR,
            Card::Dialog | Card::Alert | Card::Search | Card::Plugin => winc_theme::RADIUS_CARD,
            Card::Menu => winc_theme::RADIUS_POPUP,
        }
    }

    /// 返回出现的动画时长：菜单与位置浮窗相同，其余卡片用 [`DIALOG_IN`]。
    fn opening(self) -> Duration {
        match self {
            Card::Menu => POPUP_IN,
            _ => DIALOG_IN,
        }
    }

    /// 关闭时是否有淡出的动画。
    fn fades_out(self) -> bool {
        !matches!(self, Card::Menu | Card::Plugin)
    }
}

/// 把未加缓动的进度 `t`（0 到 1）换算为三次缓出（先快后慢）的进度。
pub(super) fn ease_out(t: f32) -> f32 {
    1.0 - (1.0 - t).powi(3)
}

/// 一段动画的时钟：从开始起经过 `duration` 结束，进度按三次缓出（先快后慢）计算。
#[derive(Debug, Clone, Copy)]
pub struct Clock {
    start: Instant,
    duration: Duration,
    /// 测试中固定的已用时间，使截图每次都相同。
    #[cfg(test)]
    frozen: Option<Duration>,
}

impl Clock {
    /// 创建从当前时刻开始、时长为 `duration` 的时钟。
    pub(super) fn new(duration: Duration) -> Clock {
        Clock {
            start: Instant::now(),
            duration,
            #[cfg(test)]
            frozen: None,
        }
    }

    /// 返回已用时间固定为 `at` 的时钟，测试中的进度不随实际时间变化。
    #[cfg(all(test, unix))]
    pub(crate) fn stopped(duration: Duration, at: Duration) -> Clock {
        Clock {
            frozen: Some(at),
            ..Clock::new(duration)
        }
    }

    fn elapsed(&self) -> Duration {
        #[cfg(test)]
        if let Some(at) = self.frozen {
            return at;
        }
        self.start.elapsed()
    }

    /// 返回应用缓出曲线之后的进度：0 表示刚开始，1 表示已结束。
    pub fn progress(&self) -> f32 {
        ease_out(self.linear())
    }

    /// 返回未加缓动的进度（经过的时间占时长的比例）：0 表示刚开始，1 表示已结束。
    ///
    /// 需要其他曲线时（例如消失时先慢后快）由调用方在此基础上计算。
    pub fn linear(&self) -> f32 {
        (self.elapsed().as_secs_f32() / self.duration.as_secs_f32()).min(1.0)
    }

    /// 返回从 `from` 过渡到 `to` 的动画在当前进度下的值。
    pub fn between(&self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.progress()
    }

    /// 返回滚动位置（显示行）从 `from` 过渡到 `to` 在当前进度下的值。
    pub fn between_rows(&self, from: f64, to: f64) -> f64 {
        from + (to - from) * f64::from(self.progress())
    }

    /// 返回淡出途中的不透明度：按未加缓动的进度从 1 平滑降到 0。
    pub fn fade_out(&self) -> f32 {
        1.0 - stage(self.linear(), 0.0, 1.0)
    }

    /// 返回先淡入、停留、再淡出途中的不透明度，淡入和淡出各用 `edge`。
    pub fn pulse(&self, edge: Duration) -> f32 {
        let edge = (edge.as_secs_f32() / self.duration.as_secs_f32()).min(0.5);
        let t = self.linear();
        stage(t, 0.0, edge) * (1.0 - stage(t, 1.0 - edge, 1.0))
    }

    /// 创建与 `self` 同时开始、时长为 `duration` 的时钟。
    pub fn lasting(self, duration: Duration) -> Clock {
        Clock { duration, ..self }
    }

    /// 创建在 `self` 结束时开始、时长为 `duration` 的时钟；开始之前进度为 0。
    pub fn then(self, duration: Duration) -> Clock {
        Clock {
            start: self.start + self.duration,
            duration,
            #[cfg(test)]
            frozen: self.frozen.map(|at| at.saturating_sub(self.duration)),
        }
    }

    /// 返回往回走的时钟：时长不变，从此刻继续当前的位置反向过渡，新时钟的进度等于 1 减去
    /// 当前的进度，动画不会跳变。
    pub fn reversed(&self) -> Clock {
        let back = 1.0 - self.progress();
        // 缓出曲线的反函数：进度为 `back` 时经过的时间比例。
        let linear = 1.0 - (1.0 - back).cbrt();
        let elapsed = self.duration.mul_f32(linear);
        Clock {
            start: Instant::now()
                .checked_sub(elapsed)
                .unwrap_or_else(Instant::now),
            duration: self.duration,
            #[cfg(test)]
            frozen: self.frozen.map(|_| elapsed),
        }
    }

    /// 返回时长。
    pub fn duration(&self) -> Duration {
        self.duration
    }

    /// 是否已经过 `duration`，即动画已结束。
    pub fn done(&self) -> bool {
        self.elapsed() >= self.duration
    }
}

/// 返回 `t` 在 `start` 到 `end` 区间内的平滑过渡值，0 到 1。
///
/// `t` 不大于 `start` 时为 0，不小于 `end` 时为 1，区间两端的变化率为 0。
pub fn stage(t: f32, start: f32, end: f32) -> f32 {
    let x = ((t - start) / (end - start)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// 返回显示比例为 `share` 的元素中内容的不透明度，0 到 1。
///
/// 比例小于 [`REVEAL_FROM`] 时内容不显示，此后平滑淡入，展开途中内容不与相邻元素重叠。
pub fn reveal(share: f32) -> f32 {
    stage(share, REVEAL_FROM, 1.0)
}

impl App {
    /// 在绘制 `card` 之前与上一帧的状态比较：刚打开（`open`）时开始淡入，刚关闭时开始淡出。
    pub(crate) fn track_card(&mut self, card: Card, open: bool) {
        let shown = self.card_fx(card).shown;
        if shown != open {
            let motion = (open || card.fades_out())
                .then(|| self.clock(if open { card.opening() } else { DIALOG_OUT }))
                .flatten()
                .map(|clock| (open, clock));
            let fx = self.card_fx(card);
            fx.shown = open;
            fx.motion = motion;
            if open {
                fx.shot = None;
            }
        }
    }

    /// 开着的 `card` 即将换成另一页内容：换页之前的画面原地淡出，新的一页按出现的动画淡入。
    ///
    /// 卡片没有开着，或系统要求减弱动态效果时什么都不做。
    pub(crate) fn turn_card(&mut self, card: Card) {
        let (leave, enter) = (self.clock(DIALOG_OUT), self.clock(DIALOG_IN));
        let fx = self.card_fx(card);
        let (Some(leave), Some(enter), true) = (leave, enter, fx.shown) else {
            return;
        };
        let Some((rect, shot)) = fx.shot.take() else {
            return;
        };
        fx.turning = Some((leave, rect, shot));
        fx.motion = Some((true, enter));
    }

    /// 返回 `card` 的动画状态。
    pub(crate) fn card_fx(&mut self, card: Card) -> &mut CardFx {
        match card {
            Card::Picker => &mut self.overlays.picker.card,
            Card::Bar => &mut self.motion.bar_card,
            Card::Dialog => &mut self.motion.dialog_card,
            Card::Alert => &mut self.motion.alert_card,
            Card::Search => &mut self.motion.search_card,
            Card::Menu => &mut self.motion.menu_card,
            Card::Plugin => &mut self.motion.plugin_card,
        }
    }

    /// 创建一段时长为 `duration` 的动画时钟，并按窗口所在显示器更新帧间隔 `frame_interval`。
    ///
    /// 没有窗口，或动态效果已关闭（见 [`App::animations_on`]）时返回 `None`，调用方应直接跳到
    /// 动画终点。
    pub(super) fn clock(&mut self, duration: Duration) -> Option<Clock> {
        let window = self.window.handle.as_ref()?;
        if !self.animations_on() {
            return None;
        }

        self.frame.frame_interval = frame_interval(window);
        Some(Clock::new(duration))
    }

    /// 是否播放过渡动画：以设置（`ui.animations`）为准，没有设置时跟随系统的「减弱动态效果」。
    ///
    /// 系统的设置只在 macOS 和 Windows 上读取，测试中视为未开启，使结果不随运行测试的机器变化。
    pub(crate) fn animations_on(&self) -> bool {
        let reduced = !cfg!(test) && system_reduces_motion();
        self.config.ui_animations.unwrap_or(!reduced)
    }

    /// 清除已经结束的动画。
    ///
    /// 每帧绘制之前调用，使动画的最后一帧按终点状态绘制。
    pub(super) fn settle_animations(&mut self) {
        fn settle<T>(slot: &mut Option<T>, clock: impl Fn(&T) -> Clock) {
            if slot.as_ref().is_some_and(|m| clock(m).done()) {
                *slot = None;
            }
        }
        if self.panes.motion.as_ref().is_some_and(|m| m.done()) {
            self.panes.motion = None;
        }

        settle(&mut self.panels.sidebar.motion, |m| m.clock);
        self.settle_plugin_panel();
        settle(&mut self.panels.tree.motion, |m| m.clock);
        self.panels.tree.labels.settle();
        self.git.commit.names.settle();
        self.panels.global.names.settle();
        settle(&mut self.git.commit.shift, |s| s.clock);
        settle(&mut self.git.context_row.motion, |m| m.1);
        settle(&mut self.git.commit.motion, |m| m.clock);
        settle(&mut self.git.log.branches_motion, |m| m.1);
        settle(&mut self.git.log.details_motion, |m| m.1);
        settle(&mut self.git.log.branch_fold, |m| m.clock);
        settle(&mut self.git.log.details_fold, |m| m.clock);
        settle(&mut self.git.log.panel_fold, |m| m.clock);
        settle(&mut self.git.log.files_motion, |m| m.1);
        self.git.log.details_names.settle();
        self.git.log.panel_names.settle();
        self.git.log.branch_names.settle();
        self.git.log.pills.settle();
        settle(&mut self.git.commit.fold_motion, |m| m.clock);
        settle(&mut self.git.commit.message_motion, |m| m.1);
        settle(&mut self.git.commit.button_motion, |m| m.1);
        settle(&mut self.git.commit.stashes.motion, |m| m.1);
        settle(&mut self.git.commit.worktrees.motion, |m| m.1);
        settle(&mut self.git.commit.history.drawer.motion, |m| m.1);
        settle(&mut self.git.panel.motion, |m| m.1);
        settle(&mut self.panels.outline.motion, |m| m.1);
        settle(&mut self.panels.outline.fold, |f| f.clock);
        self.panels.sections.settle();
        settle(&mut self.preview.markdown.toc_fade, |c| *c);
        settle(&mut self.preview.markdown.toc_close, |c| *c);
        settle(&mut self.preview.markdown.toc_glow, |g| g.1);
        settle(&mut self.git.commit.history.card_slide, |s| s.1);
        settle(&mut self.preview.markdown.toc_pin, |p| p.1);
        settle(&mut self.preview.markdown.toc_flash, |f| f.1);
        settle(&mut self.preview.markdown.anchor_flash, |f| f.1);
        settle(&mut self.git.commit.card.motion, |m| m.1);
        settle(&mut self.git.commit.undo.motion, |m| m.1);
        settle(&mut self.panels.global.field_motion, |m| m.2);
        settle(&mut self.panels.global.motion, |m| m.clock);
        settle(&mut self.motion.fold_motion, |m| m.clock);
        if let Some(motion) = &mut self.motion.caret_motion {
            motion.settle();
        }
        self.finish_diff_fold(false);
        self.finish_combined_fold(false);
        settle(&mut self.scroll.glide, |g| g.clock);
        self.scroll.pane_glides.retain(|g| !g.clock.done());
        settle(&mut self.overlays.picker.motion, |m| m.clock);
        settle(&mut self.preview.pdf.zoom_motion, |m| m.clock);
        settle(&mut self.preview.picture_view.zoom_motion, |m| m.clock);
        settle(&mut self.preview.pdf.strip_motion, |m| m.1);
        settle(&mut self.preview.pdf.status_motion, |m| m.2);
        if let Some(dialog) = &mut self.overlays.form_dialog {
            settle(&mut dialog.confirm_motion, |m| m.2);
        }
        settle(&mut self.preview.pdf.tools.motion, |m| m.1);
        settle(&mut self.overlays.picker.fold, |f| f.clock);
        if self.overlays.picker.places_in.is_some_and(|c| c.done()) {
            self.overlays.picker.places_in = None;
        }
        if self.git.branch.finished.is_some_and(|c| c.done()) {
            self.git.branch.finished = None;
        }
        settle(&mut self.overlays.picker.places_out, |g| g.clock);
        self.notices.settle();
        settle(&mut self.diff.fade, |f| f.clock);
        if self.diff.pulse.is_some_and(|c| c.done()) {
            self.diff.pulse = None;
        }
        settle(&mut self.panels.sidebar.view_slide, |s| s.1);
        settle(&mut self.settings.motion, |m| m.1);
        self.overlays.picker.card.settle();
        self.motion.bar_card.settle();
        self.motion.dialog_card.settle();
        self.motion.alert_card.settle();
        self.motion.search_card.settle();
        self.motion.menu_card.settle();
        self.motion.plugin_card.settle();
        if self.settings.motion.is_none() {
            self.settings.cache = None;
        }
        settle(&mut self.settings.mode_slide, |s| s.1);
        settle(&mut self.settings.plugin_tab_slide, |s| s.1);
        settle(&mut self.settings.plugin_subtab_slide, |s| s.1);
        settle(&mut self.settings.plugin_detail_fade, |c| *c);
        settle(&mut self.settings.plugin_body_fade, |c| *c);
        settle(&mut self.overlays.tooltip.leaving, |l| l.3);
        if let Some(bar) = &mut self.disk.loads.bar {
            bar.settle();
        }
        settle(&mut self.settings.switch_slide, |s| s.1);
        settle(&mut self.settings.key_slide, |s| s.1);
        settle(&mut self.motion.setup_intro, |c| *c);
        settle(&mut self.motion.setup_outro, |c| *c);
        settle(&mut self.motion.setup_page, |c| *c);
        settle(&mut self.motion.about_logo, |l| l.0);
        self.show_update_notice();
        settle(&mut self.git.log.fade, |c| *c);
        self.settle_hint();
        self.tabs.slides.retain(|s| !s.clock.done());
        self.tabs.closing.retain(|g| !g.clock.done());
        self.tabs.opening.retain(|(_, c)| !c.done());
        self.terminal.strip.settle();
        for dock in crate::app::terminal::Dock::ALL {
            let state = self.terminal.dock_mut(dock);
            settle(&mut state.motion, |m| m.clock);
            settle(&mut state.grow, |c| *c);
            settle(&mut state.theme_fade, |(_, _, c)| *c);
        }
        settle(&mut self.preview.markdown.motion, |m| m.clock);
        settle(&mut self.http.finished, |f| f.clock);
        self.status.motion.settle();
    }

    /// 一帧绘制完成后，如果仍有动画在进行，则安排下一帧。只有加载图标在转动时按计时器每隔
    /// [`SPIN_INTERVAL`] 绘制一帧。
    ///
    /// 存在显示链接时，由显示链接在下一次屏幕刷新时唤醒界面；否则按计时器，
    /// 在本帧开始时刻 `started` 之后经过一个 `frame_interval` 唤醒。
    pub(super) fn schedule_frame(&mut self, started: Instant) {
        let animating = self.animating();
        let interval = self.frame.frame_interval;
        self.frame.next_frame =
            (!animating && self.spinning()).then(|| started + interval.max(SPIN_INTERVAL));
        #[cfg(any(target_os = "macos", windows))]
        if let Some(link) = &mut self.frame.display_link {
            link.set_running(animating);
            return;
        }
        if animating {
            self.frame.next_frame = Some(started + interval);
        }
    }

    /// 本帧未能绘制时（呈现缓冲均被合成器占用，见 `Renderer::draw`）安排重绘。
    ///
    /// 不立即重试，避免界面线程空转等待。存在显示链接时由显示链接在下一次刷新时请求重绘；
    /// 显示链接没有回调时（窗口被遮挡），由计时器在两个 `frame_interval` 后重试，
    /// 绘制成功后 [`Self::schedule_frame`] 会取消该计时器。
    pub(super) fn retry_frame(&mut self, started: Instant) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(link) = &mut self.frame.display_link {
            link.set_running(true);
            self.frame.next_frame = Some(started + self.frame.frame_interval * 2);
            return;
        }
        self.frame.next_frame = Some(started + self.frame.frame_interval);
    }

    /// 是否有加载图标在转动，或有插件市场的加载占位在闪动。持续到操作结束，时长没有上限，与
    /// [`Self::animating`] 中的过渡分开判断。
    pub(super) fn spinning(&self) -> bool {
        self.notices.spinning()
            || self.http_animating()
            || self.plugin_buttons_spinning()
            || self.plugin_settings_spinning()
            || ((self.git.branch.running.is_some()
                || self.commit_refreshing()
                || self.git.commit.generating.running())
                && self.commit_shown())
    }

    /// 是否有过渡动画正在进行，包括滚动条的淡入、淡出和变色。
    pub(super) fn animating(&self) -> bool {
        self.panels.sidebar.motion.is_some()
            || self.plugin_panel_moving()
            || self.panels.tree.motion.is_some()
            || self.panes.motion.is_some()
            || self.panels.tree.labels.moving()
            || self.git.commit.names.moving()
            || self.panels.global.names.moving()
            || self.git.commit.shift.is_some()
            || self.git.commit.motion.is_some()
            || self.git.log.branches_motion.is_some()
            || self.git.log.details_motion.is_some()
            || self.git.log.branch_fold.is_some()
            || self.git.log.details_fold.is_some()
            || self.git.log.panel_fold.is_some()
            || self.git.log.files_motion.is_some()
            || self.git.log.details_names.moving()
            || self.git.log.panel_names.moving()
            || self.git.log.branch_names.moving()
            || self.git.log.pills.moving()
            || self.git.commit.fold_motion.is_some()
            || self.git.commit.message_motion.is_some()
            || self.git.commit.button_motion.is_some()
            || self.git.context_row.motion.is_some()
            || self.git.commit.stashes.motion.is_some()
            || self.git.commit.worktrees.motion.is_some()
            || self.git.commit.history.drawer.motion.is_some()
            || self.git.panel.motion.is_some()
            || self.panels.outline.motion.is_some()
            || self.panels.outline.fold.is_some()
            || self.panels.sections.moving()
            || self.preview.markdown.toc_fade.is_some()
            || self.preview.markdown.toc_close.is_some()
            || self.preview.markdown.toc_glow.is_some()
            || self.git.commit.history.card_slide.is_some()
            || self.preview.markdown.catch_up.pending
            || self.preview.markdown.toc_pin.is_some()
            || self.preview.markdown.toc_flash.is_some()
            || self.preview.markdown.anchor_flash.is_some()
            || self.git.commit.card.motion.is_some()
            || self.git.commit.undo.motion.is_some()
            || self.panels.global.field_motion.is_some()
            || self.panels.global.motion.is_some()
            || self.drag_autoscrolling()
            || self.panels.global.rows_moving()
            || self.motion.fold_motion.is_some()
            || self.motion.diff_fold.is_some()
            || self.git.combined.as_ref().is_some_and(|t| t.folding())
            || self.motion.caret_motion.is_some_and(|m| m.moving())
            || self.scroll.glide.is_some()
            || self.scroll.wheel.glide.is_some()
            || !self.scroll.pane_glides.is_empty()
            || self.scroll.fling.is_some()
            || self.scroll_input_live()
            || self.overlays.picker.motion.is_some()
            || self.preview.pdf.zoom_motion.is_some()
            || self.preview.picture_view.zoom_motion.is_some()
            || self.preview.pdf.strip_motion.is_some()
            || self.preview.pdf.status_motion.is_some()
            || (self.overlays.form_dialog.as_ref()).is_some_and(|d| d.confirm_motion.is_some())
            || self.preview.pdf.tools.motion.is_some()
            || self.overlays.picker.fold.is_some()
            || self.overlays.picker.places_in.is_some()
            || self.overlays.picker.places_out.is_some()
            || self.notices.animating()
            || self.diff.fade.is_some()
            || self.diff.pulse.is_some()
            || self.panels.sidebar.view_slide.is_some()
            || self.settings.motion.is_some()
            || self.overlays.picker.card.motion.is_some()
            || self.motion.bar_card.motion.is_some()
            || self.motion.dialog_card.motion.is_some()
            || self.motion.alert_card.motion.is_some()
            || self.motion.search_card.motion.is_some()
            || self.motion.menu_card.motion.is_some()
            || self.motion.plugin_card.motion.is_some()
            || self.settings.mode_slide.is_some()
            || self.settings.switch_slide.is_some()
            || self.settings.key_slide.is_some()
            || self.motion.setup_intro.is_some()
            || self.motion.setup_outro.is_some()
            || self.motion.setup_page.is_some()
            || self.motion.about_logo.is_some()
            || self.git.log.fade.is_some()
            || self.hint_animating()
            || !self.tabs.slides.is_empty()
            || !self.tabs.closing.is_empty()
            || !self.tabs.opening.is_empty()
            || self.terminal.strip.animating()
            || self.terminal.primary.motion.is_some()
            || self.terminal.primary.grow.is_some()
            || self.terminal.primary.theme_fade.is_some()
            || self.terminal.other.motion.is_some()
            || self.terminal.other.grow.is_some()
            || self.terminal.other.theme_fade.is_some()
            || self.motion.module_fx.moving()
            || self.motion.tool_fold.moving()
            || self.scrollbars_animating()
            || self.preview.markdown.motion.is_some()
            || self.preview.markdown.drag.item_motion.is_some()
            || self
                .preview
                .markdown
                .drag
                .session
                .as_ref()
                .is_some_and(crate::app::preview::markdown::drag::BlockDrag::animating)
            || self.status.motion.moving()
            || self.overlays.tooltip.leaving.is_some()
            || self.tooltip_fading_in()
            || (self.disk.loads.bar).is_some_and(|b| b.clock.is_some())
            || self.http_finishing()
            || self.plugin_settings_animating()
            || (self.git.branch.finished.is_some() && self.commit_shown())
    }
}

mod caret;
pub(crate) use caret::CaretTarget;

mod presence;
pub use presence::*;

/// 悬停提示相对它对着的范围放在哪里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TipPlace {
    /// 按钮下方居中（下方放不下时在上方）。
    Below,
    /// 按钮左侧、与按钮同高：概览标尺紧靠窗口右边缘。
    Beside,
    /// 列表的一行：文字从鼠标的横坐标开始，放在这一行下方（放不下时在上方）。
    Pointer,
}

/// 悬停提示第一行文字之前的图标及其颜色。
pub(crate) type TipIcon = (
    crate::app::plugins::sidebar_pages::PageTabSymbol,
    cpui_render::Color,
);

/// 画出的提示：对着的范围、文字、位置和图标。
pub(crate) type DrawnTip = (Rect, String, TipPlace, Option<TipIcon>);

/// 工具栏按钮悬停提示的计时状态。
#[derive(Default)]
pub struct Tooltip {
    /// 鼠标开始悬停在工具栏按钮上的时刻；悬停足够久后才显示提示。
    pub(crate) since: Option<Instant>,
    /// 提示是否已绘制出来；已绘制时无需再为提示唤醒事件循环。
    pub(crate) shown: bool,
    /// 开始悬停时鼠标的横坐标：对着列表一行的提示从这里开始（见 [`TipPlace::Pointer`]）。
    pub(crate) pointer_x: f32,
    /// 最近一次画出的提示：对着的范围、文字、位置（见 `view::draw_tip`）和图标。
    pub(crate) last: std::cell::RefCell<Option<DrawnTip>>,
    /// 鼠标离开后正在淡出的提示、淡出的时钟和提示的图标。
    pub(crate) leaving: Option<(Rect, String, TipPlace, Clock, Option<TipIcon>)>,
    /// 输入后暂停诊断提示，直到鼠标再次移动。
    pub(in crate::app) lsp_dismissed: bool,
    /// 行尾追溯刚进入或刚被关闭时的鼠标位置：过滤点击/切行后的微小抖动，位移达阈值才开始计时。
    pub(in crate::app) blame_anchor: Option<(f32, f32)>,
}

/// 悬停提示淡入、淡出的时长，取 [`DETAILS_FADE`]：只为缓和出现和消失，比卡片的动画短。
pub(crate) const TOOLTIP_FADE: Duration = DETAILS_FADE;

impl App {
    /// 行尾 Git Blame 悬浮卡片的显示延迟（毫秒，默认 900 ms，可在配置中调整）。
    pub(crate) fn inline_blame_hover_delay(&self) -> Duration {
        Duration::from_millis(
            self.config
                .git_inline_blame_hover_delay
                .unwrap_or(winc_config::Config::GIT_INLINE_BLAME_HOVER_DELAY),
        )
    }

    /// 当前悬停目标对应的提示延迟：行尾 Git Blame 卡片使用 [`Self::inline_blame_hover_delay`]，
    /// 普通提示用 [`TOOLTIP_DELAY`]。
    pub(crate) fn tooltip_delay(&self) -> Duration {
        if matches!(self.pointer.hover, Hover::InlineBlame(_)) {
            self.inline_blame_hover_delay()
        } else {
            winc_theme::TOOLTIP_DELAY
        }
    }

    /// 悬停提示此刻的不透明度：停留满 [`Self::tooltip_delay`] 之后在 [`TOOLTIP_FADE`] 内淡入；关闭了
    /// 动画效果时直接显示。
    pub(crate) fn tooltip_opacity(&self) -> f32 {
        let Some(since) = self.overlays.tooltip.since.filter(|_| self.animations_on()) else {
            return 1.0;
        };
        let shown = since.elapsed().saturating_sub(self.tooltip_delay());
        (shown.as_secs_f32() / TOOLTIP_FADE.as_secs_f32()).min(1.0)
    }

    /// 悬停提示是否正在淡入。
    fn tooltip_fading_in(&self) -> bool {
        self.overlays.tooltip.shown && self.tooltip_opacity() < 1.0
    }

    /// 立即关闭诊断卡片和行尾追溯卡片：按键、点击、跳转或滚动后不在鼠标下继续显示。
    pub(in crate::app) fn dismiss_hover_card(&mut self) {
        let diagnostic = matches!(self.pointer.hover, Hover::LspDiagnostic(_));
        let blame = matches!(self.pointer.hover, Hover::InlineBlame(_));
        let mouse = self.mouse();
        let tip = &mut self.overlays.tooltip;
        if blame {
            tip.blame_anchor = Some(mouse);
        }
        if (diagnostic || blame) && tip.since.take().is_some() {
            tip.last.take();
            tip.leaving = None;
            tip.shown = false;
            tip.lsp_dismissed |= diagnostic;
            self.request_redraw();
        }
    }

    /// 悬停的目标变了：正显示着的提示开始淡出。
    pub(super) fn leave_tooltip(&mut self) {
        let last = self.overlays.tooltip.last.take();
        // 诊断卡片和追溯卡片带着按钮与代码，直接消失，不按普通提示淡出。
        if matches!(
            self.pointer.hover,
            Hover::LspDiagnostic(_) | Hover::InlineBlame(_)
        ) {
            return;
        }
        if let (true, Some((rect, label, place, icon))) = (self.overlays.tooltip.shown, last) {
            let clock = self.clock(TOOLTIP_FADE);
            self.overlays.tooltip.leaving = clock.map(|c| (rect, label, place, c, icon));
        }
    }
}

/// 光标闪烁的状态：当前是否显示，以及闪烁周期的起点。
pub struct Blink {
    /// 是否绘制光标：处于闪烁周期的显示阶段时为真；窗口没有焦点时为假。
    pub(crate) visible: bool,
    /// 光标闪烁周期的起点；按键、点击等操作会重置该起点，使光标立即显示。
    pub(in crate::app) epoch: Instant,
}

impl Default for Blink {
    fn default() -> Self {
        Self {
            visible: true,
            epoch: Instant::now(),
        }
    }
}

/// 系统是否开启了「减弱动态效果」，在 Windows 上为关闭了「动画效果」。没有读取该设置的平台上
/// 为否。
fn system_reduces_motion() -> bool {
    #[cfg(target_os = "macos")]
    {
        crate::macos::reduce_motion()
    }
    #[cfg(windows)]
    {
        !crate::windows::client_area_animation()
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        false
    }
}

/// 界面各处出现、消失与折叠的过渡动画。
pub(crate) struct Motions {
    /// 首次设置开场动画的时钟；没有在播放时为 `None`。
    pub(crate) setup_intro: Option<animation::Clock>,
    /// 点击「完成」之后从「首次设置」换到开始页的过渡动画的时钟；没有在播放时为 `None`。
    pub(crate) setup_outro: Option<animation::Clock>,
    /// 「首次设置」两页之间切换的过渡动画的时钟；没有在播放时为 `None`。
    pub(crate) setup_page: Option<animation::Clock>,
    /// 「关于」页的图标逐层出现的动画：时钟，以及动画开始前等待的那一段占时长的比例（设置
    /// 浮层出现期间）；没有在播放时为 `None`。
    pub(crate) about_logo: Option<(animation::Clock, f32)>,
    /// 工具栏按钮收入「⋯」或从「⋯」中移出的动画。
    pub(crate) tool_fold: ToolFold,
    /// 编辑区顶部输入条出现、消失的动画。
    pub(in crate::app) bar_card: animation::CardFx,
    /// 对话框出现、消失的动画。
    pub(crate) dialog_card: animation::CardFx,
    /// 窗口内绘制的提示框出现、消失的动画。
    pub(crate) alert_card: animation::CardFx,
    /// 在文件中查找的对话框出现、消失的动画。
    pub(crate) search_card: animation::CardFx,
    /// 窗口内绘制的菜单出现的动画。
    pub(crate) menu_card: animation::CardFx,
    /// 插件输入对话框出现的动画。
    pub(crate) plugin_card: animation::CardFx,
    /// 开关 Git、终端模块时，视图切换器中的「提交」一段、状态栏的终端开关和分支名
    /// 出现、消失的动画。
    pub(crate) module_fx: animation::ModuleFx,
    /// 代码折叠、展开的动画。
    pub fold_motion: Option<FoldMotion>,
    /// 差异标签中未改动内容折叠、展开的过渡。
    pub(crate) diff_fold: Option<diff::DiffFoldMotion>,
    /// 主光标从上一位置滑到新位置的动画。
    pub(crate) caret_motion: Option<caret::CaretMotion>,
}

#[cfg(test)]
mod tests;
