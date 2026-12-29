//! Vim 模式的界面测试：开关、模式与光标形状、状态栏、各模式下是否接受文字输入、撤销分组，
//! 以及与鼠标、应用命令、标签切换的配合。

use winc_editor::Command;
use winc_vim::{Code, Mode, Named, notation};
use winit::keyboard::{Key, NamedKey};

use super::*;
use crate::app::Focus;
use crate::app::vim::CaretShape;

mod commands;
mod diff;

/// 创建打开了内容为 `text` 的文件、并已开启 Vim 模式的界面；返回界面与样本目录。
fn vim_app(name: &str, text: &str) -> (App, PathBuf) {
    let dir = sample_folder(name);
    let path = dir.join("vim.txt");
    std::fs::write(&path, text).unwrap();
    let mut app = app_with(&path, false);
    // 直接改配置：经设置开关会开始一段动画，之后各帧的像素随时间变化。
    app.config.vim_enabled = Some(true);
    app.vim_apply_config();
    paint(&mut app);
    (app, dir)
}

/// 依次输入按键记法 `keys`；Vim 层不处理的按键按编辑区原有的方式输入文字。
fn keys(app: &mut App, keys: &str) {
    for key in notation::parse(keys) {
        if app.vim_press(key) {
            continue;
        }
        match key.code() {
            Code::Char(c) if key.as_char().is_some() => app.run(Command::Insert(c.to_string())),
            Code::Named(Named::Enter) => app.run(Command::Newline),
            Code::Named(Named::Backspace) => app.run(Command::Backspace { word: false }),
            _ => {}
        }
    }
}

/// 返回当前文档主选区的端点。
fn head(app: &App) -> usize {
    app.editor.active().unwrap().selection.head
}

