//! 插件选择列表的输入保护和应答。

use std::time::Instant;

use super::*;

/// 取出插件 `acme.a` 收到的标识为 `id` 的应答的结果。
fn result_of(app: &mut App, id: &str) -> Option<Json> {
    (app.code_fake_sent("acme.a").iter())
        .filter_map(|body| Json::parse(body))
        .find(|reply| reply.get("id") == Some(&text(id)))
        .and_then(|reply| reply.get("result").cloned())
}

/// 筛选之后选中的项按它在请求中的序号应答，应答带着请求的标识。用户关掉列表时应答 `null`。
#[test]
fn a_pick_replies_with_the_index_in_the_request() {
    let dir = sample_folder("settings-plugin-code-pick");
    let mut app = app_with_plugin(&dir);
    let item = |label: &str| Json::object([("label", text(label))]);
    let items = Json::Array(vec![item("alpha"), item("beta"), item("gamma")]);
    let params = Json::object([("title", text("Choose")), ("items", items.clone())]);
    let pick = request(text("background"), "winc/showPick", params.clone());
    app.code_message("acme.a", &pick);
    assert!(!app.overlays.picker.open);
    app.start_new_entry(false);
    app.edit_field(|field| field.insert("unfinished"));
    app.code_interacted("acme.a");
    app.code_message("acme.a", &pick);
    assert!(!app.overlays.picker.open);
    assert_eq!(
        app.panels.name_input.as_ref().unwrap().field.text(),
        "unfinished"
    );
    app.close_name_input();
    app.code_interacted("acme.a");
    app.code_message("acme.a", &request(text("p1"), "winc/showPick", params));
    assert!(app.overlays.picker.open && app.overlays.picker.plugin().is_some());
    app.overlays.picker.input.set_text("gam");
    app.picker_refresh();
    app.picker_accept();
    let index = Json::object([("index", Json::Number(2.0))]);
    assert_eq!(result_of(&mut app, "p1"), Some(index));
    assert!(!app.overlays.picker.open);

    let params = Json::object([("title", text("Again")), ("items", items)]);
    app.code_message("acme.a", &request(text("p2"), "winc/showPick", params));
    app.close_picker();
    app.code_tick(Instant::now());
    let dismissed = Json::object([("index", Json::Null)]);
    assert_eq!(result_of(&mut app, "p2"), Some(dismissed));
    delete_for_test(&dir).unwrap();
}

#[test]
fn stopping_the_process_dismisses_its_input_prompt() {
    let dir = sample_folder("settings-plugin-code-input-stop");
    let mut app = app_with_plugin(&dir);
    let params = Json::object([("title", text("Name"))]);
    app.code_interacted("acme.a");
    app.code_message("acme.a", &request(text("input"), "winc/showInput", params));
    assert!(app.overlays.plugin_input.is_some());

    app.code_fake_stop("acme.a");
    app.code_tick(Instant::now());
    assert!(app.overlays.plugin_input.is_none());
    delete_for_test(&dir).unwrap();
}

#[test]
fn old_plugin_input_composition_does_not_write_into_a_new_dialog() {
    use winit::event::Ime;
    let dir = sample_folder("settings-plugin-input-composition-owner");
    let mut app = app_with_plugin(&dir);
    let open = |app: &mut App, id, value| {
        app.code_interacted("acme.a");
        let params = Json::object([("title", text("Name")), ("value", text(value))]);
        app.code_message("acme.a", &request(text(id), "winc/showInput", params));
        assert!(app.overlays.plugin_input.is_some());
    };
    open(&mut app, "first", "A");
    app.on_ime(Ime::Preedit("旧".into(), None));
    app.on_ime(Ime::Preedit(String::new(), None));
    app.close_plugin_input();
    app.code_tick(Instant::now());
    open(&mut app, "second", "B");
    app.on_ime(Ime::Commit("旧".into()));
    assert_eq!(
        app.overlays.plugin_input.as_ref().unwrap().fields[0]
            .text
            .text(),
        "B"
    );
    delete_for_test(&dir).unwrap();
}
