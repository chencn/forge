//! 滚轮与触控板的滚动：换算滚动量（按住 `Alt` 时鼠标滚轮加快）、按手势锁定方向、鼠标滚轮的
//! 过渡，以及按屏幕刷新安排绘制。
//!
//! 按住主修饰键时的缩放与调整字号在 `input/mouse.rs` 中处理，其余的滚轮事件交给
//! [`App::on_wheel`] 或带手势信息的 [`App::scroll_by_wheel`]。

use super::*;

use winit::event::{MouseScrollDelta, TouchPhase};

/// 其他系统上鼠标滚轮滚动一格的距离（逻辑像素）。
///
/// 依据 Wayland 的 `axis_value120`：一格记为 120，每单位合 1 逻辑像素。
#[cfg(not(any(windows, target_os = "macos")))]
const WHEEL_NOTCH: f32 = 120.0;

/// macOS 上鼠标滚轮一格滚动的行数，横向滚动时为字符数。
///
/// macOS 没有每格行数的设置，系统已按滚动速度放大报告的格数；取 Windows 的默认设置 3。
#[cfg(target_os = "macos")]
const WHEEL_LINES: u32 = 3;

/// 按住 `Alt`（`⌥`）转动鼠标滚轮时每格滚动距离的倍数。
///
/// 取自调参：每格 3 行时加倍为 15 行，仍少于一屏的行数，连续转动时经过的内容不会整屏跳过。
const FAST_WHEEL: f32 = 5.0;

/// 两次触控板滚动事件的间隔超过该值时视为新的手势（毫秒）。
///
/// 取自调参：用于没有手势阶段信息的事件，远长于手势进行中相邻事件的间隔。
pub(in crate::app) const WHEEL_GESTURE_GAP: Duration = Duration::from_millis(150);

/// 最近一次触控板或触摸滚动之后保持逐帧绘制的时长（毫秒）。
///
/// 长于 60 Hz 屏幕的一帧（16.7 毫秒）：事件按刷新的节奏送达时，手势进行中显示链接不在两次事件
/// 之间暂停；手势结束后在 120 Hz 屏幕上至多多绘制 3 帧。
const SCROLL_INPUT_HOLD: Duration = Duration::from_millis(20);

/// 鼠标滚轮一段过渡的基础时长，取跳转式滚动的时长。
///
/// 同方向连续滚动时，新一段的时长为此值与上一段已运行时间之和，速度从上一段当前的速度开始。
const WHEEL_GLIDE_DURATION: Duration = crate::app::animation::SCROLL_GLIDE;

/// 以 `LineDelta` 上报的触控板滚动每个事件的过渡时长（毫秒），续接的方式与鼠标滚轮相同。
///
/// 取自调参：约为 60 Hz 上报时两个事件的间隔，两次事件之间的每一帧都有位移。再长时内容明显
/// 落后于手指。
const TOUCHPAD_GLIDE_DURATION: Duration = Duration::from_millis(30);

/// 一段过渡的初速度上限，单位为该段的平均速度。不续接上一段的过渡取该值，此时进度与
/// `ease_out` 相同。
const GLIDE_SPEED: f32 = 3.0;

/// 返回时间进度 `t`（0 到 1）对应的距离比例和速度。`start` 是 `t` 为 0 时的速度，终点速度为 0，
/// 速度的单位为整段的平均速度。
fn glide_curve(t: f32, start: f32) -> (f32, f32) {
    let at = start * t * (1.0 - t).powi(2) + t * t * (3.0 - 2.0 * t);
    let speed = (1.0 - t) * (start * (1.0 - 3.0 * t) + 6.0 * t);
    (at, speed)
}

/// 触控板手势锁定的滚动方向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Axis {
    /// 只横向滚动。
    Horizontal,
    /// 只竖直滚动。
    Vertical,
}

impl Axis {
    /// 返回位移 (`dx`, `dy`) 的主方向；两者相等时取竖直方向。
    fn of(dx: f32, dy: f32) -> Axis {
        if dy.abs() >= dx.abs() {
            Axis::Vertical
        } else {
            Axis::Horizontal
        }
    }

