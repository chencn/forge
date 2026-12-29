//! 功能对话框（新建工作树、新建分支）的几何：窗口正中一张卡片，左边一列与标题对齐的名称，右边是
//! 输入框；选项是勾选框，与输入框左对齐；卡片底部右对齐「取消」「创建」两个按钮。
//!
//! 外框沿用设置浮层的尺寸：[`SETTINGS_HEADER`] 高的标题行和关闭按钮，左右、底下留
//! [`SETTINGS_PAD`]；框 [`DIALOG_FIELD_H`] 高（与提交信息框、侧栏搜索框相同），按钮
//! [`SETTINGS_CONTROL_H`] 高（与「提交」按钮相同）。名称列取 [`DIALOG_LABEL_W`]。
//!
//! `git`、`ssh` 的输入请求使用 [`DialogLayout::question`]：说明文字占整行，其下是只读信息和输入框。

use super::*;

/// 说明文字的行高（逻辑像素）。
pub const QUESTION_LINE_H: f32 = 18.0;
/// 「详情」文字两侧的点击余量，文字右端与输入框右端对齐。
pub const DIALOG_LINK_PAD: f32 = 6.0;
/// 询问对话框的宽度（逻辑像素）：等宽小字号的 SHA-256 指纹（50 个字符）可以在一行内完整显示。
const QUESTION_W: f32 = 520.0;
/// 询问对话框的名称列宽度（逻辑像素）：容纳英文名称中最长的 `Fingerprint`。
const QUESTION_LABEL_W: f32 = 76.0;

/// 交互式变基对话框的宽度（逻辑像素）：提交说明在一行内可读。
const REBASE_W: f32 = 640.0;
/// 交互式变基列表一行的高度（逻辑像素）。
pub const REBASE_ROW_H: f32 = 28.0;
/// 交互式变基列表中处理方式一列的宽度（逻辑像素）：容纳最长的文字和下拉箭头。
pub const REBASE_PILL_W: f32 = 84.0;
/// 交互式变基列表最多同时显示的行数（行）：更多的提交滚动查看，对话框高度保持在窗口之内。
const REBASE_ROWS: usize = 10;
/// 交互式变基信息框的高度（逻辑像素）：容纳约四行文字。
const REBASE_MESSAGE_H: f32 = 84.0;
/// 编辑提交说明的信息框高度（逻辑像素）：容纳约十行文字，常见的提交说明无需滚动。
const REWORD_MESSAGE_H: f32 = 212.0;
/// 交互式变基上移、下移按钮的边长（逻辑像素）。
const REBASE_MOVE: f32 = 28.0;

/// 对话框里可以点的部件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogPart {
    /// 右上角的关闭按钮。
    Close,
    /// 「取消」。
    Cancel,
    /// 主按钮（「创建」）。
    Confirm,
    /// 分支名的输入框；询问对话框中是第一个输入框。
    Branch,
    /// 询问对话框的第二个输入框：登录的密码、远程仓库的地址。
    Second,
    /// 连接对话框的第三个输入框：密钥文件。
    Third,
    /// 交互式变基的列表（键盘焦点）。
    RebaseList,
    /// 交互式变基列表的第几行。
    RebaseRow(usize),
    /// 交互式变基列表第几行的处理方式。
    RebaseAction(usize),
    /// 把选中的行上移。
    RebaseUp,
    /// 把选中的行下移。
    RebaseDown,
    /// 展开分支选择器或远程菜单的字段。
    Base,
    /// 输入框右端用于选择目录、密钥文件或远程分支的按钮。
    Change,
    /// 查看表单提交失败的详细原因。
    ErrorDetails,
    /// 「复制被忽略的文件」（勾选框连同名称都能点）。
    Copy,
    /// 「在新窗口中打开」。
    NewWindow,
    /// 新建分支的「创建后签出」。
    Checkout,
    /// 新建分支的「跟踪所选远程分支」。
    Track,
    /// 多仓库推送对话框中的第 `i` 个仓库勾选项。
    PushRepo(usize),
}

