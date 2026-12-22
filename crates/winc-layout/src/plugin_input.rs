//! 插件运行时输入与声明式对话框的几何布局。

use super::*;

/// 插件输入对话框的默认宽度（逻辑像素）。
const PLUGIN_INPUT_W: f32 = 580.0;
/// 字段标题列的宽度（逻辑像素）。
const PLUGIN_INPUT_LABEL_W: f32 = 148.0;
/// 路径输入框右侧浏览按钮的宽度（逻辑像素）。
const PLUGIN_INPUT_BROWSE_W: f32 = 72.0;
/// 路径输入框与浏览按钮的间距（逻辑像素）。
const PLUGIN_INPUT_BROWSE_GAP: f32 = 8.0;
/// 多行输入框每增加一行增加的高度（逻辑像素）。
const PLUGIN_INPUT_LINE_H: f32 = 20.0;
/// 副标题行和字段下方说明或错误行的高度（逻辑像素）。
const PLUGIN_INPUT_SUB_H: f32 = 18.0;
/// 分组卡片的水平内边距（逻辑像素）。
const PLUGIN_GROUP_PAD_X: f32 = 12.0;
/// 分组卡片的纵向内边距（逻辑像素）。
const PLUGIN_GROUP_PAD_Y: f32 = 10.0;
/// 相邻分组之间的纵向间距（逻辑像素）。
const PLUGIN_GROUP_GAP: f32 = 14.0;
/// 勾选框在标题左侧的紧凑单行高度（逻辑像素）。
const CHECK_LEFT_H: f32 = 32.0;
/// 勾选框在标题左侧的水平内边距（逻辑像素）。
const CHECK_LEFT_INSET: f32 = 10.0;
/// 勾选框在标题左侧的相邻行间距（逻辑像素，行间用细线分隔）。
const CHECK_LEFT_GAP: f32 = 0.0;
/// 勾选框在标题左侧的卡片默认宽度（逻辑像素）。
const CHOOSE_DIALOG_W: f32 = 500.0;
/// 勾选框在标题左侧的列表最多一次显示的行数。
const CHECK_LEFT_MAX_VISIBLE: usize = 12;
/// 选择插件列表顶部表头行（全选 + 说明）的高度（逻辑像素）。
const CHOOSE_HEADER_H: f32 = 30.0;
/// 勾选框在标题左侧的行中，标题文字相对行左缘的缩进（逻辑像素）。
const PLUGIN_INPUT_CHECK_TEXT_X: f32 = 20.0;
/// 命令预览行与底部按钮之间的间距（逻辑像素）。
const PLUGIN_INPUT_PREVIEW_GAP: f32 = 10.0;
/// 对话框一次最多显示的输入字段行数，超出时字段区可滚动。
pub const PLUGIN_INPUT_MAX_VISIBLE: usize = 8;

/// 插件输入对话框中可交互的部件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginInputPart {
    /// 右上角关闭按钮。
    Close,
    /// 第 `usize` 个字段的主控件或按钮行按钮。
    Field(usize),
    /// 第 `usize` 个路径字段右侧的浏览按钮。
    Browse(usize),
    /// 底部左下角记住勾选框。
    Remember,
    /// 底部取消按钮，或在对话框模式下表示左侧内置关闭按钮。
    Cancel,
    /// 底部主按钮（运行或保存）。
    Confirm,
    /// 对话框模式底部的自定义按钮，按从左到右排列。
    FooterButton(usize),
    /// 第 `usize` 个字段下方提示所需程序的一行，点击时打开安装页面。
    Link(usize),
}

/// 单个字段在内容区中的几何信息。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginInputRowLayout {
    /// 整行在滚动后的窗口坐标中的边界。
    pub bounds: Rect,
    /// 左侧标题矩形。
    pub label: Rect,
    /// 右侧主控件矩形。
    pub control: Rect,
    /// 路径字段右侧的浏览按钮矩形。
    pub browse: Option<Rect>,
    /// 控件下方的错误文字矩形。
    pub error: Option<Rect>,
    /// 行下方的说明文字矩形。
    pub description: Option<Rect>,
}

