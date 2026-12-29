//! 在消息投递与解码完成之间插入保存确认。

use super::*;
use annotations::{History, Operation};
const PLUGIN: &str = "acme.a";

const NODE: &str = r#"{"type":"documentView","id":"ink","height":320,"version":1,"formats":["rgbaBase64"],"features":["annotations"],"tools":[{"kind":"text"}]}"#;

#[test]
fn older_ink_confirmation_does_not_discard_a_new_version() {
    let (mut app, doc) = page();
    let view = app.views().unwrap().mounts[0].view;
    app.views_mut().unwrap().mounts[0].shown = true;
    app.page_dirty(PLUGIN, "list", doc, true, (Some(1), None), None);
    let bar = &mut app.views_mut().unwrap().mounts[0]
        .edit
        .as_mut()
        .unwrap()
        .bar;
    bar.dirty = true;
    bar.busy = false;
    bar.locked = false;
    let revert = super::super::annotations::Button::Revert;
    app.ink_button(doc, view, revert, None);
    let old = app.notices.top().unwrap().action.clone().unwrap();
    app.page_dirty(PLUGIN, "list", doc, true, (Some(2), None), None);
    assert_eq!(
        app.views().unwrap().mounts[0]
            .edit
            .as_ref()
            .unwrap()
            .history
            .version,
        2
    );
    app.perform_notice_action(old);
    assert!(
        app.views().unwrap().mounts[0]
            .edit
            .as_ref()
            .unwrap()
            .revert
            .is_none()
    );
}

