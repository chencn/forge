//! 分支、位置选择器：从 Git 上下文或状态栏展开的菜单式浮层。
//!
//! 卡片、行高和选中行的强调色实底都与窗口内绘制的菜单相同；顶部多一个内嵌的搜索框，底部多一栏新建的
//! 入口。选中项跟着鼠标走，行尾的「⋯」只在选中的一行。
//!
//! 卡片里的竖线从上到下是同几条：搜索框、选中行的底色和分隔线两边对着 `GUTTER`，它们里
//! 面的内容对着 `CONTENT`；放大镜、勾、箭头和底栏的加号是一列，搜索框的字、分组标题、各行的名字和底
//! 栏第一个入口的字是一列。

use std::f32::consts::FRAC_PI_2;
use std::ops::Range;

use winc_i18n::t;

use super::super::popup_menu::band_ink;
use super::commit::draw_count_pill_in;
use super::track;
use crate::app::git::branch::local_name;
use crate::app::git::branch::picker::{BranchRow, GIT_PICKER_ACTION_LIST, GIT_PICKER_ACTIONS_TOP};
use crate::app::git::location_picker::Place;
use crate::app::git::log::display_local;
use crate::app::git::log::{LogChoice, LogPill};
use crate::app::{Focus, PICKER_ROW, PickerPart};
use crate::view::*;
use winc_layout::PickerParts;

/// 搜索框、选中行的底色和分隔线离卡片边的距离（逻辑像素）。
const GUTTER: f32 = 6.0;
/// 内容离卡片左右边的距离（逻辑像素）：`GUTTER` 里面再留 8。
const CONTENT: f32 = GUTTER + 8.0;
/// 图标一列的中线离卡片左边的距离（逻辑像素）：12 宽的图标从 `CONTENT` 开始。
const ICON_CENTER: f32 = CONTENT + 6.0;
/// 文字一列离卡片左边的距离（逻辑像素）：12 宽的图标右边再隔 6。
const TEXT_LEFT: f32 = CONTENT + 12.0 + 6.0;
/// 行尾按钮右边和选中行底色右边的距离（逻辑像素）：按钮的中线和图标一列左右对称。
const ROW_BUTTON_GAP: f32 = 2.0;
/// 名字右边到右端文字的最小间距（逻辑像素）。
const NAME_GAP: f32 = 8.0;
/// 行右端文字（时间、上游）的右边比「⋯」按钮的右边缘让进的距离（逻辑像素）：和按钮里图标的
/// 右侧差不多齐，不贴着底色的圆角。
const META_PAD: f32 = 6.0;
/// 名字后面的小圆点占的宽度（逻辑像素）：6 的间距加 5 的直径。
const NAME_DOT_ROOM: f32 = 11.0;
/// 选中行上徽标底色和按钮悬停底色的不透明度：比次要文字弱得多，只从实底上浮出一层。
const ON_BAND: f32 = 0.2;

/// 绘制选择器：卡片、搜索框、列表和底栏，并记下列表以外可以点的地方。
pub(in crate::view) fn draw(app: &mut App, frame: &mut Frame<'_>) {
    let rect = app.layout.picker;
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return;
    }
    let parts = picker_parts(app, rect);
    draw_card(
        frame,
        &app.palette,
        rect,
        RADIUS_POPUP,
        app.palette.popup_bg,
    );
    draw_search(app, frame, parts.bar);

    let mut hits = Vec::new();
    draw_actions(app, frame, &parts, &mut hits);
    if app.overlays.picker.log_choices.is_some() {
        draw_log_choices(app, frame, &parts);
    } else if app.picker_lists_locations() {
        draw_location_rows(app, frame, &parts, &mut hits);
    } else {
        draw_branch_rows(app, frame, &parts, &mut hits);
    }
    if parts.footer.h > 0.0 {
        draw_footer(app, frame, &parts, &mut hits);
    }
    app.hits.picker_parts = hits;
}

/// 绘制内嵌的搜索框：左边是放大镜。
fn draw_search(app: &mut App, frame: &mut Frame<'_>, bar: Rect) {
    let p = &*app.palette;
    let field = Rect::new(
        bar.x + GUTTER,
        bar.y + GUTTER,
        bar.w - 2.0 * GUTTER,
        BUTTON_SMALL,
    );
    let focused = app.focus == Focus::Picker;
    // 焦点描边向外绘制，收进框内使两端与列表和底栏齐平。
    field_box(
        app,
        frame,
        field.inset(1.0, 1.0),
        p.popup_bg,
        focused,
        false,
    );
    let icon = (bar.x + ICON_CENTER, field.y + field.h / 2.0);
    // 使用居中的 12 像素图标，与复选框及底栏键帽共用左边线。
    icons::search(frame, icon, 12.0 / 13.0, p.text_dim, field);
    let merge = app.picker_merges_branch().then(|| {
        let branch = app.current_branch_label();
        t!(
            "git-merge-branch-picker-placeholder",
            branch = branch.as_str()
        )
    });
    let placeholder = if let Some(merge) = &merge {
        merge.as_str()
    } else if let Some(list) = &app.overlays.picker.log_choices {
        match list.pill {
            LogPill::Path => t!("git-log-path-placeholder"),
            LogPill::Branch => t!("git-log-branch-search-placeholder"),
            _ => t!("workspace-search-placeholder"),
        }
    } else if app.picker_lists_locations() && !app.git.location_all {
        t!("git-worktree-picker-placeholder")
    } else if app.picker_lists_locations() {
        t!("git-location-picker-placeholder")
    } else if app.picker_compares_branch() {
        t!("git-compare-branch-picker-placeholder")
    } else if app.picker_filters_log() || app.picker_chooses_form_base() {
        t!("git-log-branch-picker-placeholder")
    } else {
        t!("git-branch-picker-placeholder")
    };
    let x = bar.x + TEXT_LEFT;
    let area = Rect::new(x, field.y, (bar.right() - CONTENT - x).max(0.0), field.h);
    let mut input = std::mem::take(&mut app.overlays.picker.input);
    let caret = draw_bar_field(app, frame, area, &mut input, placeholder, focused);
    app.overlays.picker.input = input;
    if caret.is_some() {
        app.ime.cursor = caret;
    }
}

