//! 定义应答在目标已打开、待加载及尚未打开时的导航测试。

use winc_config::Config;
use winc_editor::Editor;
use winc_lsp::{Location, Position, PositionEncoding, Range, Response};

use super::*;

fn test_server() -> ServerKey {
    ServerKey {
        root: "/work".into(),
        program: "server".into(),
        args: Vec::new(),
        options: None,
        user_options: None,
        env: Vec::new(),
        overrides: Vec::new(),
        plugin_env: false,
        project: None,
    }
}

fn definition(app: &mut App, path: &Path, range: Range) {
    let uri = winc_lsp::file_uri(path).unwrap();
    app.lsp_navigation_result(
        test_server(),
        Goal::Definition,
        "main".into(),
        0,
        PositionEncoding::Utf16,
        Ok(Response::Definition(vec![Location {
            uri,
            range,
            selection: range,
            origin: None,
        }])),
    );
}

fn span(line: usize, start: usize, end: usize) -> Range {
    Range {
        start: Position {
            line,
            character: start,
        },
        end: Position {
            line,
            character: end,
        },
    }
}

#[test]
fn lsp_definition_loads_a_pending_target() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("source.rs");
    let target = dir.path().join("target.rs");
    std::fs::write(&source, "fn caller() { main(); }").unwrap();
    std::fs::write(&target, "\n".repeat(846) + "/*😀*/ fn main() {}\n").unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.open_path(&source);
    let index = app.editor.open_pending(&target);
    let doc = &app.editor.documents[index];
    assert!(doc.is_pending());
    let path = doc.path.clone().unwrap();
    let id = doc.id;

    definition(&mut app, &path, span(846, 10, 14));

    let doc = app.editor.active().unwrap();
    assert_eq!(doc.id, id);
    assert!(!doc.is_pending());
    let selection = doc.selection;
    assert_eq!(doc.text().pos_to_line_col(selection.from()), (846, 9));
    assert_eq!(
        doc.text_range(selection.from(), selection.to()).unwrap(),
        "main"
    );
}

#[test]
fn lsp_definition_checks_the_target_line_after_opening_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("target.rs");
    std::fs::write(&file, "fn main() {}").unwrap();
    let path = winc_config::files::canonicalize(&file).unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());

    definition(&mut app, &path, span(846, 0, 4));

    let doc = app.editor.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some(path.as_path()));
    assert_eq!(doc.selection.head, 0);
}

#[test]
fn lsp_supertypes_jumps_to_single_target_and_lists_multiple() {
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child.ts");
    let base = dir.path().join("base.ts");
    std::fs::write(&child, "class Child extends Base implements Reader {}").unwrap();
    std::fs::write(&base, "interface Base {}\ninterface Reader {}\n").unwrap();
    let base_path = winc_config::files::canonicalize(&base).unwrap();
    let base_uri = winc_lsp::file_uri(&base_path).unwrap();
    let mut app = App::for_test(Editor::default(), Config::default());
    app.open_path(&child);

    let loc = |uri: &str, range, selection| Location {
        uri: uri.into(),
        range,
        selection,
        origin: None,
    };
    let send = |app: &mut App, places| {
        app.lsp_navigation_result(
            test_server(),
            Goal::Symbol(NavigationKind::Supertypes),
            "Child".into(),
            0,
            PositionEncoding::Utf16,
            Ok(Response::Interactive(
                winc_lsp::InteractiveResponse::Locations(places),
            )),
        );
    };

    // 单个父级类型直接跳转并选中其名称。
    send(
        &mut app,
        vec![loc(&base_uri, span(0, 0, 17), span(0, 10, 14))],
    );
    let doc = app.editor.active().unwrap();
    assert_eq!(doc.path.as_deref(), Some(base_path.as_path()));
    assert_eq!(
        doc.text_range(doc.selection.from(), doc.selection.to())
            .unwrap(),
        "Base"
    );

    // 多个父级类型在位置列表中展示。
    send(
        &mut app,
        vec![
            loc(&base_uri, span(0, 0, 17), span(0, 10, 14)),
            loc(&base_uri, span(1, 0, 19), span(1, 10, 16)),
        ],
    );
    let places = app.overlays.picker.places.as_ref().unwrap();
    assert_eq!(places.kind, PlacesKind::Supertypes);
    assert_eq!(places.items.len(), 2);

    // 仅返回光标自身位置时不原地静默跳转，改为清空并提示未找到。
    app.open_path(&child);
    app.jump_to(0, 7, 0);
    let child_path = winc_config::files::canonicalize(&child).unwrap();
    let child_uri = winc_lsp::file_uri(&child_path).unwrap();
    send(
        &mut app,
        vec![loc(&child_uri, span(0, 0, 46), span(0, 6, 11))],
    );
    assert_eq!(
        app.editor.active().unwrap().path.as_deref(),
        Some(child_path.as_path())
    );
    assert!(app.jumps.name_hint.is_some());
}

