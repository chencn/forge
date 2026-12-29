//! 窗口的大小和位置：关闭时记下，建窗口时按当前的显示器校验以后沿用。

use std::time::{Duration, Instant};

use winc_config::WindowFrame;
use winit::dpi::{LogicalPosition, PhysicalPosition, PhysicalSize, Position};
use winit::event_loop::ActiveEventLoop;

use crate::app::App;
use crate::app::terminal::RESIZE_SETTLE;

/// 窗口内容区的默认宽度（逻辑像素）。
pub(super) const DEFAULT_WIDTH: f64 = 1280.0;
/// 窗口内容区的默认高度（逻辑像素）。
pub(super) const DEFAULT_HEIGHT: f64 = 820.0;
/// 窗口内容区的最小宽度（逻辑像素）。
pub(in crate::app) const MIN_WIDTH: f64 = 420.0;
/// 窗口内容区的最小高度（逻辑像素）。
pub(in crate::app) const MIN_HEIGHT: f64 = 300.0;
/// 默认大小最多占可用区域的比例：四周留出边距，看得出不是最大化的窗口；由系统决定位置时窗口
/// 从可用区域的左上角往右下错开，仍在可用区域以内。
///
/// 取 0.9。
const DEFAULT_SHARE: f64 = 0.9;
/// 窗口至少要有该尺寸（逻辑像素）留在显示器内，用户才能把它拖回来。
///
/// 取 128。
const VISIBLE_MARGIN: f64 = 128.0;

/// 窗口大小或位置最后一次变化之后，等待多久再记录窗口的大小和位置；Windows 上不等待（见
/// [`App::window_frame_changed`]）。
///
/// macOS 的缩放和还原动画逐帧改变窗口大小，除最后几帧外 `isZoomed` 均为否，动画中的大小不能当作
/// 正常大小记录。在 Apple M4 Pro、macOS 27.2 上实测，缩放和还原动画各约 340 ms；取 500 ms，
/// 记录时动画已结束。Linux 的 X11 上大小和最大化状态分别送达，大小可能先到，同样要等待。
pub(in crate::app) const FRAME_SETTLE: Duration = Duration::from_millis(500);

/// 一台显示器。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Screen {
    /// 左上角的横坐标（物理像素）。
    pub x: f64,
    /// 左上角的纵坐标（物理像素）。
    pub y: f64,
    /// 宽度（物理像素）。
    pub width: f64,
    /// 高度（物理像素）。
    pub height: f64,
    /// 缩放比例。
    pub scale: f64,
    /// 可用区域（显示器减去任务栏等系统保留区域）的宽度和高度（物理像素）；只在 Windows 上
    /// 读取，其他系统为 `None`。
    pub work: Option<(f64, f64)>,
}

/// 窗口物理坐标换算到显示器物理坐标的倍率。macOS 分别按窗口和显示器的缩放比例换算。
fn screen_ratio(screen: &Screen, scale: f64) -> f64 {
    if cfg!(target_os = "macos") {
        screen.scale / scale
    } else {
        1.0
    }
}

/// 校验之后的窗口大小和位置。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placement {
    /// 内容区的宽度（逻辑像素）。
    pub width: f64,
    /// 内容区的高度（逻辑像素）。
    pub height: f64,
    /// 外框左上角的（横，纵）坐标（物理像素）；不恢复位置时为 `None`，由系统决定。
    pub position: Option<(f64, f64)>,
}

/// 按当前的显示器校验 `frame`。
///
/// 显示器拔掉、分辨率变小以后，窗口的顶边或者足够宽的一段不在任何显示器上时不恢复位置；大小
/// 不超过窗口所在的显示器（不恢复位置时是 [`primary`]），也不小于窗口的最小尺寸。
///
/// 记录的大小盖满所在显示器的可用区域（见 [`covers`]）时，大小和位置都不恢复，使用默认大小
/// （见 [`default_size`]）。
pub(super) fn place(frame: &WindowFrame, screens: &[Screen]) -> Placement {
    place_with(frame, (MIN_WIDTH, MIN_HEIGHT), default_size, screens)
}