    /// 只保留位移 (`dx`, `dy`) 中本方向的分量。
    fn keep(self, dx: f32, dy: f32) -> (f32, f32) {
        match self {
            Axis::Vertical => (0.0, dy),
            Axis::Horizontal => (dx, 0.0),
        }
    }
}

/// 鼠标滚轮的过渡状态：一次或连续多格滚动的距离分多帧完成。
///
/// 开始时记下滚动的区域，各帧都滚动该区域；鼠标移到其他区域后不改变。
#[derive(Debug, Clone)]
pub struct WheelGlide {
    /// 本段过渡的起点到目标的总距离（横，纵），单位为逻辑像素。
    distance: (f32, f32),
    /// 本段已经应用的比例（缓出之后），取值 0 到 1。
    applied: f32,
    /// 本段的初速度，见 [`glide_curve`]。
    speed: f32,
    /// 本段过渡的开始时刻；同方向续接时为上一帧的时刻。
    started: Instant,
    /// 本段过渡的时长；同方向续接时随上一段已运行的时间延长。
    duration: Duration,
    /// 上一帧应用距离的时刻，续接新一段时作为起点。
    sampled: Instant,
    /// 滚动的区域。
    pub(crate) target: ScrollTarget,
    /// 开始时鼠标的位置（逻辑像素），见 [`App::scroll_target_by`]。
    pub(crate) origin: (f32, f32),
    /// 是否按住 `Shift`：竖直滚动按横向处理。
    pub(crate) shift: bool,
    /// 开始时的前台窗格：在其他窗格上滚动时临时换到前台的那个。
    pub(crate) pane: winc_editor::panes::PaneId,
}

impl WheelGlide {
    /// 返回尚未完成的距离（横，纵）（逻辑像素）。
    fn rest(&self) -> (f32, f32) {
        let left = 1.0 - self.applied;
        (self.distance.0 * left, self.distance.1 * left)
    }

    /// 同方向的新滚动到达时，把尚未完成的距离与新距离合并，并从上一帧的位置继续。
    ///
    /// 新一段的时长为 `base` 与上一段已经运行的时间之和，见 [`WHEEL_GLIDE_DURATION`]。方向相反
    /// 或上一段已经结束（没有余下的距离）时返回 `false`，由调用方开始一段新的过渡。
    fn extend(&mut self, delta: (f32, f32), base: Duration) -> bool {
        let left = self.rest();
        if left.0 * delta.0 + left.1 * delta.1 <= 0.0 {
            return false;
        }
        let ran = self.sampled.saturating_duration_since(self.started);
        let duration = base + ran;
        let distance = (left.0 + delta.0, left.1 + delta.1);
        let length = |(x, y): (f32, f32)| x.hypot(y);
        let (_, speed) = glide_curve(self.progress(self.sampled), self.speed);
        let speed = speed * length(self.distance) / self.duration.as_secs_f32();
        self.speed = (speed * duration.as_secs_f32() / length(distance)).clamp(0.0, GLIDE_SPEED);
        self.distance = distance;
        self.applied = 0.0;
        self.started = self.sampled;
        self.duration = duration;
        true
    }

    /// 返回时刻 `now` 的时间进度，取值 0 到 1。
    fn progress(&self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        (elapsed / self.duration.as_secs_f32()).min(1.0)
    }

    /// 在时刻 `now` 应用本帧应滚动的距离，返回该距离以及过渡是否已经结束。
    fn take_step(&mut self, now: Instant) -> ((f32, f32), bool) {
        let progress = self.progress(now);
        let (applied, _) = glide_curve(progress, self.speed);
        let fraction = applied - self.applied;
        self.applied = applied;
        self.sampled = now;
        let delta = (self.distance.0 * fraction, self.distance.1 * fraction);
        (delta, progress >= 1.0)
    }
}