/// 计算单行高度所需的只读描述。
#[derive(Debug, Clone, Copy)]
pub struct PluginInputRowSpec {
    /// 是否显示右侧浏览按钮。
    pub browse: bool,
    /// 输入框显示的文字行数，单行控件为 1。
    pub lines: usize,
    /// 是否因条件不成立而隐藏，隐藏的行不占高度。
    pub hidden: bool,
    /// 是否有说明文字。
    pub has_description: bool,
    /// 是否有校验错误文字。
    pub has_error: bool,
    /// 按钮行右侧按钮的期望宽度，普通字段为 `None`。
    pub button_width: Option<f32>,
    /// 勾选框是否在标题左侧：主控件占满整行，标题、错误与说明文字跟在勾选框之后。
    pub check_left: bool,
}

/// 对话框内容区一个分组的起止行范围。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginInputGroupSpec {
    /// 起始行下标（含）。
    pub start: usize,
    /// 结束行下标（不含）。
    pub end: usize,
}

/// 对话框内容区一个分组的几何信息。
#[derive(Debug, Clone, PartialEq)]
pub struct PluginInputGroupLayout {
    /// 分组标题矩形。
    pub heading: Rect,
    /// 分组副标题矩形。
    pub subtitle: Rect,
    /// 包围组内各行的圆角卡片矩形。
    pub card: Rect,
}

/// 运行、保存与选择插件模式中字段以外的可选部分。
#[derive(Debug, Clone, Copy, Default)]
pub struct PluginInputExtras {
    /// 左下角是否有勾选框。
    pub check: bool,
    /// 副标题下方是否有说明行。
    pub description: bool,
    /// 底部按钮上方命令预览的行数，没有预览时为 0。
    pub preview: usize,
    /// 主按钮的宽度，不足 [`DIALOG_BUTTON_W`] 时按它计。
    pub confirm_w: f32,
}

/// 对话框模式底部按钮的布局规格。
#[derive(Debug, Clone)]
pub struct PluginInputFooterSpec {
    /// 内置关闭按钮的期望宽度。
    pub close_width: f32,
    /// 紧跟关闭按钮的可选左侧按钮期望宽度。
    pub left_width: Option<f32>,
    /// 右侧按钮列表的期望宽度，按从左到右排列。
    pub right_widths: Vec<f32>,
}

/// 插件运行时输入与声明式对话框的整套几何。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PluginInputLayout {
    /// 卡片外框。
    pub card: Rect,
    /// 顶部标题矩形。
    pub title: Rect,
    /// 标题下方的插件名副标题矩形。
    pub subtitle: Rect,
    /// 插件名下方的可选对话框说明矩形。
    pub description: Option<Rect>,
    /// 右上角关闭按钮。
    pub close: Rect,
    /// 字段滚动视口。
    pub viewport: Rect,
    /// 字段区内容总高度。
    pub content_height: f32,
    /// 字段区最大可滚动距离。
    pub max_scroll: f32,
    /// 分组标题与分组卡片几何（已应用滚动偏移）。
    pub groups: Vec<PluginInputGroupLayout>,
    /// 每一行字段的几何（已应用滚动偏移）。
    pub rows: Vec<PluginInputRowLayout>,
    /// 底部记住勾选框区域，无记住项时为 `None`。
    pub remember: Option<Rect>,
    /// 底部按钮上方的命令预览行，没有预览时为 `None`。
    pub preview: Option<Rect>,
    /// 底部取消按钮，或在对话框模式下为左侧内置关闭按钮。
    pub cancel: Rect,
    /// 底部主按钮（运行与保存模式使用）。
    pub confirm: Rect,
    /// 对话框模式底部的自定义按钮矩形，按从左到右排列。
    pub footer_buttons: Vec<Rect>,
}

/// 多选字段第 `index` 个选项所在的行：第一项与单行控件垂直居中对齐，其后每项下移一行。
pub fn plugin_input_option(control: Rect, index: usize) -> Rect {
    let top = control.y + (DIALOG_FIELD_H - PLUGIN_INPUT_LINE_H) / 2.0;
    let y = top + index as f32 * PLUGIN_INPUT_LINE_H;
    Rect::new(control.x, y, control.w, PLUGIN_INPUT_LINE_H)
}

