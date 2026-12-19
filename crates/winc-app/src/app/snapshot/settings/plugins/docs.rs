//! 插件的说明文件与更新日志：菜单与插件设置页中的入口、只读的阅读标签、相对地址的限制、
//! 替换确认中的更新日志，以及社区插件仓库的说明。

use winc_editor::Reading;
use winc_i18n::t;

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuEntry};
use crate::app::plugins::{
    CommunityError, MAX_DOC_BYTES, MAX_README_BYTES, confined_path, parse_readme, readme_url,
};
use crate::layout::PluginDoc;

const DOCS: &str = r#"{"id":"acme.docs","name":"Docs","version":"1.0.0","winc":">=0.2.0"}"#;
const BARE: &str = r#"{"id":"acme.bare","name":"Bare","version":"1.0.0","winc":">=0.2.0"}"#;
const SQUARE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"><rect width="8" height="8" fill="red"/></svg>"#;

/// 等待预览的解析和图片读取完成，并绘制一帧。
fn settle(app: &mut App) {
    for _ in 0..4 {
        app.wait_for_markdown();
        paint(app);
    }
}

fn plugin_app(dir: &Path) -> App {
    let mut app = app_with(dir, false);
    app.config.plugins_enabled = Some(true);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(
        dir.join("plugins"),
        &[],
        || true,
    ))));
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    app
}

fn active_text(app: &App) -> String {
    match &app.editor.active().unwrap().reading {
        Some(Reading::Ready(text)) => text.to_string(),
        other => panic!("not a loaded reading tab: {other:?}"),
    }
}

/// 只有不超过 1 MiB 的普通文件出现在菜单中。说明在阅读标签中打开，再次打开时切换到同一个
/// 标签。其中的本地图片和链接只在插件目录之内解析：离开目录的地址解析为空，经过符号链接的
/// 图片不读取。
#[test]
fn plugin_readme_opens_once_and_stays_inside_the_folder() {
    let dir = sample_folder("settings-plugin-docs");
    let root = dir.join("plugins");
    manifest(&root, "acme.bare", BARE);
    manifest(&root, "acme.docs", DOCS);
    let folder = root.join("acme.docs");
    std::fs::create_dir_all(folder.join("img")).unwrap();
    std::fs::write(folder.join("img/in.svg"), SQUARE).unwrap();
    std::fs::write(root.join("outside.svg"), SQUARE).unwrap();
    let readme = "# Docs\n\n![in](img/in.svg)\n\n![out](../outside.svg)\n\n![up](%2e%2e/outside.svg)\n\n\
                  ![link](linked/secret.svg)\n";
    std::fs::write(folder.join("readme"), readme).unwrap();
    std::fs::write(
        folder.join("CHANGELOG.md"),
        vec![b'#'; MAX_DOC_BYTES as usize + 1],
    )
    .unwrap();
    #[cfg(unix)]
    {
        std::fs::create_dir_all(dir.join("secret")).unwrap();
        std::fs::write(dir.join("secret/secret.svg"), SQUARE).unwrap();
        std::os::unix::fs::symlink(dir.join("secret"), folder.join("linked")).unwrap();
        std::os::unix::fs::symlink(folder.join("readme"), root.join("acme.bare/README.md"))
            .unwrap();
    }
    let mut app = plugin_app(&dir);

    // 排序按 id：0 = acme.bare（只有指向别处的符号链接），1 = acme.docs。
    let readme_item = MenuEntry::Item(MenuCommand::ViewPluginReadme, true);
    let docs_menu = app.plugin_menu_entries(&folder);
    assert!(docs_menu.contains(&readme_item));
    assert!(
        !docs_menu
            .iter()
            .any(|entry| matches!(entry, MenuEntry::Item(MenuCommand::ViewPluginChangelog, _)))
    );
    assert!(
        !app.plugin_menu_entries(&root.join("acme.bare"))
            .contains(&readme_item)
    );
    assert!(app.settings.listed.plugin_details_page[0].docs.is_empty());
    assert_eq!(
        app.settings.listed.plugin_details_page[1].docs,
        [PluginDoc::Readme]
    );

    app.open_plugin_doc(&folder, PluginDoc::Readme);
    assert!(!app.settings.open);
    let doc = app.editor.active().unwrap();
    let tab = doc.id;
    assert_eq!(
        doc.name(),
        t!("settings-plugin-readme-title", name = "Docs")
    );
    assert!(doc.readonly && doc.path.is_none() && !doc.can_preview());
    assert_eq!(active_text(&app), readme);

    let base = app.plugin_doc_root().unwrap();
    assert_eq!(base, folder);
    assert_eq!(confined_path(&base, "../outside.svg"), None);
    assert_eq!(confined_path(&base, "%2e%2e/outside.svg"), None);
    assert_eq!(confined_path(&base, "/etc/hosts"), None);
    assert_eq!(confined_path(&base, "C:/Windows/win.ini"), None);
    assert_eq!(confined_path(&base, "img\\..\\..\\outside.svg"), None);
    assert_eq!(
        confined_path(&base, "./img/../img/in.svg#top"),
        Some(folder.join("img").join("in.svg"))
    );
    settle(&mut app);
    let images = &app.preview.markdown.images;
    assert!(images.keys().all(|path| path.starts_with(&folder)));
    assert!(matches!(
        images.get(&folder.join("img").join("in.svg")),
        Some(crate::app::preview::markdown::ImageSlot::Ready { .. })
    ));
    #[cfg(unix)]
    assert!(matches!(
        images.get(&folder.join("linked").join("secret.svg")),
        Some(crate::app::preview::markdown::ImageSlot::Failed)
    ));
    let tabs = app.editor.documents.len();
    app.open_link("../acme.bare/plugin.json");
    app.open_link("linked/secret.svg");
    assert_eq!(app.editor.documents.len(), tabs);
    assert_eq!(app.editor.active().unwrap().id, tab);

    // 切换到另一个标签后再次打开：切换回原来的标签，不新开标签。
    app.open_release_notes(crate::release_notes::Scope::All);
    assert_eq!(app.editor.documents.len(), tabs + 1);
    app.open_settings();
    app.open_plugin_doc(&folder, PluginDoc::Readme);
    assert!(!app.settings.open);
    assert_eq!(app.editor.documents.len(), tabs + 1);
    assert_eq!(app.editor.active().unwrap().id, tab);
    delete_for_test(&dir).unwrap();
}