/// 滚轮与触控板滚动的状态。
#[derive(Default)]
pub struct Wheel {
    /// 鼠标滚轮或触控板滚动的过渡状态，没有进行中的过渡时为 `None`。
    pub(crate) glide: Option<WheelGlide>,
    /// 调整字号时累计的滚动量（档），满一档调整一次。
    pub(in crate::app) zoom: f32,
    /// 双指捏合调整字号时累计的缩放量（相对变化），满一档调整一次。
    pub(in crate::app) pinch: f32,
    /// 当前的触控板手势是否用于调整字号。
    pub(in crate::app) zooming: bool,
    /// 上一次触控板滚动事件的时刻，用于区分两次手势。
    pub(in crate::app) pixel_at: Option<Instant>,
    /// 当前触控板手势锁定的方向；手势尚未产生位移时为 `None`。
    pub(crate) axis: Option<Axis>,
    /// 当前触控板手势是否开始于可以滚动的语言提示卡片上；只有这样的手势滚动卡片。
    pub(in crate::app) on_tip: bool,
    /// 最近一次触控板或触摸滚动的时刻，见 [`SCROLL_INPUT_HOLD`]。
    pub(in crate::app) input_at: Option<Instant>,
    /// 编辑区横向滚动中尚未体现在滚动位置上的距离（逻辑像素）。
    pub(in crate::app) carry_x: f64,
}

const FRACTIONAL_LINE_IS_TOUCHPAD: bool = !cfg!(target_os = "macos");

impl Wheel {
    /// 判断 `delta` 在时刻 `now` 是否来自连续高精度滚动（触控板或无级滚轮）。
    ///
    /// `PixelDelta` 始终是连续滚动；Windows / Linux 上精密触控板经 `LineDelta` 上报小数增量，
    /// 同一手势（[`WHEEL_GESTURE_GAP`] 内）偶发的整格增量也归入该手势。macOS 上传统鼠标滚轮
    /// 也会因系统加速上报小数 `LineDelta`，触控板始终使用 `PixelDelta`，因此不按触控板处理。
    fn is_continuous(&self, delta: MouseScrollDelta, now: Instant, fractional_line: bool) -> bool {
        match delta {
            MouseScrollDelta::PixelDelta(_) => true,
            MouseScrollDelta::LineDelta(x, y) if fractional_line => {
                x.fract() != 0.0
                    || y.fract() != 0.0
                    || self
                        .pixel_at
                        .is_some_and(|at| now.saturating_duration_since(at) <= WHEEL_GESTURE_GAP)
            }
            MouseScrollDelta::LineDelta(..) => false,
        }
    }

    /// 记录一次滚轮事件的手势状态，返回 `(是否连续触控板滚动, 是否开始了新手势)`。
    fn note_gesture(
        &mut self,
        delta: MouseScrollDelta,
        phase: TouchPhase,
        now: Instant,
        fractional_line: bool,
    ) -> (bool, bool) {
        if !self.is_continuous(delta, now, fractional_line) {
            return (false, false);
        }
        let last = self.pixel_at.replace(now);
        let fresh = phase == TouchPhase::Started
            || last.is_none_or(|at| now.saturating_duration_since(at) > WHEEL_GESTURE_GAP);
        if fresh {
            self.axis = None;
        }
        (true, fresh)
    }
}

impl App {
    /// 记录一次滚轮事件 `delta` 的手势阶段 `phase`，返回 `(是否连续触控板滚动, 是否开始了新手势)`。
    ///
    /// 触控板的事件带 `TouchPhase::Started`，或与上一事件的间隔超过 [`WHEEL_GESTURE_GAP`] 时为新
    /// 手势，此时解除方向的锁定。传统整格鼠标滚轮的事件返回 `(false, false)`。
    pub(in crate::app) fn note_wheel_gesture(
        &mut self,
        delta: MouseScrollDelta,
        phase: TouchPhase,
    ) -> (bool, bool) {
        self.scroll
            .wheel
            .note_gesture(delta, phase, Instant::now(), FRACTIONAL_LINE_IS_TOUCHPAD)
    }

