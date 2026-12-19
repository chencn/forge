//! 应用自己绘制的标题栏（macOS 以外的平台，配置 `ui.titleBarStyle` 不是 `native` 时）：窗口
//! 不要系统的边框和标题栏，顶栏两端放最小化、最大化（还原）、关闭三个按钮，各按钮在哪一端、按什么
//! 顺序跟随桌面的设置（Linux 上见 `crate::gnome`），取不到设置时都在右端；顶栏空白处仍然可以拖动
//! 窗口、双击最大化；窗口没有最大化时，四边和四角各留一条细边，按下拖动改变窗口大小。全屏时窗口
//! 占满屏幕：不显示窗口按钮，顶栏不拖动窗口，四边也不改变窗口大小。

use winit::window::ResizeDirection;

use super::*;

/// 顶栏两端的一个窗口按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowControl {
    /// 最小化。
    Minimize,
    /// 最大化；已经最大化时还原。
    Maximize,
    /// 关闭窗口。
    Close,
}

impl WindowControl {
    /// 默认的排布，也是右端从左到右的顺序：最小化、最大化、关闭。
    pub const ALL: [WindowControl; 3] = [
        WindowControl::Minimize,
        WindowControl::Maximize,
        WindowControl::Close,
    ];
}

/// 顶栏两端由应用绘制的窗口按钮：各按钮在哪一端、按什么顺序，跟随桌面的设置（Linux 上见
/// `crate::gnome`）。
///
/// 默认三个按钮都在右端，依次为最小化、最大化、关闭。一端可以没有按钮：桌面的设置把三个都放在
/// 左边时右端为空。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowControls {
    /// 左端的一组，从左到右。
    pub left: Vec<WindowControl>,
    /// 右端的一组，从左到右。
    pub right: Vec<WindowControl>,
}

impl Default for WindowControls {
    fn default() -> Self {
        Self {
            left: Vec::new(),
            right: WindowControl::ALL.to_vec(),
        }
    }
}

impl WindowControls {
    /// 关闭按钮是否在顶栏左端：浮层自带的关闭按钮与它放在同一侧。
    pub fn close_on_left(&self) -> bool {
        self.left.contains(&WindowControl::Close)
    }
}

/// 主窗口标题栏上的窗口按钮（Forge 风格）：宽 56、高与标题栏同高、彼此紧挨。
const MAIN_CONTROL_W: f32 = 56.0;
/// 主窗口和设置窗口的窗口按钮尺寸与间隔：`(宽, 高, 间隔)`。
fn control_metrics(main: bool) -> (f32, f32, f32) {
    if main {
        (MAIN_CONTROL_W, crate::theme::TOOLBAR_H, 0.0)
    } else {
        (BUTTON, BUTTON, BUTTON_GAP)
    }
}

/// 一组窗口按钮占据的宽度（逻辑像素）：`count` 个按钮，相邻间隔 `gap`；没有按钮时为 0。
fn controls_width(count: usize, w: f32, gap: f32) -> f32 {
    match count {
        0 => 0.0,
        n => n as f32 * w + (n - 1) as f32 * gap,
    }
}

/// 窗口边缘可以拖动改变大小的宽度（逻辑像素）。
pub(in crate::app) const RESIZE_EDGE: f32 = 4.0;

/// 改变窗口大小的方向对应的鼠标指针。
pub(crate) fn resize_cursor(direction: ResizeDirection) -> CursorIcon {
    match direction {
        ResizeDirection::North => CursorIcon::NResize,
        ResizeDirection::South => CursorIcon::SResize,
        ResizeDirection::East => CursorIcon::EResize,
        ResizeDirection::West => CursorIcon::WResize,
        ResizeDirection::NorthEast => CursorIcon::NeResize,
        ResizeDirection::NorthWest => CursorIcon::NwResize,
        ResizeDirection::SouthEast => CursorIcon::SeResize,
        ResizeDirection::SouthWest => CursorIcon::SwResize,
    }
}

impl App {
    /// 按配置决定是否由应用绘制标题栏，并相应地打开或关闭系统的边框和标题栏。
    pub(in crate::app) fn sync_title_bar(&mut self) {
        self.window.controls =
            !cfg!(target_os = "macos") && self.config.ui_native_title_bar != Some(true);
        if let Some(window) = &self.window.handle {
            #[cfg(windows)]
            if let Some(input) = &self.touch.window_input {
                input.set_custom_chrome(self.window.controls);
            }
            window.set_decorations(!self.window.controls);
            #[cfg(windows)]
            crate::windows::keep_shadow(
                window,
                self.window.corners_supported,
                self.window.controls,
            );
        }
        self.sync_window_corners();
    }

