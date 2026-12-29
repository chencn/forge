//! 差异视图的几何布局与横向滚动范围计算。

use super::*;

/// 差异的横向滚动范围，以及两侧水平滚动条的轨道。
///
/// 两侧共用一个横向滚动位置，两条滚动条的滑块同步移动，拖动任意一条效果相同。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct DiffHScroll {
    /// 最大横向滚动量（逻辑像素）；自动换行或内容不超出文字区时为 0。
    pub max: f32,
    /// 左侧和右侧的轨道：各侧的文字区，右侧让出竖直滚动条。单栏时两侧显示在同一个文字区，
    /// 只有右侧的一条，左侧为 `None`。
    pub tracks: [Option<Rect>; 2],
}

impl DiffHScroll {
    /// 计算差异 `view` 在布局 `parts` 中的横向滚动范围和轨道；`cell` 是字符宽度（逻辑像素）。
    pub(crate) fn of(parts: &DiffParts, view: &DiffView, cell: f32, tab_width: usize) -> Self {
        let [left, right] = [parts.panes[LEFT].text, parts.panes[RIGHT].text];
        let max = if view.is_wrapping() {
            0.0
        } else {
            // 按两侧最长的一行、较窄一侧文字区的宽度限制，末尾留出 8 个字符的空白。
            let widest = view.widest_units(tab_width) as f32 * (cell / winc_core::text::SUB as f32);
            (widest - left.w.min(right.w) + DIFF_TEXT_PAD + cell * 8.0).max(0.0)
        };
        let right = Rect::new(
            right.x,
            right.y,
            (right.w - SCROLLBAR_HIT).max(0.0),
            right.h,
        );
        Self {
            max,
            tracks: [(!view.is_unified()).then_some(left), Some(right)],
        }
    }

    /// 返回第 `side` 侧的轨道和横向滚动到 `scroll` 时的滑块；该侧没有滚动条或内容不超出时
    /// 返回 `None`。
    pub(crate) fn thumb(&self, side: usize, scroll: f32) -> Option<(Rect, Rect)> {
        let track = self.tracks[side]?;
        let thumb = hscrollbar_thumb(track, scroll, track.w + self.max)?;
        Some((track, thumb))
    }
}

/// 差异布局的外部选项：字符宽度、并排分栏比例、是否显示行号与是否显示提交勾选框。
#[derive(Debug, Clone, Copy)]
pub(crate) struct DiffLayout {
    pub cell: f32,
    pub share: Option<f32>,
    pub line_numbers: bool,
    pub inclusions: bool,
}

impl DiffLayout {
    /// 按当前字体、分栏、行号开关和仓库提交状态组装差异布局选项。
    pub(crate) fn for_view(
        cell: f32,
        share: Option<f32>,
        line_numbers: bool,
        view: &DiffView,
        status: Option<&winc_editor::git::Status>,
        staging: bool,
    ) -> Self {
        Self {
            cell,
            share,
            line_numbers,
            inclusions: diff_has_inclusions(view, status, staging),
        }
    }
}

/// 返回差异在仓库状态 `status` 中对应的提交条目；不在提交视图中时为 `None`。
pub(super) fn diff_entry_in<'a>(
    view: &DiffView,
    status: Option<&'a winc_editor::git::Status>,
) -> Option<&'a winc_editor::git::Entry> {
    let path = view.repo_path.as_deref()?;
    status?
        .entries
        .iter()
        .find(|e| e.path == path && !e.is_dir && !e.is_submodule)
}

/// 差异在给定的仓库状态和提交模式下是否显示按段/按行勾选框：非只读历史对比、子模块或未改动
/// 文件，且暂存区模式下支持按段暂存。
fn diff_has_inclusions(
    view: &DiffView,
    status: Option<&winc_editor::git::Status>,
    staging: bool,
) -> bool {
    let Some(entry) = diff_entry_in(view, status) else {
        return false;
    };
    !staging || crate::app::git::commit::stages_by_hunk(entry)
}

impl App {
    /// 按当前编辑区和差异分栏比例计算布局。
    pub(crate) fn diff_parts(&self, view: &DiffView) -> DiffParts {
        self.diff_parts_in(self.layout.editor, view)
    }

    /// 在指定区域 `area` 中按当前界面选项计算差异布局。
    pub(crate) fn diff_parts_in(&self, area: Rect, view: &DiffView) -> DiffParts {
        let layout = DiffLayout::for_view(
            self.metrics.cell,
            self.diff.split_share,
            self.line_numbers_shown(),
            view,
            self.git.status.as_ref(),
            self.git.commit.staging(),
        );
        diff_parts(area, view, layout)
    }