/// 按当前的显示器校验 `frame`，大小限制在 `min` 与显示器尺寸之间，盖满可用区域时回退到 `default`。
fn place_with(
    frame: &WindowFrame,
    min: (f64, f64),
    default: impl FnOnce(Option<&Screen>) -> (f64, f64),
    screens: &[Screen],
) -> Placement {
    let reachable = |screen: &&Screen, (x, y): (f64, f64)| {
        let ratio = screen_ratio(screen, frame.scale);
        let (x, y) = (x * ratio, y * ratio);
        let margin = VISIBLE_MARGIN * frame.scale * ratio;
        let right = x + frame.width * frame.scale * ratio;
        let overlap = right.min(screen.x + screen.width) - x.max(screen.x);
        overlap >= margin && y >= screen.y && y <= screen.y + screen.height - margin
    };
    let found = frame
        .position
        .and_then(|at| Some((screens.iter().find(|s| reachable(s, at))?, at)));
    let screen = found.map(|(screen, _)| screen).or_else(|| primary(screens));
    let size = (frame.width * frame.scale, frame.height * frame.scale);
    let (width, height, position) = if covers(size, screen.and_then(|s| s.work)) {
        let (width, height) = default(screen);
        (width, height, None)
    } else {
        (frame.width, frame.height, found.map(|(_, at)| at))
    };
    fit(width, height, min, position, screen)
}

/// 计算独立设置窗口的大小与位置：
/// 1. 有上次记下的位置且仍在当前显示器上时，沿用该位置和大小；
/// 2. 否则若有打开它的来源窗口，在该窗口所在显示器上居中显示（不越出该显示器边界）；
/// 3. 均不可用时使用 `default` 并交由系统决定位置。
pub(super) fn place_settings(
    saved: Option<WindowFrame>,
    parent: Option<super::WindowBounds>,
    default: (f64, f64),
    min: (f64, f64),
    screens: &[Screen],
) -> (Option<WindowFrame>, Placement) {
    if let Some(frame) = saved {
        let placed = place_with(&frame, min, |_| default, screens);
        if placed.position.is_some() || parent.is_none() {
            return (Some(frame), placed);
        }
    }
    if let Some(parent) = parent {
        let (px, py) = parent.position;
        let (pw, ph) = parent.size;
        let (cx, cy) = (px + pw / 2.0, py + ph / 2.0);
        let centre = |s: &Screen| {
            let ratio = screen_ratio(s, parent.scale);
            (cx * ratio, cy * ratio)
        };
        let screen = screens
            .iter()
            .find(|s| {
                let (x, y) = centre(s);
                x >= s.x && x < s.x + s.width && y >= s.y && y < s.y + s.height
            })
            .or_else(|| primary(screens));
        let (cx, cy) = screen.map_or((cx, cy), centre);
        let fitted = fit(default.0, default.1, min, None, screen);
        let s_scale = screen.map_or(parent.scale, |s| s.scale);
        let (w_px, h_px) = (fitted.width * s_scale, fitted.height * s_scale);
        let mut x = cx - w_px / 2.0;
        let mut y = cy - h_px / 2.0;
        if let Some(s) = screen {
            x = x.clamp(s.x, (s.x + s.width - w_px).max(s.x));
            y = y.clamp(s.y, (s.y + s.height - h_px).max(s.y));
        }
        let frame = WindowFrame {
            position: Some((x, y)),
            width: fitted.width,
            height: fitted.height,
            scale: s_scale,
            maximized: false,
        };
        return (
            Some(frame),
            Placement {
                position: Some((x, y)),
                ..fitted
            },
        );
    }
    (None, fit(default.0, default.1, min, None, primary(screens)))
}

/// 没有记录时新窗口的大小和位置：主显示器上的默认大小（见 [`default_size`]），位置由系统决定。
pub(super) fn place_default(screens: &[Screen]) -> Placement {
    let screen = primary(screens);
    let (width, height) = default_size(screen);
    fit(width, height, (MIN_WIDTH, MIN_HEIGHT), None, screen)
}

/// 由系统决定位置的窗口所在的显示器：左上角位于原点的一台（Windows 上即主显示器），没有时为
/// 第一台。
fn primary(screens: &[Screen]) -> Option<&Screen> {
    let origin = screens.iter().find(|s| (s.x, s.y) == (0.0, 0.0));
    origin.or(screens.first())
}