/// 绘制搜索框下面的操作：拉取、推送、获取、新建分支、新建工作树，自上而下各占一行，图标和字的
/// 位置与列表各行相同，最下面一条分隔线把它们和分支隔开。
///
/// 和上游差的提交数写在行的右端：拉取一行是落后数（蓝色「↓2」），推送一行是领先数（绿色
/// 「↑1」）。按住 ⌥ 时拉取写成拉取并变基。不能用的灰掉，原因写在悬停提示里。
fn draw_actions(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    hits: &mut Vec<(Rect, PickerPart)>,
) {
    let area = parts.actions;
    if area.h <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let (ahead, behind) = if app.picker_lists_locations() && app.git.repositories.len() >= 2 {
        app.git.repositories.iter().fold((0u32, 0u32), |(a, b), r| {
            let state = app.place_state(r);
            (
                a.saturating_add(state.ahead),
                b.saturating_add(state.behind),
            )
        })
    } else {
        (app.git.status.as_ref()).map_or((0, 0), |s| (s.ahead, s.behind))
    };
    let size = app.fonts.ui_small;
    for (i, part) in GIT_PICKER_ACTION_LIST.into_iter().enumerate() {
        let y = area.y + GIT_PICKER_ACTIONS_TOP + i as f32 * PICKER_ROW;
        let band = Rect::new(area.x + GUTTER, y, area.w - 2.0 * GUTTER, PICKER_ROW);
        let rect = Rect::new(band.x, band.y + 1.0, band.w, band.h - 2.0);
        let enabled = app.picker_part_enabled(part);
        let hovered = enabled && app.pointer.hover == Hover::PickerPart(part);
        if hovered {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, area);
        }
        let color = match (enabled, hovered) {
            (false, _) => p.text_dim,
            (true, true) => p.text,
            (true, false) => p.text_muted,
        };
        let icon = (area.x + ICON_CENTER, icon_center_y(app, band, size));
        let (text, count) = match part {
            PickerPart::Pull => {
                icons::pull_small(frame, icon, color, area);
                (app.picker_action_command(part).label(), behind)
            }
            PickerPart::Push => {
                icons::push_small(frame, icon, color, area);
                (app.picker_action_command(part).label(), ahead)
            }
            PickerPart::Fetch => {
                // 与分支行同步控件空闲时（点击即获取）的图标相同。
                icons::sync(frame, icon, color, area);
                (app.picker_action_command(part).label(), 0)
            }
            PickerPart::NewBranch => {
                icons::plus(frame, icon, 8.0, color, area);
                (t!("git-branch-picker-new"), 0)
            }
            _ => {
                icons::worktree_small(frame, icon, color, area);
                (t!("git-branch-picker-new-worktree"), 0)
            }
        };
        let ink = if enabled { p.text } else { p.text_dim };
        ui_text_small(frame, app, area.x + TEXT_LEFT, band, text, ink, area);
        let counts = match part {
            PickerPart::Pull => track::counts(0, count),
            _ => track::counts(count, 0),
        };
        let x = band.right() - NAME_GAP - track::width(frame, size, &counts);
        track::draw(frame, app, (x, band), &counts, area, |side| {
            track::ink(p, side)
        });
        // 不能用时也记下：悬停提示写明原因，点击不做事。
        hits.push((rect, part));
    }
    // 分隔线到上面最后一项的底色、到下面第一行的底色都是 3，和各组之间的分隔线一样。
    let line = area.bottom() - 3.0;
    draw_divider(frame, p, area, line, area);
}

/// 这一帧要画的行：展开、收起的动画期间下面的行往上收，视口里能多露出几行。
fn drawn_rows(app: &App, parts: &PickerParts, count: usize) -> Range<usize> {
    let scroll = drawn_scroll(app.picker_drawn_scroll());
    let hidden = app
        .overlays
        .picker
        .fold
        .as_ref()
        .map_or(0.0, |fold| fold.hidden());
    let first = ((scroll / PICKER_ROW).floor().max(0.0) as usize).min(count);
    let last = (((scroll + parts.list.h + hidden) / PICKER_ROW).ceil() as usize).min(count);
    first..last.max(first)
}

/// 第 `i` 行这一帧的矩形和裁剪范围：展开、收起的动画期间父行下面的行往上收，子行只露出父行下沿
/// 以下的部分。
fn placed_row(app: &App, parts: &PickerParts, i: usize) -> (Rect, Rect) {
    let scroll = drawn_scroll(app.picker_drawn_scroll());
    let mut row = parts.row(i, scroll);
    let mut clip = parts.list;
    if let Some(fold) = app
        .overlays
        .picker
        .fold
        .as_ref()
        .filter(|f| i > f.before.parent)
    {
        row.y -= fold.hidden();
        if i <= fold.before.parent + fold.count {
            let top = parts.row(fold.before.parent, scroll).bottom();
            let room = (clip.bottom() - top).max(0.0);
            clip = clip.intersect(Rect::new(clip.x, top, clip.w, room));
        }
    }
    (row, row.intersect(clip))
}

