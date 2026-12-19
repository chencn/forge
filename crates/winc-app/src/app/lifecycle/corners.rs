//! 窗口圆角：读取系统窗口四角的圆角，并据此确定贴近窗口四角的卡片的圆角。

use super::*;

/// 与窗口圆角同心的卡片圆角，相对窗口圆角半径的下限（比例）。
///
/// 取自调参：Windows 11 的窗口圆角为 8，减去卡片外边距 `ISLAND_MARGIN`（6）后只剩 2，
/// 卡片的角接近直角；取一半时为 4，仍能看出圆角。
const MIN_CONCENTRIC: f32 = 0.5;

impl App {
    /// 按系统窗口更新 `WindowState::corner_radii`；全屏时窗口没有圆角。
    ///
    /// 在窗口创建、大小改变（含最大化、贴靠与全屏的切换）和窗口装饰改变时调用。
    pub(in crate::app) fn sync_window_corners(&mut self) {
        self.window.corner_radii = match &self.window.handle {
            Some(_) if self.window.fullscreen => [0.0; 4],
            #[cfg(windows)]
            Some(window) => {
                [crate::windows::corner_radius(window, self.window.corners_supported); 4]
            }
            #[cfg(target_os = "macos")]
            Some(window) => crate::macos::window_corner_radii(window),
            _ => [0.0; 4],
        };
    }

    /// 返回卡片 `card` 四角的圆角半径（逻辑像素，顺序为左上、右上、右下、左下）。
    ///
    /// 卡片的角与窗口的圆角相距（两个方向上都）小于窗口圆角的半径时，与窗口圆角同心：半径为
    /// 窗口圆角减去相距的距离，且不小于 [`MIN_CONCENTRIC`] 倍的窗口圆角。其余的角，以及窗口
    /// 没有圆角（最大化、贴靠、全屏）时，半径为 `RADIUS_ISLAND`。
    pub(crate) fn island_corners(&self, card: Rect) -> [f32; 4] {
        let zoom = self.zoom();
        let window = self.layout.window;
        let left = card.x - window.x;
        let top = card.y - window.y;
        let right = window.right() - card.right();
        let bottom = window.bottom() - card.bottom();
        // 卡片可能因舍入越出窗口边缘不到半个逻辑像素，仍按贴边处理。
        let corner = |outer: f32, dx: f32, dy: f32| {
            let outer = outer / zoom;
            let near = |gap: f32| (-0.5..outer).contains(&gap);
            if outer > 0.0 && near(dx) && near(dy) {
                (outer - dx.max(dy).max(0.0)).max(outer * MIN_CONCENTRIC)
            } else {
                RADIUS_ISLAND
            }
        };
        let [top_left, top_right, bottom_right, bottom_left] = self.window.corner_radii;
        [
            corner(top_left, left, top),
            corner(top_right, right, top),
            corner(bottom_right, right, bottom),
            corner(bottom_left, left, bottom),
        ]
    }
}