/// 返回显示器 `screen` 上的默认大小（逻辑像素）：[`DEFAULT_WIDTH`] × [`DEFAULT_HEIGHT`]，可用区域
/// 已知时不超过其 [`DEFAULT_SHARE`]。
///
/// 缩放比例较大时可用区域换算成逻辑像素后较小（1920 × 1080 的显示器在 150% 下为 1280 × 720），
/// 不加限制的默认大小会盖满可用区域；这样的大小不记录（见 [`covers`]），窗口的大小、位置和
/// 最大化状态都无从记下。
fn default_size(screen: Option<&Screen>) -> (f64, f64) {
    let work = screen.and_then(|s| s.work.map(|(w, h)| (w / s.scale, h / s.scale)));
    work.map_or((DEFAULT_WIDTH, DEFAULT_HEIGHT), |(width, height)| {
        (
            DEFAULT_WIDTH.min(width * DEFAULT_SHARE),
            DEFAULT_HEIGHT.min(height * DEFAULT_SHARE),
        )
    })
}

/// 大小不超过显示器 `screen`，也不小于 `min`。
fn fit(
    mut width: f64,
    mut height: f64,
    (min_w, min_h): (f64, f64),
    position: Option<(f64, f64)>,
    screen: Option<&Screen>,
) -> Placement {
    if let Some(screen) = screen {
        width = width.min(screen.width / screen.scale);
        height = height.min(screen.height / screen.scale);
    }
    Placement {
        width: width.max(min_w),
        height: height.max(min_h),
        position,
    }
}

/// 是否盖满可用区域：宽 `width`、高 `height` 均不小于可用区域 `work` 的宽、高（物理像素）；
/// 可用区域未知时为否。
///
/// 最大化的窗口占满可用区域。未最大化的窗口使用这样的大小时与最大化的窗口无法区分，超出可用
/// 区域的部分被任务栏遮挡，因此这样的大小既不记录，也不恢复。
fn covers((width, height): (f64, f64), work: Option<(f64, f64)>) -> bool {
    work.is_some_and(|(w, h)| width >= w && height >= h)
}

/// 内容区大小 `size`（物理像素）是否小于缩放比例为 `scale` 时窗口的最小尺寸；1 物理像素以内的
/// 差值来自换算时的舍入，不计。
fn below_minimum(size: PhysicalSize<u32>, scale: f64) -> bool {
    f64::from(size.width) + 1.0 < MIN_WIDTH * scale
        || f64::from(size.height) + 1.0 < MIN_HEIGHT * scale
}

/// 返回缩放比例为 `scale` 时窗口正常显示的内容区大小（物理像素）：`frame` 记录的大小，没有记录
/// 时为默认大小，均不小于最小尺寸。
#[cfg(windows)]
fn normal_size(frame: Option<&WindowFrame>, scale: f64) -> PhysicalSize<u32> {
    let (width, height) = frame.map_or((DEFAULT_WIDTH, DEFAULT_HEIGHT), |f| (f.width, f.height));
    winit::dpi::LogicalSize::new(width.max(MIN_WIDTH), height.max(MIN_HEIGHT)).to_physical(scale)
}

/// 返回缩放比例变为 `scale` 时内容区应使用的大小（物理像素）；沿用 winit 换算的大小时为 `None`。
///
/// winit 按换算之前的内容区大小 `current`（物理像素）等比换算。窗口最小化，或 `current` 小于
/// 缩放比例为 100%（Windows 的最小缩放比例）时的最小尺寸时，`current` 不是窗口正常显示的大小，
/// 改用 [`normal_size`]。
#[cfg(windows)]
pub(super) fn rescaled_size(
    current: PhysicalSize<u32>,
    minimized: bool,
    scale: f64,
    frame: Option<&WindowFrame>,
) -> Option<PhysicalSize<u32>> {
    (minimized || below_minimum(current, 1.0)).then(|| normal_size(frame, scale))
}

