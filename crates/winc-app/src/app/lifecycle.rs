//! 应用和窗口的生命周期。
//!
//! 启动、事件循环、窗口和绘制、窗口圆角、外观、提示条、关闭和退出、热退出的备份、临时打开模式。

use super::*;

#[cfg(test)]
pub(in crate::app) use super::snapshot::OffscreenRenderer as FrameRenderer;
#[cfg(not(test))]
pub(in crate::app) type FrameRenderer = Renderer;

pub(super) mod alert;
pub(super) mod appearance;
pub(super) mod backup;
pub(super) mod closing;
#[cfg(target_os = "macos")]
pub(super) mod command_menus;
pub(super) mod corners;
pub(in crate::app) mod damage;
pub(super) mod events;
#[cfg(target_os = "macos")]
mod install;
pub(super) mod notice;
pub(super) mod one_off;
pub(in crate::app) mod placement;
mod shell_command;
pub(super) mod startup;
pub(super) mod title_bar;
pub(super) mod wallpaper;
pub(super) mod window;
#[cfg(all(unix, not(target_os = "macos")))]
pub(in crate::app) mod window_icon;

/// 下一帧画好以后执行的操作，见 [`App::paint_then`]。
pub(in crate::app) type AfterPaint = Box<dyn FnOnce(&mut App)>;

/// 帧的绘制与呈现：渲染器、下一帧的安排和测量。
pub(crate) struct FrameState {
    /// 渲染器；尚未创建时为 `None`。
    pub(in crate::app) renderer: Option<FrameRenderer>,
    /// 加载好的字体和字形缓存：量字无需渲染器，渲染器与本进程中新开的窗口共用这一份。
    pub(in crate::app) fonts: FontSystem,
    /// 动画下一帧的绘制时刻（没有显示链接时按计时器安排）。
    pub(in crate::app) next_frame: Option<Instant>,
    /// 显示器每刷新一次触发一次回调；有动画时据此绘制下一帧（macOS 14 起、Windows）。
    #[cfg(target_os = "macos")]
    pub(in crate::app) display_link: Option<crate::macos::DisplayLink>,
    /// 显示器每刷新一次触发一次回调；有动画时据此绘制下一帧（macOS 14 起、Windows）。
    #[cfg(windows)]
    pub(in crate::app) display_link: Option<crate::windows::DisplayLink>,
    /// 相邻两帧的间隔；动画开始时按窗口所在显示器的刷新率计算。
    pub(in crate::app) frame_interval: Duration,
    /// 测量钩子的状态。
    pub(in crate::app) bench: Bench,
    /// 帧日志（`WINC_FRAME_LOG`）。
    frame_log: crate::frame_log::FrameLog,
    /// 已呈现的帧数，供测量钩子使用。
    presented: usize,
    /// 是否需要重新绘制。
    pub(in crate::app) dirty: bool,
    /// 增量重绘状态（局部脏区与滚动位块搬移）。
    pub(crate) incremental: damage::IncrementalRedraw,
    /// 等下一帧画好以后要做的事，见 [`App::paint_then`]。新的请求覆盖没来得及执行的旧请求。
    pub(in crate::app) after_paint: Option<AfterPaint>,
}

/// 各字体的行高、基线等尺寸和字符格的宽度（逻辑像素），随字体设置和缩放比例更新。
#[derive(Clone)]
pub(crate) struct TextMetrics {
    /// 界面字体的行高、基线等尺寸（逻辑像素）。
    pub ui: Metrics,
    /// 等宽字体的行高、基线等尺寸（逻辑像素）。
    pub mono: Metrics,
    /// 等宽字体单个字符格的宽度（逻辑像素）。
    pub cell: f32,
    /// 终端字体的行高、基线等尺寸（逻辑像素）。
    pub terminal: Metrics,
    /// 终端里一个字符格的宽度（逻辑像素）。
    pub terminal_cell: f32,
    /// 代码字体的宽字符步进。
    pub advance: winc_core::text::Advance,
    /// 每个逻辑像素对应的物理像素数。
    scale: f32,
}

/// 一行文字的定点位置与窗口横坐标之间的换算。
#[derive(Clone, Copy)]
pub(crate) struct TextX {
    origin: f64,
    unit: f64,
    scale: f64,
}

impl TextX {
    /// 先加上行首坐标再对齐物理像素，避免长行滚动时丢失精度。
    pub(crate) fn x(self, units: usize) -> f32 {
        let x = self.origin + self.unit * units as f64;
        ((x * self.scale).round() / self.scale) as f32
    }

    /// 返回横坐标相对行首的定点位置。
    pub(crate) fn units(self, x: f32) -> usize {
        ((f64::from(x) - self.origin) / self.unit).round() as usize
    }
}