/// 社区插件的「说明」在阅读标签中打开，原文到达前显示正在读取，测试中不联网。说明中的相对
/// 图片不读取。未能取回时标签中说明，提示与社区插件列表相同的原因。
#[test]
fn community_readme_opens_in_a_reading_tab() {
    let dir = sample_folder("settings-plugin-community-readme");
    std::fs::write(dir.join("logo.svg"), SQUARE).unwrap();
    let mut app = plugin_app(&dir);
    app.load_community_body_for_test(
        br#"{"items":[{"full_name":"acme/winc-zig","html_url":"https://github.com/acme/winc-zig",
        "clone_url":"https://github.com/acme/winc-zig.git"}]}"#,
    );
    assert_eq!(
        readme_url("acme/winc-zig").as_deref(),
        Some("https://api.github.com/repos/acme/winc-zig/readme")
    );
    assert_eq!(readme_url("acme/../x"), None);
    assert_eq!(readme_url("acme/a?b"), None);

    let tabs = app.editor.documents.len();
    app.open_community_readme(0);
    assert!(!app.settings.open);
    let doc = app.editor.active().unwrap();
    let tab = doc.id;
    let title = t!(
        "settings-plugin-community-readme-title",
        repo = "acme/winc-zig"
    );
    assert_eq!(doc.name(), title);
    assert_eq!(doc.reading, Some(Reading::Loading));
    assert_eq!(app.editor.documents.len(), tabs + 1);

    let text = "# Zig\n\n![logo](logo.svg)\n\n![abs](/etc/logo.svg)\n";
    app.community_readme_loaded(tab, parse_readme(text.as_bytes().to_vec()));
    assert_eq!(active_text(&app), text);
    settle(&mut app);
    assert!(app.preview.markdown.images.is_empty());
    app.open_community_readme(0);
    assert_eq!(app.editor.documents.len(), tabs + 1);
    assert_eq!(app.editor.active().unwrap().id, tab);

    assert!(parse_readme(vec![b'#'; MAX_README_BYTES as usize + 1]).is_err());
    assert!(parse_readme(vec![0xff, 0xfe]).is_err());
    let limited = CommunityError::RateLimited {
        without_token: false,
    };
    app.community_readme_loaded(tab, Err(limited));
    assert_eq!(app.editor.active().unwrap().reading, Some(Reading::Failed));
    assert_eq!(
        app.notices.take_text().as_deref(),
        Some(t!("settings-plugin-community-rate-limited"))
    );
    app.run_placeholder_action(crate::app::PlaceholderAction::Retry);
    assert_eq!(app.editor.active().unwrap().reading, Some(Reading::Loading));
    delete_for_test(&dir).unwrap();
}