/// 回归 #1774：C/C++ 头文件与源文件可在同目录及 `include`/`src` 对应目录之间互相切换；
/// 非 C/C++ 文件不生成候选。
#[test]
fn header_source_candidates_cover_same_dir_and_include_src_pairs() {
    let from_header = header_source_candidates(Path::new("/proj/include/net/socket.hpp"));
    assert!(from_header.contains(&PathBuf::from("/proj/include/net/socket.cpp")));
    assert!(from_header.contains(&PathBuf::from("/proj/src/net/socket.cpp")));

    let from_source = header_source_candidates(Path::new("/proj/src/net/socket.cpp"));
    assert!(from_source.contains(&PathBuf::from("/proj/src/net/socket.hpp")));
    assert!(from_source.contains(&PathBuf::from("/proj/include/net/socket.hpp")));

    assert!(header_source_candidates(Path::new("/proj/src/main.rs")).is_empty());
}

/// 回归 #1795：查找引用遵循 `files.exclude`，跳转定义仍保留被排除文件。
#[test]
fn references_respect_files_exclude_while_definitions_keep_excluded_targets() {
    let dir = tempfile::tempdir().unwrap();
    let root = winc_config::files::canonicalize(dir.path()).unwrap();
    let main_go = root.join("main.go");
    let pb_go = root.join("api.pb.go");
    std::fs::write(
        &main_go,
        "package main\nfunc Foo() {}\nfunc main() { Foo() }\n",
    )
    .unwrap();
    std::fs::write(&pb_go, "package main\nfunc generated() { Foo() }\n").unwrap();

    let config = Config {
        files_exclude: Some(vec!["*.pb.go".to_owned()]),
        ..Config::default()
    };
    let mut app = App::for_test(Editor::default(), config);
    app.open_folder_now(&root);
    app.open_path(&main_go);

    let main_uri = winc_lsp::file_uri(&main_go).unwrap();
    let pb_uri = winc_lsp::file_uri(&pb_go).unwrap();
    let loc = |uri: &str, line: usize, start: usize, end: usize| Location {
        uri: uri.to_owned(),
        range: span(line, start, end),
        selection: span(line, start, end),
        origin: None,
    };

    // 查找引用：过滤掉 `api.pb.go`，仅保留 `main.go` 中的两处引用。
    app.lsp_navigation_result(
        test_server(),
        Goal::References,
        "Foo".to_owned(),
        0,
        PositionEncoding::Utf16,
        Ok(Response::References(vec![
            loc(&main_uri, 1, 5, 8),
            loc(&main_uri, 2, 14, 17),
            loc(&pb_uri, 1, 19, 22),
        ])),
    );
    let places = app.overlays.picker.places.as_ref().unwrap();
    assert_eq!(places.items.len(), 2);
    assert!(places.items.iter().all(|p| p.path == main_go));

    // 跳转定义：被 `files.exclude` 排除的生成文件仍可跳转。
    app.lsp_navigation_result(
        test_server(),
        Goal::Definition,
        "generated".to_owned(),
        0,
        PositionEncoding::Utf16,
        Ok(Response::Definition(vec![loc(&pb_uri, 1, 5, 14)])),
    );
    assert_eq!(
        app.editor.active().and_then(|d| d.path.as_deref()),
        Some(pb_go.as_path())
    );
}
