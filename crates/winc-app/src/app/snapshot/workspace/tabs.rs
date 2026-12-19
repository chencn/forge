//! 标签栏的测试：按序号与最近使用切换、拖动调整顺序、把未命名文档拖到文件树上另存、多选与关闭、
//! 双击关闭、窗口变窄时留住当前标签，以及图片和 SVG 的预览标签。

use super::*;

#[test]
fn update_quit_skips_terminal_confirmation_for_busy_tab() {
    use crate::app::terminal::TermTab;

    let dir = search_folder("tabs-update-quit");
    let mut app = app_with(&dir, false);
    let mut tab = TermTab::new(
        1,
        winc_pty::protocol::Size {
            cols: 80,
            rows: 24,
            width: 0,
            height: 0,
        },
    );
    tab.process = "spring-boot".into();
    app.terminal.tabs = vec![tab];
    app.terminal.active = 0;
    assert_eq!(app.terminal.tabs[0].busy(), Some("spring-boot"));

    app.request_quit_for_update();
    assert!(app.closing.force_quit);
    assert!(app.closing.quit_requested);
    assert!(app.closing.confirming.is_none());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 返回第 `index` 个标签（从 0 起）内的一点：距标签左边缘 20 逻辑像素，垂直居中。
fn tab_point(app: &App, index: usize) -> (f32, f32) {
    let rect = app.hits.tabs.iter().find(|h| h.index == index).unwrap().tab;
    (rect.x + 20.0, rect.y + rect.h / 2.0)
}

/// 未命名文档的标签拖到文件树中的目录上松开：在该目录中插入填好名字的输入行，确认后文档保存为
/// 该目录中的新文件，仍是原来的标签。
#[test]
fn dropping_an_untitled_tab_on_a_folder_saves_it_there() {
    let dir = search_folder("tabs-save-drop");
    let mut app = app_with(&dir, false);
    app.new_file();
    app.run(winc_editor::Command::Insert("draft".into()));
    let id = app.editor.active().unwrap().id;
    paint(&mut app);
    let (x, y) = tab_point(&app, 0);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    let (x, y) = tree_row_center(&app, 0);
    app.on_mouse_move(x, y);
    app.on_mouse_up(MouseButton::Left);
    let src = dir.join("src");
    let input = app.panels.name_input.as_ref().unwrap();
    assert_eq!((&input.dir, input.field.text()), (&src, "untitled.txt"));

    app.submit_name_input();
    let path = src.join("untitled.txt");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "draft");
    let doc = app.editor.document(id).unwrap();
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    assert!(!doc.is_dirty());
    assert_eq!(app.editor.tab_count(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 开启「关闭标签页时放弃修改」后关闭标签不询问、不写盘，退出仍然询问。
#[test]
fn closing_a_tab_discards_edits_only_when_enabled() {
    let dir = sample_folder("close-discard");
    let file = dir.join("a.txt");
    std::fs::write(&file, "a\n").unwrap();
    let mut app = app_with(&file, false);
    app.config.close_without_saving = Some(true);
    app.config.hot_exit = Some(false);
    app.run(winc_editor::Command::Insert("x".into()));
    app.close_tab(app.editor.active.unwrap());
    assert!(app.closing.prompt.is_none() && app.editor.documents.is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "a\n");

    app.open_path(&file);
    app.run(winc_editor::Command::Insert("x".into()));
    app.request_close(crate::app::lifecycle::closing::CloseRequest::Quit);
    assert!(app.closing.prompt.is_some() && !app.closing.quit_requested);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 多选跨过固定分界时，标签栏内只调整同一组，固定的预览文件不再被下一个预览替换。
#[test]
fn pinned_previews_survive_mixed_tab_drags() {
    use crate::keymap::Action;
    let dir = sample_folder("pin-preview");
    let mut app = app_with(&dir, false);
    app.config.preview_on_click = Some(true);
    app.preview_path(&dir.join("a.txt"));
    let pin = app.editor.active().unwrap().id;
    assert!(app.run_action(Action::TogglePinTab));
    app.preview_path(&dir.join("short.rs"));
    app.open_path(&dir.join("Cargo.toml"));
    app.open_path(&dir.join("Dockerfile"));
    let ids = |app: &App| app.editor.tabs().iter().map(|d| d.id).collect::<Vec<_>>();
    let before = ids(&app);
    assert_eq!(before[0], pin);
    app.activate_tab(0);
    app.select_tab_range(2);
    paint(&mut app);
    let (x, y) = tab_point(&app, 1);
    app.on_mouse_move(x, y);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(app.layout.tabs.right() - 1.0, y);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(ids(&app), [pin, before[3], before[1], before[2]]);
    app.run_action(Action::CloseAllTabs);
    assert_eq!(ids(&app), [pin]);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn each_pane_reuses_its_own_preview_tab() {
    use winc_editor::panes::Axis;
    let dir = sample_folder("preview-per-pane");
    let mut app = app_with(&dir.join("short.rs"), false);
    app.config.preview_on_click = Some(true);
    let left = app.editor.panes.focused;
    app.split_editor(Axis::Row);
    let right = app.editor.panes.focused;
    app.focus_pane(left);
    app.preview_path(&dir.join("a.txt"));
    app.focus_pane(right);
    app.preview_path(&dir.join("Dockerfile"));
    assert_eq!(app.editor.active().unwrap().name(), "Dockerfile");
    assert_eq!(app.preview_index(), app.editor.active);
    app.focus_pane(left);
    assert_eq!(app.editor.active().unwrap().name(), "a.txt");
    assert_eq!(app.preview_index(), app.editor.active);
    app.preview_path(&dir.join("Cargo.toml"));
    let names: Vec<_> = app
        .editor
        .tabs()
        .iter()
        .map(|d| d.name().into_owned())
        .collect();
    assert_eq!(names, ["short.rs", "Cargo.toml"]);
    app.settings_toggle(Setting::PreviewOnClick);
    app.settings_toggle(Setting::PreviewOnClick);
    assert!(app.preview_index().is_none());
    app.focus_pane(right);
    assert_eq!(app.editor.active().unwrap().name(), "Dockerfile");
    assert!(app.preview_index().is_none());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn related_file_results_require_the_original_pane_and_document() {
    use crate::app::workspace::related::RelatedSearch;
    use std::sync::mpsc;
    use winc_editor::panes::Axis;
    let dir = sample_folder("related-file-source");
    let path = dir.join("short.css");
    std::fs::write(&path, "").unwrap();
    let source = dir.join("short.rs");
    let mut app = app_with(&source, false);
    let pane = app.editor.panes.focused;
    let doc = app.editor.active().unwrap().id;
    let pending = |app: &mut App| {
        let (sender, result) = mpsc::channel();
        app.disk.related = Some(RelatedSearch {
            pane,
            doc,
            path: source.clone(),
            result,
        });
        sender
    };
    let sender = pending(&mut app);
    app.poll_related_file();
    app.split_editor(Axis::Row);
    // 右窗格也显示同一文档，来源仍须匹配窗格。
    sender.send(Some(path.clone())).unwrap();
    app.poll_related_file();
    assert_eq!(app.editor.active().unwrap().id, doc);

    app.focus_pane(pane);
    let sender = pending(&mut app);
    app.open_path(&dir.join("Dockerfile"));
    sender.send(Some(path.clone())).unwrap();
    app.poll_related_file();
    assert_eq!(app.editor.active().unwrap().name(), "Dockerfile");

    app.open_path(&source);
    let superseded = pending(&mut app);
    app.go_to_related_file();
    assert_eq!(app.editor.active().unwrap().name(), "short.css");
    assert!(superseded.send(Some(path)).is_err());
    std::fs::remove_dir_all(dir).unwrap();
}
