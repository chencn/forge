//! 侧栏全局搜索面板与查找条行筛选的测试：搜索与结果行、单个与全部替换、「只显示匹配的
//! 行」、结果菜单、滚动条，以及悬停与按下的目标一致。

use super::*;
use winit::keyboard::ModifiersState;

/// 结果标签页中第 `line` 行第 `col` 个字符中点的窗口坐标。
fn editor_text_point(app: &App, line: usize, col: usize) -> (f32, f32) {
    let t = app.layout.text;
    let doc = app.editor.active().unwrap();
    let axis = app.metrics.text_x(t.x + TEXT_PAD - doc.scroll_x);
    let at = |c| axis.x(doc.col_to_x(line, c, app.editor.active_tab_width()));
    (
        (at(col) + at(col + 1)) / 2.0,
        t.y + ((line as f64 - doc.scroll_line) as f32 + 0.5) * app.fonts.line_height,
    )
}

/// 结果标签页中 `⌘`/`Ctrl` 单击分组标题或结果行、双击结果行均可跳回原始位置；编辑后映射失效。
#[test]
fn search_results_editor_jumps_back_and_drops_links_after_edit() {
    let dir = search_folder("global-results-editor-jump");
    let mut app = app_with(&dir, false);
    app.open_global_search(true);
    app.panels.global.query.set_text("let config");
    app.run_global_search();
    finish_search(&mut app);

    app.open_search_results_in_editor();
    let result_id = app.editor.active().unwrap().id;
    let text = app
        .editor
        .active()
        .unwrap()
        .text()
        .substring(0, app.editor.active().unwrap().text().end_pos());
    let header = text
        .lines()
        .position(|line| line == "src/main.rs:")
        .unwrap();
    let line = text
        .lines()
        .position(|line| {
            line.trim_start().starts_with(|c: char| c.is_ascii_digit())
                && line.contains("let config")
        })
        .unwrap();
    paint(&mut app);

    // 按住主修饰键单击分组标题：打开对应文件。
    app.pointer.modifiers = command_modifiers();
    let point = editor_text_point(&app, header, 2);
    click(&mut app, point);
    app.pointer.modifiers = ModifiersState::empty();
    assert_eq!(app.editor.active().unwrap().name(), "main.rs");

    // 按住主修饰键单击结果行：跳到原始行与列。
    app.activate_tab(app.editor.index_of(result_id).unwrap());
    paint(&mut app);
    app.pointer.modifiers = command_modifiers();
    let line_text = text.lines().nth(line).unwrap();
    let col = line_text.find("config").unwrap();
    let point = editor_text_point(&app, line, col);
    click(&mut app, point);
    app.pointer.modifiers = ModifiersState::empty();
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.name(), "main.rs");
    assert_eq!(doc.text().pos_to_line_col(doc.selection.head), (1, 8));

    let double_click = |app: &mut App, point: (f32, f32)| {
        app.pointer.last_click = None;
        click(app, point);
        if let Some(last) = &mut app.pointer.last_click {
            last.at = std::time::Instant::now();
        }
        click(app, point);
    };

    // 双击结果行：同样跳到原始行与列。
    app.activate_tab(app.editor.index_of(result_id).unwrap());
    paint(&mut app);
    let point = editor_text_point(&app, line, col);
    double_click(&mut app, point);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.name(), "main.rs");
    assert_eq!(doc.text().pos_to_line_col(doc.selection.head), (1, 8));

    // 编辑结果标签页后，旧的行号映射自动失效，双击不再误跳转。
    app.activate_tab(app.editor.index_of(result_id).unwrap());
    app.run(Command::Insert("\n".into()));
    paint(&mut app);
    let shifted = editor_text_point(&app, line + 1, col);
    double_click(&mut app, shifted);
    assert_eq!(app.editor.active().unwrap().id, result_id);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn global_regex_replace_all_uses_the_same_groups_as_the_preview() {
    let dir = search_folder("global-regex-replace");
    let open = dir.join("open.txt");
    let closed = dir.join("closed.txt");
    std::fs::write(&open, "Hello World\n").unwrap();
    std::fs::write(&closed, "Hello World\n").unwrap();
    #[cfg(unix)]
    let ext = {
        let ext = dir.with_file_name("global-regex-replace-linked");
        let _ = std::fs::remove_dir_all(&ext);
        std::fs::create_dir_all(&ext).unwrap();
        std::fs::write(ext.join("linked_open.txt"), "Hello World\n").unwrap();
        std::os::unix::fs::symlink(&ext, dir.join("linked")).unwrap();
        ext
    };
    let mut app = app_with(&dir, false);
    #[cfg(unix)]
    app.open_path(&dir.join("linked/linked_open.txt"));
    app.open_path(&open);
    app.open_global_search(true);
    app.panels.global.regex = true;
    app.panels.global.query.set_text(r"(Hello)\s+(World)");
    app.panels.global.replace.set_text(r"\2 \1");
    app.run_global_search();
    finish_search(&mut app);
    let expected = if cfg!(unix) { 3 } else { 2 };
    assert_eq!(app.panels.global.engine.total(), expected);
    let preview = app.panels.global.preview().unwrap();
    assert_eq!(preview.apply("Hello World", 0..11), "World Hello");

    app.ask_replace_all();
    finish_search(&mut app);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.name(), "open.txt");
    assert_eq!(doc.text().substring(0, 100), "World Hello\n");
    assert_eq!(std::fs::read_to_string(&closed).unwrap(), "World Hello\n");
    #[cfg(unix)]
    {
        // 软链目录下已打开的文件应替换内存中的标签，而非绕过打开标签直接改写磁盘。
        let linked_doc = app
            .editor
            .documents
            .iter()
            .find(|d| d.name() == "linked_open.txt")
            .unwrap();
        assert_eq!(linked_doc.text().substring(0, 100), "World Hello\n");
        assert!(linked_doc.is_dirty());
        assert_eq!(
            std::fs::read_to_string(ext.join("linked_open.txt")).unwrap(),
            "Hello World\n"
        );
        std::fs::remove_dir_all(&ext).unwrap();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn global_search_finds_opens_and_replaces() {
    let dir = search_folder("global");
    let mut app = app_with(&dir, false);
    paint(&mut app);

    // 点击顶栏工具栏的「搜索」：侧栏切换为搜索面板，焦点在查找输入框，文件树高度变为 0。
    let (search_button, _) = app
        .hits
        .toolbar
        .iter()
        .find(|(_, button)| *button == ToolbarButton::Search)
        .expect("顶栏应有搜索按钮");
    app.on_mouse_move(
        search_button.x + search_button.w / 2.0,
        search_button.y + search_button.h / 2.0,
    );
    assert_eq!(app.pointer.hover, Hover::Toolbar(ToolbarButton::Search));
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(app.panels.sidebar.view, SidebarView::Search);
    assert_eq!(app.focus, Focus::GlobalQuery);
    assert_eq!(app.layout.tree.h, 0.0);

    // 输入后延迟一段时间才搜索（`due` 记录触发时间）；回车（这里直接调用）立即搜索。
    app.edit_field(|f| f.insert("config"));
    assert!(app.panels.global.due.is_some());
    app.run_global_search();
    finish_search(&mut app);
    let files: Vec<_> = app
        .panels
        .global
        .engine
        .results
        .iter()
        .map(|f| f.relative.as_str())
        .collect();
    assert_eq!(files, ["Cargo.toml", "src/config.rs", "src/main.rs"]);
    assert_eq!(app.panels.global.engine.total(), 8);
    assert_eq!(app.panels.global.rows().len(), 3 + 8);

    // 点击文件行收起其下的匹配，再次点击展开。
    let file_row = app.result_row_rect(0);
    app.on_mouse_move(file_row.x + 40.0, file_row.y + 10.0);
    app.on_mouse_down(MouseButton::Left);
    assert_eq!(app.panels.global.rows().len(), 3 + 7);
    app.on_mouse_down(MouseButton::Left);
    assert_eq!(app.panels.global.rows().len(), 3 + 8);

    // 点击一处匹配：打开文件并选中该匹配，焦点仍在结果列表。
    let index = app
        .panels
        .global
        .rows()
        .iter()
        .position(|&r| r == ResultRow::Match(1, 1))
        .unwrap();
    let row = app.result_row_rect(index);
    app.on_mouse_move(row.x + 60.0, row.y + 10.0);
    assert_eq!(app.pointer.hover, Hover::Result(index));
    app.on_mouse_down(MouseButton::Left);
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.name(), "config.rs");
    let selected = doc
        .text_range(doc.selection.from(), doc.selection.to())
        .unwrap();
    assert_eq!(selected, "config");
    assert_eq!(doc.text().line_of(doc.selection.head), 2);
    assert_eq!(app.focus, Focus::Results);

    // F4 跳到下一处匹配。
    app.next_result(false);
    let doc = app.editor.active().unwrap();
    assert_eq!(
        doc.text_range(doc.selection.from(), doc.selection.to())
            .unwrap(),
        "Config"
    );

    // 从结果中移除 `Cargo.toml`（不改动文件），再全部替换：未打开的文件直接写盘，
    // 已打开的文件在文档中修改。
    let cargo = app.result_row_rect(0);
    paint(&mut app);
    let (_, dismiss) = row_actions(cargo, false);
    app.on_mouse_move(dismiss.x + 4.0, dismiss.y + 4.0);
    assert_eq!(app.pointer.hover, Hover::RowAction(0, RowAction::Dismiss));
    app.on_mouse_down(MouseButton::Left);
    assert_eq!(app.panels.global.engine.results.len(), 2);

    // 弹出确认框后结果发生变化（重新搜索后少了一处）时不替换，等待用户重新确认。
    app.panels.global.replace_open = true;
    app.panels.global.replace.set_text("settings");
    let total = app.panels.global.engine.total();
    app.replace_all_confirmed(total + 1);
    assert_eq!(app.panels.global.engine.total(), total);
    assert!(
        std::fs::read_to_string(dir.join("src/main.rs"))
            .unwrap()
            .contains("config")
    );

    // 没有窗口时不弹系统确认框，直接替换。
    app.ask_replace_all();
    finish_search(&mut app);

    assert_eq!(
        std::fs::read_to_string(dir.join("src/main.rs")).unwrap(),
        "fn main() {\n    let settings = load_settings();\n    println!(\"{settings:?}\");\n}\n"
    );
    assert!(
        std::fs::read_to_string(dir.join("Cargo.toml"))
            .unwrap()
            .contains("config-demo")
    );
    // `config.rs` 已打开：替换发生在文档中，可以撤销；尚未保存，磁盘上的文件不变。
    let config = app.editor.active().unwrap();
    assert!(config.is_dirty());
    assert!(
        config
            .text()
            .substring(0, config.text().end_pos())
            .contains("load_settings")
    );
    assert!(
        std::fs::read_to_string(dir.join("src/config.rs"))
            .unwrap()
            .contains("load_config")
    );
    // 替换后重新搜索：被移除（因而未被替换）的 `Cargo.toml` 仍有匹配，其余文件已没有匹配。
    let left: Vec<_> = app
        .panels
        .global
        .engine
        .results
        .iter()
        .map(|f| f.relative.as_str())
        .collect();
    assert_eq!(left, ["Cargo.toml"]);

    // 点击左侧活动栏的「文件」回到文件树，焦点在文件树。
    let (files_button, _) = app
        .rail_buttons()
        .into_iter()
        .find(|(_, button)| *button == RailButton::Files)
        .expect("活动栏应有文件按钮");
    app.on_mouse_move(
        files_button.x + files_button.w / 2.0,
        files_button.y + files_button.h / 2.0,
    );
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_up(MouseButton::Left);
    assert_eq!(app.panels.sidebar.view, SidebarView::Files);
    assert_eq!(app.focus, Focus::Tree);
    assert!(app.layout.tree.h > 0.0);

    std::fs::remove_dir_all(&dir).unwrap();
}