    /// 处理滚轮事件 `delta`：滚动鼠标所在区域对应的内容，每个事件只按位移较大的方向滚动。
    ///
    /// 用于没有手势信息的来源（触摸滚动）；窗口的滚轮事件经 [`Self::scroll_by_wheel`] 处理。
    pub(in crate::app) fn on_wheel(&mut self, delta: MouseScrollDelta) {
        let (x, y) = self.pointer.mouse;
        if let Some(i) = self.lsp_tip_at(x, y)
            && self.hits.lsp_tips[i].max_scroll() > 0.0
        {
            self.lsp_tip_wheel(i, delta, false);
            return;
        }
        self.dismiss_hover_card();
        if let Some(pane) = self.background_pane_at(x, y) {
            self.with_pane(pane, |app| app.scroll_by_wheel(delta, false));
            self.request_redraw();
            self.pace_wheel_frame();
        } else if let Some(group) = self.terminal_group_at(x, y) {
            self.with_terminal_group(group, |app| {
                if let Some(at) = app.terminal_pane_at(x, y) {
                    app.with_terminal_pane(at, |app| app.scroll_by_wheel(delta, false));
                } else {
                    app.scroll_by_wheel(delta, false);
                }
            });
            self.request_redraw();
            self.pace_wheel_frame();
        } else {
            self.scroll_by_wheel(delta, false);
        }
    }

    /// 滚动量 `delta` 对应的距离（逻辑像素），向左和向上滚动为正。
    pub(in crate::app) fn wheel_distance(
        &self,
        delta: MouseScrollDelta,
        continuous: bool,
    ) -> (f32, f32) {
        match delta {
            MouseScrollDelta::LineDelta(x, y) => {
                let (step_x, step_y) = self.wheel_step();
                let speed = if continuous { 1.0 } else { self.wheel_speed() };
                (x * step_x * speed, y * step_y * speed)
            }
            MouseScrollDelta::PixelDelta(p) => {
                let scale = (self.frame.renderer.as_ref()).map_or(1.0, |r| r.scale());
                (p.x as f32 / scale, p.y as f32 / scale)
            }
        }
    }

    /// 处理滚轮事件 `delta`：滚动鼠标所在区域对应的内容。
    ///
    /// `gesture` 为 `true` 时触控板的滚动在整个手势中只沿手势开始时的主方向（见
    /// [`Self::note_wheel_gesture`]），鼠标滚轮按每个事件的主方向。鼠标滚轮的整格滚动和以
    /// `LineDelta` 上报的触控板滚动分多帧完成（[`WheelGlide`]），`PixelDelta` 的滚动量立即生效。
    pub(in crate::app) fn scroll_by_wheel(&mut self, delta: MouseScrollDelta, gesture: bool) {
        self.dismiss_hint();
        self.dismiss_lsp_hover();
        let now = Instant::now();
        let continuous = self
            .scroll
            .wheel
            .is_continuous(delta, now, FRACTIONAL_LINE_IS_TOUCHPAD);
        let (dx, dy) = self.wheel_distance(delta, continuous);
        // 鼠标位于全屏查看的图上时，滚动用于平移或缩放图，不再传给被遮住的预览。
        if self.diagram_view_wheel(dx, dy) {
            self.pace_wheel_frame();
            return;
        }
        if continuous {
            self.scroll.wheel.input_at = Some(now);
        }
        // 触控板竖直滚动时常伴有少量横向位移；只按位移较大的方向滚动，避免长行在竖直滚动时
        // 左右抖动。同一手势中的方向保持不变，斜向滑动不在两个方向之间交替。
        let axis = match self.scroll.wheel.axis {
            Some(axis) if gesture && continuous => axis,
            _ => Axis::of(dx, dy),
        };
        if gesture && continuous && (dx, dy) != (0.0, 0.0) {
            self.scroll.wheel.axis = Some(axis);
        }
        let (dx, dy) = axis.keep(dx, dy);

        let origin = self.pointer.mouse;
        let target = self.scroll_target_at(origin.0, origin.1);
        if gesture && let ScrollTarget::Page(doc) = target {
            self.page_interaction(Some(doc));
        }
        // 滚轮和触控板由用户直接控制：该区域的跳转过渡停在屏幕上显示的位置，从该位置继续。
        self.settle_glide_of(target);
        self.scroll.fling = None;
        if self.wheel_glides(delta, continuous) && self.next_wheel_glide() {
            self.start_wheel_glide((dx, dy), continuous);
        } else {
            self.scroll.wheel.glide = None;
            let shift = self.wheel_shift(dx, !continuous);
            self.scroll_target_by(target, origin, shift, (dx, dy));
        }
        self.pace_wheel_frame();
    }

