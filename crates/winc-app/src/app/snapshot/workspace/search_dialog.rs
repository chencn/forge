//! 在文件中查找的对话框和底部面板「搜索」标签的测试：搜索、选择、打开、移动和改变大小、
//! 按设置打开、放进底部面板、文件掩码和范围、预览的缓存、结果列表的滚动条。

use winc_keymap::Action;

use super::*;

/// 换了查询而新的结果还没到时，列表留着上一次的结果（淡色），新的结果到了再换上并回到第一条。
#[test]
fn old_results_stay_until_new_ones_arrive() {
    let dir = search_folder("search-dialog-stale");
    let mut app = app_with(&dir, false);
    paint(&mut app);
    app.open_search_dialog();
    app.search_dialog.query.set_text("config");
    app.search_dialog_changed(true);
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    let before = app.search_dialog.hits.len();
    assert!(before > 1);
    app.search_dialog_select(1);

    app.search_dialog.query.set_text("load_config");
    app.search_dialog_changed(true);
    assert!(app.search_dialog.stale);
    assert_eq!(app.search_dialog.hits.len(), before);
    // 这时回车不打开上一次的结果。
    let opened = app.editor.documents.len();
    app.search_dialog_accept();
    assert!(app.search_dialog.open);
    assert_eq!(app.editor.documents.len(), opened);

    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    assert!(!app.search_dialog.stale);
    assert!(app.search_dialog.hits.len() < before);
    assert_eq!(app.search_dialog.selected, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 焦点在对话框中时，「在文件中全部替换」不作用于侧栏中另一次搜索的结果。
#[test]
fn replace_all_in_files_ignores_the_search_dialog() {
    let mut app = blank_app(false);
    app.set_focus(Focus::GlobalReplace);
    assert!(app.action_available(Action::ReplaceAllInFiles));
    for focus in [Focus::SearchDialog, Focus::SearchMask, Focus::SearchExclude] {
        app.set_focus(focus);
        assert!(!app.run_action(Action::ReplaceAllInFiles));
    }
}

/// 当前文件查找（含无工作区的未命名文档）可直接停靠到底部「搜索」面板，并支持复制全部匹配行
/// 与在编辑器中打开结果。
#[test]
fn dock_find_in_current_file_works_on_untitled_and_exports_or_copies() {
    let mut app = blank_app(false);
    paint(&mut app);
    app.editor.open_untitled_with(
        "app.log",
        "INFO boot\nERROR first ERROR repeat\nWARN skip\nERROR second\n",
    );
    app.open_search(false);
    app.bars.search.query = "ERROR".to_owned();
    app.search_changed();

    app.dock_find_in_current_file();
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());

    assert!(!app.bars.find.open);
    assert!(app.docked_search_shown());
    assert_eq!(
        app.search_dialog.scope,
        crate::app::workspace::search_dialog::SearchScope::File
    );
    assert_eq!(app.search_dialog.hits.len(), 3);
    assert_eq!(
        app.collect_engine_lines(&app.search_dialog.engine),
        "ERROR first ERROR repeat\nERROR second"
    );

    let before_tabs = app.editor.documents.len();
    app.open_docked_results_in_editor();
    assert_eq!(app.editor.documents.len(), before_tabs + 1);
    let exported = app
        .editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string();
    assert!(exported.contains("2: ERROR first ERROR repeat"));
    assert!(exported.contains("4: ERROR second"));
    assert!(!exported.contains("WARN skip"));
}

/// 指定目录查找只返回该目录下的匹配，停靠到底部面板后可导出到编辑器。
#[test]
fn open_search_dialog_in_dir_scopes_results_and_docks_to_panel() {
    let dir = search_folder("search-dialog-dir-dock");
    let sub_a = dir.join("sub_a");
    let sub_b = dir.join("sub_b");
    std::fs::create_dir_all(&sub_a).unwrap();
    std::fs::create_dir_all(&sub_b).unwrap();
    std::fs::write(sub_a.join("a.txt"), "needle in alpha\nother\n").unwrap();
    std::fs::write(sub_b.join("b.txt"), "needle in beta\n").unwrap();

    let mut app = app_with(&dir, false);
    paint(&mut app);
    app.open_search_dialog_in_dir(sub_a.clone());
    app.search_dialog.query.set_text("needle");
    app.search_dialog_changed(true);
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());

    app.dock_search_results();
    assert!(app.docked_search_shown());
    assert_eq!(app.search_dialog.hits.len(), 1);
    assert_eq!(
        app.collect_engine_lines(&app.search_dialog.engine),
        "needle in alpha"
    );

    app.open_docked_results_in_editor();
    let exported = app
        .editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string();
    assert!(exported.contains("needle in alpha"));
    assert!(!exported.contains("needle in beta"));

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 搜索浮窗预览区存在超宽行时，点击并拖动底部水平滚动条可横向滚动预览。
#[test]
fn search_dialog_preview_horizontal_scrollbar_drags_to_scroll() {
    let dir = search_folder("search-dialog-preview-hbar");
    let long_line = format!("needle {}", "x".repeat(260));
    std::fs::write(dir.join("wide.txt"), format!("{long_line}\n")).unwrap();

    let mut app = app_with(&dir, false);
    paint(&mut app);
    app.open_search_dialog();
    app.search_dialog.query.set_text("needle");
    app.search_dialog_changed(true);
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    paint(&mut app);

    let preview = app
        .hits
        .search_preview
        .expect("preview hit area should be recorded");
    assert!(preview.max > 0.0, "long line should overflow horizontally");
    let track = preview.area;
    let bar_y = track.bottom() - 3.0;
    let start_x = track.x + 12.0;
    let end_x = track.right() - 12.0;

    app.on_mouse_move(start_x, bar_y);
    app.on_mouse_down(MouseButton::Left);
    assert!(matches!(
        app.pointer.drag,
        Drag::Scrollbar {
            bar: winc_layout::Scrollbar::SearchPreview,
            ..
        }
    ));
    app.on_mouse_move(end_x, bar_y);
    app.on_mouse_up(MouseButton::Left);

    let scrolled = app
        .search_dialog
        .preview
        .x
        .expect("dragging preview scrollbar should update the preview scroll");
    assert!(
        scrolled > preview.max * 0.5,
        "expected the preview scroll near right end, got {scrolled} (max={})",
        preview.max
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 浮动查找对话框中直接提供「复制全部匹配行」和「在编辑器中打开结果」按钮，无需先停靠到底部。
#[test]
fn floating_search_dialog_exposes_copy_all_and_open_in_editor_buttons() {
    use crate::app::workspace::search_dialog::DialogPart;

    let dir = search_folder("search-dialog-export");
    let mut app = app_with(&dir, false);
    paint(&mut app);
    app.open_search_dialog();
    app.search_dialog.query.set_text("config");
    app.search_dialog_changed(true);
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    paint(&mut app);

    let parts = app.search_dialog_parts();
    assert_eq!(
        app.search_dialog_part_at(
            parts.copy_all.x + parts.copy_all.w / 2.0,
            parts.copy_all.y + parts.copy_all.h / 2.0,
        ),
        Some(DialogPart::CopyAll)
    );
    assert_eq!(
        app.search_dialog_part_at(
            parts.open_in_editor.x + parts.open_in_editor.w / 2.0,
            parts.open_in_editor.y + parts.open_in_editor.h / 2.0,
        ),
        Some(DialogPart::OpenInEditor)
    );

    // 点击「在编辑器中打开结果」：关闭对话框并打开整理好的搜索结果标签页。
    app.press_search_dialog(
        DialogPart::OpenInEditor,
        parts.open_in_editor.x + 1.0,
        parts.open_in_editor.y + 1.0,
    );
    assert!(!app.search_dialog.open);
    let active = app.editor.active().expect("results tab should be active");
    assert!(active.path.is_none());
    let text = active.text_range(0, usize::MAX).unwrap();
    assert!(text.contains("config"));

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn search_scope_segments_fit_measured_labels_without_overlap() {
    let mut app = App::for_test(
        winc_editor::Editor::default(),
        winc_config::Config::default(),
    );
    // 模拟较宽的界面字体（如 Linux 英文界面），确保每段宽度按实测文案留出左右边距且不重叠。
    app.layout.window = Rect::new(0.0, 0.0, 1280.0, 820.0);
    app.fonts.ui_small = 15.0;
    let parts = app.search_dialog_parts();
    let font = cpui_render::Font::ui(app.fonts.ui_small);
    let labels = crate::app::workspace::search_dialog::search_scope_labels();
    for (rect, label) in parts.scopes.iter().zip(labels) {
        let text_w = app.fonts().measure(font, label);
        assert!(rect.w >= text_w + 16.0);
        assert!(rect.x >= parts.track.x && rect.right() <= parts.track.right());
    }
    assert!(parts.scopes[0].right() <= parts.scopes[1].x);
    assert!(parts.scopes[1].right() <= parts.scopes[2].x);

    // 窗口缩得很窄时分段控件按比例收缩，不越出卡片左边界，各段依然互不重叠。
    app.layout.window = Rect::new(0.0, 0.0, 360.0, 500.0);
    let narrow = app.search_dialog_parts();
    assert!(narrow.track.x >= narrow.card.x + crate::app::workspace::search_dialog::SIDE);
    assert!(narrow.scopes[0].right() <= narrow.scopes[1].x);
    assert!(narrow.scopes[1].right() <= narrow.scopes[2].x);
    assert!(narrow.scopes[2].right() <= narrow.scopes[3].x);
    assert!(narrow.scopes[3].right() <= narrow.track.right());
}

/// 「打开的文件」范围下重开对话框：打开的文档未变动时保留原选中项，文档增删或修改后自动重搜。
#[test]
fn open_files_scope_refreshes_on_reopen_only_when_documents_change() {
    use crate::app::workspace::search_dialog::SearchScope;

    let dir = search_folder("search-dialog-open-refresh");
    let a = dir.join("a.txt");
    let b = dir.join("b.txt");
    std::fs::write(&a, "needle one\nneedle two\n\n").unwrap();
    std::fs::write(&b, "needle three\n").unwrap();

    let mut app = app_with(&dir, false);
    app.open_path(&a);
    paint(&mut app);

    app.open_search_dialog();
    app.search_dialog.scope = SearchScope::Open;
    app.search_dialog.query.set_text("needle");
    app.search_dialog_changed(true);
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    assert_eq!(app.search_dialog.hits.len(), 2);
    app.search_dialog_select(1);
    app.close_search_dialog();

    // 光标停在空白处（不产生新查询词）、打开的文档未变动时重开，保留先前选中的第 2 条。
    let end = app.editor.active().unwrap().text().end_pos();
    app.editor.active_mut().unwrap().selection = winc_core::Selection::point(end);
    app.open_search_dialog();
    assert_eq!(app.search_dialog.selected, 1);
    assert_eq!(app.search_dialog.hits.len(), 2);
    app.close_search_dialog();

    // 新打开另一个文件并添加未命名草稿后重开，结果随之更新。
    app.open_path(&b);
    app.new_file();
    app.run(Command::Insert("needle four\n".into()));
    let end = app.editor.active().unwrap().text().end_pos();
    app.editor.active_mut().unwrap().selection = winc_core::Selection::point(end);
    app.open_search_dialog();
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    assert_eq!(app.search_dialog.hits.len(), 4);

    std::fs::remove_dir_all(&dir).unwrap();
}

/// 侧栏的目录和「仅搜索打开的文件」开关决定对话框的搜索范围，即使查询文字未变。
#[test]
fn search_dialog_tracks_the_sidebar_directory_and_open_files_scope() {
    let dir = search_folder("panel-open-files");
    std::fs::create_dir(dir.join("other")).unwrap();
    for name in ["src/open.txt", "src/closed.txt", "other/open.txt"] {
        std::fs::write(dir.join(name), format!("needle {name}")).unwrap();
    }
    let mut app = app_with(&dir, false);
    app.open_path(&dir.join("src/open.txt"));
    app.open_path(&dir.join("other/open.txt"));
    app.panels.global.query.set_text("needle");

    let mut search = |folder: &str, open_only| {
        app.panels.global.include.set_text(folder);
        app.panels.global.open_only = open_only;
        app.open_search_dialog_from_panel();
        app.search_dialog.engine.wait();
        app.poll_search_dialog(Instant::now());
        let lines = app.collect_engine_lines(&app.search_dialog.engine);
        app.close_search_dialog();
        lines
    };
    assert_eq!(search("./src", false).lines().count(), 2);
    assert_eq!(search("./other", false), "needle other/open.txt");
    assert_eq!(search("./src", true), "needle src/open.txt");
    assert_eq!(search("./src", false).lines().count(), 2);

    std::fs::remove_dir_all(dir).unwrap();
}

/// 拆分编辑器后打开全局搜索对话框且鼠标位于后台窗格上时，绘制帧不应重入借用字体系统导致崩溃。
#[test]
fn split_pane_search_dialog_draw_does_not_reborrow_font_system() {
    let dir = search_folder("split-search-draw");
    let a = dir.join("a.txt");
    std::fs::write(&a, "needle alpha\n").unwrap();

    let mut app = app_with(&dir, false);
    app.open_path(&a);
    app.run_action(winc_keymap::Action::SplitRight);
    paint(&mut app);

    let bg_id = app
        .background_panes()
        .into_iter()
        .next()
        .expect("split should produce a background pane");
    let bg = app
        .panes
        .rects
        .iter()
        .find(|pane| pane.id == bg_id)
        .expect("background pane should be laid out")
        .editor;
    app.pointer.mouse = (bg.x + bg.w / 2.0, bg.y + bg.h / 2.0);
    app.open_search_dialog();
    app.search_dialog.query.set_text("needle");
    app.search_dialog_changed(true);
    app.search_dialog.engine.wait();
    app.poll_search_dialog(Instant::now());
    paint(&mut app);

    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn clicking_outside_floating_search_dialog_closes_it_but_keeps_docked_panel() {
    let dir = search_folder("search-dialog-outside-click");
    let a = dir.join("a.txt");
    std::fs::write(&a, "needle alpha\n").unwrap();

    let mut app = app_with(&dir, false);
    app.open_path(&a);
    paint(&mut app);

    app.open_search_dialog();
    paint(&mut app);
    assert!(app.search_dialog.open);

    // 点击浮窗内部保持打开。
    let card = app.search_dialog_parts().card;
    app.pointer.mouse = (card.x + 24.0, card.y + 44.0);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.search_dialog.open);

    // 点击浮窗外部区域关闭浮窗并将焦点交还编辑区。取编辑区内、卡片右侧的点：
    // Forge 侧栏较宽，卡片左侧的点落在文件树上，点击后焦点本就应归文件树。
    let outside = (card.right() + 20.0, app.layout.editor.y + 20.0);
    assert!(!card.contains(outside.0, outside.1));
    assert!(app.layout.editor.contains(outside.0, outside.1));
    app.pointer.mouse = outside;
    app.on_mouse_down(MouseButton::Left);
    assert!(!app.search_dialog.open);
    assert_eq!(app.focus, Focus::Editor);

    // 停靠在底部面板后点击外部不会关闭停靠的搜索面板。
    app.open_search_dialog();
    app.dock_search_results();
    paint(&mut app);
    assert!(app.docked_search_shown());
    app.pointer.mouse = (app.layout.editor.x + 20.0, app.layout.editor.y + 20.0);
    app.on_mouse_down(MouseButton::Left);
    assert!(app.docked_search_shown());

    std::fs::remove_dir_all(dir).unwrap();
}
