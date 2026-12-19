//! Markdown 预览的显示选项：正文宽度、钉住标题列表、可编辑预览的原文行号和代码块的行号。

use winc_editor::PreviewMode;

use super::*;

/// 只看 Markdown 预览时，状态栏的只读开关锁定预览里的编辑；换到源代码就解除。
#[test]
fn the_status_lock_freezes_the_markdown_preview() {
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

    let at = lock_button(&mut app).expect("只看预览时也有开关");
    click(&mut app, at);
    assert!(!app.markdown_live());
    let text = app.editor.active().unwrap().text_range(0, usize::MAX);
    app.run(Command::Insert("x".into()));
    assert_eq!(app.editor.active().unwrap().text_range(0, usize::MAX), text);

    click(&mut app, at);
    assert!(app.markdown_live());

    click(&mut app, at);
    app.set_preview_mode(PreviewMode::Source);
    assert!(app.editor.active().unwrap().readonly_reason().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}
