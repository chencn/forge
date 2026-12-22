//! 编辑区的说明页：正在读取或打不开的文件、没有打开文件时的欢迎页。

use winc_i18n::t;

use super::*;
use crate::app::StartAction;

/// 绘制编辑区不显示文本时的说明页：正中是描边的文档图标、一句原因和可用的操作按钮。
///
/// 第一个按钮是主要操作，可以没有按钮；编辑区高度不足 200 逻辑像素时不绘制图标。
pub(super) fn draw_placeholder(
    app: &mut App,
    frame: &mut Frame<'_>,
    message: String,
    actions: &[(PlaceholderAction, &str)],
) {
    let area = app.layout.editor;
    draw_page(app, frame, area, (&message, &message), actions, None);
}

/// 在 `area` 里绘制等待中的说明页：图标和一句 `message`，没有按钮。
pub(in crate::view) fn draw_waiting(
    app: &mut App,
    frame: &mut Frame<'_>,
    area: Rect,
    message: &str,
) {
    draw_page(app, frame, area, (message, message), &[], None);
}

/// 绘制正在读取的说明页：文件名 `name`、读了百分之几，下面是读了 `fraction`（0 到 1）的进度条。
pub(super) fn draw_reading(app: &mut App, frame: &mut Frame<'_>, name: &str, fraction: f32) {
    let percent = (fraction * 100.0) as u32;
    let message = t!("editor-reading-progress", name = name, percent = percent);
    // 按 100% 时的宽度居中，百分数变化时文字不左右移动。
    let widest = t!("editor-reading-progress", name = name, percent = 100);
    let area = app.layout.editor;
    draw_page(app, frame, area, (&message, &widest), &[], Some(fraction));
}

/// 说明页在区域 `editor` 里的布局：`anchor` 是决定原因居中位置的文字，`bar` 是进度条读了多少。
fn draw_page(
    app: &mut App,
    frame: &mut Frame<'_>,
    editor: Rect,
    (message, anchor): (&str, &str),
    actions: &[(PlaceholderAction, &str)],
    bar: Option<f32>,
) {
    // 远端主机上的文件不提供交给本机程序的操作，除非它所在的目录挂载在本机
    // （`remote.localFolders`）：此时这些操作作用于本机上的那一份。
    let remote = (app.editor.active())
        .and_then(|doc| doc.path.as_deref())
        .is_some_and(|path| winc_backend::is_remote(path) && app.local_folder(path).is_none());
    let local_only = |action: PlaceholderAction| {
        matches!(
            action,
            PlaceholderAction::OpenWithDefaultApp | PlaceholderAction::Reveal
        )
    };
    let kept: Vec<(PlaceholderAction, &str)> = (actions.iter().copied())
        .filter(|&(action, _)| !(remote && local_only(action)))
        .collect();
    let actions = kept.as_slice();

    // 图标、原因与按钮的尺寸及间距（逻辑像素）。
    const ICON: (f32, f32) = (30.0, 38.0);
    const MESSAGE_H: f32 = 20.0;
    const BUTTON_H: f32 = 28.0;
    const GAP: f32 = 8.0;
    const BAR: (f32, f32) = (200.0, 4.0);

    let p = &*app.palette;
    let icon_h = if editor.h >= 200.0 {
        ICON.1 + 18.0
    } else {
        0.0
    };
    let buttons_h = match (actions.is_empty(), bar) {
        (false, _) => 18.0 + BUTTON_H,
        (true, Some(_)) => 18.0 + BAR.1,
        (true, None) => 0.0,
    };
    let total = icon_h + MESSAGE_H + buttons_h;
    let cx = editor.x + editor.w / 2.0;
    let mut y = (editor.y + (editor.h - total) / 2.0).round();

    if icon_h > 0.0 {
        let x = (cx - ICON.0 / 2.0).round();
        icons::document(frame, (x, y), ICON, p.text_dim, editor);
        y += icon_h;
    }

    let max = editor.w - 48.0;
    let message = ellipsize(frame, message, app.fonts.ui, max);
    let anchor = ellipsize(frame, anchor, app.fonts.ui, max);
    let w = frame.measure(Font::ui(app.fonts.ui), &anchor);
    let row = Rect::new(editor.x, y, editor.w, MESSAGE_H);
    ui_text(
        frame,
        app,
        (cx - w / 2.0).round(),
        row,
        &message,
        p.text_muted,
        editor,
    );
    y = row.bottom() + 18.0;

    if let Some(fraction) = bar {
        let w = BAR.0.min(max);
        let track = Rect::new((cx - w / 2.0).round(), y, w.round(), BAR.1);
        let radius = BAR.1 / 2.0;
        frame.rect_clipped(track, radius, p.accent.alpha(p.accent.a * 0.3), editor);
        let filled = Rect::new(
            track.x,
            y,
            (track.w * fraction.clamp(0.0, 1.0)).round(),
            BAR.1,
        );
        if filled.w > 0.0 {
            frame.rect_clipped(filled, radius, p.accent, editor);
        }
    }

    let widths: Vec<f32> = actions
        .iter()
        .map(|(_, label)| frame.measure(Font::ui(app.fonts.ui_small), label) + 24.0)
        .collect();
    let row_w = widths.iter().sum::<f32>() + GAP * widths.len().saturating_sub(1) as f32;
    let mut x = (cx - row_w / 2.0).round();
    let mut hits = Vec::with_capacity(actions.len());

    for (i, (&(action, label), w)) in actions.iter().zip(widths).enumerate() {
        let rect = Rect::new(x, y, w.round(), BUTTON_H);
        let (background, color) = if i == 0 {
            (p.accent_fill, p.text_on_accent)
        } else {
            (p.selected_inactive, p.text)
        };
        frame.rect_clipped(rect, RADIUS_ROW, background, editor);

        if app.pointer.hover == Hover::Placeholder(action) {
            frame.rect_clipped(rect, RADIUS_ROW, p.hover, editor);
        }

        ui_text_small(frame, app, rect.x + 12.0, rect, label, color, editor);
        hits.push((rect, action));
        x = rect.right() + GAP;
    }

    app.hits.placeholder = hits;
}

