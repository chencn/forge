//! 插件语法的加载、着色、更新和诊断测试。

use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use winc_backend::fs;
use winc_syntax::{LanguageRegistry, LanguageStatus, TokenKind};

use super::*;

const VERSION: &str = "1.0.0";

fn enable(app: &mut App, ids: &[&str], catalog: Arc<PluginCatalog>) {
    app.config.plugins_enabled = Some(true);
    for id in ids {
        app.config.plugins_active.insert((*id).to_owned(), true);
        let development = catalog.development_folder(id);
        let key = winc_config::ApprovalKey { id, development };
        app.state.approve_plugin(key, VERSION, &[]);
    }
    app.receive_plugins(Some(catalog));
}

fn notifications(registry: &LanguageRegistry) -> Receiver<()> {
    let (send, receive) = mpsc::channel();
    registry.set_waker(move || {
        let _ = send.send(());
    });
    receive
}

fn wait_for_worker(app: &mut App, receive: &Receiver<()>) {
    receive.recv_timeout(Duration::from_secs(4)).unwrap();
    app.frame.dirty = false;
    app.plugin_syntax_changed();
    assert!(app.frame.dirty);
}

fn tokens(app: &mut App, line: usize) -> Vec<TokenKind> {
    let doc = app.editor.active_mut().unwrap();
    let text = doc.text().rope().unwrap().clone();
    let mut tokens = Vec::new();
    doc.highlighter.tokens(&text, line, &mut tokens);
    tokens.into_iter().map(|token| token.kind).collect()
}

#[test]
fn plugin_highlighting_problems_keep_languages_available_as_plain_text() {
    let dir = search_folder("plugin-highlight-problems");
    let root = dir.join("plugins");
    let folder = root.join("problems");
    manifest(
        &root,
        "problems",
        r#"{
        "id":"problems","name":"Problems","version":"1.0.0","winc":">=0.2.0",
        "contributes":{"languages":[
            {"id":"bad-parse","extensions":["badparse"],"grammar":"syntax/parse.syntax"},
            {"id":"escaped","grammar":"../outside.syntax"},
            {"id":"missing","grammar":"missing.syntax"},
            {"id":"mismatch","grammar":"mismatch.syntax"},
            {"id":"inheriting","grammar":"parent.syntax"},
            {"id":"cyclic","grammar":"cycle.syntax"},
            {"id":"compile","grammar":"compile.syntax"},
            {"id":"too-large","grammar":"large.syntax"}
        ]}
    }"#,
    );
    fs::create_dir_all(folder.join("syntax")).unwrap();
    for (file, grammar) in [
        (
            "syntax/parse.syntax",
            "language bad-parse\nmode code\nunknown directive\n",
        ),
        (
            "mismatch.syntax",
            "language different\nmode code\n  /name/ keyword\n",
        ),
        ("parent.syntax", "language inheriting\nextends absent\n"),
        ("cycle.syntax", "language cyclic\nextends cyclic\n"),
        (
            "compile.syntax",
            "language compile\nmode code\n  /n(?=a)/ keyword\n",
        ),
    ] {
        fs::write(folder.join(file), grammar.as_bytes()).unwrap();
    }
    fs::write(
        folder.join("large.syntax"),
        vec![b'x'; winc_syntax::runtime::MAX_DEFINITION_BYTES + 1],
    )
    .unwrap();
    fs::write(
        root.join("outside.syntax"),
        b"language escaped\nmode code\n  /name/ type\n",
    )
    .unwrap();
    let file = dir.join("example.badparse");
    fs::write(&file, b"name\n").unwrap();

    let mut app = app_with(&file, false);
    enable(
        &mut app,
        &["problems"],
        Arc::new(PluginCatalog::load(root, &[], || true)),
    );
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    let problems = &app.settings.listed.plugin_details_page[0].problems;
    let missing = t!("settings-plugin-file-missing", path = "missing.syntax");
    for evidence in [
        "syntax/parse.syntax:3:",
        missing.as_str(),
        "mismatch.syntax:1:",
        "parent.syntax:2:",
        "cycle.syntax:2:",
        "large.syntax:1:",
    ] {
        assert!(
            plugin_has_problem(&app, 0, evidence),
            "{evidence}: {problems:?}"
        );
    }
    let registry = app.plugin_registry().unwrap().clone();
    assert_eq!(
        app.editor.active().unwrap().highlighter.language().id,
        "bad-parse"
    );
    assert!(tokens(&mut app, 0).is_empty());
    for id in [
        "escaped",
        "missing",
        "mismatch",
        "inheriting",
        "cyclic",
        "too-large",
    ] {
        assert!(app.editor.find_language(id).is_some());
        assert_eq!(registry.status(id), LanguageStatus::Missing);
    }

    let wake = notifications(&registry);
    app.use_language(app.editor.find_language("compile").unwrap());
    assert!(!plugin_has_problem(&app, 0, "compile.syntax:3:"));
    assert!(tokens(&mut app, 0).is_empty());
    wait_for_worker(&mut app, &wake);
    assert!(plugin_has_problem(&app, 0, "compile.syntax:3:"));
    assert!(tokens(&mut app, 0).is_empty());
    delete_for_test(&dir).unwrap();
}

#[cfg(unix)]
#[test]
fn plugin_highlighting_rejects_a_link_outside_the_plugin_folder() {
    let dir = search_folder("plugin-highlight-link");
    let root = dir.join("plugins");
    manifest(
        &root,
        "linked",
        r#"{
        "id":"linked","name":"Linked","version":"1.0.0","winc":">=0.2.0",
        "contributes":{"languages":[{"id":"linked","grammar":"link.syntax"}]}
    }"#,
    );
    let outside = dir.join("outside.syntax");
    fs::write(&outside, b"language linked\nmode code\n  /name/ keyword\n").unwrap();
    std::os::unix::fs::symlink(outside, root.join("linked/link.syntax")).unwrap();
    let mut app = app_with(&dir, false);
    enable(
        &mut app,
        &["linked"],
        Arc::new(PluginCatalog::load(root, &[], || true)),
    );
    assert!(app.editor.find_language("linked").is_some());
    assert!(app.plugin_registry().is_none());
    assert!(plugin_has_problem(&app, 0, "link.syntax:1:"));
    delete_for_test(&dir).unwrap();
}

#[test]
fn a_plugin_language_extending_a_built_in_language_uses_its_highlighting() {
    let dir = search_folder("plugin-highlight-extends");
    let root = dir.join("plugins");
    manifest(
        &root,
        "processing",
        r#"{
        "id":"processing","name":"Processing","version":"1.0.0","winc":">=0.2.0",
        "contributes":{"languages":[
            {"id":"processing","name":"Processing","extends":"java","extensions":["pde"]}
        ]}
    }"#,
    );
    let file = dir.join("sketch.pde");
    fs::write(&file, b"public class Sketch {}\n").unwrap();

    let mut app = app_with(&file, false);
    enable(
        &mut app,
        &["processing"],
        Arc::new(PluginCatalog::load(root, &[], || true)),
    );
    let language = app.editor.active().unwrap().highlighter.language();
    assert_eq!(language.id, "processing");
    assert!(app.plugin_registry().is_none());
    assert!(tokens(&mut app, 0).contains(&TokenKind::Keyword));
    delete_for_test(&dir).unwrap();
}