/// 新建工作树对话框的整套几何；绘制、悬停和点击都从这里取位置。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DialogLayout {
    /// 卡片。
    pub card: Rect,
    /// 交互式变基的提交列表；其他对话框为空矩形。
    pub list: Rect,
    /// 多仓库推送的列表内容超出 `list` 的高度，即最大的滚动量，其他对话框为 0。
    pub list_overflow: f32,
    /// 询问对话框的说明文字；没有说明时为空矩形。
    pub message: Rect,
    /// 询问对话框的只读信息行。
    pub values: Vec<Rect>,
    /// 询问对话框的第二个输入框；其他对话框为空矩形。
    pub second: Rect,
    /// 连接对话框的第三个输入框；其他对话框为空矩形。
    pub third: Rect,
    /// 连接对话框的密钥文件选择按钮或拉取对话框的远程分支选择按钮。
    pub choose: Option<Rect>,
    /// 提交失败时的错误说明和「详情」链接。
    pub error: Option<(Rect, Rect)>,
    /// 顶部的标题行。
    pub header: Rect,
    /// 关闭按钮。
    pub close: Rect,
    /// 每行左边的名称：分支、基于，有「位置」一行时还有位置。
    pub labels: Vec<Rect>,
    /// 分支名的输入框。
    pub branch: Rect,
    /// 展开分支选择器或远程菜单的字段。
    pub base: Rect,
    /// 「位置」：只读的目录，和它右端选目录的按钮（新建工作树才有）。
    pub location: Option<(Rect, Rect)>,
    /// 勾选项，一项一行。
    pub options: Vec<(DialogPart, Rect)>,
    /// 「取消」。
    pub cancel: Rect,
    /// 主按钮。
    pub confirm: Rect,
}

impl DialogLayout {
    /// 计算对话框的几何：`window` 是窗口矩形，`location` 表示有没有「位置」一行，`options` 是
    /// 下面的勾选项。
    ///
    /// 卡片宽 [`DIALOG_W`]，窗口太窄时缩到窗口以内；高度按内容算，水平居中。竖直方向偏上：
    /// 顶边距窗口上边缘为剩余空间高度的 42%，使视觉重心落在窗口中部。
    pub fn compute(window: Rect, location: bool, options: &[DialogPart]) -> Self {
        Self::form(window, location, options, 0)
    }

    /// 计算推送对话框的几何：远程的菜单、目标分支的输入框，其下 `lines` 行待推送的提交，再往下
    /// 是勾选项。
    ///
    /// 版式与 [`DialogLayout::compute`] 相同，只是菜单在上、输入框在下；提交列表在 `message`，
    /// 它的名称是 `labels` 的最后一项。
    pub fn push(window: Rect, lines: usize, options: &[DialogPart]) -> Self {
        let mut layout = Self::form(window, false, options, lines);
        std::mem::swap(&mut layout.branch, &mut layout.base);
        layout
    }

    /// 计算多仓库「推送提交」对话框的几何：宽 `REBASE_W`，中部是统一的仓库与提交树列表（`list`），
    /// 每个仓库的勾选行以 [`DialogPart::PushRepo`] 记在 `options`、提交预览区域按同下标记在 `values`，
    /// 列表下方为纵向排列的「推送标签 / 强制推送」勾选项，底部右侧为取消和主按钮。
    ///
    /// 列表的高度以卡片不超出窗口为限，其余内容滚动查看：`scroll` 是滚动量，超出范围时收紧。
    pub fn multi_push(window: Rect, commit_lines: &[usize], scroll: f32) -> Self {
        let w = REBASE_W.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        let x = SETTINGS_PAD;
        let header = Rect::new(0.0, 0.0, w, SETTINGS_HEADER);
        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );

