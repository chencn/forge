//! 「未提交的更改」标签：各段的顺序和比较的内容、跨文件跳转、折叠、与差异标签对等的操作、
//! 合并差异视图的开关、滚动中的排版，以及跟随 Git 状态和编辑器更新。

use super::*;
use crate::app::git::combined::Body;
use winc_editor::diff_view::RIGHT;

/// 第 `i` 段上一帧画出的差异部件。
fn section_hits(app: &App, i: usize) -> Vec<(Rect, DiffTarget)> {
    let tab = app.combined_tab().unwrap();
    (tab.section_hits.iter())
        .find(|(at, _)| *at == i)
        .map(|(_, hits)| hits.clone())
        .unwrap_or_default()
}

/// 第 `i` 段的差异。
fn view(app: &App, i: usize) -> &winc_editor::diff_view::DiffView {
    match &app.combined_tab().unwrap().sections[i].body {
        Body::Ready(view) => view,
        _ => panic!("第 {i} 段还没有差异"),
    }
}

/// 在仓库里加三个 40 行的新文件 `src/big_0.rs` … `src/big_2.rs`，标签比一屏长。
fn add_big_files(root: &Path) {
    let text: String = (0..40).map(|i| format!("let line_{i} = {i};\n")).collect();
    for i in 0..3 {
        std::fs::write(root.join(format!("src/big_{i}.rs")), &text).unwrap();
    }
}

/// 路径以 `name` 结尾的那一段在第几段。
fn section_of(app: &App, name: &str) -> usize {
    let sections = &app.combined_tab().unwrap().sections;
    sections
        .iter()
        .position(|s| s.path.ends_with(name))
        .unwrap()
}

#[test]
fn jump_to_source_opens_the_selected_combined_section_at_its_caret() {
    use winc_core::Lines;
    use winc_editor::diff_view::ReadSelection;

    let Some((mut app, root)) = git_app("combined-jump-to-source", true) else {
        return;
    };
    assert!(app.run_action(Action::GitShowAllChanges));
    paint(&mut app);
    let main = section_of(&app, "src/main.rs");
    let path = root.join("src/main.rs");
    let tab = app.git.combined.as_mut().unwrap();
    tab.current = Some(main);
    let Body::Ready(view) = &mut tab.sections[main].body else {
        panic!("差异段尚未读取");
    };
    let pos = view.new.text.line_col_to_pos(6, 4);
    view.read_selection = Some(ReadSelection {
        side: RIGHT,
        range: (pos, pos),
    });

    app.open_palette();
    app.overlays.picker.selected = app
        .overlays
        .picker
        .hits
        .iter()
        .position(|&hit| crate::app::palette()[hit] == Action::DiffOpenSource)
        .unwrap();
    app.palette_accept();
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    assert_eq!(doc.text().pos_to_line_col(doc.selection.head), (6, 4));
    assert!(matches!(
        app.combined_tab().unwrap().sections[main].body,
        Body::Ready(_)
    ));
    std::fs::remove_dir_all(root).unwrap();
}

/// 「未提交的更改」标签的样子：浅色和深色，开头和滚到中间（段头吸顶）。
///
/// 运行：`cargo test -p winc-app shoot_combined -- --ignored`，图片写到 `WINC_SNAPSHOT_DIR`
/// （默认为临时目录下的 `winc-snapshots`）。
#[test]
#[ignore = "截图，手动运行"]
fn shoot_combined() {
    for dark in [false, true] {
        let Some((mut app, root)) = git_app_in("git-combined-shot", true, dark) else {
            return;
        };
        add_big_files(&root);
        app.git_refresh();
        app.show_commit();
        assert!(app.run_action(Action::GitShowAllChanges));
        paint(&mut app);
        let theme = if dark { "dark" } else { "light" };
        shoot(&mut app, &format!("combined-{theme}"));
        let starts = app.combined_starts();
        app.set_active_scroll(starts[1] + 6.0);
        // 鼠标停在吸顶的段头上，露出它的按钮。
        let body = app.combined_parts().body;
        app.on_mouse_move(body.x + body.w / 2.0, body.y + 20.0);
        shoot(&mut app, &format!("combined-scrolled-{theme}"));
    }
}

