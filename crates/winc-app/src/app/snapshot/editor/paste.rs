//! 粘贴的测试：Markdown 中的链接与图片、其他文档中的路径、文件树中的复制粘贴（文件，以及
//! 粘贴为新文件的文本与图片）。

use super::*;

/// 在 `dir` 的 `docs` 子目录中写入内容为 `text` 的 `notes.md` 并打开，光标放在末尾。
fn open_markdown(app: &mut App, dir: &Path, text: &str) -> PathBuf {
    let path = dir.join("docs/notes.md");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    app.open_path(&path);
    let end = text.chars().count();
    app.select(end, end);
    path
}

fn text(app: &App) -> String {
    let doc = app.editor.active().unwrap();
    doc.text_range(0, doc.text().end_pos()).unwrap()
}

fn selected(app: &App) -> String {
    let doc = app.editor.active().unwrap();
    let range = doc.selection.range();
    doc.text_range(range.start, range.end).unwrap()
}

#[test]
fn an_image_pasted_into_markdown_is_saved_beside_the_document() {
    let dir = search_folder("paste-image");
    let mut app = app_with(&dir, false);
    open_markdown(&mut app, &dir, "");

    app.clipboard.copied_image = Some(b"first".to_vec());
    app.paste();
    assert_eq!(text(&app), "![image](image.png)");
    assert_eq!(selected(&app), "image");
    assert_eq!(std::fs::read(dir.join("docs/image.png")).unwrap(), b"first");

    // 再粘贴一张：不覆盖已有的图片。
    app.select(19, 19);
    app.paste();
    assert!(text(&app).ends_with("![image-1](image-1.png)"));
    assert_eq!(
        std::fs::read(dir.join("docs/image-1.png")).unwrap(),
        b"first"
    );

    // 剪贴板中同时有文本和图片时（例如从表格中复制）粘贴文本。
    let end = text(&app).chars().count();
    app.select(end, end);
    app.clipboard.copied = Some("单元格".into());
    app.paste();
    assert!(text(&app).ends_with("单元格"));
    assert!(!dir.join("docs/image-2.png").exists());

    let _ = std::fs::remove_dir_all(&dir);
}

/// 回归（#426）：从别的编辑器整篇复制几百行粘贴到新建的文件里，全部内容都粘贴进来：剪贴板里是
/// LF 或 CRLF 换行，新文件按粘贴的内容识别出语言，文档本身用 CRLF 换行，都不丢行。
#[test]
fn long_multi_line_text_is_pasted_whole() {
    let mut app = blank_app(false);
    for (eol, document_eol) in [
        ("\n", winc_core::LineEnding::Lf),
        ("\r\n", winc_core::LineEnding::Lf),
        ("\r\n", winc_core::LineEnding::CrLf),
    ] {
        let mut body = format!("#!/usr/bin/env python3{eol}import os{eol}{eol}");
        for i in 0..150 {
            body += &format!("def func_{i}(x):{eol}    return x + {i}  # 你好{eol}");
        }
        app.new_file();
        app.editor.active_mut().unwrap().line_ending = document_eol;
        app.clipboard.copied = Some(body.clone());
        app.paste();
        paint(&mut app);
        let want = body
            .replace("\r\n", "\n")
            .replace('\n', document_eol.as_str());
        assert_eq!(text(&app), want, "{eol:?} -> {document_eol:?}");
        let doc = app.editor.active().unwrap();
        assert_eq!(doc.highlighter.language().id, "python");
        assert_eq!(doc.text().line_count(), 304);
    }
}