#[test]
fn a_change_and_its_typed_text_undo_together_and_repeat() {
    let (mut app, dir) = vim_app("vim-undo", "one two three\nfour\n");
    keys(&mut app, "cwab cd<Esc>");
    assert_eq!(text(&app), "ab cd two three\nfour\n");
    assert_eq!((app.vim_mode(), head(&app)), (Some(Mode::Normal), 4));
    // 点重复重放命令与键入的文字。
    keys(&mut app, "ww.");
    assert_eq!(text(&app), "ab cd two ab cd\nfour\n");
    // 每次修改连同键入的文字是一个撤销单元。
    keys(&mut app, "u");
    assert_eq!(text(&app), "ab cd two three\nfour\n");
    keys(&mut app, "u");
    assert_eq!(
        (text(&app).as_str(), head(&app)),
        ("one two three\nfour\n", 0)
    );
    keys(&mut app, "<C-r>");
    assert_eq!(text(&app), "ab cd two three\nfour\n");

    // 新开的行沿用所在行的缩进；带次数时重复输入，整体是一个撤销单元。
    keys(&mut app, "uI    <Esc>");
    keys(&mut app, "2ox<Esc>");
    assert_eq!(text(&app), "    one two three\n    x\n    x\nfour\n");
    keys(&mut app, "jOy<Esc>");
    assert_eq!(text(&app), "    one two three\n    x\n    x\ny\nfour\n");
    keys(&mut app, "uu");
    assert_eq!(text(&app), "    one two three\nfour\n");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn switching_tabs_returns_to_normal_mode_and_ends_the_insert() {
    let (mut app, dir) = vim_app("vim-tabs", "first\n");
    let first = dir.join("vim.txt");
    let second = dir.join("a.txt");
    keys(&mut app, "ix");
    assert_eq!(app.vim_mode(), Some(Mode::Insert));

    app.open_path(&second);
    paint(&mut app);
    assert_eq!(app.vim_mode(), Some(Mode::Normal));
    assert!(!app.takes_text());

    // 原文档的插入已经结束：回去之后的两次修改各是一个撤销单元。
    app.open_path(&first);
    paint(&mut app);
    assert_eq!(text(&app), "xfirst\n");
    keys(&mut app, "$xx");
    assert_eq!(text(&app), "xfir\n");
    keys(&mut app, "u");
    assert_eq!(text(&app), "xfirs\n");
    keys(&mut app, "uu");
    assert_eq!(text(&app), "first\n");

    // 关闭 Vim 模式时同样结束进行中的插入。
    keys(&mut app, "iy");
    app.settings_toggle(Setting::VimMode);
    assert!(app.vim.is_none() && app.takes_text());
    app.run(Command::Insert("z".into()));
    app.run(Command::Undo);
    assert_eq!(text(&app), "yfirst\n");

    let _ = std::fs::remove_dir_all(&dir);
}

/// 插入模式下无论是待查补全（120 ms 防抖未弹出）还是已弹出的补全列表，首次按 `Esc` 都必须同时取消补全并退出插入模式。
#[test]
fn escape_cancels_pending_and_visible_completion_without_staying_in_insert() {
    let dir = sample_folder("vim-escape-completion");
    let file = dir.join("example.ts");
    std::fs::write(&file, "").unwrap();
    std::fs::create_dir_all(dir.join("snippets")).unwrap();
    std::fs::write(
        dir.join("snippets/typescript.json"),
        r#"{ "Log": { "prefix": "clg", "body": "console.log($1);$0" } }"#,
    )
    .unwrap();
    let mut app = app_with(&file, false);
    app.store.config_path = Some(dir.join("config.json"));
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(None);
    app.config.vim_enabled = Some(true);
    app.vim_apply_config();

    // 1. 待查/尚未绘制卡片的补全：`dismiss_editor_completion_on_escape` 取消补全且不吞掉 Esc。
    keys(&mut app, "iclg");
    assert_eq!(app.vim_mode(), Some(Mode::Insert));
    app.show_lsp_completion();
    assert!(!app.dismiss_editor_completion_on_escape());
    assert!(!app.escape_lsp_completion());
    keys(&mut app, "<Esc>");
    assert_eq!(app.vim_mode(), Some(Mode::Normal));

    // 2. 已弹出的补全列表：`suggest_key(Esc)` 关掉列表并立即退回普通模式。
    keys(&mut app, "a");
    assert_eq!(app.vim_mode(), Some(Mode::Insert));
    app.show_lsp_completion();
    paint(&mut app);
    assert!(app.suggest_key(&Key::Named(NamedKey::Escape)));
    assert_eq!(app.vim_mode(), Some(Mode::Normal));

    // 3. 通过 `Ctrl+[` 退出插入模式时同样清理已挂起的补全状态。
    keys(&mut app, "a");
    app.show_lsp_completion();
    keys(&mut app, "<C-[>");
    assert_eq!(app.vim_mode(), Some(Mode::Normal));
    assert!(!app.escape_lsp_completion());

    let _ = delete_for_test(&dir);
}

/// 在命令行的输入条中输入 `line` 并回车。
fn ex(app: &mut App, line: &str) {
    keys(app, ":");
    app.edit_field(|field| field.insert(line));
    app.submit_prompt();
}

#[test]
fn switching_buffers_does_not_undo_a_multiline_substitution_in_the_old_tab() {
    let mut editor = Editor::default();
    editor.open_untitled_with("other", "other\n");
    let old = editor.open_untitled_with("draft", "a\r\nbc\r\n");
    let mut app = App::for_test(editor, Config::default());
    app.focus = Focus::Editor;
    app.config.vim_enabled = Some(true);
    app.vim_apply_config();
    ex(&mut app, r"s/a\nb/X/");
    assert_eq!(text(&app), "Xc\r\n");
    ex(&mut app, "bn | u");
    assert_eq!(text(&app), "other\n");
    assert_eq!(app.editor.documents[old].text().rope().unwrap(), "Xc\r\n");
}

#[test]
fn visual_line_keeps_fold_at_eof_closed() {
    let dir = sample_folder("vim-fold-eof");
    let path = dir.join("fold.py");
    std::fs::write(&path, "# first\ndef main():\n    a = 1\n    return a").unwrap();
    let mut app = app_with(&path, false);
    app.config.vim_enabled = Some(true);
    app.vim_apply_config();
    paint(&mut app);
    assert!(app.editor.active_mut().unwrap().toggle_fold_at(1, 4));
    assert_eq!(app.editor.active().unwrap().folded(), [(1, 3)]);
    keys(&mut app, "Vj");
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.folded(), [(1, 3)]);
    assert_eq!(doc.selection, Selection::new(0, doc.text().end_pos()));
    assert_eq!(app.vim_caret().unwrap().0, doc.text().line_start(1));
    keys(&mut app, "zo");
    assert!(app.editor.active().unwrap().folded().is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}