/// 在某一段里与差异标签一样操作：点勾选框把这一处移出提交、文件成为部分提交；点进右侧的文字
/// 放下光标，键入的文字写进这个文件。
#[test]
fn sections_stage_and_edit_like_the_diff_tab() {
    let Some((mut app, root)) = git_app("git-combined-edit", true) else {
        return;
    };
    assert!(app.run_action(Action::GitShowAllChanges));
    paint(&mut app);
    let main = section_of(&app, "src/main.rs");
    let check = (section_hits(&app, main).into_iter())
        .find(|(_, t)| *t == DiffTarget::Include(0))
        .unwrap()
        .0;
    click(&mut app, (check.x + check.w / 2.0, check.y + check.h / 2.0));
    let status = app.git.status.as_ref().unwrap();
    let entry = status
        .entries
        .iter()
        .find(|e| e.path.ends_with("src/main.rs"))
        .unwrap();
    assert_eq!(app.git.commit.file_state(entry), Some(false));

    // 点在第一行的文字上放下只读光标，键入一个字时才打开 `src/main.rs`，字写进它的文档。
    paint(&mut app);
    let (area, _) = app.combined_section_area(main).unwrap();
    let parts = crate::app::diff_parts(
        area,
        view(&app, main),
        app.metrics.cell,
        app.diff.split_share,
    );
    let text = parts.panes[RIGHT].text;
    let at = (text.x + 8.0, text.y + app.fonts.line_height / 2.0);
    click(&mut app, at);
    assert!(view(&app, main).editing.is_none());
    assert!(app.diff_edit_text("x"));
    let path = winc_editor::canonical_path(&root.join("src/main.rs"));
    let doc = app
        .editor
        .documents
        .iter()
        .find(|d| d.path.as_deref() == Some(path.as_path()));
    let first = doc.and_then(|d| d.text_range(0, 1));
    assert_eq!(first.as_deref(), Some("x"), "没有写进文件");
}

/// 回归：在某一段里放下光标后 Git 状态刷新、前面多了一个文件：按键仍然交给原来那个文件的段，
/// 不交给现在排在原位置上的另一个文件。
#[test]
fn the_current_section_follows_its_file_across_refreshes() {
    let Some((mut app, root)) = git_app("git-combined-current", true) else {
        return;
    };
    add_big_files(&root);
    app.git_refresh();
    assert!(app.run_action(Action::GitShowAllChanges));
    let i = section_of(&app, "src/big_1.rs");
    app.set_active_scroll(app.combined_heads()[i]);
    paint(&mut app);
    let (area, _) = app.combined_section_area(i).unwrap();
    let parts = crate::app::diff_parts(area, view(&app, i), app.metrics.cell, app.diff.split_share);
    let text = parts.panes[RIGHT].text;
    let at = (text.x + 8.0, text.y + app.fonts.line_height / 2.0);
    click(&mut app, at);
    assert_eq!(app.combined_tab().unwrap().current, Some(i));

    // 排在它前面的新文件。
    std::fs::write(root.join("src/big_00.rs"), "let a = 1;\n").unwrap();
    app.git_refresh();
    let current = app.combined_tab().unwrap().current.unwrap();
    assert_ne!(current, i, "新文件应排在前面");
    assert_eq!(current, section_of(&app, "src/big_1.rs"));
}

#[test]
fn image_diffs_compare_head_index_and_worktree() {
    use crate::app::git::DiffKind;

    let root = search_folder("git-image-versions");
    if !make_repo(&root) {
        return;
    }
    let path = root.join("image.png");
    let write_version = |width| {
        write_png(
            &path,
            &Snapshot {
                pixels: vec![0xff_336699; width as usize * 16],
                width,
                height: 16,
            },
        )
        .unwrap();
    };
    write_version(32);
    git_in(&root, &["add", "image.png"]);
    git_in(&root, &["commit", "-qm", "add image", "--", "image.png"]);
    write_version(48);
    git_in(&root, &["add", "image.png"]);
    write_version(64);
    let Some((mut app, root)) = open_git_app(&root, false) else {
        return;
    };
    let path = root.join("image.png");
    let widths = |view: &winc_editor::diff_view::DiffView| {
        view.image
            .as_ref()
            .unwrap()
            .sides
            .each_ref()
            .map(|side| side.picture().unwrap().width)
    };
    for (kind, expected) in [
        (DiffKind::Staged, [32, 48]),
        (DiffKind::Unstaged, [48, 64]),
        (DiffKind::Whole, [32, 64]),
    ] {
        app.fetch_diff(&path, Target::Open, kind);
        let diff = app
            .editor
            .active()
            .and_then(|doc| doc.diff.as_deref())
            .unwrap();
        assert_eq!(widths(diff), expected);
        assert!(diff.editable_path(0).is_none() && diff.editable_path(1).is_none());
    }

    assert!(app.run_action(Action::GitShowAllChanges));
    let i = section_of(&app, "image.png");
    assert_eq!(widths(view(&app, i)), [32, 64]);
    paint(&mut app);
    let rect = section_hits(&app, i)
        .into_iter()
        .find_map(|(rect, target)| (target == DiffTarget::ImageZoom).then_some(rect))
        .expect("the comparison has a clickable image");
    click(&mut app, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
    assert!(!view(&app, i).image.as_ref().unwrap().fit);
    paint(&mut app);
    let rect = section_hits(&app, i)
        .into_iter()
        .find_map(|(rect, target)| (target == DiffTarget::ImageZoom).then_some(rect))
        .expect("the image remains clickable at its original size");
    click(&mut app, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0));
    assert!(view(&app, i).image.as_ref().unwrap().fit);
    fs::remove_dir_all(root).unwrap();
}