/// 正在绘制的一行。
struct Line {
    row: Rect,
    clip: Rect,
    /// 键盘选中的行：强调色底，回车作用在它上面。分支选择器打开时自动选中的行不算，见
    /// [`Line::begin`]。
    selected: bool,
    /// 分支选择器打开时自动选中的行：浅色底，回车作用在它上面。
    default: bool,
    /// 鼠标所在的行：浅色底。与选中的行相互独立，鼠标移动不改变选中项。
    hovered: bool,
    /// 名字的颜色。
    text: Color,
    /// 次要文字和箭头的颜色。
    dim: Color,
    /// 图标的竖直中线。
    cy: f32,
}

impl Line {
    /// 开始绘制第 `i` 行：选中时先铺强调色底，文字改用底色上的颜色；鼠标所在的行铺浅色底。
    ///
    /// 分支选择器打开时自动选中的行（`Picker::default`）铺比悬停稍深的浅色底，文字颜色不变：
    /// 回车仍作用在它上面，但不与行首对勾标出的当前分支混淆。移动选中项或输入查询后改为强调色底。
    fn begin(app: &App, frame: &mut Frame<'_>, parts: &PickerParts, i: usize) -> Line {
        let p = &*app.palette;
        let (row, clip) = placed_row(app, parts, i);
        let picker = &app.overlays.picker;
        let chosen = picker
            .fold
            .as_ref()
            .map_or(picker.selected, |fold| fold.drawn_index(picker.selected))
            == i;
        // 多选行的焦点只用浅底，勾选状态由复选框独立表示。
        let multi = picker.log_choices.is_some();
        let default = chosen && (multi || picker.default == Some(picker.selected));
        let selected = chosen && !default;
        // 展开、收起的动画期间各行的位置在变化，悬停记录的行号与绘制位置不对应，因此不画悬停。
        let hovered = picker.fold.is_none()
            && matches!(app.pointer.hover,
                Hover::PickerRow(r)
                    | Hover::PickerPart(PickerPart::More(r) | PickerPart::StarRow(r))
                    if r == i);
        let band = row.inset(GUTTER, 1.0);
        let (text, dim) = if selected {
            frame.rect_clipped(band, RADIUS_ROW, p.accent_fill, clip);
            band_ink(p)
        } else {
            if default {
                frame.rect_clipped(band, RADIUS_ROW, p.selected_inactive, clip);
            } else if hovered {
                frame.rect_clipped(band, RADIUS_ROW, p.hover, clip);
            }
            (p.text, p.text_dim)
        };
        // 多选框按整像素绘制，直接对齐行中心，避免文字基线和图标位置先后取整。
        let cy = if multi {
            center(row).1
        } else {
            icon_center_y(app, row, app.fonts.ui)
        };
        Line {
            row,
            clip,
            selected,
            default,
            hovered,
            text,
            dim,
            cy,
        }
    }

    /// 图标一列的中线和文字一列的左边，每深一层缩进 `TREE_INDENT`。
    fn columns(&self, depth: usize) -> (f32, f32) {
        let indent = depth as f32 * winc_theme::TREE_INDENT;
        (
            self.row.x + ICON_CENTER + indent,
            self.row.x + TEXT_LEFT + indent,
        )
    }

    /// 行右端那一列的右边：选中行「⋯」按钮的右边缘，数量徽标也对齐到这里。
    fn end(&self) -> f32 {
        self.row.right() - GUTTER - ROW_BUTTON_GAP
    }

    /// 行右端文字（时间、上游）的右边：比按钮的右边缘让进 [`META_PAD`]，和按钮里的图标差不多齐。
    fn right(&self) -> f32 {
        self.end() - META_PAD
    }

    /// 在图标一列画第 `i` 行展开、收起的箭头：这一行正在展开或收起时跟着动画转到对应角度。
    fn draw_fold(&self, app: &App, frame: &mut Frame<'_>, (i, depth, open): (usize, usize, bool)) {
        self.draw_fold_at(app, frame, (i, depth, open), self.cy);
    }

    /// 画分组标题行（最近、本地、远程、标签）的箭头，对着标题文字的中线。
    ///
    /// 标题是小一号的字，汉字和大写字母一样高，中线在基线上方半个大写高度处；[`Line::cy`] 对的
    /// 是正文字号里大小写字母中线的中点，比它低，箭头会显得往下掉。
    fn draw_group_fold(&self, app: &App, frame: &mut Frame<'_>, (i, open): (usize, bool)) {
        let size = app.fonts.ui_small;
        let cap = app.metrics.ui.cap_height * size / app.fonts.ui;
        let cy = ui_baseline(app, self.row, size) - cap / 2.0;
        self.draw_fold_at(app, frame, (i, 0, open), (cy * 2.0).round() / 2.0);
    }

    fn draw_fold_at(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        (i, depth, open): (usize, usize, bool),
        cy: f32,
    ) {
        let turned = match &app.overlays.picker.fold {
            Some(fold) if fold.before.parent == i => fold.turned(),
            _ => f32::from(u8::from(open)),
        };
        let at = (self.columns(depth).0, cy);
        icons::chevron_turned(frame, at, 6.0, turned * FRAC_PI_2, self.dim, self.clip);
    }

