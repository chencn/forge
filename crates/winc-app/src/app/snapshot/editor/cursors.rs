//! 多光标与列选择的测试：键位表中的快捷键、`⌥` 单击、`⇧⌥` 拖动与中键拖动、多光标的复制粘贴。

use super::*;

/// 测试样本：6 行长短不一的 Rust 代码，用于区分列位置与行尾。
const CODE: &str = "fn main() {\n    let alpha = 1;\n    let beta = 2;\n    let gamma = 3;\n    println!(\"{alpha} {beta} {gamma}\");\n}\n";

/// 打开内容为 [`CODE`] 的 `src/main.rs` 并绘制一帧，返回界面与目录。
fn cursors_app(name: &str, dark: bool) -> (App, PathBuf) {
    let dir = sample_folder(name);
    std::fs::write(dir.join("src/main.rs"), CODE).unwrap();
    let mut app = app_with(&dir.join("src/main.rs"), dark);
    app.focus = Focus::Editor;
    paint(&mut app);
    (app, dir)
}

fn text(app: &App) -> String {
    let doc = app.editor.active().unwrap();
    doc.text_range(0, usize::MAX).unwrap()
}

#[test]
fn copy_and_paste_with_several_cursors() {
    let (mut app, dir) = cursors_app("cursor-clipboard", false);
    let doc = app.editor.active_mut().unwrap();
    let start = |line| doc.text().line_start(line);
    let all = vec![
        Selection::new(start(1) + 8, start(1) + 13),
        Selection::new(start(2) + 8, start(2) + 12),
        Selection::new(start(3) + 8, start(3) + 13),
    ];
    doc.set_selections(all, 2);

    // 复制：各选区的文字以换行符连接。粘贴到三个光标处时，每个光标各得一行。
    app.copy(false);
    assert_eq!(app.clipboard.copied.as_deref(), Some("alpha\nbeta\ngamma"));
    app.run(Command::LineEnd { extend: false });
    app.paste();
    assert!(
        text(&app).contains("let alpha = 1;alpha\n    let beta = 2;beta\n    let gamma = 3;gamma")
    );
    app.run(Command::Undo);

    // 剪切只删除选中的文字；光标处没有选区时复制整行。
    app.run(Command::LineStart { extend: true });
    app.copy(true);
    assert_eq!(
        app.clipboard.copied.as_deref(),
        Some("let alpha = 1;\nlet beta = 2;\nlet gamma = 3;")
    );
    assert!(text(&app).contains("{\n    \n    \n    \n    println!"));
    app.run(Command::Undo);
    app.run(Command::LineEnd { extend: false });
    app.copy(false);
    assert_eq!(
        app.clipboard.copied.as_deref(),
        Some("    let alpha = 1;\n    let beta = 2;\n    let gamma = 3;\n")
    );
    // 整行粘贴：剪贴板的行数与光标数相同，每个光标所在行的上方各插入一行。
    app.paste();
    assert!(
        text(&app).contains(
            "    let alpha = 1;\n    let alpha = 1;\n    let beta = 2;\n    let beta = 2;"
        )
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn wide_click_and_block_caret_use_the_same_boundaries() {
    use winc_core::text::{Advance, Gaps, RowX};
    let mut app = blank_app(false);
    app.metrics.advance = Advance::measured(77., 64., 1.);
    app.editor.set_advance(app.metrics.advance);
    app.editor.open_untitled_with("wide", "中文中文");
    app.focus = Focus::Editor;
    app.window.focused = true;
    app.config.cursor_style = Some(winc_config::CursorStyle::Block);
    paint(&mut app);
    let row = RowX::of(&['中', '文', '中', '文'], 0, app.cell_rule(4), Gaps::NONE);
    let axis = app.metrics.text_x(app.layout.text.x + app.text_pad());
    let (left, right) = (axis.x(row.x_of(2)), axis.x(row.x_of(3)));
    let y = app.layout.text.y + app.fonts.line_height / 2.;
    click(&mut app, (left, y));
    assert_eq!(app.editor.active().unwrap().selection.head, 2);

    // 对比光标亮灭时同一条扫描线的像素，验证块的左右边界。
    let scan = |app: &mut App, visible| {
        app.blink.visible = visible;
        draw(app);
        let image = app.frame.renderer.as_ref().unwrap().snapshot().unwrap();
        let start = ((app.layout.text.y + 2.) * SCALE).round() as usize * image.width as usize;
        let x = (left * SCALE) as usize;
        image.pixels[start + x - 1..start + (right * SCALE) as usize + 1].to_vec()
    };
    let (on, off) = (scan(&mut app, true), scan(&mut app, false));
    let changed: Vec<_> = (0..on.len()).filter(|&i| on[i] != off[i]).collect();
    assert_eq!(changed, (1..on.len() - 1).collect::<Vec<_>>());
}