    /// 是否把竖直滚动按横向处理：按住 `Shift` 转动鼠标滚轮。
    ///
    /// 只用于鼠标滚轮（`line`）。触控板本身支持横向滚动，手指离开后仍持续发出惯性滚动事件；
    /// 此时按 `⇧Tab` 等组合键，惯性滚动会被视为横向滚动，使编辑区意外右移数列。
    fn wheel_shift(&self, dx: f32, line: bool) -> bool {
        self.pointer.modifiers.shift_key() && dx == 0.0 && line
    }

    /// 鼠标滚轮按设置调整滚动距离，触控板保持原有距离。
    pub(in crate::app) fn wheel_sensitivity(&self, continuous: bool) -> f32 {
        if continuous {
            1.0
        } else {
            self.config.mouse_wheel_scroll_sensitivity.unwrap_or(1.0)
        }
    }

    /// 鼠标滚轮每格滚动距离的倍数：设置的倍数，按住 `Alt`（`⌥`）时再乘 [`FAST_WHEEL`]。
    ///
    /// 只用于鼠标滚轮，触控板不加倍，原因同 [`Self::wheel_shift`]。终端中 `Alt` 不加倍：滚轮可能
    /// 上报给终端中的程序，修饰键的含义由程序决定。由程序处理的滚轮也不按设置加倍。
    fn wheel_speed(&self) -> f32 {
        let (x, y) = self.pointer.mouse;
        let speed = self.wheel_sensitivity(false);
        if self.terminal_contains(x, y) {
            let program = self.scroll_target_at(x, y) == ScrollTarget::Terminal
                && (self.terminal_reports_mouse_at(x, y)
                    || self.terminal_alternate_screen_at(x, y));
            if program { 1.0 } else { speed }
        } else if self.pointer.modifiers.alt_key() {
            speed * FAST_WHEEL
        } else {
            speed
        }
    }

    /// 是否对滚动量 `delta` 使用过渡：鼠标滚轮的整格滚动，以及以 `LineDelta` 上报的触控板滚动
    /// （`continuous`）。
    ///
    /// Windows 的高精度触控板上报的事件与屏幕刷新不同步，立即生效时部分帧没有位移。鼠标位于终端时
    /// 不使用过渡：终端把每格滚动转换为发给程序的按键，不可拆分。
    fn wheel_glides(&self, delta: MouseScrollDelta, continuous: bool) -> bool {
        let MouseScrollDelta::LineDelta(x, y) = delta else {
            return false;
        };
        let (mouse_x, mouse_y) = self.pointer.mouse;
        (continuous || x.abs() >= 1.0 || y.abs() >= 1.0)
            && !self.terminal_contains(mouse_x, mouse_y)
    }

    /// 鼠标滚轮滚动一格的距离（逻辑像素），依次为横向和竖直。
    ///
    /// - 终端中为 3 行；程序开启鼠标上报时为 1 行，每格发送一次滚轮上报，由程序决定滚动距离。
    /// - macOS 上为 3 行（`WHEEL_LINES`）：系统按滚动的速度增加每格的行数。
    /// - Windows 上为系统设置的行数；设置为一次滚动一屏时为编辑区的一屏。
    /// - 以上两者每行一个编辑区的行高；横向按同样的字符数，每个字符一个字符宽度。
    /// - 其他系统上为 `WHEEL_NOTCH`。
    pub(in crate::app) fn wheel_step(&self) -> (f32, f32) {
        let (x, y) = self.pointer.mouse;
        if self.terminal_contains(x, y) {
            let lines = if self.scroll_target_at(x, y) == ScrollTarget::Terminal
                && self.terminal_reports_mouse_at(x, y)
            {
                1.0
            } else {
                3.0
            };
            return (
                self.metrics.terminal_cell * lines,
                self.fonts.terminal_line_height * lines,
            );
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            #[cfg(windows)]
            let (rows, chars) = crate::windows::wheel_scroll_amounts();
            #[cfg(target_os = "macos")]
            let (rows, chars) = (Some(WHEEL_LINES), WHEEL_LINES);
            let line = self.fonts.line_height;
            let page = (self.layout.text.h - line).max(line);
            let y = rows.map_or(page, |rows| rows as f32 * line);
            (chars as f32 * self.metrics.cell, y)
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            (WHEEL_NOTCH, WHEEL_NOTCH)
        }
    }

