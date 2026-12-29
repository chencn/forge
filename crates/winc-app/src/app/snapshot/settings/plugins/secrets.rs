//! 插件机密设置与机密输入：保存位置、设置页的显示、命令的环境变量、输出遮盖和移除插件。

use winc_config::plugin::Permission;
use winc_editor::shell::BackgroundOutput;

use super::*;
use crate::app::plugins::secrets::{self, DOTS};
use crate::credentials;
use winc_layout::PluginInputPart;

const TOKEN: Setting = Setting::PluginValue(0, 0, SettingType::Secret, SettingsPage::Plugins);
const SPARE: Setting = Setting::PluginValue(0, 2, SettingType::Secret, SettingsPage::Plugins);

/// 在 `dir` 中安装并启用标识为 `id` 的插件：两项机密设置、一项普通设置、一项机密输入，命令
/// `check` 在环境变量中引用设置，命令 `login` 引用输入。
fn secret_app(dir: &Path, id: &str) -> App {
    let root = dir.join("plugins");
    manifest(
        &root,
        "secret",
        &format!(
            r#"{{
                "id":"{id}","name":"Secret Tools","version":"1.0.0","winc":">=0.2.0",
                "permissions":["process"],
                "contributes":{{
                    "settings":[
                        {{"key":"token","title":"API token","type":"secret"}},
                        {{"key":"region","title":"Region","type":"string","default":"eu"}},
                        {{"key":"spare","title":"Spare key","type":"secret"}}
                    ],
                    "inputs":[{{"key":"otp","title":"One-time code","type":"secret"}}],
                    "commands":[
                        {{"id":"check","title":"Check","command":"tool","in":"background",
                          "env":{{"AUTH":"Bearer ${{setting:token}}","SPARE":"${{setting:spare}}",
                                  "REGION":"${{setting:region}}"}},
                          "problemPattern":{{"regexp":"^([^:]+):(\\d+): (.*)$",
                                             "file":1,"line":2,"message":3}}}},
                        {{"id":"login","title":"Log in","command":"tool","in":"background",
                          "env":{{"OTP":"${{input:otp}}"}}}}
                    ]
                }}
            }}"#
        ),
    );
    winc_backend::fs::write(dir.join("a.txt"), b"first\nsecond\n").unwrap();
    let mut app = app_with(dir, false);
    app.editor.open(&dir.join("a.txt"));
    app.store.config_path = Some(dir.join("config.json"));
    app.config.plugins_enabled = Some(true);
    app.config.plugins_active.insert(id.into(), true);
    app.state
        .approve_plugin(id, "1.0.0", &[Permission::Process]);
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(root, &[], || true))));
    app
}

/// 返回最近一次后台运行的环境变量 `name` 的值。
fn env(app: &App, name: &str) -> String {
    let run = app.plugin_runtime.command_runs.background.back().unwrap();
    let found = run.entry.config.env.iter().find(|(key, _)| key == name);
    found.map(|(_, value)| value.clone()).unwrap()
}

/// 以失败结束最早的后台运行，标准错误为 `stderr`，失败说明为 `failure`。
fn fail(app: &mut App, stderr: &str, failure: &str) {
    let run = app
        .plugin_runtime
        .command_runs
        .background
        .pop_front()
        .unwrap();
    if let Some(problems) = &run.problems {
        problems.push(1, stderr.as_bytes());
    }
    let output = BackgroundOutput {
        stdout: String::new(),
        cut: false,
        failure: Some(failure.into()),
        exit: winc_editor::shell::BackgroundExit::Code(1),
    };
    let done = run
        .command
        .finish(run.entry.config.name, run.problems.as_ref(), output);
    app.finish_background_plugin_command(done);
}

fn config_text(dir: &Path) -> String {
    winc_backend::fs::read_to_string(dir.join("config.json")).unwrap_or_default()
}

/// 设置页上保存的机密设置只写入凭据存储，显示为固定的圆点。编辑从空白开始，「清除」与
/// 「全部恢复默认」删除凭据存储中的条目。
#[test]
fn secret_settings_are_kept_in_the_credential_store_and_shown_as_dots() {
    let id = "secret.page";
    let dir = search_folder("plugin-secret-page");
    let mut app = secret_app(&dir, id);
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    app.open_plugin_settings(0);
    assert_eq!(app.plugin_value_text(TOKEN).as_deref(), Some(""));
    assert_eq!(
        app.plugin_value_placeholder(TOKEN),
        Some(t!("settings-plugin-secret-not-set"))
    );
    let details = &app.settings.listed.plugin_detail_text[0];
    let settings = ["API token", "Spare key"].join(t!("settings-list-separator"));
    assert!(details.contains(&t!("settings-plugin-secrets", settings = settings.as_str())));

    click_part(&mut app, SettingsPart::Field(TOKEN));
    app.edit_field(|field| field.insert("tok-0123"));
    app.settings_commit_field();
    assert_eq!(
        credentials::find_plugin_secret(id, "token").as_deref(),
        Some("tok-0123")
    );
    assert!(!config_text(&dir).contains("tok-0123"));
    assert!(!format!("{:?}", app.config.plugins_settings).contains("tok-0123"));
    assert_eq!(app.plugin_value_text(TOKEN).as_deref(), Some(DOTS));
    assert_eq!(app.plugin_value_text(SPARE).as_deref(), Some(""));
    assert!(app.settings.changed.contains(&TOKEN));
    assert!(!app.settings.changed.contains(&SPARE));
    assert_eq!(app.reset_label(TOKEN), t!("settings-plugin-secret-clear"));
    app.settings_scroll_by(-1000.0);
    shoot_if_asked(&mut app, "settings-plugin-secrets");
    show_row(&mut app, TOKEN);

    // 再次编辑时输入框为空，不带出已保存的值。留空提交不改变已保存的值。
    click_part(&mut app, SettingsPart::Field(TOKEN));
    let (_, field) = app.settings.editing.as_ref().unwrap();
    assert_eq!(field.text(), "");
    app.settings_commit_field();
    assert!(credentials::find_plugin_secret(id, "token").is_some());

    paint(&mut app);
    click_part(&mut app, SettingsPart::Reset(TOKEN));
    assert!(credentials::find_plugin_secret(id, "token").is_none());
    assert_eq!(app.plugin_value_text(TOKEN).as_deref(), Some(""));

    credentials::save_plugin_secret(id, "token", "tok-1");
    credentials::save_plugin_secret(id, "spare", "spare-1");
    app.reset_plugin_settings(0);
    assert!(credentials::plugin_secret_keys(id).is_empty());
    delete_for_test(&dir).unwrap();
}

