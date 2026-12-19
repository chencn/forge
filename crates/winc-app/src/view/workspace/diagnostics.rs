//! 文件树与提交视图共用的诊断标记绘制：计数圆角徽标与名称下方的红/琥珀色波浪线。

use cpui_render::{Color, Font, Frame, Rect};
use winc_lsp::Severity;

use crate::app::App;
use crate::app::lsp::DiagSummary;
use crate::theme::Palette;
use crate::view::{draw_curly_underline, ui_text_small};

/// 诊断计数徽标的内边距、最小宽度与高度（逻辑像素）。
const DIAG_BADGE_PAD: f32 = 4.0;
const DIAG_BADGE_MIN_W: f32 = 15.0;
const DIAG_BADGE_H: f32 = 14.0;

/// 把文件的诊断摘要转为 `(显示文字, 最高严重级别, 徽标宽度, 文字宽度)`；无 Error / Warning
/// 时为 `None`。
pub(in crate::view) fn diag_badge(
    app: &App,
    frame: &mut Frame<'_>,
    summary: DiagSummary,
) -> Option<(String, Severity, f32, f32)> {
    let severity = summary.severity()?;
    let total = summary.total();
    let text = if total > 99 {
        "99+".to_owned()
    } else {
        total.to_string()
    };
    let tw = frame.measure(Font::ui(app.fonts.ui_small), &text);
    let w = (tw + DIAG_BADGE_PAD * 2.0).max(DIAG_BADGE_MIN_W).ceil();
    Some((text, severity, w, tw))
}

/// 绘制文件行右侧的诊断计数圆角徽标（Error 为红色、Warning 为琥珀色），与 Git 状态区分。
pub(in crate::view) fn draw_diag_badge(
    app: &App,
    frame: &mut Frame<'_>,
    (x, row, w, tw): (f32, Rect, f32, f32),
    (text, severity): (&str, Severity),
    clip: Rect,
) {
    let base = diag_color(&app.palette, severity);
    let pill = Rect::new(
        x,
        (row.y + (row.h - DIAG_BADGE_H) / 2.0).round(),
        w,
        DIAG_BADGE_H,
    );
    frame.rect_clipped(pill, 4.0, base.alpha(base.a * 0.14), clip);
    let tx = x + ((w - tw) / 2.0).max(0.0);
    ui_text_small(frame, app, tx, row, text, base, clip);
}

/// 在文件或目录名称 `x0..x1` 下方绘制诊断波浪线（Error 红色、Warning 琥珀色）。
pub(in crate::view) fn draw_diag_wave(
    p: &Palette,
    frame: &mut Frame<'_>,
    severity: Option<Severity>,
    (x0, x1): (f32, f32),
    row: Rect,
    clip: Rect,
) {
    if let Some(severity) = severity
        && x1 > x0
    {
        draw_curly_underline(
            frame,
            (x0, x1),
            row.bottom() - 3.5,
            diag_color(p, severity),
            clip,
        );
    }
}

/// 诊断严重级别对应的主题颜色（Error 红色、Warning 琥珀色）。
fn diag_color(p: &Palette, severity: Severity) -> Color {
    match severity {
        Severity::Error => p.error,
        _ => p.warning,
    }
}