/// 独立设置窗口中的更新日志、社区插件的说明与介绍、更新后的更新日志都交给编辑窗口打开，
/// 设置窗口保持打开，自己不新开标签。
#[test]
fn standalone_settings_opens_reading_tabs_in_the_editor_window() {
    use crate::app::plugins::PluginDocEvent;
    use crate::winc::{EditorRequest, Request, Winc};

    let dir = sample_folder("settings-reading-tabs-in-editor");
    let mut settings = plugin_app(&dir);
    settings.window.settings_only = true;
    settings.load_community_body_for_test(
        br#"{"items":[{"full_name":"acme/winc-zig","html_url":"https://github.com/acme/winc-zig",
        "clone_url":"https://github.com/acme/winc-zig.git"}]}"#,
    );
    let mut winc = Winc::new(None, None);
    let editor = winc.add_detached(blank_app(false));
    let settings_key = winc.add_detached(settings);

    let app = winc.app(settings_key);
    app.settings_open_release_notes();
    app.open_community_readme(0);
    app.open_community_overview(0);
    let text: Arc<str> = Arc::from("# 1.1.0\n");
    app.plugin_doc_event(PluginDocEvent::Changelog {
        title: "Zig changelog".to_owned(),
        text: text.clone(),
        sequenced: false,
    });
    assert!(app.settings.open && !app.window.hidden);
    assert!(app.editor.documents.iter().all(|doc| doc.reading.is_none()));
    assert!(app.release_notes.tab.is_none());

    let (requests, _) = winc.settle_for_test();
    let expected = [
        EditorRequest::ReleaseNotes,
        EditorRequest::CommunityReadme(
            "acme/winc-zig".to_owned(),
            "https://github.com/acme/winc-zig".to_owned(),
        ),
        EditorRequest::CommunityOverview(
            "acme/winc-zig".to_owned(),
            "https://github.com/acme/winc-zig".to_owned(),
        ),
        EditorRequest::Changelog("Zig changelog".to_owned(), text),
    ];
    let requests: Vec<_> = requests
        .into_iter()
        .filter_map(|request| match request {
            Request::InEditor(request) => Some(request),
            _ => None,
        })
        .collect();
    assert_eq!(requests, expected);
    for request in requests {
        winc.run_in_editor(editor, request);
    }

    let app = winc.app(settings_key);
    assert!(app.settings.open && !app.window.hidden);
    assert!(app.editor.documents.iter().all(|doc| doc.reading.is_none()));
    let titles = [
        t!("workspace-release-notes-title").to_owned(),
        t!(
            "settings-plugin-community-readme-title",
            repo = "acme/winc-zig"
        ),
        t!(
            "settings-plugin-community-overview-title",
            repo = "acme/winc-zig"
        ),
        "Zig changelog".to_owned(),
    ];
    let app = winc.app(editor);
    let opened: Vec<_> = (app.editor.documents.iter())
        .filter(|doc| doc.reading.is_some())
        .map(|doc| doc.name().into_owned())
        .collect();
    assert_eq!(opened, titles);
    assert_eq!(active_text(app), "# 1.1.0\n");
    delete_for_test(&dir).unwrap();
}