/// 返回多选字段中纵坐标 `y` 所在选项的下标，`count` 为选项数，越出首尾的位置取首项或末项。
pub fn plugin_input_option_at(control: Rect, y: f32, count: usize) -> usize {
    let top = control.y + (DIALOG_FIELD_H - PLUGIN_INPUT_LINE_H) / 2.0;
    let index = ((y - top) / PLUGIN_INPUT_LINE_H).floor().max(0.0) as usize;
    index.min(count.saturating_sub(1))
}

type RawRow = (Rect, Rect, Rect, Option<Rect>, Option<Rect>, Option<Rect>);

fn layout_row(spec: PluginInputRowSpec, row_x: f32, row_w: f32, row_top: f32) -> (RawRow, f32) {
    if spec.hidden {
        let empty = Rect::new(row_x, row_top, 0.0, 0.0);
        return ((empty, empty, empty, None, None, None), row_top);
    }
    let label_w = PLUGIN_INPUT_LABEL_W.min((row_w * 0.36).max(80.0));
    let (cx, cw, label) = if spec.check_left {
        let cx = row_x + CHECK_LEFT_INSET + PLUGIN_INPUT_CHECK_TEXT_X;
        let cw = (row_w - CHECK_LEFT_INSET * 2.0 - PLUGIN_INPUT_CHECK_TEXT_X).max(0.0);
        (cx, cw, Rect::new(cx, row_top, cw, CHECK_LEFT_H))
    } else {
        let cx = row_x + label_w + DIALOG_LABEL_GAP;
        let cw = (row_w - label_w - DIALOG_LABEL_GAP).max(0.0);
        (cx, cw, Rect::new(row_x, row_top, label_w, DIALOG_FIELD_H))
    };
    let field_h = DIALOG_FIELD_H + spec.lines.saturating_sub(1) as f32 * PLUGIN_INPUT_LINE_H;
    let (control, browse) = if spec.check_left {
        (
            Rect::new(
                row_x + CHECK_LEFT_INSET,
                row_top,
                (row_w - CHECK_LEFT_INSET * 2.0).max(0.0),
                CHECK_LEFT_H,
            ),
            None,
        )
    } else if let Some(button_w) = spec.button_width {
        (
            Rect::new(cx, row_top, button_w.min(cw), DIALOG_FIELD_H),
            None,
        )
    } else if spec.browse && cw > PLUGIN_INPUT_BROWSE_W + 48.0 {
        let field_w = (cw - PLUGIN_INPUT_BROWSE_W - PLUGIN_INPUT_BROWSE_GAP).max(0.0);
        let field = Rect::new(cx, row_top, field_w, DIALOG_FIELD_H);
        let button = Rect::new(
            field.right() + PLUGIN_INPUT_BROWSE_GAP,
            row_top,
            PLUGIN_INPUT_BROWSE_W,
            DIALOG_FIELD_H,
        );
        (field, Some(button))
    } else {
        (Rect::new(cx, row_top, cw, field_h), None)
    };
    let mut sub_y = control.bottom();
    let error = spec.has_error.then(|| {
        let rect = Rect::new(cx, sub_y + 2.0, cw, PLUGIN_INPUT_SUB_H);
        sub_y = rect.bottom();
        rect
    });
    let description = (spec.has_description && !spec.check_left).then(|| {
        let rect = Rect::new(row_x, sub_y + 2.0, row_w, PLUGIN_INPUT_SUB_H);
        sub_y = rect.bottom();
        rect
    });
    let bounds = Rect::new(row_x, row_top, row_w, sub_y - row_top);
    ((bounds, label, control, browse, error, description), sub_y)
}

