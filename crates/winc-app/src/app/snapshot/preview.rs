//! Markdown 预览的测试：三段切换、后台解析、分栏联动滚动、点击链接、本地与远程图片、全屏查看
//! mermaid 图。

use winc_editor::PreviewMode;

use super::*;

mod block_menu;
mod drag;
mod drag_drop;
mod live;
mod markdown;
mod options;
mod pdf;

fn settle(app: &mut App) {
    for _ in 0..4 {
        app.wait_for_markdown();
        paint(app);
    }
}

/// 打开内容为 `text` 的 Markdown 文件，只看预览，等待解析、排版完成。
fn live_doc(name: &str, text: &str) -> (App, PathBuf) {
    let dir = sample_folder(name);
    let path = dir.join("LIVE.md");
    std::fs::write(&path, text).unwrap();
    let mut app = app_with(&path, false);
    paint(&mut app);
    app.set_preview_mode(PreviewMode::Preview);
    settle(&mut app);
    (app, dir)
}

#[test]
fn deeply_nested_documents_lay_out_and_paint() {
    // 嵌套超过上限的引用、列表、公式：排版和绘制同样按层递归，测试线程与后台线程的栈都是 2 MB。
    let lists: String = (0..300)
        .map(|i| format!("{}- x{i}\n", "  ".repeat(i)))
        .collect();
    let text = format!(
        "{} deep\n\n{lists}\n$${}x$$\n\n${}x$\n",
        ">".repeat(20_000),
        "{".repeat(50_000),
        "\\hat".repeat(50_000),
    );
    let (app, dir) = live_doc("md-deep", &text);
    assert!(app.preview.markdown.height > app.preview.markdown.area.h);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 返回文档当前的文字。
fn doc_text(app: &App) -> String {
    app.editor
        .active()
        .unwrap()
        .text()
        .rope()
        .unwrap()
        .to_string()
}

/// 将光标放到第一处 `needle` 之后（`after` 为假时之前），等待排版完成。
fn put_caret(app: &mut App, needle: &str, after: bool) {
    let text = doc_text(app);
    let byte = text.find(needle).unwrap() + if after { needle.len() } else { 0 };
    let doc = app.editor.active_mut().unwrap();
    let pos = doc.text().rope().unwrap().byte_to_char(byte);
    doc.selection = winc_core::Selection::point(pos);
    settle(app);
}

/// 写一份 `count` 页的 PDF（每页 US Letter 大小，612 × 792 点）：每页顶部用 Helvetica 写页号，
/// 下方绘制一条长度随页号变化的红色横条。交叉引用表按各对象的实际偏移写出。
#[cfg(any(target_os = "macos", windows))]
fn sample_pdf(count: usize) -> Vec<u8> {
    outlined_pdf(count, &[])
}

/// 与 [`sample_pdf`] 相同，另带目录：`outline` 的各项为标题、层级（顶层为 0）、指向的页
/// （从 0 起）和页内的高度（页面坐标，792 为上沿）。
#[cfg(any(target_os = "macos", windows))]
pub(super) fn outlined_pdf(count: usize, outline: &[(&str, usize, usize, u32)]) -> Vec<u8> {
    let mut objects: Vec<String> = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        format!(
            "<< /Type /Pages /Kids [{}] /Count {count} >>",
            (0..count)
                .map(|k| format!("{} 0 R", 3 + k * 2))
                .collect::<Vec<_>>()
                .join(" ")
        ),
    ];
    for k in 0..count {
        let content = format!(
            "BT /F1 36 Tf 72 700 Td (Page {}) Tj ET 1 0 0 rg 72 620 {} 40 re f",
            k + 1,
            100 + k * 40
        );
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {} 0 R \
             /Resources << /Font << /F1 << /Type /Font /Subtype /Type1 \
             /BaseFont /Helvetica >> >> >> >>",
            4 + k * 2
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    if !outline.is_empty() {
        let root = objects.len() + 1;
        objects[0] = format!("<< /Type /Catalog /Pages 2 0 R /Outlines {root} 0 R >>");
        let id = |k: usize| root + 1 + k;
        let parent = |k: usize| (0..k).rev().find(|&j| outline[j].1 < outline[k].1);
        let next = |k: usize| {
            let level = outline[k].1;
            let after = outline[k + 1..].iter().position(|item| item.1 <= level);
            after.map(|j| k + 1 + j).filter(|&j| outline[j].1 == level)
        };
        let first = |k: usize| (outline.get(k + 1)).filter(|item| item.1 > outline[k].1);
        objects.push(format!("<< /Type /Outlines /First {} 0 R >>", id(0)));
        for (k, &(title, _, page, y)) in outline.iter().enumerate() {
            let mut body = format!(
                "<< /Title ({title}) /Parent {} 0 R /Dest [{} 0 R /XYZ 0 {y} 0]",
                parent(k).map_or(root, id),
                3 + page * 2
            );
            if let Some(n) = next(k) {
                body.push_str(&format!(" /Next {} 0 R", id(n)));
            }
            if first(k).is_some() {
                body.push_str(&format!(" /First {} 0 R", id(k + 1)));
            }
            objects.push(body + " >>");
        }
    }
    let mut out = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (k, body) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.extend(format!("{} 0 obj\n{body}\nendobj\n", k + 1).as_bytes());
    }
    let xref = out.len();
    out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).as_bytes());
    for offset in offsets {
        out.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    out.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// 打开 `path`，等待渲染线程完成打开和视口附近各页的渲染。
#[cfg(any(target_os = "macos", windows))]
fn open_pdf(path: &Path, dark: bool) -> App {
    let mut app = app_with(path, dark);
    for _ in 0..3 {
        paint(&mut app);
        app.wait_for_pdf();
    }
    paint(&mut app);
    app
}
