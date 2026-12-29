//! 同方向的终端平分一行或一列，交叉拆分在被选中的终端内另起一层。

use super::*;
use crate::app::workspace::panes::{DIVIDER, GRIP};
use winc_editor::panes::Axis;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum PaneLayout {
    Pane(u16),
    Split {
        /// 默认拆分跟随停靠位置，指定方向的拆分保留该方向。
        axis: Option<Axis>,
        children: Vec<(f32, PaneLayout)>,
    },
}

impl PaneLayout {
    pub(super) fn insert(&mut self, source: u16, new: u16, axis: Option<Axis>) -> bool {
        match self {
            Self::Pane(id) if *id == source => {
                *self = Self::Split {
                    axis,
                    children: vec![(1.0, Self::Pane(source)), (1.0, Self::Pane(new))],
                };
                true
            }
            Self::Pane(_) => false,
            Self::Split {
                axis: existing,
                children,
            } => {
                if *existing == axis
                    && let Some(at) = children
                        .iter()
                        .position(|(_, node)| *node == Self::Pane(source))
                {
                    children.insert(at + 1, (1.0, Self::Pane(new)));
                    for (share, _) in children {
                        *share = 1.0;
                    }
                    return true;
                }
                children
                    .iter_mut()
                    .any(|(_, node)| node.insert(source, new, axis))
            }
        }
    }

    /// 把终端 `old` 的位置交给终端 `new`，份额不变。
    pub(super) fn replace(&mut self, old: u16, new: u16) {
        match self {
            Self::Pane(id) if *id == old => *id = new,
            Self::Pane(_) => {}
            Self::Split { children, .. } => {
                for (_, node) in children {
                    node.replace(old, new);
                }
            }
        }
    }

    pub(super) fn remove(&mut self, id: u16) -> bool {
        let Self::Split { children, .. } = self else {
            return false;
        };
        if let Some(at) = children
            .iter()
            .position(|(_, node)| *node == Self::Pane(id))
        {
            children.remove(at);
            if children.len() == 1 {
                *self = children.remove(0).1;
            }
            return true;
        }
        children.iter_mut().any(|(_, node)| node.remove(id))
    }

    /// 是否上下排列，单个终端为 `None`。
    fn column(&self, dock_column: bool) -> Option<bool> {
        match self {
            Self::Pane(_) => None,
            Self::Split { axis, .. } => Some(axis.map_or(dock_column, |a| a == Axis::Column)),
        }
    }

