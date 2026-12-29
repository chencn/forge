//! 拖放编辑的测试：拖动选中的文字移动或复制、撤销一次即恢复、没有拖动时按单击放置光标、放回
//! 选区之内不改动，以及关闭设置后按拖选处理。

use super::*;
use winc_keymap::Action;

const SAMPLE: &str = "let alpha = 1;\nlet beta = 2;\n";

/// 打开内容为 [`SAMPLE`] 的文件，选中第一行的 `alpha`（第 4 至 9 列）；`dark` 为是否用深色主题。
fn drag_app(name: &str, dark: bool) -> (App, PathBuf) {
    let dir = sample_folder(name);
    std::fs::write(dir.join("a.txt"), SAMPLE).unwrap();
    let mut app = app_with(&dir.join("a.txt"), dark);
    app.focus = Focus::Editor;
    paint(&mut app);
    app.editor.active_mut().unwrap().selection = Selection::new(4, 9);
    (app, dir)
}

/// 第 `line` 行第 `col` 列那个字符正中的窗口坐标（行、列从 0 起）。
fn over(app: &App, line: usize, col: usize) -> (f32, f32) {
    let t = app.layout.text;
    let doc = app.editor.active().unwrap();
    (
        {
            let axis = app.metrics.text_x(t.x + TEXT_PAD - doc.scroll_x);
            let at = |c| axis.x(doc.col_to_x(line, c, app.editor.active_tab_width()));
            (at(col) + at(col + 1)) / 2.0
        },
        t.y + ((line as f64 - doc.scroll_line) as f32 + 0.5) * app.fonts.line_height,
    )
}

/// 第 `line` 行第 `col` 列之前的字符边界的窗口坐标。
fn before(app: &App, line: usize, col: usize) -> (f32, f32) {
    let doc = app.editor.active().unwrap();
    let x = doc.col_to_x(line, col, app.editor.active_tab_width());
    let axis = app
        .metrics
        .text_x(app.layout.text.x + TEXT_PAD - doc.scroll_x);
    (axis.x(x), over(app, line, col).1)
}

fn selected(app: &App) -> (usize, usize) {
    let s = app.editor.active().unwrap().selection;
    (s.from(), s.to())
}

#[test]
fn dragging_the_selection_moves_it_and_undo_puts_it_back() {
    let (mut app, dir) = drag_app("text-drag-move", false);
    // 拖动途中显示将放下的位置，指针为箭头。
    app.pointer.last_click = None;
    let (from, to) = (over(&app, 0, 6), before(&app, 1, 4));
    app.on_mouse_move(from.0, from.1);
    app.on_mouse_down(MouseButton::Left);
    assert_eq!(selected(&app), (4, 9), "按下时不收起选区");
    app.on_mouse_move(to.0, to.1);
    assert_eq!(app.text_drop(), Some(19));
    paint(&mut app);
    app.on_mouse_up(MouseButton::Left);

    assert_eq!(text(&app), "let  = 1;\nlet alphabeta = 2;\n");
    assert_eq!(selected(&app), (14, 19), "选区落在移过去的文字上");
    assert_eq!(app.text_drop(), None);
    // 移动是一次撤销。
    app.run_action(Action::Undo);
    assert_eq!(text(&app), SAMPLE);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 拖选途中文档被不经过编辑命令的途径改动（Vim、重新载入、格式化）：之后的鼠标移动结束拖动，
/// 不按改动前的起点重新选中。
#[test]
fn a_drag_ends_when_its_document_changes_by_any_path() {
    let (mut app, dir) = drag_app("drag-stale", false);
    app.editor.active_mut().unwrap().selection = Selection::point(0);
    let (from, to) = (before(&app, 1, 4), before(&app, 1, 8));
    app.pointer.last_click = None;
    app.on_mouse_move(from.0, from.1);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(to.0, to.1);
    assert_eq!(
        app.editor.active().unwrap().selection,
        Selection::new(19, 23)
    );

    // 直接改动文档，不经过 `App::run`：选中的 `beta` 换成 `b`。
    let doc = app.editor.active_mut().unwrap();
    doc.execute(winc_editor::Command::Insert("b".into()), 10, 4);
    let caret = Selection::point(20);
    assert_eq!(app.editor.active().unwrap().selection, caret);
    app.on_mouse_move(from.0, from.1);
    assert_eq!(app.pointer.drag, Drag::None);
    assert_eq!(app.editor.active().unwrap().selection, caret);

    // 拖选途中换到其他文档（快捷键切换标签）：同样结束，不在新文档里按旧的起点选中。
    std::fs::write(dir.join("b.txt"), SAMPLE).unwrap();
    let first = app.editor.active;
    app.open_path(&dir.join("b.txt"));
    app.editor.active = first;
    paint(&mut app);
    app.pointer.last_click = None;
    app.on_mouse_move(from.0, from.1);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(to.0, to.1);
    assert_ne!(app.pointer.drag, Drag::None);
    app.open_path(&dir.join("b.txt"));
    let fresh = app.editor.active().unwrap().selection;
    app.on_mouse_move(from.0, from.1);
    assert_eq!(app.pointer.drag, Drag::None);
    assert_eq!(app.editor.active().unwrap().selection, fresh);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 按下鼠标后再按住 `⇧⌥` 拖选改为列选择，松开后回到从按下处开始的普通选区。
#[test]
fn holding_shift_alt_during_a_drag_switches_between_columns_and_a_plain_selection() {
    use winit::keyboard::ModifiersState;
    let (mut app, dir) = drag_app("text-drag-columns", false);
    app.pointer.last_click = None;
    let start = over(&app, 1, 0);
    let end = over(&app, 0, 6);
    app.on_mouse_move(start.0, start.1);
    app.on_mouse_down(MouseButton::Left);
    app.on_mouse_move(end.0, end.1);
    let plain = selected(&app);
    assert_eq!(plain, (6, 15));

    app.pointer.modifiers = ModifiersState::SHIFT | ModifiersState::ALT;
    app.text_drag_modifiers_changed();
    assert_eq!(app.editor.active().unwrap().selections().0.len(), 2);

    app.pointer.modifiers = ModifiersState::empty();
    app.text_drag_modifiers_changed();
    assert!(!app.editor.active().unwrap().has_cursors());
    assert_eq!(selected(&app), plain);
    app.on_mouse_up(MouseButton::Left);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 按住 `⌥` 连击：双击把词、三击把整行加入选区，原来的光标不变。
#[test]
fn alt_double_click_adds_the_word_as_a_selection() {
    let (mut app, dir) = drag_app("text-drag-alt-double", false);
    app.editor.active_mut().unwrap().selection = Selection::point(0);
    app.pointer.last_click = None;
    app.pointer.modifiers = winit::keyboard::ModifiersState::ALT;
    let at = over(&app, 1, 1);
    let mut seen = Vec::new();
    for _ in 0..3 {
        app.on_mouse_move(at.0, at.1);
        app.on_mouse_down(MouseButton::Left);
        app.on_mouse_up(MouseButton::Left);
        let doc = app.editor.active().unwrap();
        let all = doc.selections().0;
        let texts = all.iter().map(|s| doc.text().substring(s.from(), s.to()));
        seen.push(texts.collect::<Vec<_>>());
    }
    assert_eq!(seen, [["", ""], ["", "let"], ["", "let beta = 2;\n"]]);
    let _ = std::fs::remove_dir_all(&dir);
}