    /// 在横坐标 `x`（[`Line::columns`] 的第一列）绘制对勾，标出当前项。
    fn draw_check(&self, frame: &mut Frame<'_>, x: f32) {
        icons::check(frame, (x, self.cy), 9.0, self.text, self.clip);
    }

    /// 从 `x` 起绘制名字，到 `right` 为止，放不下时截短。查询命中的字用强调色标出；选中行的底色
    /// 就是强调色，截短了的名字下标对不上，都不标。
    fn draw_name(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        (x, right): (f32, f32),
        name: &str,
        color: Color,
    ) {
        let size = app.fonts.ui;
        let shown = ellipsize(frame, name, size, (right - x).max(0.0));
        let marked = if self.selected || shown.len() != name.len() {
            Vec::new()
        } else {
            app.git_picker_matched(name)
        };
        let at = (x, self.row);
        marked_label(frame, app, size, at, &shown, &marked, color, self.clip);
    }

    /// 同 [`Line::draw_name`]，`dotted` 时名字后面有一个小圆点，表示有未提交的更改。
    fn draw_dotted_name(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        (x, right): (f32, f32),
        name: &str,
        color: Color,
        dotted: bool,
    ) {
        if !dotted {
            self.draw_name(app, frame, (x, right), name, color);
            return;
        }
        let room = (right - NAME_DOT_ROOM).max(x);
        self.draw_name(app, frame, (x, room), name, color);
        let width = frame.measure(Font::ui(app.fonts.ui), name).min(room - x);
        let ink = if self.selected {
            self.text
        } else {
            app.palette.accent
        };
        let dot = Rect::new(x + width + 6.0, self.cy - 2.5, 5.0, 5.0);
        frame.rect_clipped(dot, 2.5, ink, self.clip);
    }

    /// 在 `right` 左边绘制次要文字，把 `right` 移到文字左边。
    fn draw_meta(&self, app: &App, frame: &mut Frame<'_>, right: &mut f32, text: &str) {
        let size = app.fonts.ui_small;
        *right -= frame.measure(Font::ui(size), text);
        ui_text_small(frame, app, *right, self.row, text, self.dim, self.clip);
    }

    /// 和上游差的提交数中 `side` 一侧的颜色：选中行的底色是强调色，用行内的字色。
    fn count_ink(&self, app: &App, side: track::Side) -> Color {
        match self.selected {
            true => self.text,
            false => track::ink(&app.palette, side),
        }
    }

    /// 在行右端绘制数量徽标，把 `right` 移到徽标左边。
    fn draw_pill(&self, app: &App, frame: &mut Frame<'_>, right: &mut f32, count: usize) {
        let p = &*app.palette;
        let colors = if self.selected {
            (p.text_on_accent.alpha(ON_BAND), p.text_on_accent)
        } else {
            (p.hover, p.text_muted)
        };
        let text = count.to_string();
        let row = self.row;
        // 徽标右边和「⋯」按钮的右边缘对齐（`draw_count_pill_in` 留 4）。
        let band = Rect::new(row.x, row.y, self.end() + 4.0 - row.x, row.h);
        draw_count_pill_in(app, frame, band, &text, colors, self.clip);
        *right = self.end() - frame.measure(Font::ui(app.fonts.ui_small), &text) - 12.0 - 6.0;
    }

    /// 绘制第 `i` 行行尾的「⋯」，记下它的位置，返回按钮左边可以写名字的右边；选中的行（含自动
    /// 选中的行）和鼠标所在的行才有，其余行返回 `None`。按钮盖在行右端文字的位置上，这几行不写
    /// 那段文字。
    fn draw_more(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        i: usize,
        hits: &mut Vec<(Rect, PickerPart)>,
    ) -> Option<f32> {
        if !self.selected && !self.default && !self.hovered {
            return None;
        }
        let part = PickerPart::More(i);
        let row = self.row;
        let button = Rect::new(
            self.end() - BUTTON_SMALL,
            row.y + 2.0,
            BUTTON_SMALL,
            row.h - 4.0,
        );
        self.draw_row_button(app, frame, button, part);
        icons::more(frame, center(button), self.text, self.clip);
        hits.push((button, part));
        Some(button.x - ROW_BUTTON_GAP)
    }

    /// 在横坐标 `cx` 处绘制第 `i` 行的收藏星标按钮：不叠画第二层灰色底框，悬停时以琥珀色高亮星标。
    fn draw_star_at(
        &self,
        app: &App,
        frame: &mut Frame<'_>,
        (i, cx, starred): (usize, f32, bool),
        hits: &mut Vec<(Rect, PickerPart)>,
    ) {
        let part = PickerPart::StarRow(i);
        let x = (cx - BUTTON_SMALL / 2.0).max(self.row.x + GUTTER);
        let button = Rect::new(x, self.row.y + 2.0, BUTTON_SMALL, self.row.h - 4.0);
        let hovered = app.pointer.hover == Hover::PickerPart(part);
        let ink = if starred || hovered {
            if self.selected {
                self.text
            } else {
                app.palette.warning
            }
        } else {
            self.dim
        };
        icons::star(frame, (cx, self.cy), starred, ink, self.clip);
        hits.push((button, part));
    }

