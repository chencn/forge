//! 并排差异的测试：打开与逐处跳转、编辑右侧、从左侧取回改动、滚动、点击、转到定义和符号，以及
//! 跟随文件更新。

use super::*;

mod edit;
mod side;

#[test]
fn jump_to_source_uses_the_diff_caret_and_the_idea_shortcut() {
    use crate::keymap::{Custom, KeyCode, Mods, Preset, Stroke, install};
    use winc_core::Lines;
    use winc_editor::diff_view::{DiffSide, DiffView, ReadSelection};

    let dir = sample_folder("diff-jump-to-source");
    let path = dir.join("a.txt");
    let text = "first\nsecond line\n";
    std::fs::write(&path, text).unwrap();
    let mut app = app_with(&dir, false);
    let language = winc_syntax::detect("a.txt");
    let mut diff = DiffView::new(
        DiffSide::new("old", "first\n", None, language),
        DiffSide::new("new", text, Some(path.clone()), language),
    );
    let pos = diff.new.text.line_col_to_pos(1, 4);
    diff.read_selection = Some(ReadSelection {
        side: RIGHT,
        range: (pos, pos),
    });
    app.editor.show_diff("a.txt", diff);
    app.set_focus(Focus::Editor);
    app.relayout();
    install(Preset::Idea, &Custom::default());
    let key = if cfg!(target_os = "macos") {
        Stroke {
            key: KeyCode::Down,
            mods: Mods::META,
        }
    } else {
        Stroke {
            key: KeyCode::F(4),
            mods: Mods::NONE,
        }
    };

    assert!(app.on_shortcut(key));
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    assert_eq!(doc.text().pos_to_line_col(doc.selection.head), (1, 4));
    assert!(!app.on_shortcut(key));
    std::fs::remove_dir_all(dir).unwrap();
}

/// 截图：当前文件改动的并排差异，深浅两套配色。
#[test]
#[ignore]
fn shoot_git_diff() {
    for dark in [false, true] {
        let dir = search_folder(if dark {
            "git-diff-dark"
        } else {
            "git-diff-light"
        });
        if !long_repo(&dir) {
            return;
        }
        let mut app = app_with(&dir.join("src/main.rs"), dark);
        app.settings_toggle(Setting::GitModule);
        // 在开头再添加两行且不保存：三种改动（新增、修改、删除）都有。
        app.run(winc_editor::Command::Insert(
            "use std::fs;\nuse std::io;\n".into(),
        ));
        app.run_action(Action::GitShowChanges);
        // 光标放在右侧第一处改动上。
        paint(&mut app);
        let view = app.editor.active().unwrap().diff.as_deref().unwrap();
        let parts = app.diff_parts(view);
        let lh = app.fonts.line_height;
        click(
            &mut app,
            (parts.panes[1].text.x + 120.0, parts.body.y + lh * 3.5),
        );
        shoot(&mut app, if dark { "diff-dark" } else { "diff-light" });
        // 鼠标停在第二处改动的「»」上，提示已显示。
        let revert = app
            .hits
            .diff
            .iter()
            .find(|(_, t)| *t == DiffTarget::Revert(1))
            .unwrap()
            .0;
        app.on_mouse_move(revert.x + 4.0, revert.y + 4.0);
        app.overlays.tooltip.since = Some(
            std::time::Instant::now()
                - crate::theme::TOOLTIP_DELAY
                - crate::app::animation::TOOLTIP_FADE,
        );
        shoot(
            &mut app,
            if dark {
                "diff-revert-dark"
            } else {
                "diff-revert-light"
            },
        );
        // 鼠标停在第二处改动的勾选框上。
        let check = app
            .hits
            .diff
            .iter()
            .find(|(_, t)| *t == DiffTarget::Include(1))
            .unwrap()
            .0;
        app.on_mouse_move(check.x + 4.0, check.y + 4.0);
        app.overlays.tooltip.since = None;
        shoot(
            &mut app,
            if dark {
                "diff-check-dark"
            } else {
                "diff-check-light"
            },
        );
        // 新文件（不在 `HEAD` 中）：左侧为空。
        let text: String = (0..80)
            .map(|i| format!("pub const C{i}: u32 = {i};\n"))
            .collect();
        std::fs::write(dir.join("src/new.rs"), text).unwrap();
        app.open_path(&dir.join("src/new.rs"));
        app.run_action(Action::GitShowChanges);
        paint(&mut app);
        // 滚动一次，滚动条的滑块显示。
        app.editor.active_mut().unwrap().scroll_line = 20.0;
        shoot(
            &mut app,
            if dark {
                "diff-new-dark"
            } else {
                "diff-new-light"
            },
        );
        // 滚动到底：滑块停在卡片的圆角上方，不超出卡片。
        app.editor.active_mut().unwrap().scroll_line = 78.0;
        shoot(
            &mut app,
            if dark {
                "diff-new-bottom-dark"
            } else {
                "diff-new-bottom-light"
            },
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