/// 返回窗口从最小化还原后内容区应使用的大小（物理像素）：`current` 小于缩放比例为 `scale` 时的
/// 最小尺寸时为 [`normal_size`]，否则为 `None`。
#[cfg(windows)]
pub(super) fn restored_size(
    current: PhysicalSize<u32>,
    scale: f64,
    frame: Option<&WindowFrame>,
) -> Option<PhysicalSize<u32>> {
    below_minimum(current, scale).then(|| normal_size(frame, scale))
}

/// 新窗口相对打开它的窗口往右下错开的距离（逻辑像素）：与 macOS 标题栏的高度接近，层叠的
/// 各窗口露出标题栏。
const CASCADE: f64 = 28.0;

/// 返回从外框左上角位于 `at`（物理像素）、缩放比例为 `scale` 的窗口打开的新窗口的外框左上角
/// 位置（物理像素）：往右下错开 [`CASCADE`]。
pub(super) fn cascaded((x, y): (f64, f64), scale: f64) -> (f64, f64) {
    (x + CASCADE * scale, y + CASCADE * scale)
}

/// 物理像素的坐标换成建窗口用的位置。
///
/// macOS 的坐标按各显示器自己的缩放比例换算，建窗口时不知道窗口会落在哪一台，用记录时的比例
/// 换回逻辑坐标；其他系统的物理坐标在所有显示器之间是连续的，直接使用。
pub(super) fn window_position((x, y): (f64, f64), scale: f64) -> Position {
    if cfg!(target_os = "macos") {
        LogicalPosition::new(x / scale, y / scale).into()
    } else {
        PhysicalPosition::new(x, y).into()
    }
}

/// 返回显示器 `monitor` 可用区域的宽度和高度（物理像素）；只在 Windows 上读取。
fn work_size(monitor: &winit::monitor::MonitorHandle) -> Option<(f64, f64)> {
    #[cfg(windows)]
    {
        use winit::platform::windows::MonitorHandleExtWindows;
        crate::windows::work_size(monitor.hmonitor())
    }
    #[cfg(not(windows))]
    {
        let _ = monitor;
        None
    }
}

/// 当前连接的显示器。Wayland 上返回空列表：那里只能得到物理像素的大小和向上取整的缩放比例，
/// 换算不出逻辑大小，过大的窗口由合成器限制。
pub(super) fn screens(event_loop: &ActiveEventLoop) -> Vec<Screen> {
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        use winit::platform::wayland::ActiveEventLoopExtWayland;
        if event_loop.is_wayland() {
            return Vec::new();
        }
    }
    event_loop
        .available_monitors()
        .map(|monitor| {
            let (at, size) = (monitor.position(), monitor.size());
            Screen {
                x: f64::from(at.x),
                y: f64::from(at.y),
                width: f64::from(size.width),
                height: f64::from(size.height),
                scale: monitor.scale_factor(),
                work: work_size(&monitor),
            }
        })
        .collect()
}

impl App {
    /// 窗口移动或改变大小时调用：Windows 上立即记录正常窗口的大小和位置，并在 [`FRAME_SETTLE`]
    /// 之后落盘；其他平台在 [`FRAME_SETTLE`] 之后一并记录并落盘。在此之前再次调用时推迟到新的时刻。
    ///
    /// Windows 上立即记录：等待期间窗口被最大化或最小化时，正常窗口的大小和位置已无从读取；
    /// 最大化后的大小盖满可用区域（见 [`covers`]），不会被当作正常大小记下。
    pub(in crate::app) fn window_frame_changed(&mut self) {
        if cfg!(windows) {
            self.note_window_frame();
        }
        let maximized_changed = self.window.handle.as_ref().is_some_and(|window| {
            let now = window.is_maximized();
            now || self
                .window
                .persisted_frame
                .as_ref()
                .is_some_and(|(_, frame)| frame.maximized != now)
        });
        if maximized_changed {
            self.persist_window_frame();
        }
        self.window.frame_due = Some(Instant::now() + FRAME_SETTLE);
    }

