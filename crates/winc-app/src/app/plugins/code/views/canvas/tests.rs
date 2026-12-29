//! 请求期间的输入合并，以及隐藏的画布不发出请求。

use super::*;
use winit::event::MouseButton;
use winit::keyboard::{Key, NamedKey};

const PLUGIN: &str = "acme.a";
const NODE: &str = r#"{"type":"canvas","id":"model","version":1,"formats":["rgbaBase64"]}"#;

fn page() -> (App, DocumentId) {
    let mut app = App::for_test(Editor::default(), Config::default());
    app.plugins = Some(Box::default());
    app.code_fake_start(PLUGIN, "test");
    app.code_fake_file_page(PLUGIN, "list", &[]);
    let (doc, _) = app.open_plugin_page(PLUGIN, "list", "model").unwrap();
    let body = format!(r#"{{"method":"winc/render","params":{{"page":"list","nodes":[{NODE}]}}}}"#);
    app.code_message(PLUGIN, &body);
    app.code_fake_sent(PLUGIN);
    (app, doc)
}

fn show(app: &mut App, doc: DocumentId) {
    let spec = declaration(&Json::parse(NODE).unwrap()).unwrap();
    let area = Rect::new(10., 20., 40., 30.);
    app.paint_canvas(doc, &"model".into(), &spec, (area, area, 2.), |_| {});
    app.finish_document_frame();
}

/// 运行一次调度并返回发出的消息。
fn sent(app: &mut App) -> Vec<Json> {
    app.document_tick(Instant::now());
    (app.code_fake_sent(PLUGIN).iter())
        .map(|body| Json::parse(body).unwrap())
        .collect()
}

fn reply(app: &mut App, request: &Json) {
    let id = request.get("id").unwrap().as_number().unwrap();
    let result = r#"{"width":1,"height":1,"data":"AAAA/w=="}"#;
    let body = format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#);
    assert!(app.view_reply(PLUGIN, id as u64, Some(body.into())));
    let views = app.views().unwrap();
    let done = views.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    views.tx.send(done).unwrap();
}

#[test]
fn input_during_a_request_is_merged_without_losing_presses() {
    let (mut app, doc) = page();
    show(&mut app, doc);
    let first = sent(&mut app).remove(0);
    let size = |key| first.get("params").unwrap().get(key).unwrap().as_number();
    assert_eq!((size("width"), size("height")), (Some(80.), Some(60.)));

    let view = app.views().unwrap().canvases[0].view;
    app.pointer.mouse = (15., 25.);
    app.canvas_down(view, MouseButton::Left, 1);
    for x in [20., 90.] {
        app.pointer.mouse.0 = x;
        app.canvas_drag();
    }
    assert!(app.canvas_up(MouseButton::Left));
    app.canvas_scroll(view, (1., 2.));
    app.canvas_scroll(view, (3., 4.));
    app.canvas_zoom(view, 2.);
    app.canvas_zoom(view, 1.5);
    assert!(app.canvas_key(doc, &Key::Named(NamedKey::ArrowLeft)));
    assert!(!app.canvas_key(doc, &Key::Named(NamedKey::Tab)));
    let asks = |m: &Json| m.get("method").unwrap().as_str() == Some("winc/canvasFrame");
    assert!(!sent(&mut app).iter().any(asks));

    reply(&mut app, &first);
    let next = sent(&mut app).into_iter().find(asks).unwrap();
    let events = next.get("params").unwrap().get("events").unwrap();
    let expected = r#"[
        {"type":"down","button":"left","buttons":["left"],"clicks":1,"modifiers":[],"x":5,"y":5},
        {"type":"move","buttons":["left"],"modifiers":[],"x":80,"y":5},
        {"type":"up","button":"left","buttons":[],"modifiers":[],"x":80,"y":5},
        {"type":"wheel","dx":4,"dy":6,"modifiers":[],"x":80,"y":5},
        {"type":"pinch","factor":3,"modifiers":[],"x":80,"y":5},
        {"type":"key","key":"ArrowLeft","modifiers":[]}
    ]"#;
    assert_eq!(events, &Json::parse(expected).unwrap());
}

#[test]
fn a_hidden_canvas_cancels_its_request_and_asks_for_nothing() {
    let (mut app, doc) = page();
    show(&mut app, doc);
    let view = app.views().unwrap().canvases[0].view;
    app.set_canvas_gesture(Some((doc, view, false)));
    assert_eq!(sent(&mut app).len(), 1);
    app.finish_document_frame();
    // 隐藏画布时同步清掉锁存的滚轮手势，避免后续惯性滚动被已隐藏画布吞掉。
    assert_eq!(app.canvas_gesture(), None);
    let cancelled = sent(&mut app);
    assert_eq!(cancelled.len(), 1);
    let method = cancelled[0].get("method").unwrap().as_str();
    assert_eq!(method, Some("$/cancelRequest"));
    app.redraw_canvas(PLUGIN, "list", None, "model");
    assert!(sent(&mut app).is_empty());
    show(&mut app, doc);
    assert_eq!(sent(&mut app).len(), 1);
}

#[test]
fn busy_retry_restore_enforces_event_limit() {
    let (mut app, doc) = page();
    show(&mut app, doc);
    let first = sent(&mut app).remove(0);
    reply(&mut app, &first);
    let _ = sent(&mut app);
    let asks = |m: &Json| m.get("method").and_then(Json::as_str) == Some("winc/canvasFrame");
    let view = app.views().unwrap().canvases[0].view;
    // 先点击画布获得键盘焦点并排空初始点击事件，再填满按键队列测试 BUSY 退避恢复上限。
    app.pointer.mouse = (15., 25.);
    app.canvas_down(view, MouseButton::Left, 1);
    assert!(app.canvas_up(MouseButton::Left));
    let focus_req = sent(&mut app).into_iter().find(asks).unwrap();
    reply(&mut app, &focus_req);
    let _ = sent(&mut app);
    // 塞满一轮独立按键后发出请求，在途期间再塞满新一轮按键。
    for _ in 0..input::EVENTS {
        assert!(app.canvas_key(doc, &Key::Named(NamedKey::ArrowLeft)));
    }
    let second = sent(&mut app).into_iter().find(asks).unwrap();
    for _ in 0..input::EVENTS {
        assert!(app.canvas_key(doc, &Key::Named(NamedKey::ArrowRight)));
    }
    let id = second.get("id").unwrap().as_number().unwrap();
    let busy = format!(
        r#"{{"jsonrpc":"2.0","id":{id},"error":{{"code":{},"message":"busy"}}}}"#,
        host::BUSY
    );
    assert!(app.view_reply(PLUGIN, id as u64, Some(busy.into())));
    let views = app.views().unwrap();
    let done = views.rx.recv_timeout(Duration::from_secs(5)).unwrap();
    views.tx.send(done).unwrap();
    app.document_tick(Instant::now());
    // 退避恢复后重发，队列长度不得突破 `EVENTS` 上限。
    app.document_tick(Instant::now() + Duration::from_secs(1));
    let retry = app
        .code_fake_sent(PLUGIN)
        .into_iter()
        .map(|body| Json::parse(&body).unwrap())
        .find(|m| m.get("method").and_then(Json::as_str) == Some("winc/canvasFrame"))
        .expect("retried frame");
    let events = retry
        .get("params")
        .unwrap()
        .get("events")
        .unwrap()
        .as_array()
        .unwrap();
    assert!(events.len() <= input::EVENTS);
    assert!(app.views().unwrap().canvases.iter().any(|c| c.view == view));
}