    /// 绘制行内按钮悬停时的底色。
    fn draw_row_button(&self, app: &App, frame: &mut Frame<'_>, button: Rect, part: PickerPart) {
        let p = &*app.palette;
        let hovered = app.pointer.hover == Hover::PickerPart(part);
        if hovered && self.selected {
            let fill = p.text_on_accent.alpha(ON_BAND);
            frame.rect_clipped(button, RADIUS_ROW, fill, self.clip);
        } else {
            draw_button(frame, p, button, self.clip, hovered, false);
        }
    }
}

/// 列表为空时在第一行写明。
fn draw_empty(app: &App, frame: &mut Frame<'_>, list: Rect, text: &str) {
    let row = Rect::new(list.x, list.y, list.w, list.h.min(PICKER_ROW));
    let x = list.x + TEXT_LEFT;
    ui_text(frame, app, x, row, text, app.palette.text_dim, list);
}

/// 绘制位置选择器的各行：每个位置一行。
fn draw_location_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    hits: &mut Vec<(Rect, PickerPart)>,
) {
    let rows = app.overlays.picker.location_rows().map(Vec::as_slice);
    let rows = rows.unwrap_or_default();
    if rows.is_empty() {
        let none = if app.git.location_all {
            t!("git-location-picker-empty")
        } else {
            t!("git-worktree-picker-empty")
        };
        draw_empty(app, frame, parts.list, none);
        return;
    }
    for i in drawn_rows(app, parts, rows.len()) {
        let line = Line::begin(app, frame, parts, i);
        draw_place_row(app, frame, &line, i, &rows[i], hits);
    }
}

/// 绘制第 `i` 行的一个位置，和分支行的结构相同：名字、右端一段淡色文字，操作都在选中行的「⋯」里。
///
/// 当前位置打勾，右端写分支和与上游的差异，目录已不在的写明；有未提交的更改时名字后面有小圆点。
fn draw_place_row(
    app: &App,
    frame: &mut Frame<'_>,
    line: &Line,
    i: usize,
    place: &Place,
    hits: &mut Vec<(Rect, PickerPart)>,
) {
    let (check, mut text) = line.columns(place.depth);
    if place.current {
        line.draw_check(frame, check);
    }
    if place.depth == 0
        && app.git.repositories.len() >= 2
        && let Some(repo_index) = app.git.repositories.iter().position(|r| r == &place.path)
    {
        let dot_size = 7.0;
        let dot = Rect::new(
            text,
            (line.row.y + (line.row.h - dot_size) / 2.0).round(),
            dot_size,
            dot_size,
        );
        frame.rect_clipped(dot, 2.0, app.palette.git_lane(repo_index as u8), line.clip);
        text += dot_size + 6.0;
    }
    let mut right = line.right();
    let more = (place.worktree.is_some() || !place.missing)
        .then(|| line.draw_more(app, frame, i, hits))
        .flatten();
    let state = app.place_state(&place.path);
    if let Some(at) = more {
        right = at + NAME_GAP;
    } else if place.missing {
        line.draw_meta(app, frame, &mut right, t!("git-worktree-missing"));
    } else {
        // 分支名后跟着和上游差的提交数；放不下时截短的是分支名。
        let size = app.fonts.ui_small;
        let counts = track::counts(state.ahead, state.behind);
        let mut room = line.row.w * 0.45;
        if !counts.is_empty() {
            right -= track::width(frame, size, &counts);
            track::draw(frame, app, (right, line.row), &counts, line.clip, |side| {
                line.count_ink(app, side)
            });
            let space = frame.measure(Font::ui(size), " ");
            right -= space;
            room -= space + track::width(frame, size, &counts);
        }
        let head = state.head.as_deref().unwrap_or_default();
        let shown = ellipsize(frame, head, size, room.max(0.0));
        line.draw_meta(app, frame, &mut right, &shown);
    }
    let color = if place.missing { line.dim } else { line.text };
    let dotted = !place.missing && state.changes > 0;
    line.draw_dotted_name(
        app,
        frame,
        (text, right - NAME_GAP),
        &place.label,
        color,
        dotted,
    );
}