    /// 是否对鼠标滚轮和触控板使用过渡。
    ///
    /// 只有存在显示链接、开着平滑滚动（`editor.smoothScrolling`）和界面动画时使用过渡。
    /// Windows 和 macOS 14 起按显示器的刷新率绘制；其他系统上按计时器绘制，帧与屏幕刷新不同步，
    /// 过渡只增加绘制量而不会更平滑。
    fn next_wheel_glide(&self) -> bool {
        #[cfg(any(target_os = "macos", windows))]
        let follows_refresh = self.frame.display_link.is_some();
        #[cfg(not(any(target_os = "macos", windows)))]
        let follows_refresh = false;
        follows_refresh
            && self.smooth_scrolling()
            && self.window.handle.is_some()
            && self.animations_on()
    }

    /// 鼠标滚轮和以 `LineDelta` 上报的触控板是否平滑滚动（`editor.smoothScrolling`，没写时为是）。
    pub(in crate::app) fn smooth_scrolling(&self) -> bool {
        self.config.smooth_scrolling != Some(false)
    }

    /// 在鼠标所在的区域追加滚动距离 `delta`（逻辑像素），`continuous` 表示来自触控板。
    ///
    /// 进行中的过渡滚动同一区域且方向相同时，从当前画面位置继续并累积目标；方向相反时从当前
    /// 位置重新开始。滚动其他区域时，未完成的距离立即作用于原来的区域，原来的区域在另一个
    /// 窗格里时丢掉。
    fn start_wheel_glide(&mut self, delta: (f32, f32), continuous: bool) {
        let origin = self.pointer.mouse;
        let target = self.scroll_target_at(origin.0, origin.1);
        let shift = self.wheel_shift(delta.0, !continuous);
        let duration = if continuous {
            TOUCHPAD_GLIDE_DURATION
        } else {
            WHEEL_GLIDE_DURATION
        };
        let now = Instant::now();
        let pane = self.editor.panes.focused;
        let mut continued = false;
        if let Some(mut glide) = self.scroll.wheel.glide.take().filter(|g| g.pane == pane) {
            let same_place = glide.target == target && glide.shift == shift;
            if same_place && glide.extend(delta, duration) {
                self.scroll.wheel.glide = Some(glide);
                continued = true;
            } else if !same_place {
                self.scroll_target_by(glide.target, glide.origin, glide.shift, glide.rest());
            }
        }
        if !continued {
            self.scroll.wheel.glide = Some(WheelGlide {
                distance: delta,
                applied: 0.0,
                speed: GLIDE_SPEED,
                started: now,
                duration,
                sampled: now,
                target,
                origin,
                shift,
                pane,
            });
        }
        self.request_redraw();
    }

    /// 应用本帧对应的滚动距离，绘制前调用；过渡结束时清除过渡状态。
    ///
    /// 记下的区域已不可滚动时（切换了标签页、关闭了面板）丢弃余下的距离。
    pub(in crate::app) fn advance_wheel_glide(&mut self) {
        let Some(pane) = self.scroll.wheel.glide.as_ref().map(|g| g.pane) else {
            return;
        };
        if pane != self.editor.panes.focused {
            // 在其他窗格上开始的：换到那个窗格里继续滚。
            let known = self.panes.rects.iter().any(|r| r.id == pane);
            if known {
                self.with_pane(pane, Self::step_wheel_glide);
            } else {
                self.scroll.wheel.glide = None;
            }
            return;
        }
        self.step_wheel_glide();
    }