    /// 到达安排的时刻时记录并持久化窗口的大小、位置和最大化状态，返回下一次唤醒的时刻；
    /// 没有待记录的变化时返回 `None`。
    pub(in crate::app) fn window_frame_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.window.frame_due?;
        if now < due {
            return Some(due);
        }
        self.window.frame_due = None;
        self.note_window_frame();
        self.persist_window_frame();
        None
    }

    /// 窗口逻辑宽度在 `now` 从 `prev_w` 变为 `next_w`：超过 `LIVE_WRAP_CHARS` 的文件延后到宽度
    /// 稳定满 [`RESIZE_SETTLE`] 之后再自动换行。
    pub(in crate::app) fn note_window_resize(&mut self, prev_w: f32, next_w: f32, now: Instant) {
        if prev_w > 0.0 && (next_w - prev_w).abs() > 0.5 {
            self.window.resize_due = Some(now + RESIZE_SETTLE);
        }
    }

    /// 到达窗口拖动防抖截止时刻后解除延后并按最终宽度重排；返回下一次唤醒时刻。
    pub(in crate::app) fn window_resize_tick(&mut self, now: Instant) -> Option<Instant> {
        let due = self.window.resize_due?;
        if now < due {
            return Some(due);
        }
        self.window.resize_due = None;
        self.relayout();
        self.clamp_scroll();
        self.request_redraw();
        None
    }

    /// 记录窗口当前的大小和位置；窗口最大化、全屏或最小化时不记录，还原后恢复到记录的大小。
    ///
    /// 盖满所在显示器可用区域的大小（见 [`covers`]）和小于最小尺寸的大小不记录，保留此前记录的
    /// 大小。
    pub(super) fn note_window_frame(&mut self) {
        let Some(window) = &self.window.handle else {
            return;
        };
        if self.window.hidden
            || window.is_minimized() == Some(true)
            || window.is_maximized()
            || window.fullscreen().is_some()
        {
            return;
        }
        let inner = window.inner_size();
        let work = window.current_monitor().and_then(|m| work_size(&m));
        if covers((f64::from(inner.width), f64::from(inner.height)), work) {
            return;
        }
        let scale = window.scale_factor();
        if below_minimum(inner, scale) {
            return;
        }
        let size = inner.to_logical::<f64>(scale);
        let at = window.outer_position().ok();
        self.window.frame = Some(WindowFrame {
            position: at.map(|at| (f64::from(at.x), f64::from(at.y))),
            width: size.width,
            height: size.height,
            scale,
            maximized: false,
        });
    }

    /// 缩放比例变为 `scale` 时（`WindowEvent::ScaleFactorChanged`）通过 `writer` 指定内容区的大小。
    ///
    /// 最小化的窗口在还原时才处理缩放比例的变化，winit 此时按最小化窗口的内容区（无边框窗口为
    /// 160×28）换算新的大小；该大小不是窗口正常显示的大小，改用记录的大小（见 [`rescaled_size`]）。
    #[cfg(windows)]
    pub(super) fn rescale_window(&self, scale: f64, mut writer: winit::event::InnerSizeWriter) {
        let Some(window) = &self.window.handle else {
            return;
        };
        let minimized = window.is_minimized() == Some(true);
        let frame = self.window.frame.as_ref();
        if let Some(size) = rescaled_size(window.inner_size(), minimized, scale, frame) {
            let _ = writer.request_inner_size(size);
        }
    }

    /// 窗口从最小化还原后内容区小于最小尺寸时，恢复到记录的大小（见 [`restored_size`]），返回是否
    /// 请求了新的大小。
    ///
    /// winit 不将 `WM_WINDOWPOSCHANGING` 交给系统的默认处理，最小尺寸只限制拖动边框，不限制程序
    /// 设定的大小。
    #[cfg(windows)]
    pub(super) fn ensure_restored_size(&self) -> bool {
        let Some(window) = &self.window.handle else {
            return false;
        };
        if window.is_maximized() || window.fullscreen().is_some() {
            return false;
        }
        let frame = self.window.frame.as_ref();
        let Some(size) = restored_size(window.inner_size(), window.scale_factor(), frame) else {
            return false;
        };
        let _ = window.request_inner_size(size);
        true
    }

    /// 计算窗口此刻的大小、位置和最大化状态（不触发延迟记录）；不记录窗口位置或窗口隐藏时为 `None`。
    fn current_window_frame(&self) -> Option<WindowFrame> {
        if self.config.restore_window == Some(false) || self.window.hidden {
            return None;
        }
        let window = self.window.handle.as_ref()?;
        let maximized = window.is_maximized();
        // 全屏期间关闭窗口时，仍保存临时还原前的最大化状态。
        #[cfg(windows)]
        let effective_maximized = maximized || self.window.fullscreen_was_maximized;
        #[cfg(not(windows))]
        let effective_maximized = maximized;
        let frame = match self.window.frame {
            Some(frame) => frame,
            // 窗口初始即为最大化且尚未记录正常大小时，仍需保存最大化状态。
            None if effective_maximized => WindowFrame {
                position: None,
                width: DEFAULT_WIDTH,
                height: DEFAULT_HEIGHT,
                scale: window.scale_factor(),
                maximized: true,
            },
            None => return None,
        };
        // 拖到屏幕顶边最大化时，最后一次移动停在拖动途中，外框的顶边可能已越出屏幕；还原后的
        // 位置以系统记录的为准。
        #[cfg(windows)]
        let frame = match maximized.then(|| crate::windows::normal_position(window)) {
            Some(Some(at)) => WindowFrame {
                position: Some(at),
                ..frame
            },
            _ => frame,
        };
        Some(WindowFrame {
            maximized: effective_maximized,
            ..frame
        })
    }

    /// 返回窗口此刻要记下的大小和位置，含是否最大化；不记录窗口位置或窗口隐藏时为 `None`。
    pub(in crate::app) fn window_frame_now(&mut self) -> Option<WindowFrame> {
        if self.config.restore_window == Some(false) || self.window.hidden {
            return None;
        }
        // 最后一次变化距今不足 `FRAME_SETTLE` 或建窗后尚未记录过时，在此立即记录。
        if self.window.frame_due.take().is_some() || self.window.frame.is_none() {
            self.note_window_frame();
        }
        self.current_window_frame()
    }

    /// 运行期间将窗口的大小、位置和最大化状态写入状态文件（全局与当前目录的现场）。
    ///
    /// 进程被结束或关机后再次启动，多窗口各自的最大化状态仍可恢复；与上次写入相同时跳过。
    pub(crate) fn persist_window_frame(&mut self) {
        if self.frame.bench.silent() || self.store.state_path.is_none() {
            return;
        }
        let Some(frame) = self.current_window_frame() else {
            return;
        };
        let settings = self.is_settings_window();
        let folder = (!settings).then(|| self.session_key()).flatten();
        let key = (folder.clone(), frame);
        if self.window.persisted_frame.as_ref() == Some(&key) {
            return;
        }
        self.window.persisted_frame = Some(key);
        self.update_state(move |state| {
            if settings {
                state.settings_window = Some(frame);
                return;
            }
            state.window = Some(frame);
            if let Some(folder) = folder {
                let mut session =
                    state
                        .session_for(&folder)
                        .cloned()
                        .unwrap_or_else(|| winc_config::Session {
                            folder,
                            ..winc_config::Session::default()
                        });
                session.window = Some(frame);
                state.set_session(session);
            }
        });
    }

    /// 窗口要关了：记下它的大小和位置；有多个窗口时最后关闭的算数。
    pub(in crate::app) fn remember_window(&mut self) {
        let settings = self.is_settings_window();
        if let Some(frame) = self.window_frame_now() {
            self.update_state(move |state| {
                if settings {
                    state.settings_window = Some(frame);
                } else {
                    state.window = Some(frame);
                }
            });
        }
    }

    /// 建窗口时沿用的大小和位置：开着目录时先用该目录记下的，再用最后关闭的窗口的。
    pub(in crate::app) fn saved_window_frame(&self) -> Option<WindowFrame> {
        // 测量时窗口大小必须固定，测量结果才可比较。
        if self.config.restore_window == Some(false) || self.frame.bench.silent() {
            return None;
        }
        if self.is_settings_window() {
            return self.state.settings_window;
        }
        let own = self.current_session().and_then(|session| session.window);
        own.or(self.state.window)
    }
}

#[cfg(test)]
mod tests;
