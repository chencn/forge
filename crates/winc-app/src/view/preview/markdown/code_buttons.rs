//! 代码块和图右上角的按钮：复制、已复制提示和语言。

use cpui_render::{Color, Font, Frame, Rect};

use crate::icons;
use crate::theme::Palette;

/// 绘制代码块或图右上角的一个按钮：不透明底色遮住下方内容，中间绘制图标 `icon`。
pub(super) fn code_button(
    frame: &mut Frame<'_>,
    p: &Palette,
    button: Rect,
    clip: Rect,
    icon: fn(&mut Frame<'_>, (f32, f32), Color, Rect),
) {
    code_toggle_button(frame, p, button, clip, false, icon);
}

/// 绘制代码块右上角的可切换按钮：`active` 为真时以强调色标出已开启状态。
pub(super) fn code_toggle_button(
    frame: &mut Frame<'_>,
    p: &Palette,
    button: Rect,
    clip: Rect,
    active: bool,
    icon: fn(&mut Frame<'_>, (f32, f32), Color, Rect),
) {
    frame.rect_clipped(button, 6.0, p.editor_bg, clip);
    let tint = if active {
        p.accent.alpha(0.14)
    } else {
        p.text.alpha(0.08)
    };
    frame.rect_clipped(button, 6.0, tint, clip);
    let center = (button.x + button.w / 2.0, button.y + button.h / 2.0);
    let ink = if active { p.accent } else { p.text_muted };
    icon(frame, center, ink, clip);
}

/// 绘制复制按钮 `button` 处的「已复制」提示：绿色底、对勾和文字，右边缘与按钮对齐，向左延伸；
/// 返回提示的范围。文字颜色按底色调到对比度不低于 4.5。
pub(super) fn copied_pill(
    frame: &mut Frame<'_>,
    p: &Palette,
    button: Rect,
    optical: f32,
    clip: Rect,
) -> Rect {
    const SIZE: f32 = 12.0;
    const PAD: f32 = 8.0;
    const CHECK: f32 = 10.0;
    const GAP: f32 = 4.0;
    let text = winc_i18n::t!("preview-markdown-copied");
    let w = PAD * 2.0 + CHECK + GAP + frame.measure(Font::ui(SIZE), text);
    let pill = Rect::new(button.right() - w, button.y, w, button.h);
    let ink = crate::theme::readable(p.text_on_accent, p.git_added, 4.5);
    frame.rect_clipped(pill, 6.0, p.editor_bg, clip);
    frame.rect_clipped(pill, 6.0, p.git_added, clip);
    let center_y = pill.y + pill.h / 2.0;
    icons::check(
        frame,
        (pill.x + PAD + CHECK / 2.0, center_y),
        CHECK,
        ink,
        clip,
    );
    let x = pill.x + PAD + CHECK + GAP;
    let baseline = (center_y + optical).round();
    frame.text(Font::ui(SIZE), (x, baseline), text, ink, clip);
    pill
}

/// 绘制围栏代码块 `code` 的语言按钮：当前语言的名称和朝下的箭头，右边缘在 `right`，与按钮
/// `slot`（代码块右上角的复制按钮）同高、同样式；返回按钮的范围，代码块放不下时返回 `None`。
#[allow(clippy::too_many_arguments)]
pub(super) fn language_button(
    frame: &mut Frame<'_>,
    p: &Palette,
    code: Rect,
    slot: Rect,
    right: f32,
    name: &str,
    optical: f32,
    clip: Rect,
) -> Option<Rect> {
    // 字号 12、左右内边距 8、箭头宽 8、与名称间隔 4（逻辑像素，取自调参）。
    const SIZE: f32 = 12.0;
    const PAD: f32 = 8.0;
    const ARROW: f32 = 8.0;
    const GAP: f32 = 4.0;
    let room = right - (code.x + 6.0) - PAD * 2.0 - ARROW;
    if room < 0.0 {
        return None;
    }
    let name = crate::view::truncate_end(frame, name, SIZE, (room - GAP).max(0.0));
    let name_w = frame.measure(Font::ui(SIZE), &name);
    let gap = if name.is_empty() { 0.0 } else { GAP };
    let w = PAD * 2.0 + name_w + gap + ARROW;
    let chip = Rect::new(right - w, slot.y, w, slot.h);
    frame.rect_clipped(chip, 6.0, p.editor_bg, clip);
    frame.rect_clipped(chip, 6.0, p.text.alpha(0.08), clip);
    let center_y = chip.y + chip.h / 2.0;
    let baseline = (center_y + optical).round();
    frame.text(
        Font::ui(SIZE),
        (chip.x + PAD, baseline),
        &name,
        p.text_muted,
        clip,
    );
    let arrow = (chip.right() - PAD - ARROW / 2.0, center_y);
    icons::chevron(
        frame,
        arrow,
        ARROW,
        icons::Direction::Down,
        p.text_muted,
        clip,
    );
    Some(chip)
}

/// 返回代码块 `code`（屏幕坐标，逻辑像素）右上角的复制按钮。
///
/// 边长 28 逻辑像素，离代码块右边和上边各 6 逻辑像素（取自调参）。
pub(crate) fn copy_button(code: Rect) -> Rect {
    const SIZE: f32 = 28.0;
    Rect::new(code.right() - SIZE - 6.0, code.y + 6.0, SIZE, SIZE)
}