        let list_pad = 10.0;
        let list_top = header.bottom() + 4.0;
        let mut y = list_top + list_pad;
        let row_x = x + list_pad;
        let row_w = (inner - list_pad * 2.0).max(0.0);
        let mut options = Vec::with_capacity(commit_lines.len() + 2);
        let mut values = Vec::with_capacity(commit_lines.len());
        for (i, &lines) in commit_lines.iter().enumerate() {
            if i > 0 {
                y += 6.0;
            }
            let row = Rect::new(row_x, y, row_w, DIALOG_FIELD_H);
            options.push((DialogPart::PushRepo(i), row));
            y += row.h;
            if lines > 0 {
                let h = lines as f32 * QUESTION_LINE_H;
                values.push(Rect::new(row_x + 34.0, y, (row_w - 34.0).max(0.0), h));
                y += h + 2.0;
            } else {
                values.push(Rect::default());
            }
        }
        let min_h = DIALOG_FIELD_H + list_pad * 2.0;
        let content = (y + list_pad - list_top).max(min_h);
        // 列表以外的部分：标题行，下方的两个勾选项、按钮和各处间距。
        let fixed =
            list_top + 10.0 + DIALOG_FIELD_H * 2.0 + 14.0 + SETTINGS_CONTROL_H + SETTINGS_PAD;
        let list_h = content.min((window.h - SETTINGS_MARGIN * 2.0 - fixed).max(min_h));
        let list = Rect::new(x, list_top, inner, list_h);
        let list_overflow = content - list_h;
        let scroll = scroll.clamp(0.0, list_overflow);
        let rows = options.iter_mut().map(|(_, row)| row);
        for rect in rows.chain(&mut values) {
            rect.y -= scroll;
        }

        // 下方勾选项与列表内仓库复选框共用同一条左对齐竖线，避免上下视觉错位。
        let mut opt_y = list.bottom() + 10.0;
        for part in [DialogPart::Copy, DialogPart::Track] {
            let row = Rect::new(row_x, opt_y, row_w, DIALOG_FIELD_H);
            options.push((part, row));
            opt_y += row.h;
        }

        let footer_y = opt_y + 14.0;
        let confirm = Rect::new(
            x + inner - DIALOG_BUTTON_W,
            footer_y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let cancel = Rect::new(
            confirm.x - 8.0 - DIALOG_BUTTON_W,
            footer_y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );

        let h = confirm.bottom() + SETTINGS_PAD;
        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);