    /// 在顶栏两端放置窗口按钮：右端的一组让标签栏让出这一块，左端的一组让侧栏开关和标签让到它们
    /// 右边。
    ///
    /// 不由应用绘制标题栏或窗口全屏时为空矩形。
    pub(in crate::app) fn place_window_controls(&mut self) {
        let window = self.layout.window;
        let main = !self.is_settings_window();
        let (cw, ch, gap) = control_metrics(main);
        let top = if main {
            // 主窗口的窗口按钮占满标题栏高度、贴右边缘（Forge 的 56px 宽平铺按钮）。
            window.y
        } else {
            window.y + (crate::theme::SETTINGS_HEADER - ch) / 2.0
        };
        // 一组按钮的矩形：`x` 是这一组最左边一个按钮的左边缘。
        let group = |controls: &[WindowControl], x: f32| {
            Rect::new(x, top, controls_width(controls.len(), cw, gap), ch)
        };
        let shown = self.window.controls && !self.window.fullscreen;
        let buttons = &self.window.buttons;
        let edge = if main { 0.0 } else { ISLAND_MARGIN + 6.0 };
        let right = (shown && !buttons.right.is_empty()).then(|| {
            let x = window.right() - edge - controls_width(buttons.right.len(), cw, gap);
            group(&buttons.right, x)
        });
        // 左端的按钮贴着窗口左上角，与右端到窗口右边缘的距离相同。
        let left = (shown && !buttons.left.is_empty())
            .then(|| group(&buttons.left, window.x + edge));

        let l = &mut self.layout;
        l.controls = right.unwrap_or_default();
        l.controls_left = left.unwrap_or_default();
        // 标签栏延伸到右端按钮的左边。
        if l.controls.w > 0.0 {
            let end = l.controls.x - TAB_GAP;
            if l.tabs.right() > end {
                l.tabs.w = (end - l.tabs.x).max(0.0);
            }
        }
    }

    /// 顶栏左端一组窗口按钮的右端距窗口左边缘的距离（逻辑像素），与 `place_window_controls`
    /// 放置的位置一致。左端没有按钮、不由应用绘制标题栏或窗口全屏时为 0。
    ///
    /// 只取决于本窗口的状态，`Layout::compute` 据此让出侧栏开关和标签的位置。
    pub(in crate::app) fn left_controls_end(&self) -> f32 {
        let left = &self.window.buttons.left;
        if !self.window.controls || self.window.fullscreen || left.is_empty() {
            return 0.0;
        }
        let main = !self.is_settings_window();
        let (cw, _, gap) = control_metrics(main);
        let edge = if main { 0.0 } else { ISLAND_MARGIN + 6.0 };
        edge + controls_width(left.len(), cw, gap)
    }

    /// 本窗口红绿灯右端距窗口左边缘的距离（逻辑像素）。
    ///
    /// 红绿灯尚未摆放时（窗口创建之前、测试中）取默认值 [`TRAFFIC_LIGHTS_END`]，窗口全屏时为
    /// 0。
    ///
    /// [`TRAFFIC_LIGHTS_END`]: crate::theme::TRAFFIC_LIGHTS_END
    fn traffic_lights_end(&self) -> f32 {
        #[cfg(target_os = "macos")]
        if let Some(lights) = &self.link.traffic_lights {
            return lights.end();
        }
        crate::theme::TRAFFIC_LIGHTS_END
    }

    /// 顶栏左端的窗口按钮（红绿灯或应用绘制的窗口按钮）的右端距窗口左边缘的距离（逻辑像素），
    /// 没有时为 0。只取决于本窗口的状态，`Layout::compute` 据此让出侧栏开关和标签的位置。
    pub(in crate::app) fn left_end(&self) -> f32 {
        self.traffic_lights_end().max(self.left_controls_end())
    }

    /// 本窗口侧栏的最小宽度：左端有窗口按钮时比 [`MIN_PANEL_WIDTH`] 宽，见
    /// [`crate::layout::min_panel_width`]。
    pub(in crate::app) fn min_panel_width(&self) -> f32 {
        crate::layout::min_panel_width(self.left_end())
    }

    /// 顶栏两端各一组窗口按钮及其位置：左端一组在前。不绘制标题栏、全屏或那一端没有按钮时，该组的
    /// 矩形宽度为 0。
    fn control_groups(&self) -> [(Rect, &[WindowControl], bool); 2] {
        [
            (self.layout.controls_left, &self.window.buttons.left, true),
            (self.layout.controls, &self.window.buttons.right, false),
        ]
    }

