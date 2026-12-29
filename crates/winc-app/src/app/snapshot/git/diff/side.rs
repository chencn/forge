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

#[cfg(unix)]
#[test]
fn undoing_a_diff_hunk_in_a_closed_user_config_uses_its_save_policy() {
    use std::os::unix::fs::PermissionsExt;
    use winc_editor::diff_view::{DiffSide, DiffView};

    let dir = sample_folder("git-diff-user-config-privacy");
    let path = dir.join("config.json");
    let from = "{\"editor\":{\"size\":16}}\n";
    let to = "{\"editor\":{\"size\":26}}\n";
    let utf16: Vec<u8> = [0xff, 0xfe]
        .into_iter()
        .chain(to.encode_utf16().flat_map(u16::to_le_bytes))
        .collect();
    let mut app = app_with(&dir, false);
    app.store.config_path = Some(path.clone());
    let language = winc_syntax::detect("config.json");
    for (original, expected, mode) in [
        (to.as_bytes(), from.as_bytes(), 0o600),
        (utf16.as_slice(), utf16.as_slice(), 0o644),
    ] {
        std::fs::write(&path, original).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        app.show_compare(
            "fixture (worktree)",
            DiffView::new(
                DiffSide::new("HEAD", from, None, language),
                DiffSide::new("worktree", to, Some(path.clone()), language),
            ),
        );
        app.press_diff(DiffTarget::Revert(0));
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            mode
        );
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn closed_new_file_diff_keeps_the_file_and_rejects_a_stale_selection() {
    use winc_backend::fs;
    use winc_editor::diff_view::{DiffSide, DiffView, RIGHT, ReadSelection};

    let dir = tempfile::tempdir().unwrap();
    let path = winc_editor::canonical_path(dir.path()).join("new.txt");
    let shown = "right a\nright b\n";
    fs::write(&path, shown).unwrap();
    let language = winc_syntax::detect("new.txt");
    let mut view = DiffView::new(
        DiffSide::new("HEAD", "", None, language).with_missing(true),
        DiffSide::new("worktree", shown, Some(path.clone()), language),
    );
    view.read_selection = Some(ReadSelection {
        side: RIGHT,
        range: (0, 5),
    });
    let mut app = blank_app(false);
    app.show_compare("new.txt", view);
    assert_eq!(app.diff_caret_hunk(), None);
    app.revert_diff_hunk(0);
    assert_eq!(fs::read_to_string(&path).unwrap(), shown);

    let changed = "first\nright a\nright b\n";
    fs::write(&path, changed).unwrap();
    app.diff_edit_text("X");
    let source = app.file_compare_document(&path).unwrap();
    assert_eq!(source.text().rope().unwrap().to_string(), changed);
    assert!(!source.is_dirty());
}

#[test]
fn deferred_revert_requires_the_same_diff_after_loading() {
    use crate::app::diff::DeferredRevert;
    use winc_editor::diff_view::{DiffSide, DiffView};

    let dir = sample_folder("git-diff-deferred-revert");
    let before = "left a\nsame 1\nsame 2\nsame 3\nsame 4\nleft b\n";
    let shown = "right a\nsame 1\nsame 2\nsame 3\nsame 4\nright b\n";
    let reverted = "left a\nsame 1\nsame 2\nsame 3\nsame 4\nright b\n";
    let language = winc_syntax::detect("work.txt");
    for (name, loaded) in [("unchanged.txt", shown), ("changed.txt", reverted)] {
        let file = dir.join(name);
        std::fs::write(&file, loaded).unwrap();
        let mut app = app_with(&dir, false);
        app.open_path(&file);
        let index = app.editor.active.unwrap();
        app.show_compare(
            "fixture (worktree)",
            DiffView::new(
                DiffSide::new("HEAD", before, None, language),
                DiffSide::new("worktree", shown, Some(file.clone()), language),
            ),
        );
        let doc = app.editor.active().unwrap();
        let view = doc.diff.as_deref().unwrap();
        assert_eq!(view.hunks.len(), 2);
        app.diff.revert_after_load = DeferredRevert::new(doc.id, None, view, 0);
        app.diff_source_loaded(index);
        let source = &app.editor.documents[index];
        assert_eq!(source.text().rope().unwrap().to_string(), reverted);
        assert_eq!(source.is_dirty(), loaded == shown);
        assert_eq!(std::fs::read_to_string(file).unwrap(), loaded);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn deferred_diff_input_is_discarded_on_caret_move_or_text_change() {
    use crate::app::diff::DeferredTyping;
    use winc_editor::diff_view::{DiffSide, DiffView, RIGHT, ReadSelection};

    let caret = |at| ReadSelection {
        side: RIGHT,
        range: (at, at),
    };
    let cases = [
        (
            "git-diff-moved-caret",
            "right a\nright b\n",
            "right a\nright b\n",
            caret(0),
            caret("right a\n".len()),
        ),
        (
            "git-diff-changed-before-load",
            "right a\nright b\n",
            "new line\nright a\nright b\n",
            ReadSelection {
                side: RIGHT,
                range: (0, 5),
            },
            ReadSelection {
                side: RIGHT,
                range: (0, 5),
            },
        ),
    ];
    for (name, shown, loaded, saved_sel, live_sel) in cases {
        let dir = sample_folder(name);
        let file = dir.join("work.txt");
        std::fs::write(&file, loaded).unwrap();
        let mut app = app_with(&dir, false);
        app.open_path(&file);
        let index = app.editor.active.unwrap();
        let source = app.editor.active().unwrap().id;
        let language = winc_syntax::detect("work.txt");
        app.show_compare(
            "fixture",
            DiffView::new(
                DiffSide::new("HEAD", "left a\nleft b\n", None, language),
                DiffSide::new("worktree", shown, Some(file.clone()), language),
            ),
        );
        let doc = app.editor.active_mut().unwrap();
        doc.diff.as_mut().unwrap().read_selection = Some(live_sel);
        app.diff.type_after_load = Some(DeferredTyping {
            tab: doc.id,
            source,
            section: None,
            path: file,
            selection: saved_sel,
            shown: ropey::Rope::from_str(shown),
            text: "X".into(),
        });
        app.diff_source_loaded(index);
        let doc = app.editor.document(source).unwrap();
        assert_eq!(doc.text().rope().unwrap().to_string(), loaded);
        assert!(!doc.is_dirty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// 关闭行号时并排差异收起双侧行号列且保留勾选/撤回交互，只读对比不预留提交勾选框列宽。
#[test]
fn side_by_side_diff_reclaims_hidden_line_numbers_and_readonly_columns() {
    use winc_editor::diff_view::{DiffSide, DiffView, LEFT};

    let Some((mut app, root)) = git_app("diff-compact-middle", true) else {
        return;
    };
    let file = winc_editor::canonical_path(&root.join("src/main.rs"));
    app.open_path(&file);
    assert!(app.run_action(Action::GitShowChanges));
    paint(&mut app);

    let code_width =
        |parts: &crate::app::DiffParts| parts.panes[LEFT].text.w + parts.panes[RIGHT].text.w;
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let with_numbers = app.diff_parts(view);
    assert!(with_numbers.line_checks[LEFT].w > 0.0);
    assert!(with_numbers.line_checks[RIGHT].w > 0.0);
    assert!(with_numbers.revert_x < with_numbers.panes[LEFT].gutter.x);
    assert!(with_numbers.include_x > with_numbers.panes[RIGHT].gutter.right());

    app.config.line_numbers = Some(false);
    app.relayout();
    paint(&mut app);
    let view = app.editor.active().unwrap().diff.as_deref().unwrap();
    let without_numbers = app.diff_parts(view);
    assert!(
        code_width(&without_numbers) > code_width(&with_numbers),
        "关闭行号应扩大并排差异代码区宽度"
    );
    assert!(without_numbers.panes[LEFT].gutter.w > 0.0);
    assert!(without_numbers.panes[RIGHT].gutter.w > 0.0);
    // 关闭行号后改动勾选框依然可命中且能正常切换提交勾选状态。
    let include_hit = app
        .hits
        .diff
        .iter()
        .find(|(_, target)| matches!(target, crate::app::DiffTarget::Include(0)))
        .map(|(rect, _)| (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0))
        .expect("关闭行号后仍应保留改动勾选框命中区域");
    let entry = app
        .git
        .status
        .as_ref()
        .unwrap()
        .entries
        .iter()
        .find(|e| e.path.ends_with("src/main.rs"))
        .unwrap()
        .clone();
    let before_state = app.git.commit.file_state(&entry);
    click(&mut app, include_hit);
    assert_ne!(app.git.commit.file_state(&entry), before_state);

    // 只读对比（无 repo_path）不预留逐行勾选列与右侧勾选按钮列。
    app.config.line_numbers = Some(true);
    let language = winc_syntax::detect("main.rs");
    let readonly = DiffView::new(
        DiffSide::new("old", "a\nb\n", None, language),
        DiffSide::new("new", "a\nc\n", None, language),
    );
    let ro_parts = app.diff_parts(&readonly);
    assert_eq!(ro_parts.line_checks[LEFT].w, 0.0);
    assert_eq!(ro_parts.line_checks[RIGHT].w, 0.0);
    assert!(
        code_width(&ro_parts) > code_width(&with_numbers),
        "只读对比不应预留提交勾选框列宽"
    );

    std::fs::remove_dir_all(root).unwrap();
}
