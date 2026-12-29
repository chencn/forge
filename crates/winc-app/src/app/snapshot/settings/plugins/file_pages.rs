//! 插件的文件页面：由页面打开的文件、页面标签的编号和文件，以及「打开方式」的原位互换。

use super::*;
use crate::app::input::context_menu::MenuTarget;

/// 打开插件可用的窗口，登记插件 `acme.a` 已启动，页面 `outline` 打开 `*.py`，并写入 `tool.py`。
fn app_with_file_page(dir: &Path) -> App {
    winc_backend::fs::write(dir.join("tool.py"), b"def main():\n    pass\n").unwrap();
    let mut app = app_with_plugin(dir);
    app.code_fake_file_page("acme.a", "outline", &["*.py"]);
    app
}

fn editable(app: &mut App, dir: &Path) -> winc_editor::DocumentId {
    app.open_path(&dir.join("tool.py"));
    let id = app.editor.active().unwrap().id;
    let tab = Json::Number(id.0 as f64);
    app.code_message(
        "acme.a",
        &notification(
            "winc/setDirty",
            Json::object([
                ("page", text("outline")),
                ("tab", tab.clone()),
                ("dirty", Json::Bool(false)),
                ("edits", Json::Array(vec![text("body"), text("remove")])),
            ]),
        ),
    );
    let input = Json::object([("type", text("input")), ("id", text("body"))]);
    app.code_message(
        "acme.a",
        &notification(
            "winc/render",
            Json::object([
                ("page", text("outline")),
                ("tab", tab),
                ("nodes", Json::Array(vec![input])),
            ]),
        ),
    );
    app.focus_page_field(id, "body".into());
    app.code_fake_sent("acme.a");
    id
}

/// 停用时保留本地内容，替代进程不能覆盖或保存旧页面。
#[test]
fn disabled_plugin_retains_unsaved_page_without_transferring_ownership() {
    use crate::app::SaveChoice;
    let dir = sample_folder("plugin-page-disable");
    let mut app = app_with_file_page(&dir);
    let id = editable(&mut app, &dir);
    app.edit_field(|field| field.insert("keep"));
    app.code_restart("acme.a");
    app.save_active();
    assert!(app.page_request_pending(id));
    app.config.plugins_enabled = Some(false);
    app.receive_plugins(None);
    app.config.plugins_enabled = Some(true);
    app.code_fake_start("acme.a", "python3 main.py");
    let tab = Json::Number(id.0 as f64);
    app.code_message(
        "acme.a",
        &notification(
            "winc/setDirty",
            Json::object([
                ("page", text("outline")),
                ("tab", tab),
                ("dirty", Json::Bool(false)),
                ("version", Json::Number(12.0)),
            ]),
        ),
    );
    app.code_message(
        "acme.a",
        &notification(
            "winc/render",
            Json::object([("page", text("outline")), ("nodes", Json::Array(vec![]))]),
        ),
    );
    app.save_active();
    assert!(!app.page_request_pending(id));
    assert!(app.editor.document(id).unwrap().is_dirty());
    assert_eq!(app.plugin_page(id).unwrap().inputs[0].field.text(), "keep");
    app.close_tabs(vec![id]);
    app.answer_save_prompt(SaveChoice::Discard);
    assert!(app.editor.document(id).is_none());
    delete_for_test(&dir).unwrap();
}

/// 「打开方式」把文本标签换成页面标签、再换回文本标签，标签都留在原位置。恢复的现场中要换成
/// 已不存在的页面的标签留作文本标签。
#[test]
fn open_with_swaps_in_place_and_a_missing_page_keeps_the_text_tab() {
    let dir = sample_folder("settings-plugin-file-page-swap");
    let mut app = app_with_file_page(&dir);
    let file = dir.join("tool.py");
    app.open_text_path(&file);
    app.open_path(&dir.join("short.rs"));
    let text_doc = app.editor.tabs()[0].id;
    assert_eq!(app.editor.tabs()[0].path.as_deref(), Some(file.as_path()));

    let mut back = text_doc;
    for starting in [true, false] {
        if starting {
            app.code_fake_starting("acme.a");
        } else {
            app.code_fake_start("acme.a", "python3 main.py");
        }
        app.run_open_with(&MenuTarget::Tab(back), 1);
        let page = app.editor.tabs()[0].id;
        assert!(app.plugin_page(page).is_some());
        assert!(app.editor.document(back).is_none());
        assert_eq!(app.editor.tab_count(), 2);
        assert!(app.code_fake_page_grant("acme.a", page));

        app.run_open_with(&MenuTarget::Tab(page), 0);
        let tab = &app.editor.tabs()[0];
        assert_eq!(tab.path.as_deref(), Some(file.as_path()));
        assert!(app.plugin_page(page).is_none() && app.editor.tab_count() == 2);
        back = tab.id;
    }
    let gone = ("acme.a".to_owned(), "gone".to_owned());
    app.wait_for_pages(vec![(back, Some(gone))]);
    assert_eq!(app.editor.tabs()[0].id, back);
    delete_for_test(&dir).unwrap();
}

#[test]
fn opening_a_new_file_page_auto_saves_the_previous_tab() {
    let dir = sample_folder("first-page-auto-save");
    let mut app = app_with_file_page(&dir);
    let source = dir.join("notes.txt");
    std::fs::write(&source, b"old\n").unwrap();
    app.config.auto_save = Some(winc_config::AutoSave::OnFocusChange);
    app.open_path(&source);
    let id = app.editor.active().unwrap().id;
    app.run(winc_editor::Command::Insert("changed ".into()));
    assert!(app.editor.document(id).unwrap().is_dirty());
    app.open_path(&dir.join("tool.py"));
    assert!(app.plugin_page(app.editor.active().unwrap().id).is_some());
    app.wait_for_saves();
    assert_eq!(std::fs::read(&source).unwrap(), b"changed old\n");
    delete_for_test(&dir).unwrap();
}