    /// 收集同一行或一列中的各块，当前方向相同的内层拆分并入外层，各块使用自己的份额。
    fn line<'a>(&'a self, dock_column: bool, out: &mut Vec<&'a (f32, PaneLayout)>) {
        let column = self.column(dock_column);
        let Self::Split { children, .. } = self else {
            return;
        };
        for child in children {
            if child.1.column(dock_column) == column {
                child.1.line(dock_column, out);
            } else {
                out.push(child);
            }
        }
    }

    /// 与 [`Self::line`] 相同，返回可变引用。
    fn line_mut<'a>(&'a mut self, dock_column: bool, out: &mut Vec<&'a mut (f32, PaneLayout)>) {
        let column = self.column(dock_column);
        let Self::Split { children, .. } = self else {
            return;
        };
        for child in children {
            if child.1.column(dock_column) == column {
                child.1.line_mut(dock_column, out);
            } else {
                out.push(child);
            }
        }
    }

    /// 终端 `id` 所在的一行或一列恢复平分，其余各层的份额不变。
    pub(super) fn even(&mut self, id: u16, dock_column: bool) {
        let mut line = Vec::new();
        self.line(dock_column, &mut line);
        if line.iter().any(|(_, node)| *node == Self::Pane(id)) {
            self.reset_line(dock_column);
        } else if let Self::Split { children, .. } = self {
            for (_, node) in children {
                node.even(id, dock_column);
            }
        }
    }

    fn reset_line(&mut self, dock_column: bool) {
        let column = self.column(dock_column);
        let Self::Split { children, .. } = self else {
            return;
        };
        for (share, node) in children {
            *share = 1.0;
            if node.column(dock_column) == column {
                node.reset_line(dock_column);
            }
        }
    }

    /// 本层的分隔线排在子层之前，与 `place` 中的顺序一致。
    pub(super) fn resize(&mut self, index: &mut usize, fraction: f32, dock_column: bool) -> bool {
        let mut line = Vec::new();
        self.line_mut(dock_column, &mut line);
        let Some(count) = line.len().checked_sub(1) else {
            return false;
        };
        if *index < count {
            let total = line[*index].0 + line[*index + 1].0;
            line[*index].0 = total * fraction;
            line[*index + 1].0 = total - line[*index].0;
            return true;
        }
        *index -= count;
        line.into_iter()
            .any(|(_, node)| node.resize(index, fraction, dock_column))
    }

    fn place(&self, body: Rect, dock_column: bool, out: &mut PaneGeometry) {
        match self {
            Self::Pane(_) => out.bodies.push(body),
            Self::Split { axis, .. } => {
                let column = axis.map_or(dock_column, |a| a == Axis::Column);
                let mut children = Vec::new();
                self.line(dock_column, &mut children);
                let shares: Vec<_> = children.iter().map(|(share, _)| *share).collect();
                let parts = groups::group_cards(body, &shares, column);
                for pair in parts.windows(2) {
                    let (left, right) = (pair[0], pair[1]);
                    let (line, start, end) = if column {
                        (
                            Rect::new(left.x, left.bottom(), left.w, DIVIDER),
                            left.y,
                            right.bottom(),
                        )
                    } else {
                        (
                            Rect::new(left.right(), left.y, DIVIDER, left.h),
                            left.x,
                            right.right(),
                        )
                    };
                    out.dividers.push(PaneDivider {
                        line,
                        column,
                        start,
                        end,
                    });
                }
                for ((_, child), part) in children.iter().zip(parts) {
                    child.place(part, dock_column, out);
                }
            }
        }
    }

    pub(super) fn geometry(&self, card: Rect, dock_column: bool) -> PaneGeometry {
        let header = header_height(card);
        let body = Rect::new(card.x, card.y + header, card.w, (card.h - header).max(0.0));
        let mut out = PaneGeometry::default();
        self.place(body, dock_column, &mut out);
        out
    }
}

#[derive(Default)]
pub(super) struct PaneGeometry {
    pub bodies: Vec<Rect>,
    pub dividers: Vec<PaneDivider>,
}

/// 同一层相邻两块之间的分隔线，以及可重新分配的范围。
pub(crate) struct PaneDivider {
    pub line: Rect,
    pub column: bool,
    pub(super) start: f32,
    pub(super) end: f32,
}

impl PaneDivider {
    pub(super) fn hit(&self, x: f32, y: f32) -> bool {
        let line = self.line;
        let grip = if self.column {
            Rect::new(line.x, line.y - GRIP, line.w, line.h + 2.0 * GRIP)
        } else {
            Rect::new(line.x - GRIP, line.y, line.w + 2.0 * GRIP, line.h)
        };
        grip.contains(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligned_splits_share_evenly_and_default_splits_follow_the_dock() {
        let sizes = |layout: &PaneLayout, dock_column| -> Vec<_> {
            let card = Rect::new(0.0, 500.0, 302.0, 201.0 + HEADER);
            let bodies = layout.geometry(card, dock_column).bodies;
            bodies.iter().map(|body| (body.w, body.h)).collect()
        };
        let mut layout = PaneLayout::Pane(1);
        layout.insert(1, 2, None);
        layout.resize(&mut 0, 0.8, false);
        layout.insert(2, 3, Some(Axis::Row));
        layout.even(3, false);
        assert_eq!(sizes(&layout, false), [(100.0, 201.0); 3]);
        assert_eq!(
            sizes(&layout, true),
            [(302.0, 100.0), (150.0, 100.0), (151.0, 100.0)]
        );
        layout.remove(2);
        assert_eq!(sizes(&layout, false), [(150.0, 201.0), (151.0, 201.0)]);
    }
}