fn page() -> (App, DocumentId) {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start(PLUGIN, "test");
    app.code_fake_file_page(PLUGIN, "list", &["*.py"]);
    let path = std::env::temp_dir().join("ink.py");
    let (doc, _) = app
        .open_page_tab(PLUGIN, "list", Some(&path), "ink")
        .unwrap();
    let node = NODE;
    app.code_message(
        PLUGIN,
        &format!(r#"{{"method":"winc/render","params":{{"page":"list","nodes":[{{"type":"input","id":"cell"}},{node}]}}}}"#),
    );
    let spec = declaration(&Json::parse(node).unwrap(), |_| None).unwrap();
    app.paint_document(
        doc,
        &"ink".into(),
        &spec,
        (Rect::default(), Rect::default(), 1.),
        |_, _| {},
    )
    .unwrap();
    let m = &mut app.views_mut().unwrap().mounts[0];
    m.book = Book::read(
        &Json::parse(r#"{"pages":[{"width":600,"height":800}]}"#).unwrap(),
        &spec,
    );
    m.origin = Some(Default::default());
    m.edit = Some(Box::new(EditorState::new(
        spec.tools.unwrap(),
        History::default(),
        true,
    )));
    app.sync_ink(doc, 0, false);
    (app, doc)
}

/// 窗格宽度不同时，首个批注落点和两组图块均属于同一个快照。
#[test]
fn pane_switch_preserves_ink_coordinates_and_both_tile_sizes() {
    let (mut app, doc) = page();
    let first = app.editor.panes.focused;
    let spec = app.views().unwrap().mounts[0].spec.clone();
    let draw = |app: &mut App, x, width| {
        let area = Rect::new(x, 0., width, 320.);
        app.paint_document(doc, &"ink".into(), &spec, (area, area, 1.), |_, _| {})
            .unwrap();
    };
    draw(&mut app, 0., 364.);
    app.editor.split(winc_editor::panes::Axis::Row).unwrap();
    app.select_document_pane();
    draw(&mut app, 364., 664.);
    app.finish_document_frame();
    assert!(app.switch_pane(first));
    let views = app.views().unwrap();
    assert_eq!(views.mounts.len(), 1);
    let m = &views.mounts[0];
    assert_eq!(app.under(doc, (82., 82.)), Some(m.view));
    assert_eq!(m.point((82., 82.)), Some((0, 100., 100.)));
    for width in [300, 600] {
        assert!(
            m.raster
                .wanted
                .iter()
                .any(|d| d.tile.size[0] == width && d.tile.snapshot == m.snapshot)
        );
    }
}

fn send(app: &mut App, version: u64) -> u64 {
    let mut views = app.plugins.as_mut().unwrap().code.views.take().unwrap();
    assert!(views.start(app, 0, Kind::Edit(version, 1), Instant::now()));
    let id = views.jobs[0].id;
    app.plugins.as_mut().unwrap().code.views = Some(views);
    id
}

fn finish(app: &mut App) {
    let mut views = app.plugins.as_mut().unwrap().code.views.take().unwrap();
    let (token, done) = views.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    views.complete(app, token, done);
    app.plugins.as_mut().unwrap().code.views = Some(views);
}

#[test]
fn saved_undo_stays_dirty_on_either_side_of_decode_completion() {
    for (before, delayed) in [(true, true), (false, true), (true, false), (false, false)] {
        let (mut app, doc) = page();
        app.page_dirty(PLUGIN, "list", doc, true, (Some(1), None), None);
        let e = app.views_mut().unwrap().mounts[0].edit.as_mut().unwrap();
        assert!(e.push(Operation {
            kind: "undo",
            index: 0,
            mark: None,
            delta: (0., 0.)
        }));
        let id = send(&mut app, 1);
        if before {
            app.page_dirty(PLUGIN, "list", doc, false, (Some(2), None), None);
        }
        let reply = r#"{"jsonrpc":"2.0","result":{"sequence":1,"version":2,"dirty":false,"canUndo":false,"canRedo":true,"changes":[]}}"#;
        assert!(app.view_reply(PLUGIN, id, Some(reply.into())));
        if !before {
            app.page_dirty(PLUGIN, "list", doc, false, (Some(2), None), None);
        }
        if !delayed {
            finish(&mut app)
        }
        app.views_mut().unwrap().saved(doc, 1, &Default::default());
        app.page_dirty(PLUGIN, "list", doc, true, (Some(2), None), None);
        if delayed {
            finish(&mut app)
        }
        assert!(app.editor.document(doc).unwrap().is_dirty());
        let e = app.views().unwrap().mounts[0].edit.as_ref().unwrap();
        assert!(e.queue.is_empty() && e.history.version == 2 && e.history.dirty);
    }
}

#[test]
fn exit_preserves_fields_and_annotations_on_either_side_of_decode() {
    let accepted = |version| {
        format!(
            r#""result":{{"sequence":1,"version":{version},"dirty":true,"canUndo":true,"canRedo":false,"changes":[]}}"#
        )
    };
    for (fields, delayed, response, pending) in [
        (false, true, accepted(1), false),
        (true, false, accepted(2), false),
        (false, false, String::new(), true),
        (
            false,
            true,
            r#""error":{"code":-32005,"message":"busy"}"#.into(),
            true,
        ),
        (true, true, r#""result":{}"#.into(), true),
    ] {
        let (mut app, doc) = page();
        let version = u64::from(fields);
        if fields {
            app.page_dirty(
                PLUGIN,
                "list",
                doc,
                true,
                (Some(version), Some(Arc::from("field=value"))),
                None,
            );
        }
        let e = app.views_mut().unwrap().mounts[0].edit.as_mut().unwrap();
        let mut mark = e.bar.tools[0].mark();
        mark.kind = "rectangle";
        mark.rect = [10., 20., 30., 40.];
        assert!(e.push(Operation {
            kind: "add",
            index: 0,
            mark: Some(Arc::new(mark)),
            delta: (0., 0.),
        }));
        app.mark_page_unsaved(doc);
        let id = send(&mut app, version);
        if !response.is_empty() {
            app.code_message(
                PLUGIN,
                &format!(r#"{{"jsonrpc":"2.0","id":{id},{response}}}"#),
            );
            if !delayed {
                finish(&mut app);
            }
        }
        app.plugins
            .as_mut()
            .unwrap()
            .code
            .running
            .get_mut(PLUGIN)
            .unwrap()
            .phase = Phase::Draining;
        app.code_fake_stop(PLUGIN);
        if delayed {
            finish(&mut app);
        }
        let p = app.plugin_page(doc).unwrap();
        let text = p.recovery_text().unwrap();
        assert!(p.detached() && p.recoverable());
        assert_eq!(text.starts_with("field=value\n"), fields);
        assert_eq!(text.matches("rectangle").count(), 1);
        assert_eq!(text.contains(r#""pending":true"#), pending);
    }
}

const PREVIEW: &str =
    r#"{"type":"documentView","id":"out","height":320,"version":1,"formats":["rgbaBase64"]}"#;

/// 登记一个跟随源文档的视图，每次排版只有一页。
fn preview() -> (App, DocumentId) {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start(PLUGIN, "test");
    app.code_fake_file_page(PLUGIN, "list", &[]);
    let (doc, _) = app.open_plugin_page(PLUGIN, "list", "out").unwrap();
    app.code_message(
        PLUGIN,
        &format!(r#"{{"method":"winc/render","params":{{"page":"list","nodes":[{PREVIEW}]}}}}"#),
    );
    show(&mut app, doc);
    app.views_mut().unwrap().mounts[0].live = Some(Box::new(live::Live::new(doc)));
    (app, doc)
}

/// 绘制一帧，返回各个图块的首字节。
fn show(app: &mut App, doc: DocumentId) -> Vec<u8> {
    let spec = declaration(&Json::parse(PREVIEW).unwrap(), |_| None).unwrap();
    let area = Rect::new(0., 0., 364., 320.);
    let mut seen = Vec::new();
    app.paint_document(doc, &"out".into(), &spec, (area, area, 1.), |_, p| {
        if let Paint::Pixels(p) = p {
            seen.push(p.rgba[0]);
        }
    })
    .unwrap();
    app.finish_document_frame();
    seen
}

fn lay_out(app: &mut App, pages: &str) {
    let mut views = app.plugins.as_mut().unwrap().code.views.take().unwrap();
    assert!(views.start(app, 0, Kind::Layout, Instant::now()));
    let id = views.jobs.last().unwrap().id;
    app.plugins.as_mut().unwrap().code.views = Some(views);
    let body = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{{"pages":[{pages}]}}}}"#);
    assert!(app.view_reply(PLUGIN, id, Some(body.into())));
    finish(app);
}

/// 完成最多 `count` 个图块请求，像素的每个字节均为 `value`。
fn fill(app: &mut App, count: usize, value: u8) {
    let v = app.views_mut().unwrap();
    let wanted = v.mounts[0].raster.wanted.iter().take(count);
    for tile in wanted.map(|d| d.tile).collect::<Vec<_>>() {
        let pixels = winc_preview::image::Pixels {
            width: tile.rect[2],
            height: tile.rect[3],
            rgba: vec![value; tile.bytes()],
        };
        assert!(v.cache.insert(tile, pixels));
    }
}

/// 新版本的可见图块齐全后一次替换旧画面，有图块无法绘制时不停留在旧画面。
#[test]
fn a_new_version_replaces_the_old_one_at_once() {
    const PAGE: &str = r#"{"width":600,"height":800}"#;
    let (mut app, doc) = preview();
    lay_out(&mut app, PAGE);
    show(&mut app, doc);
    fill(&mut app, 64, 1);
    let old = show(&mut app, doc);
    assert!(old.len() > 2 && old.iter().all(|&v| v == 1));

    lay_out(&mut app, PAGE);
    let new = vec![2; old.len()];
    let mut now = show(&mut app, doc);
    assert_eq!(now, old);
    while !app.views().unwrap().mounts[0].raster.wanted.is_empty() {
        fill(&mut app, 1, 2);
        now = show(&mut app, doc);
        assert!(now == old || now == new, "{now:?}");
    }
    assert_eq!(now, new);

    lay_out(&mut app, PAGE);
    show(&mut app, doc);
    fill(&mut app, 2, 3);
    assert_eq!(show(&mut app, doc), new);
    let m = &mut app.views_mut().unwrap().mounts[0];
    let tile = m.raster.wanted[0].tile;
    m.raster.reject(tile, Instant::now());
    assert!(show(&mut app, doc).contains(&3));
}