fn layout_dialog_footer(
    x: f32,
    inner: f32,
    footer_y: f32,
    spec: &PluginInputFooterSpec,
) -> (Rect, Vec<Rect>) {
    let gap = 8.0;
    let mid_gap = if spec.right_widths.is_empty() {
        0.0
    } else {
        12.0
    };
    let left_gap = if spec.left_width.is_some() { gap } else { 0.0 };
    let right_gaps = gap * spec.right_widths.len().saturating_sub(1) as f32;
    let total_gaps = left_gap + mid_gap + right_gaps;
    let total_buttons =
        spec.close_width + spec.left_width.unwrap_or(0.0) + spec.right_widths.iter().sum::<f32>();
    let scale = if total_buttons > 0.0 && total_buttons + total_gaps > inner {
        ((inner - total_gaps).max(0.0) / total_buttons).min(1.0)
    } else {
        1.0
    };
    let close_w = (spec.close_width * scale).floor();
    let cancel = Rect::new(x, footer_y, close_w, SETTINGS_CONTROL_H);
    let mut buttons =
        Vec::with_capacity(usize::from(spec.left_width.is_some()) + spec.right_widths.len());
    if let Some(left) = spec.left_width {
        let left_w = (left * scale).floor();
        buttons.push(Rect::new(
            cancel.right() + gap,
            footer_y,
            left_w,
            SETTINGS_CONTROL_H,
        ));
    }
    let scaled_right: Vec<f32> = spec
        .right_widths
        .iter()
        .map(|width| (width * scale).floor())
        .collect();
    let right_total = scaled_right.iter().sum::<f32>() + right_gaps;
    let mut rx = (x + inner - right_total).round();
    for width in scaled_right {
        buttons.push(Rect::new(rx, footer_y, width, SETTINGS_CONTROL_H));
        rx += width + gap;
    }
    (cancel, buttons)
}

impl PluginInputLayout {
    /// 根据窗口矩形、字段行规格、字段以外的可选部分和滚动位置计算运行、保存与选择插件模式的
    /// 布局。
    pub fn compute(
        window: Rect,
        specs: &[PluginInputRowSpec],
        extras: PluginInputExtras,
        scroll: f32,
    ) -> Self {
        Self::compute_full(window, specs, &[], extras, None, scroll)
    }

    /// 根据窗口矩形、分组与自定义底部规格计算声明式对话框布局。
    pub fn compute_dialog(
        window: Rect,
        specs: &[PluginInputRowSpec],
        groups: &[PluginInputGroupSpec],
        has_description: bool,
        footer: &PluginInputFooterSpec,
        scroll: f32,
    ) -> Self {
        let extras = PluginInputExtras {
            description: has_description,
            ..PluginInputExtras::default()
        };
        Self::compute_full(window, specs, groups, extras, Some(footer), scroll)
    }

    fn compute_full(
        window: Rect,
        specs: &[PluginInputRowSpec],
        group_specs: &[PluginInputGroupSpec],
        extras: PluginInputExtras,
        dialog_footer: Option<&PluginInputFooterSpec>,
        scroll: f32,
    ) -> Self {
        let is_choose = specs.first().is_some_and(|s| s.check_left);
        let w = (if is_choose {
            CHOOSE_DIALOG_W
        } else {
            PLUGIN_INPUT_W
        })
        .min(window.w - SETTINGS_MARGIN * 2.0)
        .max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        let x = SETTINGS_PAD;

        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );
        let title_w = (close.x - 8.0 - x).max(0.0);
        let title = Rect::new(x, 12.0, title_w, 22.0);
        let subtitle = Rect::new(x, title.bottom() + 2.0, title_w, PLUGIN_INPUT_SUB_H);
        let description = (extras.description)
            .then(|| Rect::new(x, subtitle.bottom() + 2.0, inner, PLUGIN_INPUT_SUB_H));
        let header_h = if let Some(desc) = description {
            desc.bottom() + 6.0
        } else {
            SETTINGS_HEADER + 14.0
        };

