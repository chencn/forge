//! 分支相对上游的领先、落后计数：落后（要拉取）写作 `↓N`，用 Git 修改的蓝色；领先（要推送）
//! 写作 `↑M`，用 Git 新增的绿色。日志的分支树、分支选择器、同步按钮、其他仓库和状态栏共用。

use cpui_render::{Color, Font, Frame, Rect};
use winc_i18n::t;

use crate::app::App;
use crate::icons::{self, Direction};
use crate::theme::Palette;
use crate::view::{icon_center_y, ui_text_small};

/// 分支图标的宽度（逻辑像素），位于分支名左侧。
pub(crate) const BRANCH_ICON: f32 = 14.0;

/// 下拉箭头的宽度（逻辑像素），位于分支名右侧。
pub(crate) const BRANCH_ARROW: f32 = 12.0;

/// 当前分支项的文字：分支名（分离头指针时是提交号），和上游有差异时加上落后的 `↓N`、领先的
/// `↑M`，有分支操作在跑时跟着在做什么。
pub(crate) fn current_label(app: &App) -> Option<String> {
    use winc_editor::git::Head;
    let status = app.git.status.as_ref()?;
    let mut label = match status.head.as_ref()? {
        Head::Branch(name) => name.clone(),
        Head::Detached(oid) => format!("({oid})"),
    };
    for count in counts(status.ahead, status.behind) {
        label.push(' ');
        label.push_str(&count.text);
    }
    if let Some(running) = &app.git.branch.running {
        label.push_str(" · ");
        label.push_str(&t!(
            "workspace-status-branch-running",
            task = running.as_str()
        ));
    } else if let Some(operation) = status.operation {
        label.push_str(" · ");
        let operation = operation.label();
        label.push_str(&t!(
            "workspace-status-branch-operation",
            operation = operation
        ));
    }
    Some(label)
}

/// 把 [`current_label`] 写出的文字（其后可以接着 ` · ` 和正在做的事）拆成分支名、提交数和其余
/// 的文字。Git 的分支名里没有空格，名字之后以空格隔开的 `↓N`、`↑M` 就是提交数。
pub(crate) fn parts(text: &str) -> (&str, Vec<Count>, &str) {
    let name = text.split(' ').next().unwrap_or_default();
    let mut rest = &text[name.len()..];
    let mut counts = Vec::new();
    while let Some(word) = rest.strip_prefix(' ') {
        let word = word.split(' ').next().unwrap_or_default();
        let side = match word.chars().next() {
            Some('↓') => Side::Behind,
            Some('↑') => Side::Ahead,
            _ => break,
        };
        counts.push(Count {
            text: word.to_owned(),
            side,
        });
        rest = &rest[1 + word.len()..];
    }
    (name, counts, rest)
}

/// 在 `row` 的 `x` 处绘制分支项：分支图标、分支名、领先落后计数和下拉箭头；`alpha` 为整项的
/// 不透明度。状态栏与顶栏共用这一份绘制，保证两处显示一致。
pub(crate) fn draw_branch(
    frame: &mut Frame<'_>,
    app: &App,
    (x, row): (f32, Rect),
    text: &str,
    clip: Rect,
    alpha: f32,
) {
    if alpha <= 0.0 {
        return;
    }
    let p = &*app.palette;
    let fade = |c: Color| c.alpha(c.a * alpha);
    let cy = icon_center_y(app, row, app.fonts.ui_small);
    let text_w = frame.measure(Font::ui(app.fonts.ui_small), text);
    icons::branch_small(frame, (x + 4.0, cy), fade(p.text_muted), clip);
    icons::chevron(
        frame,
        (x + BRANCH_ICON + text_w + 7.0, cy),
        5.5,
        Direction::Down,
        fade(p.text_dim),
        clip,
    );
    let (name, counts, rest) = parts(text);
    let mut x = ui_text_small(
        frame,
        app,
        x + BRANCH_ICON,
        row,
        name,
        fade(p.text_muted),
        clip,
    );
    if !counts.is_empty() {
        x += frame.measure(Font::ui(app.fonts.ui_small), " ");
    }
    let paint = |side| fade(ink(p, side));
    x = draw(frame, app, (x, row), &counts, clip, paint);
    ui_text_small(frame, app, x, row, rest, fade(p.text_muted), clip);
}

/// 计数的一侧。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Side {
    /// 落后上游：要拉取的提交。
    Behind,
    /// 领先上游：要推送的提交。
    Ahead,
}

/// 计数的一段：`↓N` 或 `↑M`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Count {
    pub text: String,
    pub side: Side,
}

/// 相对上游的计数：没有差异时为空，分叉时先落后后领先（`↓2 ↑3`）。
pub(crate) fn counts(ahead: u32, behind: u32) -> Vec<Count> {
    let behind = (behind > 0).then(|| Count {
        text: format!("↓{behind}"),
        side: Side::Behind,
    });
    let ahead = (ahead > 0).then(|| Count {
        text: format!("↑{ahead}"),
        side: Side::Ahead,
    });
    behind.into_iter().chain(ahead).collect()
}

/// 一侧计数的颜色。
pub(crate) fn ink(p: &Palette, side: Side) -> Color {
    match side {
        Side::Behind => p.git_modified,
        Side::Ahead => p.git_added,
    }
}

/// 各段连同段间空格的宽度（逻辑像素），按小号界面字号量；没有计数时为 0。
pub(crate) fn width(frame: &mut Frame<'_>, size: f32, counts: &[Count]) -> f32 {
    let font = Font::ui(size);
    let gaps = counts.len().saturating_sub(1) as f32 * frame.measure(font, " ");
    counts
        .iter()
        .map(|c| frame.measure(font, &c.text))
        .sum::<f32>()
        + gaps
}

/// 从 `x` 起在 `row` 中绘制计数，段间一个空格，每段的颜色取 `paint(侧)`；返回末尾的 x。
///
/// 一般传 [`ink`]；选中行的底色是强调色时改用行内的字色，计数仍看得清。
pub(crate) fn draw(
    frame: &mut Frame<'_>,
    app: &App,
    (mut x, row): (f32, Rect),
    counts: &[Count],
    clip: Rect,
    paint: impl Fn(Side) -> Color,
) -> f32 {
    let space = frame.measure(Font::ui(app.fonts.ui_small), " ");
    for (i, count) in counts.iter().enumerate() {
        if i > 0 {
            x += space;
        }
        x = ui_text_small(frame, app, x, row, &count.text, paint(count.side), clip);
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_list_behind_before_ahead_and_skip_zeros() {
        let texts = |ahead, behind| -> Vec<(String, Side)> {
            counts(ahead, behind)
                .into_iter()
                .map(|c| (c.text, c.side))
                .collect()
        };
        assert!(texts(0, 0).is_empty());
        assert_eq!(texts(3, 0), [("↑3".to_owned(), Side::Ahead)]);
        assert_eq!(
            texts(1, 4),
            [
                ("↓4".to_owned(), Side::Behind),
                ("↑1".to_owned(), Side::Ahead)
            ]
        );
    }
}