    /// 每个窗口按钮的绘制位置：左端一组在前、右端一组在后，各组从左到右。
    ///
    /// 每帧绘制时调用，逐个产出而不分配内存。
    pub(crate) fn window_control_rects(&self) -> impl Iterator<Item = (Rect, WindowControl)> + '_ {
        let main = !self.is_settings_window();
        let (cw, ch, gap) = control_metrics(main);
        self.control_groups()
            .into_iter()
            .filter(|(group, _, _)| group.w > 0.0)
            .flat_map(move |(group, controls, _)| {
                controls.iter().enumerate().map(move |(i, &control)| {
                    let x = group.x + i as f32 * (cw + gap);
                    (Rect::new(x, group.y, cw, ch), control)
                })
            })
    }

    /// 每个窗口按钮的可点击范围。
    ///
    /// 窗口最大化时各按钮向上延伸到窗口顶部，关闭按钮另向所在的那一端延伸到窗口边缘：指针移到
    /// 屏幕的右上角（按钮在右端时）或左上角即可关闭窗口。
    pub(in crate::app) fn window_control_areas(
        &self,
    ) -> impl Iterator<Item = (Rect, WindowControl)> + '_ {
        let maximized = self.window_maximized();
        let window = self.layout.window;
        let main = !self.is_settings_window();
        let (cw, ch, gap) = control_metrics(main);
        self.control_groups()
            .into_iter()
            .filter(|(group, _, _)| group.w > 0.0)
            .flat_map(move |(group, controls, on_left)| {
                controls.iter().enumerate().map(move |(i, &control)| {
                    let x = group.x + i as f32 * (cw + gap);
                    let mut area = Rect::new(x, group.y, cw, ch);
                    if maximized {
                        area.h = area.bottom() - window.y;
                        area.y = window.y;
                        // 关闭按钮不在这一组的最外侧时不向外延伸，否则会盖住外侧的按钮。
                        let outermost = if on_left {
                            i == 0
                        } else {
                            i + 1 == controls.len()
                        };
                        if control == WindowControl::Close && outermost {
                            let right = area.right();
                            if on_left {
                                area.x = window.x;
                                area.w = right - window.x;
                            } else {
                                area.w = window.right() - area.x;
                            }
                        }
                    }
                    (area, control)
                })
            })
    }

    /// `(x, y)` 处的窗口按钮。
    pub(in crate::app) fn window_control_at(&self, x: f32, y: f32) -> Option<WindowControl> {
        // 只有顶栏两端可能命中，其他位置不查询窗口状态；不绘制窗口按钮时两组都是空矩形。最大化的
        // 关闭按钮向外延伸到窗口边缘，因此两端各只限制朝里的那一侧：右端一组不限右边界，左端一组
        // 不限左边界。
        let (left, right) = (self.layout.controls_left, self.layout.controls);
        let inside = (right.w > 0.0 && x >= right.x && y < right.bottom())
            || (left.w > 0.0 && x < left.right() && y < left.bottom());
        if !inside {
            return None;
        }
        self.window_control_areas()
            .find(|(area, _)| area.contains(x, y))
            .map(|(_, control)| control)
    }

    /// `(x, y)` 处可以拖动改变窗口大小的方向：只在应用绘制标题栏、窗口没有最大化或全屏时有。
    pub(in crate::app) fn resize_edge_at(&self, x: f32, y: f32) -> Option<ResizeDirection> {
        if !self.window.controls
            || self.window.fullscreen
            || self
                .window
                .handle
                .as_ref()
                .is_some_and(|w| w.is_maximized())
        {
            return None;
        }
        let w = self.layout.window;
        let (left, right) = (x < RESIZE_EDGE, x >= w.right() - RESIZE_EDGE);
        let (top, bottom) = (y < RESIZE_EDGE, y >= w.bottom() - RESIZE_EDGE);
        Some(match (top, bottom, left, right) {
            (true, _, true, _) => ResizeDirection::NorthWest,
            (true, _, _, true) => ResizeDirection::NorthEast,
            (_, true, true, _) => ResizeDirection::SouthWest,
            (_, true, _, true) => ResizeDirection::SouthEast,
            (true, ..) => ResizeDirection::North,
            (_, true, ..) => ResizeDirection::South,
            (_, _, true, _) => ResizeDirection::West,
            (_, _, _, true) => ResizeDirection::East,
            _ => return None,
        })
    }

    /// 按下窗口边缘：交给系统拖动改变窗口大小。
    pub(in crate::app) fn start_resize(&self, direction: ResizeDirection) {
        if let Some(window) = &self.window.handle {
            let _ = window.drag_resize_window(direction);
        }
    }

    /// 点击窗口按钮。
    pub(in crate::app) fn press_window_control(&mut self, control: WindowControl) {
        match control {
            WindowControl::Minimize => {
                if let Some(window) = &self.window.handle {
                    window.set_minimized(true);
                    #[cfg(target_os = "linux")]
                    self.stop_gifs();
                }
            }
            WindowControl::Maximize => self.toggle_maximized(),
            WindowControl::Close => self.request_close_window(),
        }
    }

    /// 换成桌面设置给出的窗口按钮排布（见 `crate::gnome`）；排布变了就重新排布并重绘。
    pub(crate) fn set_window_controls(&mut self, controls: WindowControls) {
        if controls == self.window.buttons {
            return;
        }
        self.window.buttons = controls;
        self.relayout();
        self.request_redraw();
    }

    /// 窗口是否最大化（没有窗口时为否）。
    pub(crate) fn window_maximized(&self) -> bool {
        self.window
            .handle
            .as_ref()
            .is_some_and(|w| w.is_maximized())
    }

    /// 切换窗口的最大化。
    pub(in crate::app) fn toggle_maximized(&self) {
        if let Some(window) = &self.window.handle {
            window.set_maximized(!window.is_maximized());
        }
    }
}