        let mut content_y = 0.0f32;
        let mut raw_rows = Vec::with_capacity(specs.len());
        let mut raw_groups = Vec::with_capacity(group_specs.len());
        let mut visible_cap_h = 0.0f32;
        if group_specs.is_empty() {
            for (i, &spec) in specs.iter().enumerate() {
                if i > 0 && !spec.hidden {
                    content_y += if spec.check_left {
                        CHECK_LEFT_GAP
                    } else {
                        DIALOG_GAP
                    };
                }
                let (row, end_y) = layout_row(spec, 0.0, inner, content_y);
                content_y = end_y;
                let max_visible = if spec.check_left {
                    CHECK_LEFT_MAX_VISIBLE
                } else {
                    PLUGIN_INPUT_MAX_VISIBLE
                };
                if i < max_visible {
                    visible_cap_h = content_y;
                }
                raw_rows.push(row);
            }
        } else {
            let leading_end = group_specs[0].start.min(specs.len());
            for (i, &spec) in specs.iter().enumerate().take(leading_end) {
                if i > 0 && !spec.hidden {
                    content_y += DIALOG_GAP;
                }
                let (row, end_y) = layout_row(spec, 0.0, inner, content_y);
                content_y = end_y;
                if i < PLUGIN_INPUT_MAX_VISIBLE {
                    visible_cap_h = content_y;
                }
                raw_rows.push(row);
            }
            let group_row_w = (inner - PLUGIN_GROUP_PAD_X * 2.0).max(0.0);
            for group in group_specs {
                let start = group.start.min(specs.len());
                let end = group.end.min(specs.len());
                if start >= end {
                    continue;
                }
                if specs[start..end].iter().all(|spec| spec.hidden) {
                    for &spec in &specs[start..end] {
                        raw_rows.push(layout_row(spec, PLUGIN_GROUP_PAD_X, 0.0, content_y).0);
                    }
                    let empty = Rect::new(0.0, content_y, 0.0, 0.0);
                    raw_groups.push((empty, empty, empty));
                    continue;
                }
                if content_y > 0.0 {
                    content_y += PLUGIN_GROUP_GAP;
                }
                let heading = Rect::new(0.0, content_y, inner, PLUGIN_INPUT_SUB_H);
                let sub = Rect::new(0.0, heading.bottom() + 1.0, inner, PLUGIN_INPUT_SUB_H);
                content_y = sub.bottom() + 6.0;
                let card_top = content_y;
                content_y += PLUGIN_GROUP_PAD_Y;
                let mut first = true;
                for (i, &spec) in specs.iter().enumerate().take(end).skip(start) {
                    if !first && !spec.hidden {
                        content_y += DIALOG_GAP;
                    }
                    first &= spec.hidden;
                    let (row, end_y) = layout_row(spec, PLUGIN_GROUP_PAD_X, group_row_w, content_y);
                    content_y = end_y;
                    if i < PLUGIN_INPUT_MAX_VISIBLE {
                        visible_cap_h = content_y;
                    }
                    raw_rows.push(row);
                }
                content_y += PLUGIN_GROUP_PAD_Y;
                if end <= PLUGIN_INPUT_MAX_VISIBLE {
                    visible_cap_h = content_y;
                }
                let card = Rect::new(0.0, card_top, inner, content_y - card_top);
                raw_groups.push((heading, sub, card));
            }
        }

        let content_height = content_y;
        let footer_top_gap = 16.0;
        let preview_h = match extras.preview {
            0 => 0.0,
            lines => lines as f32 * PLUGIN_INPUT_SUB_H + PLUGIN_INPUT_PREVIEW_GAP,
        };
        let choose_header_h = if is_choose && extras.check {
            CHOOSE_HEADER_H
        } else {
            0.0
        };
        let footer_h = footer_top_gap + preview_h + SETTINGS_CONTROL_H + SETTINGS_PAD;
        let max_card_h =
            (window.h - SETTINGS_MARGIN * 2.0).max(header_h + choose_header_h + footer_h);
        let max_viewport_h = (max_card_h - header_h - 4.0 - choose_header_h - footer_h).max(0.0);
        let max_visible = if is_choose {
            CHECK_LEFT_MAX_VISIBLE
        } else {
            PLUGIN_INPUT_MAX_VISIBLE
        };
        let viewport_h = if specs.len() > max_visible {
            visible_cap_h.min(max_viewport_h)
        } else {
            content_height.min(max_viewport_h)
        };
        let max_scroll = (content_height - viewport_h).max(0.0);
        let scroll = scroll.clamp(0.0, max_scroll);
        let choose_header_y = header_h + 4.0;
        let viewport_local = Rect::new(x, choose_header_y + choose_header_h, inner, viewport_h);

