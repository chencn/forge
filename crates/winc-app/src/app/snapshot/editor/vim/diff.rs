//! 差异视图中只读的一侧：移动、可视选择、复制、查找与标记，修改类命令提示只读，以及差异中
//! 光标的形状。

use winc_editor::diff_view::{DiffSide, DiffView, LEFT, RIGHT, ReadSelection};

use super::*;

/// 返回当前差异。
fn view(app: &mut App) -> &mut DiffView {
    let doc = app.editor.active_mut().unwrap();
    doc.diff.as_deref_mut().unwrap()
}

/// 返回差异中 Vim 模式的光标。
fn caret(app: &App) -> Option<(usize, usize, CaretShape)> {
    let doc = app.editor.active().unwrap();
    app.vim_diff_caret(doc.diff.as_deref().unwrap())
}

/// 像鼠标那样把只读一侧的选区设为第 `side` 侧的 `range`。
fn point(app: &mut App, side: usize, range: (usize, usize)) {
    view(app).read_selection = Some(ReadSelection { side, range });
    paint(app);
}

#[test]
fn the_editable_side_shows_the_modal_caret_and_saves_its_document() {
    let (mut app, dir) = vim_app("vim-diff-edit", "one\ntwo\nthree\n");
    let path = app.editor.active().unwrap().path.clone().unwrap();
    let language = winc_syntax::detect("vim.txt");
    let mut diff = DiffView::new(
        DiffSide::new("old", "one\nthree\n", None, language),
        DiffSide::new(
            "worktree",
            "one\ntwo\nthree\n",
            Some(path.clone()),
            language,
        ),
    );
    diff.editing = Some(RIGHT);
    app.editor
        .show_diff_in(None, "vim.txt (worktree)", diff, None);
    app.focus = Focus::Editor;
    paint(&mut app);
    // 按键作用于可编辑一侧对应的文档，差异随之更新。
    let source = |app: &App| {
        (app.editor.documents.iter())
            .find(|doc| doc.path.as_deref() == Some(path.as_path()))
            .and_then(|doc| doc.text_range(0, doc.text().end_pos()))
    };
    assert_eq!(app.vim_mode(), Some(Mode::Normal));
    keys(&mut app, "ggjdd");
    assert_eq!(source(&app).as_deref(), Some("one\nthree\n"));
    assert!(app.editor.active().unwrap().diff.is_some());
    keys(&mut app, "u");
    assert_eq!(source(&app).as_deref(), Some("one\ntwo\nthree\n"));
    keys(&mut app, "ggj");
    assert_eq!(caret(&app), Some((RIGHT, 4, CaretShape::Block)));
    // 插入模式用竖线光标，重绘之后仍是插入模式。
    keys(&mut app, "cw");
    assert!(app.diff_edit_text("TWO"));
    assert_eq!(caret(&app), None);
    paint(&mut app);
    assert_eq!(app.vim_mode(), Some(Mode::Insert));
    keys(&mut app, "<Esc>");
    assert_eq!(caret(&app), Some((RIGHT, 6, CaretShape::Block)));
    // `:w` 保存的是可编辑一侧对应的文档。
    ex(&mut app, "w");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\nTWO\nthree\n");

    // 离开可编辑的一侧之后不再处理；光标移到只读的左侧：修改被拒绝，提示来自该侧。
    view(&mut app).editing = None;
    assert_eq!(app.vim_mode(), None);
    point(&mut app, LEFT, (0, 0));
    keys(&mut app, "x");
    assert_eq!(app.status.message.as_deref(), Some("差异的此侧为只读"));
    assert_eq!(caret(&app), Some((LEFT, 0, CaretShape::Block)));

    // `:wq` 保存可编辑一侧对应的文档，关闭的是差异的标签。
    view(&mut app).read_selection = None;
    view(&mut app).editing = Some(RIGHT);
    paint(&mut app);
    keys(&mut app, "ggx");
    ex(&mut app, "wq");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "ne\nTWO\nthree\n");
    let open = &app.editor.documents;
    assert_eq!((open.len(), open[0].diff.is_none()), (1, true));
    let _ = std::fs::remove_dir_all(&dir);
}