/// 绘制打开了目录但没有标签时的欢迎页：几条常用操作，前面是图标，快捷键放在圆角键帽里；
/// 点击一项执行该命令，悬停时铺底色。
pub(super) fn draw_welcome(app: &mut App, frame: &mut Frame<'_>) {
    #[derive(Clone, Copy)]
    enum Icon {
        Open,
        OpenFile,
        New,
        Find,
        Quick,
        Sidebar,
        Settings,
    }

    // 只有 macOS 的选择器能同时选文件和目录，其他平台上打开文件和打开目录是两项。
    let mut items = if cfg!(target_os = "macos") {
        vec![(Icon::Open, t!("editor-welcome-open"), Action::OpenFile)]
    } else {
        vec![
            (
                Icon::OpenFile,
                t!("editor-welcome-open-file"),
                Action::OpenFile,
            ),
            (
                Icon::Open,
                t!("editor-welcome-open-folder"),
                Action::OpenFolder,
            ),
        ]
    };
    items.extend([
        (Icon::New, t!("editor-welcome-new-file"), Action::NewFile),
        (
            Icon::Quick,
            t!("editor-welcome-go-to-file"),
            Action::QuickOpen,
        ),
        (
            Icon::Find,
            t!("editor-welcome-find-in-files"),
            Action::FindInFiles,
        ),
        (
            Icon::Sidebar,
            t!("editor-welcome-toggle-sidebar"),
            Action::ToggleSidebar,
        ),
        (
            Icon::Settings,
            t!("editor-welcome-settings"),
            Action::Settings,
        ),
    ]);
    // 一行的高度与整列的宽度（逻辑像素）。
    const ROW: f32 = 36.0;
    const WIDTH: f32 = 280.0;

    let p = &*app.palette;
    let editor = app.layout.editor;
    let left = (editor.x + (editor.w - WIDTH) / 2.0).round();
    let top = (editor.y + (editor.h - items.len() as f32 * ROW) / 2.0).round();

    let mut hits = Vec::with_capacity(items.len());
    for (i, (icon, action, key)) in items.into_iter().enumerate() {
        let row = Rect::new(left, top + i as f32 * ROW, WIDTH, ROW);
        let (cx, cy) = (row.x + 10.0, icon_center_y(app, row, app.fonts.ui));
        let color = p.text_muted;
        // 悬停底色左右各多出 8，使图标与底色边缘留出间距；上下各收进 4，相邻两行的底色之间
        // 留出空隙。点击范围与底色相同。
        let target = StartAction::Command(key);
        let pill = row.inset(-8.0, 4.0);
        if app.pointer.hover == Hover::Start(target) {
            frame.rect_clipped(pill, RADIUS_ROW, p.hover, editor);
        }
        hits.push((pill, target));

        match icon {
            Icon::Open => icons::folder(frame, (cx - 7.5, cy - 6.0), true, color, editor),
            Icon::OpenFile => icons::files(frame, (cx, cy), 1.0, color, editor),
            Icon::New => icons::new_file(frame, (cx - 6.0, cy - 7.5), color, editor),
            Icon::Find => icons::search(frame, (cx, cy), 1.0, color, editor),
            Icon::Quick => icons::files(frame, (cx, cy), 1.0, color, editor),
            Icon::Sidebar => icons::sidebar(frame, (cx, cy), true, color, editor),
            Icon::Settings => icons::gear(frame, (cx, cy), color, editor),
        }

        ui_text(frame, app, row.x + 32.0, row, action, p.text_muted, editor);
        if let Some(key) = winc_keymap::shortcut(key) {
            draw_keycap(app, frame, row, &key, editor);
        }
    }
    app.hits.start = hits;
}
