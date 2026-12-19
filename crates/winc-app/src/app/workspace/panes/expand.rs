//! 展开前台窗格：从窗格树的根到前台窗格的每一个拆分，都把前台窗格所在的一侧放到最大，另一侧压到
//! 它的最小尺寸；其余拆分按保存的比例划分，但两侧都不小于各自的最小尺寸，压小的一侧里每个窗格
//! 都不小于 [`PANE_MIN`]。窗格树中保存的比例不变，退出后回到原来的布局；展开的窗格不另记，排版时
//! 按当前的前台窗格计算，前台换了展开的窗格随之换。

use super::*;

/// 窗格树 `node` 沿 `axis` 方向的最小尺寸（逻辑像素）：每个窗格至少 [`PANE_MIN`]，同向的拆分
/// 两侧相加再加上分隔线，异向的拆分取两侧中较大的。
pub(crate) fn min_extent(node: &Node, axis: Axis) -> f32 {
    match node {
        Node::Pane(_) => PANE_MIN,
        Node::Split {
            axis: own,
            first,
            second,
            ..
        } => {
            let (a, b) = (min_extent(first, axis), min_extent(second, axis));
            if *own == axis {
                a + DIVIDER + b
            } else {
                a.max(b)
            }
        }
    }
}

/// 返回展开前台窗格 `front` 时，沿 `axis` 长 `size`、保存比例为 `share` 的拆分中 `first` 所占的
/// 比例：`front` 所在的一侧最大，另一侧为它的最小尺寸；`front` 不在其中时按 `share`，两侧不小于
/// 各自的最小尺寸。
///
/// 放不下两侧的最小尺寸或 `share` 无需调整时为 `None`；`first` 的长度取整，分隔线落在整像素上。
pub(crate) fn expanded_share(
    axis: Axis,
    size: f32,
    share: f32,
    first: &Node,
    second: &Node,
    front: PaneId,
) -> Option<f32> {
    let (min_first, min_second) = (min_extent(first, axis), min_extent(second, axis));
    if size - DIVIDER < min_first + min_second {
        return None;
    }
    // 最小尺寸都是整数，放得下时 `most` 不小于 `min_first`。
    let most = (size - DIVIDER - min_second).floor();
    let len = if first.contains(front) {
        most
    } else if second.contains(front) {
        min_first
    } else {
        // 与 `split_area` 按保存的比例取的长度相同，只在越过最小尺寸时改动。
        let saved = (size * share).round().clamp(0.0, size);
        let len = saved.clamp(min_first, most);
        if len == saved {
            return None;
        }
        len
    };
    Some(len / size)
}

impl App {
    /// 切换是否展开前台窗格；没有拆分时什么也不做。布局的变化用窗格增减时的淡入淡出过渡。
    pub(in crate::app) fn toggle_expanded_pane(&mut self) {
        if !self.editor.panes.is_split() {
            return;
        }
        self.capture_panes();
        self.editor.panes.expanded = !self.editor.panes.expanded;
        self.relayout();
        self.request_redraw();
    }

    /// 按下鼠标 `button` 时把前台换成窗格 `pane`。展开前台窗格时布局保持到松开这个键，仍展开原来
    /// 的窗格：这次按下按按下时看到的布局处理。另一个键已在按住、布局已在保持时，展开的仍是那时
    /// 保持的窗格，到松开那个键为止。
    pub(in crate::app) fn press_pane(&mut self, pane: PaneId, button: MouseButton) {
        let held = self.editor.panes.focused;
        let fresh = self.editor.panes.expanded && self.panes.hold.is_none();
        if fresh {
            self.panes.hold = Some((held, button));
        }
        self.focus_pane(pane);
        if fresh && self.editor.panes.focused == held {
            self.panes.hold = None;
        }
    }

    /// 保持布局的是鼠标 `button` 的按下时结束保持（见 [`App::end_pane_hold_after_press`]）；保持
    /// 属于另一个还按着的键时不变。用于这个键松开、再次按下（上一次没有收到松开），或它的松开被
    /// 系统菜单收走时。
    pub(in crate::app) fn end_pane_hold_of(&mut self, button: MouseButton) {
        if self.panes.hold.is_some_and(|(_, b)| b == button) {
            self.end_pane_hold_after_press();
        }
    }

    /// 结束按住鼠标期间对布局的保持，按当前的前台窗格重新排版；返回布局是否因此改变。
    pub(in crate::app) fn end_pane_hold(&mut self) -> bool {
        if self.panes.hold.take().is_none() {
            return false;
        }
        let before = self.panes.rects.clone();
        self.relayout();
        let moved = self.panes.rects != before;
        if moved {
            self.refresh_pointer_hover();
            self.request_redraw();
        }
        moved
    }

    /// 结束一次按下保持的布局（松开，按下没有收到松开，或松开被系统菜单收走）。布局因此改变时，
    /// 在同一处再按，下面已是别的内容：这次按下不计入顶栏的双击（普通点击的连击记录在排版时已
    /// 作废，见 `App::after_expanded_change`）。
    pub(in crate::app) fn end_pane_hold_after_press(&mut self) {
        if self.end_pane_hold() {
            self.pointer.title_click = None;
        }
    }

    /// 松开鼠标 `button`，在松开的其余处理之后调用：双击普通标签的第二下没有变成拖动、前台仍是
    /// 按下时的窗格且标签仍在其中时切换是否展开前台窗格；松开的是开始保持布局的键时结束保持。
    pub(in crate::app) fn finish_press(&mut self, button: MouseButton) {
        if button == MouseButton::Left
            && let Some((pane, doc)) = self.pointer.expand_tab.take()
            && self.editor.panes.focused == pane
            && self.editor.pane_tabs(pane).0.contains(&doc)
        {
            self.toggle_expanded_pane();
        }
        self.end_pane_hold_of(button);
    }

    /// 排版时展开的窗格变了（`changed`，含开启、关闭展开）且窗格的位置与排版前的 `before` 不同：
    /// 在同一处再按，下面已是别的内容，连击记录作废。窗格都没有动时双击照常识别。
    pub(super) fn after_expanded_change(&mut self, changed: bool, before: &[PaneRects]) {
        if changed && self.panes.rects != before {
            self.pointer.last_click = None;
        }
    }

    /// 退出展开前台窗格并保留眼前的布局：各拆分这次排版生效的比例写回窗格树。没有展开时什么也
    /// 不做。
    pub(in crate::app) fn keep_expanded_layout(&mut self) {
        if !std::mem::take(&mut self.editor.panes.expanded) {
            return;
        }
        // 这样退出不移动任何窗格：之后的排版不当作展开的窗格变了（见 `App::place_panes`）。
        self.panes.expanded_pane = None;
        for divider in &self.panes.dividers {
            if let Some(slot) = self.editor.panes.tree.share_mut(divider.index) {
                *slot = divider.share;
            }
        }
    }
}