/// 绘制分支选择器的各行：分组标题、按 `/` 分层的目录和分支，以及「新建分支」。
fn draw_branch_rows(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    hits: &mut Vec<(Rect, PickerPart)>,
) {
    let rows = match &app.overlays.picker.fold {
        Some(fold) if !fold.expanding => fold.before.branches.as_slice(),
        _ => app
            .overlays
            .picker
            .branch_rows()
            .map(Vec::as_slice)
            .unwrap_or_default(),
    };
    if rows.is_empty() {
        draw_empty(app, frame, parts.list, t!("git-branch-picker-empty"));
        return;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let form_base = app
        .picker_chooses_form_base()
        .then(|| app.applied_form_base_row(rows));
    for i in drawn_rows(app, parts, rows.len()) {
        let checked = form_base.map(|base| base == Some(i));
        let line = Line::begin(app, frame, parts, i);
        let group = matches!(
            rows[i],
            BranchRow::Favorites { .. }
                | BranchRow::Remotes { .. }
                | BranchRow::Tags { .. }
                | BranchRow::Locals { .. }
        );
        if group && i > 0 {
            draw_divider(frame, &app.palette, line.row, line.row.y - 0.5, parts.list);
        }
        // 分组里的各行比标题缩进一层（日志的分支筛选也分组，与平时相同）。
        let inner = 1;
        match &rows[i] {
            BranchRow::Head => {
                let (check, x) = line.columns(0);
                if app.log_branch_filter() == Some("HEAD") {
                    line.draw_check(frame, check);
                }
                line.draw_name(app, frame, (x, line.right()), "HEAD", line.text);
            }
            BranchRow::CurrentHead(label) => {
                let (icon, text) = line.columns(inner);
                if checked == Some(true) {
                    line.draw_check(frame, icon);
                } else {
                    icons::ref_icon(
                        frame,
                        crate::icons::RefMark::Commit,
                        (icon, line.cy),
                        line.dim,
                        line.clip,
                    );
                }
                line.draw_name(app, frame, (text, line.right()), label, line.text);
            }
            // 和提交视图的组标题一样：小一号的次要色字，右端一个写数量的小圆角徽标。
            BranchRow::Favorites { count, open } => {
                line.draw_group_fold(app, frame, (i, *open));
                let x = line.columns(0).1;
                let title = t!("git-branch-picker-favorites");
                ui_text_small(frame, app, x, line.row, title, line.dim, line.clip);
                let mut right = line.right();
                line.draw_pill(app, frame, &mut right, *count);
            }
            BranchRow::Locals {
                recent,
                count,
                open,
            } => {
                line.draw_group_fold(app, frame, (i, *open));
                let title = if *recent {
                    t!("git-branch-picker-recent")
                } else {
                    t!("git-branch-picker-other")
                };
                let x = line.columns(0).1;
                ui_text_small(frame, app, x, line.row, title, line.dim, line.clip);
                let mut right = line.right();
                line.draw_pill(app, frame, &mut right, *count);
            }
            BranchRow::Remotes { count, open } => {
                line.draw_group_fold(app, frame, (i, *open));
                let title = t!("git-branch-picker-remote");
                let x = line.columns(0).1;
                ui_text_small(frame, app, x, line.row, title, line.dim, line.clip);
                let mut right = line.right();
                line.draw_pill(app, frame, &mut right, *count);
            }
            BranchRow::Tags { count, open } => {
                line.draw_group_fold(app, frame, (i, *open));
                let title = t!("git-branch-picker-tags");
                let x = line.columns(0).1;
                ui_text_small(frame, app, x, line.row, title, line.dim, line.clip);
                let mut right = line.right();
                line.draw_pill(app, frame, &mut right, *count);
            }
            // 标签与分支同列：对勾的位置画标签图标，选中或悬停时行尾是「⋯」。
            BranchRow::Tag(index) => {
                let (icon, text) = line.columns(inner);
                let mark = crate::icons::RefMark::Tag;
                icons::ref_icon(frame, mark, (icon, line.cy), line.dim, line.clip);
                let more = app
                    .picker_has_branch_menus()
                    .then(|| line.draw_more(app, frame, i, hits))
                    .flatten();
                let name = app.git.tags.get(*index).map_or("", String::as_str);
                let end = more.unwrap_or(line.right());
                line.draw_name(app, frame, (text, end), name, line.text);
            }
            // 目录不写分支数：展开就看得见，每层写一遍是重复信息。
            BranchRow::Folder {
                label, depth, open, ..
            } => {
                // 分组里的目录行：文件夹图标和名字与同层的分支对齐，箭头在图标左边一层的位置。
                let depth = *depth + inner;
                line.draw_fold(app, frame, (i, depth - 1, *open));
                let (icon, text) = line.columns(depth);
                icons::folder_small(frame, (icon, line.cy), line.dim, line.clip);
                line.draw_name(app, frame, (text, line.right()), label, line.text);
            }
            BranchRow::Branch {
                index,
                depth,
                label,
            } => {
                let row = BranchLine {
                    index: *index,
                    depth: *depth + inner,
                    label,
                    now,
                    checked,
                };
                draw_branch_row(app, frame, &line, i, &row, hits);
            }
            BranchRow::Create(name) => {
                let (icon, text) = line.columns(0);
                icons::plus(frame, (icon, line.cy), 8.0, line.dim, line.clip);
                let label = t!("git-branch-picker-create-row", name = name.as_str());
                let shown = ellipsize(frame, &label, app.fonts.ui, line.right() - text);
                ui_text(frame, app, text, line.row, &shown, line.text, line.clip);
            }
        }
    }
}

/// 在纵坐标 `y` 画一条分隔线，两端对着 `GUTTER`。
fn draw_divider(frame: &mut Frame<'_>, p: &Palette, rect: Rect, y: f32, clip: Rect) {
    let line = Rect::new(rect.x + GUTTER, y, rect.w - 2.0 * GUTTER, 1.0);
    frame.rect_clipped(line, 0.0, p.separator, clip);
}

/// 一个分支行的内容。
struct BranchLine<'a> {
    /// [`GitState::branches`](crate::app::git::GitState::branches) 的下标。
    index: usize,
    depth: usize,
    label: &'a str,
    /// 此刻的 Unix 时间（秒）：写最后一次提交离现在多久。
    now: i64,
    /// 表单起点的对勾状态。其他模式沿用当前分支标记。
    checked: Option<bool>,
}