    /// 应用本帧的一段滚动距离。
    fn step_wheel_glide(&mut self) {
        let Some(glide) = &mut self.scroll.wheel.glide else {
            return;
        };
        let (target, origin, shift) = (glide.target, glide.origin, glide.shift);
        let now = Instant::now();
        let (delta, done) = glide.take_step(now);
        let gone = self.scroll_target_at(origin.0, origin.1) != target;
        if done || gone {
            self.scroll.wheel.glide = None;
        }
        if !gone {
            self.scroll_target_by(target, origin, shift, delta);
        }
    }

    /// 是否在触控板或触摸滚动之后的 [`SCROLL_INPUT_HOLD`] 之内，需要继续逐帧绘制。
    pub(in crate::app) fn scroll_input_live(&self) -> bool {
        (self.scroll.wheel.input_at).is_some_and(|at| at.elapsed() < SCROLL_INPUT_HOLD)
    }

    /// 把滚轮事件引起的绘制推迟到下一次屏幕刷新，每次刷新最多绘制一帧。
    ///
    /// winit 收到重绘请求后在处理完当前事件时绘制，不等待屏幕刷新。滚轮事件与刷新不同步时，
    /// 部分刷新周期绘制两帧，部分周期没有新帧，滚动出现抖动。没有显示链接（macOS 14 以下，或
    /// Windows 上无法启动其线程）或窗口不可见时不推迟。
    pub(in crate::app) fn pace_wheel_frame(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        if self.frame.display_link.is_some() && !self.unseen() {
            self.frame.dirty = false;
            self.retry_frame(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 连续滚动时速度在新的一格到达的时刻不突变，停下后滚完全部距离。
    #[test]
    fn repeated_notches_keep_the_speed_of_the_running_glide() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut glide = WheelGlide {
            distance: (0.0, 60.0),
            applied: 0.0,
            speed: GLIDE_SPEED,
            started: start,
            duration: WHEEL_GLIDE_DURATION,
            sampled: start,
            target: ScrollTarget::Popup,
            origin: (0.0, 0.0),
            shift: false,
            pane: winc_editor::panes::PaneId(0),
        };
        let mut moved = 0.0;
        let mut steps = Vec::new();
        for ms in (8..=1200).step_by(8) {
            let ((_, dy), _) = glide.take_step(at(ms));
            moved += dy;
            if (240..=720).contains(&ms) {
                steps.push(dy);
            }
            if ms % 80 == 0 && ms <= 720 {
                assert!(glide.extend((0.0, 60.0), WHEEL_GLIDE_DURATION));
            }
        }
        assert!((moved - 600.0).abs() < 0.1, "{moved}");
        let slowest = steps.iter().copied().fold(f32::MAX, f32::min);
        let fastest = steps.iter().copied().fold(0.0, f32::max);
        assert!(fastest < slowest * 1.3, "{slowest} {fastest}");
    }

    #[test]
    fn fractional_line_deltas_are_tracked_as_continuous_touchpad_gestures() {
        let mut wheel = Wheel::default();
        let t0 = Instant::now();
        assert_eq!(
            wheel.note_gesture(
                MouseScrollDelta::LineDelta(0.0, -0.25),
                TouchPhase::Moved,
                t0,
                true,
            ),
            (true, true)
        );
        wheel.axis = Some(Axis::Vertical);
        // 手势内偶发的整格增量仍归入当前触控板手势，保留方向锁定。
        assert_eq!(
            wheel.note_gesture(
                MouseScrollDelta::LineDelta(0.0, -1.0),
                TouchPhase::Moved,
                t0 + Duration::from_millis(12),
                true,
            ),
            (true, false)
        );
        assert_eq!(wheel.axis, Some(Axis::Vertical));
        // 超过手势间隔后的整格增量按传统鼠标滚轮处理；macOS 小数 LineDelta 也不按触控板处理。
        let later = t0 + Duration::from_millis(12) + WHEEL_GESTURE_GAP + Duration::from_millis(1);
        assert_eq!(
            wheel.note_gesture(
                MouseScrollDelta::LineDelta(0.0, -1.0),
                TouchPhase::Moved,
                later,
                true,
            ),
            (false, false)
        );
        assert_eq!(
            wheel.note_gesture(
                MouseScrollDelta::LineDelta(0.0, -0.25),
                TouchPhase::Moved,
                later,
                false,
            ),
            (false, false)
        );
    }
}