        DialogLayout {
            card: at(Rect::new(0.0, 0.0, w, h)),
            list: at(list),
            list_overflow,
            values: values
                .into_iter()
                .map(|r| if r.w > 0.0 { at(r) } else { r })
                .collect(),
            header: at(header),
            close: at(close),
            options: options.into_iter().map(|(p, r)| (p, at(r))).collect(),
            cancel: at(cancel),
            confirm: at(confirm),
            ..DialogLayout::default()
        }
    }

    /// [`DialogLayout::compute`] 的实现；`lines` 不为 0 时各行之后多一块 `lines` 行高的只读
    /// 文字（`message`），名称加在 `labels` 末尾。
    fn form(window: Rect, location: bool, options: &[DialogPart], lines: usize) -> Self {
        let w = DIALOG_W.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        // 先按卡片左上角在原点排好，最后整体平移到窗口里。
        let x = SETTINGS_PAD;
        let cx = x + DIALOG_LABEL_W + DIALOG_LABEL_GAP;
        let cw = (inner - DIALOG_LABEL_W - DIALOG_LABEL_GAP).max(0.0);
        let header = Rect::new(0.0, 0.0, w, SETTINGS_HEADER);
        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );

        // 一行：左边名称，右边一个和提交信息框一样高的框，行与行隔 `DIALOG_GAP`。
        let mut y = header.bottom() + 4.0;
        let field = |y: &mut f32| {
            let label = Rect::new(x, *y, DIALOG_LABEL_W, DIALOG_FIELD_H);
            let control = Rect::new(cx, *y, cw, DIALOG_FIELD_H);
            *y += DIALOG_FIELD_H + DIALOG_GAP;
            (label, control)
        };
        let (branch_label, branch) = field(&mut y);
        let (base_label, base) = field(&mut y);
        let mut labels = vec![branch_label, base_label];
        let location = location.then(|| {
            let (label, location) = field(&mut y);
            labels.push(label);
            // 选目录的按钮在框里面的右端，上下各留 2。
            let change = Rect::new(
                location.right() - 2.0 - DIALOG_CHANGE_W,
                location.y + 2.0,
                DIALOG_CHANGE_W,
                location.h - 4.0,
            );
            (location, change)
        });

        let message = if lines > 0 {
            labels.push(Rect::new(x, y, DIALOG_LABEL_W, QUESTION_LINE_H));
            let block = Rect::new(cx, y, cw, lines as f32 * QUESTION_LINE_H);
            y = block.bottom() + DIALOG_GAP;
            Some(block)
        } else {
            None
        };

        // 勾选项排在框那一列，勾选框的左边和框的左边对齐。
        y += 2.0;
        let options: Vec<_> = (options.iter())
            .map(|&part| {
                let row = Rect::new(cx, y, cw, DIALOG_FIELD_H);
                y += row.h;
                (part, row)
            })
            .collect();

        y += 16.0;
        let confirm = Rect::new(
            x + inner - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let cancel = Rect::new(
            confirm.x - 8.0 - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let h = confirm.bottom() + SETTINGS_PAD;

        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);

        DialogLayout {
            card: at(Rect::new(0.0, 0.0, w, h)),
            list: Rect::default(),
            list_overflow: 0.0,
            message: message.map(at).unwrap_or_default(),
            values: Vec::new(),
            second: Rect::default(),
            third: Rect::default(),
            choose: None,
            error: None,
            header: at(header),
            close: at(close),
            labels: labels.into_iter().map(at).collect(),
            branch: at(branch),
            base: at(base),
            location: location.map(|(l, c)| (at(l), at(c))),
            options: options.into_iter().map(|(p, r)| (p, at(r))).collect(),
            cancel: at(cancel),
            confirm: at(confirm),
        }
    }

    /// 计算询问对话框的几何：`lines` 是说明文字的行数，`values` 是只读信息的行数，`inputs` 是输入框
    /// 的个数（最多 3 个），`remember` 表示输入框下面有「记住密码」一项
    /// （[`DialogPart::Checkout`]）。
    ///
    /// 窗口太窄时卡片缩到窗口以内，位置规则与 [`DialogLayout::compute`] 相同。标签在 `labels` 中
    /// 按只读信息、输入框的顺序排列。
    pub fn question(
        window: Rect,
        lines: usize,
        values: usize,
        inputs: usize,
        remember: bool,
    ) -> Self {
        let w = QUESTION_W.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        let x = SETTINGS_PAD;
        // 只读信息的标签有指纹等长名称，普通输入表单与分支对话框共用列宽。
        let label_w = if values > 0 {
            QUESTION_LABEL_W
        } else {
            DIALOG_LABEL_W
        };
        let cx = x + label_w + DIALOG_LABEL_GAP;
        let cw = (inner - label_w - DIALOG_LABEL_GAP).max(0.0);
        let header = Rect::new(0.0, 0.0, w, SETTINGS_HEADER);
        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );
        let mut y = header.bottom() + 4.0;
        let message = Rect::new(x, y, inner, lines as f32 * QUESTION_LINE_H);
        if lines > 0 {
            y = message.bottom() + DIALOG_GAP + 2.0;
        }
        let mut labels = Vec::new();
        let mut row = |y: &mut f32| {
            labels.push(Rect::new(x, *y, label_w, DIALOG_FIELD_H));
            let control = Rect::new(cx, *y, cw, DIALOG_FIELD_H);
            *y += DIALOG_FIELD_H + DIALOG_GAP;
            control
        };
        let rows: Vec<Rect> = (0..values).map(|_| row(&mut y)).collect();
        let fields: Vec<Rect> = (0..inputs).map(|_| row(&mut y)).collect();
        // 勾选框的左边与输入框的左边对齐，与上面一行的间隔同其他表单的勾选项。
        let option = remember.then(|| {
            let option = Rect::new(cx, y + 2.0, cw, DIALOG_FIELD_H);
            y = option.bottom();
            option
        });
        y += 6.0;
        let confirm = Rect::new(
            x + inner - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let cancel = Rect::new(
            confirm.x - 8.0 - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let h = confirm.bottom() + SETTINGS_PAD;
        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
        let field = |i: usize| fields.get(i).map_or(Rect::default(), |&r| at(r));
        DialogLayout {
            card: at(Rect::new(0.0, 0.0, w, h)),
            message: at(message),
            values: rows.iter().map(|&r| at(r)).collect(),
            second: field(1),
            third: field(2),
            header: at(header),
            close: at(close),
            labels: labels.into_iter().map(at).collect(),
            branch: field(0),
            options: (option.into_iter())
                .map(|row| (DialogPart::Checkout, at(row)))
                .collect(),
            cancel: at(cancel),
            confirm: at(confirm),
            ..DialogLayout::default()
        }
    }

    /// 计算交互式变基对话框的几何：`rows` 是提交数，`warning` 表示有已推送的提交。
    ///
    /// `values` 依次是上移、下移按钮，`branch` 是信息框，`message` 是已推送提交的提醒。
    pub fn rebase(window: Rect, rows: usize, warning: bool) -> Self {
        let w = REBASE_W.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        let x = SETTINGS_PAD;
        let header = Rect::new(0.0, 0.0, w, SETTINGS_HEADER);
        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );
        let mut y = header.bottom() + 4.0;
        let message = Rect::new(x, y, inner, if warning { QUESTION_LINE_H } else { 0.0 });
        if warning {
            y = message.bottom() + DIALOG_GAP;
        }
        let list_h = rows.min(REBASE_ROWS) as f32 * REBASE_ROW_H;
        let list = Rect::new(x, y, inner, list_h);
        y = list.bottom() + DIALOG_GAP;
        let field = Rect::new(x, y, inner, REBASE_MESSAGE_H);
        y = field.bottom() + DIALOG_GAP + 6.0;
        let confirm = Rect::new(
            x + inner - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let cancel = Rect::new(
            confirm.x - 8.0 - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let move_y = y + (SETTINGS_CONTROL_H - REBASE_MOVE) / 2.0;
        let up = Rect::new(x, move_y, REBASE_MOVE, REBASE_MOVE);
        let down = Rect::new(up.right() + 4.0, move_y, REBASE_MOVE, REBASE_MOVE);
        let h = confirm.bottom() + SETTINGS_PAD;
        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
        DialogLayout {
            card: at(Rect::new(0.0, 0.0, w, h)),
            list: at(list),
            message: at(message),
            values: vec![at(up), at(down)],
            header: at(header),
            close: at(close),
            branch: at(field),
            cancel: at(cancel),
            confirm: at(confirm),
            ..DialogLayout::default()
        }
    }

    /// 计算编辑提交说明对话框的几何：名称列与询问对话框相同，宽度与交互式变基相同。
    ///
    /// `values` 是提交一行，`branch` 是信息框，`labels` 依次是两行的名称。
    pub fn reword(window: Rect) -> Self {
        let w = REBASE_W.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        let x = SETTINGS_PAD;
        let cx = x + QUESTION_LABEL_W + DIALOG_LABEL_GAP;
        let cw = (inner - QUESTION_LABEL_W - DIALOG_LABEL_GAP).max(0.0);
        let header = Rect::new(0.0, 0.0, w, SETTINGS_HEADER);
        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );
        let mut y = header.bottom() + 4.0;
        let commit = Rect::new(cx, y, cw, DIALOG_FIELD_H);
        let commit_label = Rect::new(x, y, QUESTION_LABEL_W, DIALOG_FIELD_H);
        y = commit.bottom() + DIALOG_GAP;
        let field = Rect::new(cx, y, cw, REWORD_MESSAGE_H);
        let field_label = Rect::new(x, y, QUESTION_LABEL_W, DIALOG_FIELD_H);
        y = field.bottom() + DIALOG_GAP + 6.0;
        let confirm = Rect::new(
            x + inner - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let cancel = Rect::new(
            confirm.x - 8.0 - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let h = confirm.bottom() + SETTINGS_PAD;
        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
        DialogLayout {
            card: at(Rect::new(0.0, 0.0, w, h)),
            values: vec![at(commit)],
            labels: vec![at(commit_label), at(field_label)],
            header: at(header),
            close: at(close),
            branch: at(field),
            cancel: at(cancel),
            confirm: at(confirm),
            ..DialogLayout::default()
        }
    }

    /// 计算克隆仓库对话框的几何：地址、名称和位置三行，版式与询问对话框相同。
    ///
    /// 主按钮克隆中显示「正在克隆…」，按字定宽：`confirm_w` 是这一帧的按钮宽度，不足标准宽度时
    /// 取标准宽度。
    pub fn clone_form(window: Rect, confirm_w: f32) -> Self {
        let mut layout = Self::question(window, 0, 0, 3, false);
        layout.widen_confirm(confirm_w);
        let rect = std::mem::take(&mut layout.third);
        let change = Rect::new(
            rect.right() - 2.0 - DIALOG_CHANGE_W,
            rect.y + 2.0,
            DIALOG_CHANGE_W,
            rect.h - 4.0,
        );
        layout.location = Some((rect, change));
        layout
    }

    /// 计算从 Git 安装插件对话框的几何：上方左对齐标签 + 全宽输入框，紧凑对称。
    pub fn plugin_git_form(window: Rect, confirm_w: f32) -> Self {
        let w = 460.0_f32.min(window.w - SETTINGS_MARGIN * 2.0).max(0.0);
        let inner = (w - SETTINGS_PAD * 2.0).max(0.0);
        let x = SETTINGS_PAD;
        let header = Rect::new(0.0, 0.0, w, SETTINGS_HEADER);
        let close = Rect::new(
            w - 12.0 - BUTTON,
            (SETTINGS_HEADER - BUTTON) / 2.0,
            BUTTON,
            BUTTON,
        );
        let label = Rect::new(x, header.bottom(), inner, 18.0);
        let field = Rect::new(x, label.bottom() + 6.0, inner, DIALOG_FIELD_H);
        let y = field.bottom() + 18.0;
        let confirm = Rect::new(
            x + inner - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let cancel = Rect::new(
            confirm.x - 8.0 - DIALOG_BUTTON_W,
            y,
            DIALOG_BUTTON_W,
            SETTINGS_CONTROL_H,
        );
        let h = confirm.bottom() + SETTINGS_PAD;
        let room = (window.h - h).max(0.0);
        let (dx, dy) = (
            (window.x + (window.w - w) / 2.0).round(),
            (window.y + room * 0.42).round(),
        );
        let at = |r: Rect| Rect::new(r.x + dx, r.y + dy, r.w, r.h);
        let mut layout = DialogLayout {
            card: at(Rect::new(0.0, 0.0, w, h)),
            header: at(header),
            close: at(close),
            labels: vec![at(label)],
            branch: at(field),
            cancel: at(cancel),
            confirm: at(confirm),
            ..DialogLayout::default()
        };
        layout.widen_confirm(confirm_w);
        layout
    }

    /// 计算连接远端主机对话框的几何：主机、端口和密钥文件三行，版式与克隆仓库相同；密钥
    /// 文件一行的右端有选文件的按钮，位置同「位置」一行的目录按钮。
    ///
    /// 主按钮的字随连接的进度变化（「连接」「正在安装服务程序…」等），按字定宽：`confirm_w`
    /// 是这一帧的按钮宽度，不足标准宽度时取标准宽度。
    pub fn connect_form(window: Rect, confirm_w: f32) -> Self {
        let mut layout = Self::question(window, 0, 0, 3, false);
        layout.widen_confirm(confirm_w);
        layout.place_choose(layout.third);
        layout
    }

    /// 将选择按钮放在输入框右端。
    pub fn place_choose(&mut self, rect: Rect) {
        self.choose = Some(Rect::new(
            rect.right() - 2.0 - DIALOG_CHANGE_W,
            rect.y + 2.0,
            DIALOG_CHANGE_W,
            rect.h - 4.0,
        ));
    }

    /// 在表单和操作按钮之间插入错误说明。优先向下展开，保持正在编辑的字段位置不变。
    pub fn show_error(&mut self, window: Rect) {
        let extra = 2.0 * QUESTION_LINE_H;
        let (left, right, y) = if self.card.bottom() + extra <= window.bottom() {
            let y = self.cancel.y - 2.0;
            self.card.h += extra;
            self.cancel.y += extra;
            self.confirm.y += extra;
            (self.branch.x, self.confirm.right(), y)
        } else {
            // 高度不够时，沿用按钮左侧的空间，确保操作按钮仍可见。
            (
                self.card.x + SETTINGS_PAD,
                self.cancel.x - DIALOG_GAP,
                self.cancel.y + (self.cancel.h - DIALOG_FIELD_H) / 2.0,
            )
        };
        let width = 40.0 + 2.0 * DIALOG_LINK_PAD;
        let link = Rect::new(right + DIALOG_LINK_PAD - width, y, width, DIALOG_FIELD_H);
        let message = Rect::new(left, y, (link.x - DIALOG_GAP - left).max(0.0), link.h);
        self.error = Some((message, link));
    }

    /// 主按钮加宽到 `w`（不比原来窄）：右边缘不动，向左伸展，「取消」随之左移。
    fn widen_confirm(&mut self, w: f32) {
        let grow = (w.ceil() - self.confirm.w).max(0.0);
        self.confirm.x -= grow;
        self.confirm.w += grow;
        self.cancel.x -= grow;
    }

    /// 返回输入框右端的选择按钮（[`DialogPart::Change`]），没有时为 `None`。
    pub fn change(&self) -> Option<Rect> {
        self.location.map(|(_, change)| change).or(self.choose)
    }

    /// 返回 `(x, y)` 处可点击的部件；落在部件之外时返回 `None`。
    pub fn part_at(&self, x: f32, y: f32) -> Option<DialogPart> {
        let change = self.change().map(|change| (change, DialogPart::Change));
        let parts = [
            (self.close, DialogPart::Close),
            (self.cancel, DialogPart::Cancel),
            (self.confirm, DialogPart::Confirm),
            (self.branch, DialogPart::Branch),
            (self.second, DialogPart::Second),
            (self.third, DialogPart::Third),
            (self.base, DialogPart::Base),
        ];
        // 选择按钮叠在输入框里面，先匹配这一项。
        (change.into_iter().chain(parts))
            .chain(self.error.map(|(_, link)| (link, DialogPart::ErrorDetails)))
            .chain(self.options.iter().map(|&(part, row)| match part {
                // 滚动到列表以外的仓库行不可点击。
                DialogPart::PushRepo(_) => (row.intersect(self.list), part),
                _ => (row, part),
            }))
            .find(|(rect, _)| rect.contains(x, y))
            .map(|(_, part)| part)
    }
}