/// 绘制第 `i` 行的一个分支：当前分支打勾（选择表单起点时是所选的起点），右端淡色写它的上游
/// （没有上游时写「当前」），被别的工作树占着的写那个工作树，其余写最后一次提交的时间，都靠右
/// 对齐。选中的行和鼠标所在的行右端换成「⋯」。
fn draw_branch_row(
    app: &App,
    frame: &mut Frame<'_>,
    line: &Line,
    i: usize,
    row: &BranchLine<'_>,
    hits: &mut Vec<(Rect, PickerPart)>,
) {
    let (check, text) = line.columns(row.depth);
    let branch = app.git.branches.get(row.index);
    let current = branch.is_some_and(|b| b.current);
    let checked = row.checked.unwrap_or(current);
    let starred = branch.is_some_and(|b| app.is_favorite_branch(b));
    let show_star = starred || line.hovered || line.selected || line.default;
    // 非当前分支：星标原地替换分支图标，避免双图标堆砌；当前分支保留对勾，星标置于最左列。
    if checked {
        line.draw_check(frame, check);
        if show_star && row.depth > 0 {
            line.draw_star_at(app, frame, (i, line.columns(0).0, starred), hits);
        }
    } else if show_star {
        line.draw_star_at(app, frame, (i, check, starred), hits);
    } else if let Some(branch) = branch {
        let mark = if branch.remote {
            crate::icons::RefMark::Remote
        } else {
            crate::icons::RefMark::Branch
        };
        icons::ref_icon(frame, mark, (check, line.cy), line.dim, line.clip);
    }
    let mut right = line.right();
    let more = app
        .picker_has_branch_menus()
        .then(|| line.draw_more(app, frame, i, hits))
        .flatten();
    let held = branch
        .filter(|b| !b.remote)
        .and_then(|b| app.git.worktree_holding(local_name(b)))
        .and_then(|i| app.git.worktrees.get(i))
        .map(crate::app::git::worktree::worktree_name);
    // (次要文字, 是否为时间戳)；时间戳被截断成「昨天...:38」无法阅读，放不下时宁可隐藏。
    let meta = match (held, current, branch) {
        (Some(name), ..) => Some((name, false)),
        (_, true, Some(b)) => Some((
            b.upstream
                .clone()
                .unwrap_or_else(|| t!("git-branch-picker-current").to_owned()),
            false,
        )),
        (_, _, Some(b)) if !b.remote => Some((display_local(&b.local, b.time, row.now), true)),
        _ => None,
    };
    // 和上游差的提交数写在右侧文字的左边（落后蓝色、领先绿色，选中行上用行内的字色）：哪个
    // 分支有提交没推送、落后了多少，不用切过去就看得到。
    let counts = branch.map_or_else(Vec::new, |b| {
        track::counts(u32::from(b.ahead), u32::from(b.behind))
    });
    let size = app.fonts.ui_small;
    let track_w = match counts.is_empty() {
        true => 0.0,
        false => NAME_GAP + track::width(frame, size, &counts),
    };
    match (more, meta) {
        (Some(at), _) => right = at + NAME_GAP,
        // 名字优先：右端的文字使用名字和提交数之外的宽度，时间戳放不下时直接隐藏。
        (None, Some((meta, is_time))) => {
            let name = frame.measure(Font::ui(app.fonts.ui), row.label);
            if let Some(room) = meta_room(right - text, name + NAME_GAP + track_w)
                && (!is_time || frame.measure(Font::ui(size), &meta) <= room)
            {
                let shown = ellipsize(frame, &meta, size, room);
                line.draw_meta(app, frame, &mut right, &shown);
            }
        }
        (None, None) => {}
    }
    if !counts.is_empty() {
        right -= track_w;
        track::draw(frame, app, (right, line.row), &counts, line.clip, |side| {
            line.count_ink(app, side)
        });
    }
    let at = (text, right - NAME_GAP);
    line.draw_name(app, frame, at, row.label, line.text);
}

/// 右端次要文字至少需要的宽度（逻辑像素）：约六个字符，截短后首尾各保留两三个字符。
const META_MIN: f32 = 48.0;

/// 返回右端次要文字可用的宽度：`total` 是从名字左边到右端的宽度，`taken` 是名字及其后内容的宽度；
/// 不足 [`META_MIN`] 时为 `None`。
pub(in crate::view) fn meta_room(total: f32, taken: f32) -> Option<f32> {
    let room = total - taken;
    (room >= META_MIN).then_some(room)
}

/// 绘制工作树选择器列表下方的底栏：上沿一条分隔线，里面是新建工作树，图标和字的位置与各行相同。
/// 分支选择器没有底栏：新建的入口在搜索框下面的操作里（见 [`draw_actions`]）。
fn draw_footer(
    app: &App,
    frame: &mut Frame<'_>,
    parts: &PickerParts,
    hits: &mut Vec<(Rect, PickerPart)>,
) {
    if let Some(list) = &app.overlays.picker.log_choices {
        draw_log_select_footer(app, frame, parts.footer, hits, list);
        return;
    }
    let p = &*app.palette;
    let foot = parts.footer;
    if foot.h <= 0.0 {
        return;
    }
    draw_divider(frame, p, foot, foot.y, foot);

    let size = app.fonts.ui_small;
    let entries = [(
        PickerPart::NewWorktree,
        t!("git-branch-picker-new-worktree"),
    )];
    let mut x = foot.x + GUTTER;
    let y = foot.bottom() - GUTTER - BUTTON_SMALL;
    for (part, text) in entries {
        let room = foot.w - 2.0 * GUTTER - (TEXT_LEFT - GUTTER) - 8.0;
        let text = fit(frame, text, size, room, false);
        let w = TEXT_LEFT - GUTTER + frame.measure(Font::ui(size), &text) + 8.0;
        let button = Rect::new(x, y, w, BUTTON_SMALL);
        let hovered = app.pointer.hover == Hover::PickerPart(part);
        draw_button(frame, p, button, foot, hovered, false);
        let color = if hovered { p.text } else { p.text_muted };
        // 图标与文字按同一字号垂直居中。
        let icon = (x + ICON_CENTER - GUTTER, icon_center_y(app, button, size));
        icons::plus(frame, icon, 8.0, color, foot);
        ui_text_small(
            frame,
            app,
            x + TEXT_LEFT - GUTTER,
            button,
            &text,
            color,
            foot,
        );
        hits.push((button, part));
        x += w + BUTTON_GAP;
    }
}

