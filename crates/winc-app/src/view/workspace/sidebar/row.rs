//! 文件树中一行的位置和样式。插件页面中的树形列表也由此绘制，两处的外观因此一致。

use std::f32::consts::FRAC_PI_2;

use super::*;

/// 有下级的行有改动时，右端圆点的直径（逻辑像素）。
pub(super) const GIT_DOT: f32 = 6.0;

/// 返回文件树一行内名称起点的 x 坐标：位于缩进、箭头和图标之后，再加上横向滚动偏移
/// `shift`（为负值）。
///
/// 目录和文件的图标同宽。
pub(in crate::view) fn tree_label_x(row: Rect, depth: usize, shift: f32) -> f32 {
    row.x + 48.0 + depth as f32 * TREE_INDENT + shift
}

/// 是否名称末尾 `label_end` 超出了该行圆角底色的右边界。
pub(in crate::view) fn label_overflows(tree: Rect, label_end: f32) -> bool {
    label_end > tree.right() - 12.0
}

/// 返回一行的圆角底色矩形和四个角的半径。
///
/// 名称放不下（`overflows`）时底色铺到侧栏边缘，右侧为直角。
pub(in crate::view) fn tree_row_pill(row: Rect, overflows: bool) -> (Rect, [f32; 4]) {
    let (y, h) = (row.y + 1.0, row.h - 2.0);

    if overflows {
        let r = RADIUS_ROW;
        (Rect::new(row.x + 8.0, y, row.w - 8.0, h), [r, 0.0, 0.0, r])
    } else {
        (Rect::new(row.x + 8.0, y, row.w - 16.0, h), [RADIUS_ROW; 4])
    }
}

/// 在父目录箭头的正下方绘制缩进参考线，各行的线段首尾相接。
fn draw_tree_indent_guides(
    app: &App,
    frame: &mut Frame<'_>,
    indent: f32,
    depth: usize,
    row: Rect,
    clip: Rect,
) {
    if app.config.tree_show_indent_guides == Some(false) {
        return;
    }
    for level in 0..depth {
        let x = (indent + level as f32 * TREE_INDENT + 4.0).round();
        frame.rect_clipped(
            Rect::new(x, row.y, 1.0, row.h),
            0.0,
            app.palette.indent_guide,
            clip,
        );
    }
}

/// 树中的一行。
#[derive(Debug, Clone, Copy)]
pub(in crate::view) struct TreeRow {
    /// 行的范围，左右到列表的边缘。
    pub rect: Rect,
    /// 裁剪范围。
    pub clip: Rect,
    /// 缩进的层数，从 0 起。
    pub depth: usize,
    /// 横向滚动偏移，为负值。
    pub shift: f32,
}

/// 名称之前的图标。
#[derive(Debug, Clone, Copy)]
pub(in crate::view) enum RowIcon<'a> {
    /// 目录，值为图标是否打开。
    Folder(bool),
    /// 文件名对应的类型图标。
    File(&'a str),
}

impl TreeRow {
    /// 第一层箭头所在列的左边。
    fn indent(&self) -> f32 {
        self.rect.x + 14.0 + self.shift
    }

    /// 图标所在列的左边和图标的垂直中心。
    pub(in crate::view) fn icon_at(&self, app: &App) -> (f32, f32) {
        let x = self.indent() + self.depth as f32 * TREE_INDENT;
        (x + 14.0, icon_center_y(app, self.rect, app.fonts.ui))
    }

    /// 绘制名称之前的部分：缩进参考线、箭头和图标。
    ///
    /// `arrow` 是箭头已转过的比例（0 为收起，1 为展开），没有下级的行为 `None`。
    pub(in crate::view) fn draw_lead(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        arrow: Option<f32>,
        icon: Option<RowIcon<'_>>,
    ) {
        let (p, clip) = (&*app.palette, self.clip);
        let indent = self.indent();
        draw_tree_indent_guides(app, frame, indent, self.depth, self.rect, clip);

        let (x, cy) = self.icon_at(app);
        if let Some(open) = arrow {
            let center = (indent + self.depth as f32 * TREE_INDENT + 4.0, cy);
            icons::chevron_turned(frame, center, 6.0, open * FRAC_PI_2, p.text_dim, clip);
        }
        match icon {
            Some(RowIcon::Folder(open)) => {
                icons::folder(frame, (x, (cy - 6.0).round()), open, p.folder, clip);
            }
            Some(RowIcon::File(name)) => {
                draw_file_icon(frame, app, (x + 1.5, cy), name, clip);
            }
            None => {}
        }
    }

    /// 截断在 `right` 处的名称在末尾 `reach` 宽的一段内逐渐淡出，避免在半个字处直接截断。
    ///
    /// `base` 是列表的底色，`fill` 是叠在它上面的行底色。
    pub(in crate::view) fn fade_end(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        (right, reach): (f32, f32),
        (base, fill): (Color, Option<Color>),
    ) {
        let solid = fill.map_or(base, |color| panel::over(base, color));
        let edge = Rect::new(right - reach, self.rect.y, reach, self.rect.h);
        frame.within(self.clip, |frame| fade(app, frame, edge, solid, false));
    }
}

/// 行右端的状态标记：文件是带颜色的状态字母（M、U、A……），有下级的行是圆点。
#[derive(Debug)]
pub(in crate::view) struct RowMark {
    change: Change,
    /// 状态字母，圆点时为 `None`。
    letter: Option<String>,
    /// 标记的宽度（逻辑像素）。
    pub width: f32,
}

impl RowMark {
    /// 返回状态 `change` 的标记，`dot` 为真时是圆点。
    pub(in crate::view) fn new(
        app: &App,
        frame: &mut Frame<'_>,
        change: Change,
        dot: bool,
    ) -> Self {
        let letter = (!dot).then(|| change.letter().to_string());
        let width = letter.as_ref().map_or(GIT_DOT, |letter| {
            frame.measure(Font::ui(app.fonts.ui_small), letter)
        });
        Self {
            change,
            letter,
            width,
        }
    }

    /// 在 `row` 中从 `x` 起绘制标记。
    pub(in crate::view) fn draw(&self, app: &App, frame: &mut Frame<'_>, x: f32, row: &TreeRow) {
        let color = git_color(&app.palette, self.change);
        match &self.letter {
            Some(letter) => {
                ui_text_small(frame, app, x, row.rect, letter, color, row.clip);
            }
            None => {
                let (_, cy) = row.icon_at(app);
                let dot = Rect::new(x, cy - GIT_DOT / 2.0, GIT_DOT, GIT_DOT);
                frame.rect_clipped(dot, GIT_DOT / 2.0, color, row.clip);
            }
        }
    }
}