        let preview = (extras.preview > 0).then(|| {
            let y = viewport_local.bottom() + footer_top_gap;
            Rect::new(x, y, inner, extras.preview as f32 * PLUGIN_INPUT_SUB_H)
        });
        let footer_y = viewport_local.bottom() + footer_top_gap + preview_h;
        let (cancel, confirm, remember, footer_buttons) = if let Some(footer) = dialog_footer {
            let (cancel, buttons) = layout_dialog_footer(x, inner, footer_y, footer);
            (cancel, Rect::default(), None, buttons)
        } else {
            let confirm_w = extras.confirm_w.max(DIALOG_BUTTON_W);
            let confirm = Rect::new(
                x + inner - confirm_w,
                footer_y,
                confirm_w,
                SETTINGS_CONTROL_H,
            );
            let cancel = Rect::new(
                confirm.x - 8.0 - DIALOG_BUTTON_W,
                footer_y,
                DIALOG_BUTTON_W,
                SETTINGS_CONTROL_H,
            );
            let remember = extras.check.then(|| {
                if is_choose {
                    Rect::new(
                        x + CHECK_LEFT_INSET,
                        choose_header_y,
                        (inner - CHECK_LEFT_INSET * 2.0).max(0.0),
                        CHOOSE_HEADER_H,
                    )
                } else {
                    Rect::new(
                        x,
                        footer_y,
                        (cancel.x - 12.0 - x).max(0.0),
                        SETTINGS_CONTROL_H,
                    )
                }
            });
            (cancel, confirm, remember, Vec::new())
        };
        let h = cancel.bottom() + SETTINGS_PAD;

        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
        let viewport = at(viewport_local);
        let row_at = |r: Rect| Rect::new(viewport.x + r.x, viewport.y + r.y - scroll, r.w, r.h);
        let groups = raw_groups
            .into_iter()
            .map(|(heading, subtitle, card)| PluginInputGroupLayout {
                heading: row_at(heading),
                subtitle: row_at(subtitle),
                card: row_at(card),
            })
            .collect();
        let rows = raw_rows
            .into_iter()
            .map(
                |(bounds, label, control, browse, error, description)| PluginInputRowLayout {
                    bounds: row_at(bounds),
                    label: row_at(label),
                    control: row_at(control),
                    browse: browse.map(row_at),
                    error: error.map(row_at),
                    description: description.map(row_at),
                },
            )
            .collect();

        Self {
            card: at(Rect::new(0.0, 0.0, w, h)),
            title: at(title),
            subtitle: at(subtitle),
            description: description.map(at),
            close: at(close),
            viewport,
            content_height,
            max_scroll,
            groups,
            rows,
            remember: remember.map(at),
            preview: preview.map(at),
            cancel: at(cancel),
            confirm: if confirm.w > 0.0 {
                at(confirm)
            } else {
                Rect::default()
            },
            footer_buttons: footer_buttons.into_iter().map(at).collect(),
        }
    }

    /// 返回 `(x, y)` 命中的交互部件。
    pub fn part_at(&self, x: f32, y: f32) -> Option<PluginInputPart> {
        if self.close.contains(x, y) {
            return Some(PluginInputPart::Close);
        }
        if self.cancel.contains(x, y) {
            return Some(PluginInputPart::Cancel);
        }
        if self.confirm.w > 0.0 && self.confirm.contains(x, y) {
            return Some(PluginInputPart::Confirm);
        }
        for (index, rect) in self.footer_buttons.iter().enumerate() {
            if rect.contains(x, y) {
                return Some(PluginInputPart::FooterButton(index));
            }
        }
        if self.remember.is_some_and(|rect| rect.contains(x, y)) {
            return Some(PluginInputPart::Remember);
        }
        if self.viewport.contains(x, y) {
            for (index, row) in self.rows.iter().enumerate() {
                if row.browse.is_some_and(|rect| rect.contains(x, y)) {
                    return Some(PluginInputPart::Browse(index));
                }
                if row.control.contains(x, y) {
                    return Some(PluginInputPart::Field(index));
                }
                if row.error.is_some_and(|rect| rect.contains(x, y)) {
                    return Some(PluginInputPart::Link(index));
                }
            }
        }
        None
    }
}