    /// 返回当前差异标签或合并差异的横向滚动范围和轨道；当前标签两者都不是时返回 `None`。
    pub(crate) fn diff_hscroll(&self) -> Option<DiffHScroll> {
        if let Some(bars) = self.combined_hscroll() {
            return Some(bars);
        }
        let view = self.editor.active()?.diff.as_deref()?;
        let parts = self.diff_parts(view);
        let tab_width = self.editor.active_tab_width();
        Some(DiffHScroll::of(&parts, view, self.metrics.cell, tab_width))
    }
}

/// 差异中显示行区域的上边离编辑区上边多远（逻辑像素）：标题栏，有提交说明条时再加上它。
pub(crate) fn diff_top(view: &DiffView) -> f32 {
    if view.banner.is_some() {
        2.0 * DIFF_HEADER
    } else {
        DIFF_HEADER
    }
}

/// 差异正文区域在 `area` 中的高度（逻辑像素），等于总高减去标题栏和提交说明条。
pub(crate) fn diff_body_height(area: Rect, view: &DiffView) -> f32 {
    (area.h - diff_top(view)).max(0.0)
}

/// 在区域 `area` 中计算差异 `view` 的几何布局。
///
/// 中间从左到右依次是「»」、左侧行号栏、连接带、右侧行号栏、勾选框，行号栏按两侧最大行号的
/// 位数定宽；关闭行号时省略数字列，只保留折叠与按行操作所需的最窄留白。并排时左侧文字区按
/// 比例 `layout.share` 分得剩余宽度（规则见 `split::left_width`），右侧占其余宽度；单栏布局
/// 不受比例影响。
pub(crate) fn diff_parts(area: Rect, view: &DiffView, layout: DiffLayout) -> DiffParts {
    let cell = layout.cell;
    let share = layout.share;
    let banner_h = diff_top(view) - DIFF_HEADER;
    let banner = Rect::new(area.x, area.y, area.w, banner_h);
    // 提交说明条下面，左边是文件栏：地方不够时先变窄，窄到最小宽度仍放不下时不显示。
    let full = match view.panel.min(area.w - DIFF_MIN_WITH_FILES) {
        w if view.panel > 0.0 && w >= DIFF_FILES_MIN => w.round(),
        _ => 0.0,
    };
    let files_w = (full * view.panel_shown.clamp(0.0, 1.0)).round();
    let files = Rect::new(
        area.x,
        banner.bottom(),
        files_w,
        (area.bottom() - banner.bottom()).max(0.0),
    );
    let editor = Rect::new(
        area.x + files_w,
        area.y,
        (area.w - files_w).max(0.0),
        area.h,
    );
    let header = Rect::new(editor.x, banner.bottom(), editor.w, DIFF_HEADER);
    let body = Rect::new(
        editor.x,
        header.bottom(),
        editor.w,
        (editor.bottom() - header.bottom()).max(0.0),
    );
    if view.image.is_some() {
        return image::parts(banner, files, full, header, body);
    }
    let lines = view.old.text.len_lines().max(view.new.text.len_lines());
    let digits = lines.to_string().len().max(2) as f32;
    let left_buttons = replaces_hunks(view);
    let right_buttons = layout.inclusions || (view.file_pair.is_some() && left_buttons);
    let column = |x: f32, w: f32| Rect::new(x, body.y, w, body.h);
    if view.is_unified() {
        // 单栏：「»」、修改前的行号、修改后的行号、逐行追溯（开着时）、勾选框、加减号（行勾选框与
        // 之同列）和文字。
        let gutter_w = if layout.line_numbers {
            (digits * cell + 2.0 * DIFF_GUTTER_PAD).round()
        } else {
            DIFF_GUTTER_PAD
        };
        let blamed = view.blamed.contains(&true);
        let arrows = column(editor.x, if left_buttons { DIFF_ARROWS } else { 0.0 });
        let left_gutter = column(arrows.right(), gutter_w);
        let right_gutter = column(left_gutter.right(), gutter_w);
        let blame = column(
            right_gutter.right(),
            if blamed { DIFF_BLAME_W } else { 0.0 },
        );
        let checks = column(blame.right(), if right_buttons { DIFF_CHECKS } else { 0.0 });
        let sign = (DIFF_SIGN_CELLS * cell).round();
        let lines = column(checks.right(), sign);
        let text = column(lines.right(), (editor.right() - lines.right()).max(0.0));
        let rect = column(editor.x, editor.w);
        return DiffParts {
            banner,
            files,
            files_w: full,
            header,
            body,
            panes: [
                DiffPane {
                    rect,
                    gutter: left_gutter,
                    number_end: left_gutter.right() - DIFF_GUTTER_PAD,
                    blame,
                    text,
                },
                DiffPane {
                    rect,
                    gutter: right_gutter,
                    number_end: right_gutter.right() - DIFF_GUTTER_PAD,
                    blame,
                    text,
                },
            ],
            ribbon: column(lines.right(), 0.0),
            split_free: 0.0,
            checks,
            line_checks: [lines, lines],
            revert_x: arrows.x + arrows.w / 2.0,
            include_x: checks.x + checks.w / 2.0,
        };
    }
    // 并排：文字、「»」、行号、行勾选框、连接带，右侧与之对称。行勾选框仅在支持提交勾选时
    // 预留并放在行号栏靠连接带的一侧；行号栏外侧一栏放折叠箭头和按钮，没有按钮的一侧只留
    // 折叠箭头的宽度。
    let line_w = if layout.inclusions {
        DIFF_LINE_CHECK
    } else {
        0.0
    };
    let inner_pad = line_w.max(DIFF_SPLIT_FOLD);
    let (digits_w, number_gap) = if layout.line_numbers {
        (digits * cell, DIFF_SPLIT_NUMBER_GAP)
    } else {
        (0.0, 0.0)
    };
    let gutter_w = (digits_w + inner_pad + number_gap).round();
    let outer = |buttons: bool| {
        if buttons {
            DIFF_SPLIT_BUTTONS
        } else {
            DIFF_SPLIT_FOLD
        }
    };
    let arrows_w = outer(left_buttons);
    let checks_w = outer(right_buttons);
    // 开启逐行追溯时，在该侧行号栏和连接带之间留出一栏。
    let blame_w = view.blamed.map(|on| if on { DIFF_BLAME_W } else { 0.0 });
    let middle =
        arrows_w + 2.0 * gutter_w + DIFF_RIBBON + checks_w + blame_w[LEFT] + blame_w[RIGHT];
    let free = (editor.w - middle).max(0.0);
    let left_w = split::left_width(free, share);

    let left_text = column(editor.x, left_w);
    let arrows = column(left_text.right(), arrows_w);
    let left_gutter = column(arrows.right(), gutter_w);
    let left_blame = column(left_gutter.right(), blame_w[LEFT]);
    let ribbon = column(left_blame.right(), DIFF_RIBBON);
    let right_blame = column(ribbon.right(), blame_w[RIGHT]);
    let right_gutter = column(right_blame.right(), gutter_w);
    let checks = column(right_gutter.right(), checks_w);
    let right_text = column(checks.right(), (editor.right() - checks.right()).max(0.0));
    DiffParts {
        banner,
        files,
        files_w: full,
        header,
        body,
        panes: [
            DiffPane {
                rect: column(editor.x, (left_blame.right() - editor.x).max(0.0)),
                gutter: left_gutter,
                number_end: left_gutter.right() - inner_pad,
                blame: left_blame,
                text: left_text,
            },
            DiffPane {
                rect: column(right_blame.x, (editor.right() - right_blame.x).max(0.0)),
                gutter: right_gutter,
                number_end: right_gutter.right() - number_gap,
                blame: right_blame,
                text: right_text,
            },
        ],
        ribbon,
        split_free: free,
        checks,
        line_checks: [
            column(left_gutter.right() - line_w, line_w),
            column(right_gutter.x, line_w),
        ],
        // 按钮在外侧一栏靠行号的部分居中。
        revert_x: arrows.right() - (DIFF_SPLIT_BUTTONS - DIFF_SPLIT_FOLD) / 2.0,
        include_x: checks.x + (DIFF_SPLIT_BUTTONS - DIFF_SPLIT_FOLD) / 2.0,
    }
}

/// 差异能否按段替换：两个文件的比较可以互相复制，Git 差异的右侧是工作区的文件且左侧不为空
/// （新文件替换会清空整个文件）时可以用左侧替换右侧。
pub(crate) fn replaces_hunks(view: &DiffView) -> bool {
    if view.file_pair.is_some() {
        !view.old.missing && !view.new.missing
    } else {
        view.new.path.is_some() && view.old.text.len_chars() != 0
    }
}