/// 宽字符的步进：字体的宽字符恰为两个未取整字符格宽时（半宽与全宽按 1:2 设计的字体）占两个
/// 取整后的字符格，否则按字形步进。
#[cfg(not(test))]
fn wide_advance(wide: f32, natural_cell: f32, cell: f32, scale: f32) -> winc_core::text::Advance {
    if (wide - 2. * natural_cell).abs() * scale <= 0.5 {
        winc_core::text::Advance::GRID
    } else {
        winc_core::text::Advance::measured(wide, cell, scale)
    }
}

impl TextMetrics {
    /// 以指定的逻辑横坐标作为行首。
    pub(crate) fn text_x(&self, origin: f32) -> TextX {
        TextX {
            origin: origin.into(),
            unit: f64::from(self.cell) / winc_core::text::SUB as f64,
            scale: self.scale.into(),
        }
    }

    /// 返回字体 `fonts` 按字号 `sizes` 在缩放比例 `scale` 下的度量；等宽与终端字符格宽对齐到
    /// 整数物理像素（[`Metrics::on_pixel_grid`]）。
    pub(in crate::app) fn of(fonts: &FontSystem, sizes: &ViewFonts, scale: f32) -> Self {
        let natural = fonts.metrics(Font::mono(sizes.code));
        let mono = natural.on_pixel_grid(scale);
        let terminal = fonts
            .metrics(Font::new(TERMINAL_FONT, sizes.terminal))
            .on_pixel_grid(scale);
        Self {
            ui: fonts.metrics(Font::ui(sizes.ui)),
            mono,
            cell: mono.cell,
            scale,
            #[cfg(test)]
            advance: winc_core::text::Advance::GRID,
            #[cfg(not(test))]
            advance: wide_advance(
                fonts.measure(Font::mono(sizes.code), "中"),
                natural.cell,
                mono.cell,
                scale,
            ),
            terminal,
            terminal_cell: terminal.cell,
        }
    }
}

/// 窗口的外框位置与大小（物理像素）及缩放比例；用于将独立设置窗口居中显示在来源窗口所在的显示器上。
#[derive(Debug, Clone, Copy)]
pub(crate) struct WindowBounds {
    pub position: (f64, f64),
    pub size: (f64, f64),
    pub scale: f64,
}

/// 创建窗口或切到前台时使用一次的参数：位置、是否全屏、激活令牌和等着合成器发来的令牌。
pub(crate) struct Opening {
    /// 新窗口的位置（外框左上角，物理像素）与来源窗口的缩放比例；新窗口相对来源窗口向右下错开。
    ///
    /// 创建窗口时按当前显示器校验后使用一次，见 `App::cascade_from`。
    pub(crate) cascade: Option<((f64, f64), f64)>,
    /// 打开独立设置窗口的来源窗口的外框范围；没有记住设置窗口位置时用于在来源窗口所在显示器上
    /// 居中显示，使用一次。
    pub(crate) parent_bounds: Option<WindowBounds>,
    /// 窗口创建并显示后是否进入全屏（来源窗口处于全屏时），使用一次。
    pub(crate) fullscreen: bool,
    /// 窗口创建后首次空闲时是否打开启动终端，使用一次，见 `App::show_startup_view`。
    pub(crate) terminal: bool,
    /// 待使用的激活令牌（见 [`App::set_activation`]）。
    #[cfg(all(unix, not(target_os = "macos")))]
    activation: Option<winit::window::ActivationToken>,
    /// 向合成器申请的激活令牌的编号，和令牌发来后要切到前台的窗口（见
    /// [`App::focus_window_with`]）。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub(crate) handoff: Option<(
        winit::event_loop::AsyncRequestSerial,
        crate::winc::WindowKey,
    )>,
}

/// 本窗口与应用层的联系：事件代理、窗口编号和各窗口共用的状态。
pub(crate) struct AppLink {
    /// 后台线程和系统回调通过该代理把事件送回事件循环（附带本窗口的编号，见 [`crate::winc`]）；
    /// 测试中没有事件循环，为 `None`。
    pub(in crate::app) proxy: Option<crate::winc::WindowProxy>,
    /// 窗口的红绿灯（见 [`crate::macos::TrafficLights`]），窗口创建后才有，随窗口一同释放。
    #[cfg(target_os = "macos")]
    traffic_lights: Option<crate::macos::TrafficLights>,
    /// 本窗口在进程内的编号；测试中单独创建的 `App` 为 `None`。
    pub(crate) key: Option<crate::winc::WindowKey>,
    /// 各窗口共用的状态：其他窗口打开的内容、剪切的文件，以及请求应用层执行的操作。
    pub(crate) shared: std::rc::Rc<crate::winc::Shared>,
}
