//! 并排差异的测试：两侧的排版、滚动与点击。

use super::*;

#[test]
fn diff_right_side_edits_the_file_and_takes_hunks_from_the_left() {
    let dir = search_folder("git-diff-edit");
    if !long_repo(&dir) {
        return;
    }
    let file = winc_editor::canonical_path(&dir.join("src/main.rs"));
    let mut app = app_with(&dir, false);
    app.settings_toggle(Setting::GitModule);
    if git_unusable(&app) {
        return;
    }
    app.fetch_changes(&file, Target::Open);
    let tabs = app.editor.documents.len();
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .hunks
            .len(),
        2
    );

    // 文件未打开：「»」直接修改磁盘上的文件，不新开标签。
    paint(&mut app);
    assert!(
        app.hits
            .diff
            .iter()
            .any(|(_, t)| *t == DiffTarget::Revert(0))
    );
    app.press_diff(DiffTarget::Revert(0));
    assert_eq!(app.editor.documents.len(), tabs);
    let disk = std::fs::read_to_string(&file).unwrap();
    assert!(disk.contains("let value_5 = 5;\n"));
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .hunks
            .len(),
        1
    );

    // 在右侧点击放置光标：文件未打开时是只读光标，不为此打开文件。
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let parts = app.diff_parts(view);
    let pane = parts.panes[1];
    let at = (
        pane.text.x + 30.0,
        parts.body.y + app.fonts.line_height * 0.5,
    );
    let read_caret = |app: &App| {
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        (view.editing.is_none())
            .then(|| view.read_caret().map(|c| c.0))
            .flatten()
    };
    click(&mut app, at);
    assert_eq!(app.editor.documents.len(), tabs);
    assert!(app.editor.active().unwrap().diff.is_some());
    assert_eq!(read_caret(&app), Some(RIGHT));

    // 左侧：拖选一段，⌘C 复制；右侧的光标关闭。
    let lh = app.fonts.line_height;
    let left = parts.panes[0].text;
    let from = (left.x + 14.0, parts.body.y + lh * 1.5);
    let to = (left.x + 60.0, parts.body.y + lh * 2.5);
    app.on_mouse_move(from.0, from.1);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(to.0, to.1);
    app.on_mouse_up(MouseButton::Left);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(view.editing.is_none());
    let selected = view.read_selected().unwrap();
    assert!(
        selected.contains('\n') && selected.starts_with("et value_"),
        "{selected:?}"
    );
    assert!(app.run_action(Action::Copy));
    assert!(app.run_action(Action::SelectAll));
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.read_selected().unwrap(), view.old.text.to_string());
    click(&mut app, at);
    assert_eq!(read_caret(&app), Some(RIGHT));

    // 首次键入创建源文档并保持差异标签，撤销交给同一个文档。
    assert!(app.diff_edit_text("X"));
    assert_eq!(app.editor.documents.len(), tabs + 1);
    assert_eq!(app.editor.tab_count(), tabs);
    assert!(app.editor.active().unwrap().diff.is_some());
    let source = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(file.as_path()))
        .unwrap();
    assert!(source.is_dirty());
    assert!(source.text().rope().unwrap().to_string().contains('X'));
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.hunks.len(), 2);
    assert_eq!(view.new.title, "工作区 · 未保存");
    assert!(app.run_action(Action::Undo));
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert_eq!(view.hunks.len(), 1);

    // ⌘F 查找右侧的文件：跳转到的匹配是右侧文档的选区，差异随之滚动到该处；查找条位于
    // 差异的标题栏下方。
    assert!(app.run_action(Action::Find));
    assert!(app.bars.find.open);
    assert!(app.layout.search.y >= app.layout.editor.y + crate::app::diff::DIFF_HEADER);
    app.bars.find.input.set_text("value_55 ");
    app.bars.search.query = "value_55 ".into();
    app.search_changed();
    assert!(app.editor.active().unwrap().diff.is_some());
    let source = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(file.as_path()))
        .unwrap();
    let selected = source.text_range(source.selection.from(), source.selection.to());
    assert_eq!(selected.as_deref(), Some("value_55 "));
    let line = source.text().pos_to_line_col(source.selection.head).0;
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let row = view.row_of_new(line);
    let scroll = app.editor.active().unwrap().scroll_line as usize;
    assert!(row >= scroll && row < scroll + app.visible_lines());
    app.close_search();

    // 光标不在改动上时「回滚光标处的改动」不生效；移到被删除行的位置再回滚，两侧内容一致。
    assert!(app.run_action(Action::GitRevertChange));
    assert_eq!(
        app.editor
            .active()
            .unwrap()
            .diff
            .as_deref()
            .unwrap()
            .hunks
            .len(),
        1
    );
    let source = app
        .editor
        .documents
        .iter_mut()
        .find(|d| d.path.as_deref() == Some(file.as_path()))
        .unwrap();
    let pos = source.text().line_start(50);
    source.selection = winc_core::Selection::point(pos);
    assert!(app.run_action(Action::GitRevertChange));
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    assert!(view.is_identical());
    assert!(app.run_action(Action::SaveWithoutFormatting));
    assert!(
        std::fs::read_to_string(&file)
            .unwrap()
            .contains("let value_50 = 50;\n")
    );
    assert!(!app.file_compare_document(&file).unwrap().is_dirty());
    assert_eq!(app.editor.tab_count(), tabs);

    let _ = std::fs::remove_dir_all(&dir);
}
