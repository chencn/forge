//! Markdown 预览中实时编辑的测试：光标、按键和围栏代码块。

use super::*;

/// 回归：输入之后、重新解析之前，光标所在块的范围来自上一版文档。文档变短或范围落在多字节
/// 字符中间时，绘制或按回车不应 panic（发布版中 panic 即进程中止）。
#[test]
fn edits_before_the_next_parse_keep_the_live_block_inside_the_text() {
    use winit::keyboard::{Key, NamedKey};

    let text =
        "第一段中文\n\n第二段中文内容\n\n| 表头 | 中 |\n| - | - |\n| 一 | 二 |\n\n最后一段\n";
    for keep in ["", "中", "中文\n\n表", "第一段中文\n\n第"] {
        let (mut app, dir) = live_doc("md-stale", text);
        // 按后台解析处理：输入之后的排版与按键仍依据上一版的解析结果。
        app.preview.markdown.cost = Some(std::time::Duration::MAX);
        let doc = app.editor.active_mut().unwrap();
        let count = doc.text().rope().unwrap().len_chars();
        doc.selection = winc_core::Selection::new(0, count);
        // 整篇替换为更短的文字，不等待重新解析：后台的解析结果仍属于上一版。
        app.run(winc_editor::Command::Insert(keep.into()));
        let count = app
            .editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .len_chars();
        for at in 0..=count {
            app.editor.active_mut().unwrap().selection = winc_core::Selection::point(at);
            let rope = app.editor.active().unwrap().text().rope().unwrap().clone();
            if let Some(live) = app.live_leaf() {
                let _ = rope.byte_slice(live.range.clone());
                let _ = rope.byte_slice(live.leaf.clone());
            }
            app.markdown_key(&Key::Named(NamedKey::Enter), false);
            paint(&mut app);
            app.run(winc_editor::Command::Undo);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// 可编辑预览中全选链接的可见文字后删除，连同隐藏的 `[` 和 `](url)` 一并删掉；只选部分文字时
/// 保留链接结构（#1632）。
#[test]
fn deleting_selected_link_label_in_live_preview_removes_whole_link() {
    use winit::keyboard::{Key, NamedKey};
    let dir = sample_folder("md-delete-link");
    let path = dir.join("doc.md");
    std::fs::write(
        &path,
        "# [标题](https://example.com)\n\n看 [文档](https://winc.dev) 与 [参考][ref]\n\n[ref]: https://example.org\n",
    )
    .unwrap();
    let mut app = app_with(&path, false);
    app.set_preview_mode(PreviewMode::Preview);
    settle(&mut app);

    let content = |app: &App| {
        app.editor
            .active()
            .unwrap()
            .text()
            .rope()
            .unwrap()
            .to_string()
    };

    // 1. 全选标题中链接的全部可见文字「标题」后退格，不残留 `[](https://example.com)`。
    let text = content(&app);
    let start = text.find("标题").unwrap();
    let (a, b) = (
        text[..start].chars().count(),
        text[..start + "标题".len()].chars().count(),
    );
    app.editor.active_mut().unwrap().selection = winc_core::Selection::new(a, b);
    assert!(app.markdown_key(&Key::Named(NamedKey::Backspace), false));
    assert_eq!(
        content(&app),
        "# \n\n看 [文档](https://winc.dev) 与 [参考][ref]\n\n[ref]: https://example.org\n"
    );

    // 2. 全选引用式链接的可见文字「参考」后删除，连同 `[` 与 `][ref]` 一并删除。
    let text = content(&app);
    let start = text.find("参考").unwrap();
    let (a, b) = (
        text[..start].chars().count(),
        text[..start + "参考".len()].chars().count(),
    );
    app.editor.active_mut().unwrap().selection = winc_core::Selection::new(a, b);
    assert!(app.markdown_key(&Key::Named(NamedKey::Delete), false));
    assert_eq!(
        content(&app),
        "# \n\n看 [文档](https://winc.dev) 与 \n\n[ref]: https://example.org\n"
    );

    // 3. 只选「文档」中的「文」后删除，仍保留链接结构。
    let text = content(&app);
    let start = text.find("文档").unwrap();
    let (a, b) = (
        text[..start].chars().count(),
        text[..start + "文".len()].chars().count(),
    );
    app.editor.active_mut().unwrap().selection = winc_core::Selection::new(a, b);
    assert!(!app.markdown_key(&Key::Named(NamedKey::Delete), false));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 多字节原文中的匹配应落在对应段落，等量的新结果不能沿用旧位置。
#[test]
fn live_find_marks_follow_source_bytes_and_query_changes() {
    let text = "开头的中文段落\n\n第一处\n\n第二处\n";
    let (mut app, dir) = live_doc("md-find-marks", text);
    assert!(app.run_action(crate::keymap::Action::Find));
    for query in ["第一处", "第二处"] {
        app.bars.find.input.set_text(query);
        app.bars.search.query = query.into();
        app.search_changed();
        settle(&mut app);
        let laid = app.preview.markdown.layout.as_ref().unwrap();
        let (_, y, _) = laid.caret_point(text.find(query).unwrap()).unwrap();
        let row = y.round() as usize;
        assert_eq!(app.markdown_find_marks(), Some(&[row][..]));
    }
    let _ = std::fs::remove_dir_all(dir);
}
