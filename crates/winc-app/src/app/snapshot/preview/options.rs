//! Markdown 预览的显示选项：正文宽度、钉住标题列表、可编辑预览的原文行号和代码块的行号。

use winc_editor::PreviewMode;

use super::*;

/// 只看 Markdown 预览时，状态栏的只读按钮同样弹出完整菜单（含「全部只读」），
/// 锁定预览编辑后换到源代码自动解除；开启「全部只读」时锁按钮保持显示。
#[test]
fn the_status_lock_freezes_the_markdown_preview() {
    use crate::app::input::context_menu::{MenuCommand, MenuEntry};

    let dir = sample_folder("preview-lock");
    let mut app = app_with(&dir.join("a.txt"), false);
    app.use_language(winc_syntax::find("markdown").unwrap());
    app.run(Command::Insert("# 标题\n\n正文\n".into()));
    let lock_button = |app: &mut App| {
        paint(app);
        let found = app
            .hits
            .status
            .iter()
            .find(|(_, i)| *i == StatusItem::ReadOnly);
        found.map(|(rect, _)| (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0))
    };
    app.set_preview_mode(PreviewMode::Preview);
    settle(&mut app);
    assert!(app.markdown_live());

    // 点击锁图标弹出完整菜单，包含当前文档/预览只读和全部只读两项。
    let at = lock_button(&mut app).expect("只看预览时也有开关");
    click(&mut app, at);
    let menu = app
        .overlays
        .context_menu
        .as_ref()
        .expect("Markdown 预览下点击只读按钮应弹出菜单");
    assert!(
        menu.entries
            .contains(&MenuEntry::Item(MenuCommand::ReadOnly(true), true))
    );
    assert!(
        menu.entries
            .contains(&MenuEntry::Item(MenuCommand::ReadOnlyAll(true), true))
    );
    app.run_menu_command(MenuCommand::ReadOnly(true));
    assert!(!app.markdown_live());
    let text = app.editor.active().unwrap().text_range(0, usize::MAX);
    app.run(Command::Insert("x".into()));
    assert_eq!(app.editor.active().unwrap().text_range(0, usize::MAX), text);

    // 取消预览锁定恢复编辑。
    click(&mut app, at);
    app.run_menu_command(MenuCommand::ReadOnly(false));
    assert!(app.markdown_live());

    // 开启「全部只读」后，Markdown 预览下锁按钮仍然显示，可继续点开取消。
    click(&mut app, at);
    app.run_menu_command(MenuCommand::ReadOnlyAll(true));
    assert!(!app.markdown_live());
    let at = lock_button(&mut app).expect("全部只读时 Markdown 预览仍应显示锁按钮");
    click(&mut app, at);
    let menu = app.overlays.context_menu.as_ref().expect("应弹出只读菜单");
    assert!(
        menu.entries
            .contains(&MenuEntry::Item(MenuCommand::ReadOnlyAll(false), true))
    );
    app.run_menu_command(MenuCommand::ReadOnlyAll(false));
    assert!(app.markdown_live());

    // 单独锁定预览后切回源代码自动解除。
    click(&mut app, at);
    app.run_menu_command(MenuCommand::ReadOnly(true));
    app.set_preview_mode(PreviewMode::Source);
    assert!(app.editor.active().unwrap().readonly_reason().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
