//! 并排差异的文字区宽度与连接带拖动。

use super::{App, DiffTarget, LEFT};
use crate::app::{Drag, Hover};

/// 并排差异空间充足时每侧文字区的最小宽度（逻辑像素）。
const DIFF_SPLIT_MIN: f32 = 120.0;

/// 返回剩余宽度 `free` 中左侧文字区的宽度：按比例 `share`（未设置时为一半）向下取整，两侧
/// 各至少留 `DIFF_SPLIT_MIN`，剩余宽度不够两份最小宽度时平分。
pub(super) fn left_width(free: f32, share: Option<f32>) -> f32 {
    if free < 2.0 * DIFF_SPLIT_MIN {
        (free / 2.0).floor()
    } else {
        (free * share.unwrap_or(0.5))
            .floor()
            .clamp(DIFF_SPLIT_MIN, (free - DIFF_SPLIT_MIN).floor())
    }
}

impl App {
    /// 鼠标是否悬停在连接带上或正在拖动连接带：此时在连接带中间画出强调色竖线。
    pub(crate) fn diff_split_active(&self) -> bool {
        self.pointer.hover == Hover::Diff(DiffTarget::Split)
            || matches!(self.pointer.drag, Drag::DiffSplit { .. })
    }

    /// 在连接带上按下鼠标：双击恢复平分，否则记下按下时的横坐标和左侧文字区宽度，开始拖动。
    pub(in crate::app) fn press_diff_split(&mut self, x: f32, y: f32) {
        if self.click_count(x, y) == 2 {
            self.diff.split_share = None;
        } else if let Some(view) = self.editor.active().and_then(|doc| doc.diff.as_deref()) {
            let parts = self.diff_parts(view);
            self.pointer.drag = Drag::DiffSplit {
                start_x: x,
                start_left: parts.panes[LEFT].text.w,
            };
        }
        self.request_redraw();
    }

    /// 拖动连接带到横坐标 `x`：左侧文字区宽度随鼠标的位移变化，限制在最小宽度之间后换算成
    /// 共用的分栏比例。
    pub(in crate::app) fn drag_diff_split(&mut self, x: f32, start_x: f32, start_left: f32) {
        let Some(view) = self.editor.active().and_then(|doc| doc.diff.as_deref()) else {
            return;
        };
        let free = self.diff_parts(view).split_free;
        if x == start_x || free < 2.0 * DIFF_SPLIT_MIN {
            return;
        }
        let desired = start_left + (x - start_x);
        let bounded = desired.clamp(DIFF_SPLIT_MIN, (free - DIFF_SPLIT_MIN).floor());
        if bounded != desired {
            // 到达最小宽度后以当前指针位置为基准，反向拖动时立即离开边界。
            self.pointer.drag = Drag::DiffSplit {
                start_x: x,
                start_left: bounded,
            };
        }
        let width = bounded.floor();
        let share = width / free;
        // 商的舍入误差可能使乘积小于目标宽度，此时取紧邻的较大比例。
        let share = if free * share < width {
            share.next_up()
        } else {
            share
        };
        self.diff.split_share = Some(share);
        self.pointer.last_click = None;
        self.request_redraw();
    }
}