/// 复用 Git 选择器的搜索、列表行与底栏。
fn draw_log_choices(app: &App, frame: &mut Frame<'_>, parts: &PickerParts) {
    let picker = &app.overlays.picker;
    let Some(list) = &picker.log_choices else {
        return;
    };
    if list.loading {
        let (row, clip) = placed_row(app, parts, picker.hits.len());
        ui_text(
            frame,
            app,
            row.x + TEXT_LEFT,
            row,
            t!("git-log-loading"),
            app.palette.text_dim,
            clip,
        );
    } else if picker.hits.is_empty() {
        draw_empty(app, frame, parts.list, t!("git-log-select-empty"));
    }
    for i in drawn_rows(app, parts, picker.hits.len()) {
        let item = &list.items[picker.hits[i]];
        let group = i > 0
            && picker.input.text().is_empty()
            && matches!(
                list.items[picker.hits[i - 1]],
                LogChoice::AllRepositories
                    | LogChoice::Scope(_)
                    | LogChoice::Favorites(_)
                    | LogChoice::Me(_)
            )
            && matches!(item, LogChoice::Value(_) | LogChoice::Repository { .. });
        let p = &app.palette;
        let line = Line::begin(app, frame, parts, i);
        // 两侧都是可勾选的普通行，分隔线放在底色之间，不压缩下一行。
        if group {
            draw_divider(frame, p, line.row, line.row.y - 0.5, parts.list);
        }
        let (check, mut x) = line.columns(0);
        let state = list.checked(item);
        match item {
            LogChoice::CustomPath(_) => {
                icons::plus(frame, (check, line.cy), 8.0, line.dim, line.clip)
            }
            LogChoice::Scope(_) | LogChoice::Favorites(_) => {
                if state.is_some() {
                    line.draw_check(frame, check);
                } else if matches!(item, LogChoice::Favorites(_)) {
                    icons::star(frame, (check, line.cy), true, p.warning, line.clip);
                }
            }
            _ => icons::checkbox(
                frame,
                (check, line.cy),
                state,
                p.accent_fill,
                p.text_dim,
                p.text_on_accent,
                line.clip,
            ),
        }
        let label = item.label(list.pill);
        if let LogChoice::Value(item) = item
            && list.pill == LogPill::Branch
        {
            use crate::icons::RefMark;
            let mark = if item == "HEAD" {
                RefMark::Commit
            } else if item.starts_with("refs/remotes/") {
                RefMark::Remote
            } else if item.starts_with("refs/tags/") {
                RefMark::Tag
            } else {
                RefMark::Branch
            };
            icons::ref_icon(frame, mark, (x + 6.0, line.cy), line.dim, line.clip);
            x += 18.0;
        } else if let LogChoice::Repository { root, .. } = item {
            super::log::repository_dot(app, frame, root, x + 3.0, line.row, line.clip);
            x += 12.0;
        }
        line.draw_name(app, frame, (x, line.right()), label, line.text);
    }
}

/// 多选底栏与搜索框两端对齐，左侧空间足够时显示键盘提示。
fn draw_log_select_footer(
    app: &App,
    frame: &mut Frame<'_>,
    foot: Rect,
    hits: &mut Vec<(Rect, PickerPart)>,
    list: &crate::app::git::log::LogChoices,
) {
    let p = &app.palette;
    draw_divider(frame, p, foot, foot.y, foot);
    let y = foot.bottom() - GUTTER - BUTTON_SMALL;
    let content = foot.inset(GUTTER, 0.0);
    let mut right = content.right();
    for (part, text, role, enabled) in [
        (
            PickerPart::LogApply,
            t!("git-log-select-apply"),
            ButtonRole::Primary,
            list.can_apply(),
        ),
        (
            PickerPart::LogClear,
            t!("git-log-select-clear"),
            ButtonRole::Normal,
            list.can_clear(),
        ),
    ] {
        let width = frame.measure(Font::ui(app.fonts.ui), text).ceil() + 24.0;
        if right - content.x < width && part == PickerPart::LogClear {
            return;
        }
        let width = width.min((right - content.x).max(0.0));
        let button = Rect::new(right - width, y, width, BUTTON_SMALL);
        let hovered = app.pointer.hover == Hover::PickerPart(part);
        draw_action_button(app, frame, button, text, role, enabled, hovered);
        if enabled {
            hits.push((button, part));
        }
        right = button.x - GUTTER;
    }

    let hint = t!("git-log-select-hint");
    let key = Rect::new(content.x, y, keycap_width(app, frame, "Tab"), BUTTON_SMALL);
    let x = key.right() + GUTTER;
    if x + frame.measure(Font::ui(app.fonts.ui_small), hint) + NAME_GAP <= right {
        draw_keycap(app, frame, key, "Tab", foot);
        ui_text_small(frame, app, x, key, hint, p.text_muted, foot);
    }
}