#[test]
fn restoring_a_plugin_page_does_not_replace_text_during_composition() {
    use winit::event::Ime;

    let dir = sample_folder("restored-page-during-preedit");
    let mut app = app_with_file_page(&dir);
    app.open_text_path(&dir.join("tool.py"));
    let doc = app.editor.active().unwrap().id;
    assert!(app.plugin_page(doc).is_none());
    assert!(!app.editor.document(doc).unwrap().is_dirty());
    app.on_ime(Ime::Preedit("★".into(), None));
    app.on_ime(Ime::Preedit(String::new(), None));
    app.wait_for_pages([(doc, Some(("acme.a".into(), "outline".into())))]);
    assert!(app.plugin_page(doc).is_none());
    app.on_ime(Ime::Commit("★".into()));
    assert_eq!(
        app.editor
            .document(doc)
            .unwrap()
            .text_range(0, 1)
            .as_deref(),
        Some("★")
    );
    delete_for_test(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn file_page_confines_workspace_symlinks_and_plugin_open_file_escalation() {
    use crate::app::plugins::file_pages::OpenOrigin;
    use winc_config::plugin::Permission;

    let dir = sample_folder("plugin-file-page-confinement");
    let outside = sample_folder("plugin-file-page-outside");
    let real_txt = dir.join("notes.txt");
    let ext_py = outside.join("secret.py");
    winc_backend::fs::write(&real_txt, b"plain\n").unwrap();
    winc_backend::fs::write(&ext_py, b"secret\n").unwrap();
    let alias_txt = dir.join("alias.py");
    let escape_py = dir.join("escape.py");
    std::os::unix::fs::symlink(&real_txt, &alias_txt).unwrap();
    std::os::unix::fs::symlink(&ext_py, &escape_py).unwrap();

    let mut app = app_with_file_page(&dir);
    app.code_fake_grants("acme.a", &[Permission::WorkspaceFiles]);

    // 1. 指向 .txt 的 .py 链接按真实目标匹配，不会落入 *.py 文件页。
    app.open_path(&alias_txt);
    assert!(app.plugin_page(app.editor.active().unwrap().id).is_none());

    // 2. 工作区内指向工作区外的链接在缺少 AllFiles 时拒绝进入文件页（含恢复现场）。
    assert!(!app.open_in_file_page(&escape_py, false, OpenOrigin::User));
    app.open_text_path(&escape_py);
    let escaped_doc = app.editor.active().unwrap().id;
    app.wait_for_pages([(escaped_doc, Some(("acme.a".into(), "outline".into())))]);
    assert!(app.plugin_page(escaped_doc).is_none());

    // 3. 插件发起的跳转不能为无文件权限的另一插件新开文件页。
    app.code_fake_grants("acme.a", &[]);
    let tool = dir.join("tool.py");
    assert!(!app.open_in_file_page(&tool, false, OpenOrigin::Plugin));
    assert!(!app.open_in_file_page(&tool, false, OpenOrigin::Checked));
    assert!(app.open_in_file_page(&tool, false, OpenOrigin::User));

    delete_for_test(&dir).unwrap();
    delete_for_test(&outside).unwrap();
}

#[test]
fn open_with_across_split_panes_and_startup_tab_replacement() {
    let dir = sample_folder("plugin-file-page-panes");
    let mut app = app_with_file_page(&dir);

    // 启动时的空白未命名标签在打开首个文件页面时一并替换。
    app.new_file();
    let untitled = app.editor.active().unwrap().id;
    app.startup_file = Some(untitled);
    assert_eq!(app.startup_file_index(), Some(0));
    let file = dir.join("tool.py");
    app.open_path(&file);
    let page = app.editor.active().unwrap().id;
    assert!(app.plugin_page(page).is_some());
    assert!(app.editor.document(untitled).is_none());
    assert_eq!(app.editor.tab_count(), 1);

    // 固定并拆分窗格后切换打开方式：不会在另一窗格残留旧页面标签，且保留固定分组。
    app.open_path(&dir.join("short.rs"));
    app.editor.pin_tab(0, true);
    app.activate_tab(0);
    app.split_editor(winc_editor::panes::Axis::Row);
    assert!(app.editor.panes.elsewhere(page));

    // 已修改的页面不能经「打开方式」再开一份重复的文本标签。
    let id = editable(&mut app, &dir);
    assert_eq!(id, page);
    app.edit_field(|field| field.insert("draft"));
    app.flush_page_inputs();
    assert!(app.editor.document(page).unwrap().is_dirty());
    app.run_open_with(&MenuTarget::Tab(page), 0);
    assert!(app.plugin_page(page).is_some());
    assert!(
        !app.editor
            .documents
            .iter()
            .any(|d| d.path.as_deref() == Some(file.as_path()))
    );

    // 恢复干净状态后切换为文本，两个窗格中都不再保留旧页面。
    app.code_message(
        "acme.a",
        &notification(
            "winc/setDirty",
            Json::object([
                ("page", text("outline")),
                ("tab", Json::Number(page.0 as f64)),
                ("dirty", Json::Bool(false)),
                ("version", Json::Number(99.0)),
            ]),
        ),
    );
    assert!(!app.editor.document(page).unwrap().is_dirty());
    app.run_open_with(&MenuTarget::Tab(page), 0);
    assert!(app.editor.document(page).is_none());
    assert!(app.plugin_page(page).is_none());
    let text_doc = app.editor.active().unwrap();
    assert_eq!(text_doc.path.as_deref(), Some(file.as_path()));
    assert!(text_doc.is_pinned());

    delete_for_test(&dir).unwrap();
}