/// 命令的环境变量取得机密设置的值，未设置时为空。失败通知和诊断中的机密值被遮盖，被截断的
/// 输出末尾开头残留的后半段也被遮盖。
#[test]
fn commands_get_secret_settings_and_their_output_is_masked() {
    let id = "secret.env";
    let dir = search_folder("plugin-secret-env");
    let mut app = secret_app(&dir, id);
    credentials::save_plugin_secret(id, "token", "tok-4567");
    assert!(app.run_plugin_command(0));
    assert_eq!(env(&app, "AUTH"), "Bearer tok-4567");
    assert_eq!(env(&app, "SPARE"), "");
    assert_eq!(env(&app, "REGION"), "eu");

    fail(
        &mut app,
        "a.txt:2: token tok-4567 was rejected",
        "exit status: 1\nauth tok-4567 rejected",
    );
    let notice = app.notices.top().unwrap().detail.clone().unwrap();
    assert!(
        notice.contains(&format!("auth {DOTS} rejected")),
        "{notice}"
    );
    assert!(!notice.contains("tok-4567"));
    let doc = app.editor.active().unwrap();
    let (_, problem) = doc.plugin_diagnostics(0..2).next().unwrap();
    assert_eq!(problem.message, format!("token {DOTS} was rejected"));

    let mut tail = format!("exit status: 1\n4567 {}", "x".repeat(4100));
    secrets::mask(&mut tail, &["tok-4567".to_owned()], true);
    assert!(tail.starts_with(&format!("exit status: 1\n{DOTS} x")));
    let mut short = "exit status: 1\n4567 failed".to_owned();
    secrets::mask(&mut short, &["tok-4567".to_owned()], true);
    assert_eq!(short, "exit status: 1\n4567 failed");
    // 首行含长度不同于 DOTS 的机密值时不得因旧字节偏移 panic，且无头原始截断输出的首行后半段也须遮盖。
    let s31 = "s".repeat(31);
    let s50 = "k".repeat(50);
    let mut mixed = format!("{s31}\n{s31}{}", "x".repeat(4060));
    secrets::mask(&mut mixed, &[s31.clone(), s50], true);
    assert!(mixed.starts_with(&format!("{DOTS}\n{DOTS}x")));
    let mut raw_tail = format!("4567 {}", "x".repeat(4100));
    secrets::mask(&mut raw_tail, &["tok-4567".to_owned()], true);
    assert!(raw_tail.starts_with(&format!("{DOTS} x")));
    delete_for_test(&dir).unwrap();
}

/// 机密输入每次都从空白开始，值不记住，它的值同样从失败通知中遮盖。
#[test]
fn secret_inputs_start_empty_are_not_remembered_and_are_masked() {
    let id = "secret.input";
    let dir = search_folder("plugin-secret-input");
    let mut app = secret_app(&dir, id);
    let project = app.editor.root().unwrap().to_path_buf();
    for code in ["918273", "564738"] {
        assert!(app.run_plugin_command(1));
        let dialog = app.overlays.plugin_input.as_mut().unwrap();
        let index = (dialog.fields.iter())
            .position(|field| field.spec.key == "otp")
            .unwrap();
        assert_eq!(dialog.fields[index].text.text(), "");
        dialog.focus = PluginInputPart::Field(index);
        dialog.fields[index].text.set_text(code);
        app.plugin_input_field_changed();
        app.submit_plugin_input();
        assert!(app.overlays.plugin_input.is_none());
        assert_eq!(env(&app, "OTP"), code);
        let saved = app.state.plugin_inputs(Some(&project), id);
        assert!(saved.is_none_or(|values| !values.contains_key("otp")));
    }
    app.plugin_runtime.command_runs.background.pop_front();
    fail(&mut app, "", "exit status: 1\ncode 564738 expired");
    let notice = app.notices.top().unwrap().detail.clone().unwrap();
    assert!(notice.contains(&format!("code {DOTS} expired")), "{notice}");
    delete_for_test(&dir).unwrap();
}

/// 移除插件时删除它保存的全部机密设置，包括清单中已不再声明的，停用插件时保留。
#[test]
fn removing_a_plugin_deletes_its_secrets() {
    let id = "secret.remove";
    let dir = search_folder("plugin-secret-remove");
    let mut app = secret_app(&dir, id);
    credentials::save_plugin_secret(id, "token", "tok-1");
    credentials::save_plugin_secret(id, "dropped", "old-1");
    app.config.plugins_active.insert(id.into(), false);
    app.refresh_plugins();
    assert_eq!(credentials::plugin_secret_keys(id).len(), 2);
    let folder = dir.join("plugins").join("secret");
    app.remove_plugin(folder.clone());
    assert!(!folder.exists());
    assert!(credentials::plugin_secret_keys(id).is_empty());
    delete_for_test(&dir).unwrap();
}
