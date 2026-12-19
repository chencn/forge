//! 插件运行时输入对话框、记住值、入口与快照测试。

use std::sync::Arc;

use winc_config::plugin::Permission;
use winc_i18n::t;

use super::*;
use crate::app::input::context_menu::{MenuCommand, MenuTarget};
use crate::app::plugins::PluginCatalog;
use crate::layout::{PluginInputPart, Setting, SettingsPage};

fn cpp_manifest() -> &'static str {
    r#"{
        "id": "acme.cpp",
        "name": "C++ Tools",
        "version": "1.0.0",
        "winc": ">=0.2.0",
        "permissions": [{"kind": "process", "command": "clang++"}],
        "contributes": {
            "inputs": [
                {"key": "output", "title": "Output file", "type": "saveFile", "default": "build/${file:stem}"},
                {"key": "std", "title": "C++ standard", "type": "choice", "options": ["c++17", "c++20", "c++23"], "default": "c++20"},
                {"key": "include", "title": "Include folder", "type": "folder", "required": false},
                {"key": "source", "title": "Main file", "type": "file", "extensions": ["c", "cpp", "cc"]},
                {"key": "jobs", "title": "Parallel jobs", "type": "number", "default": 4, "min": 1, "max": 64},
                {"key": "debug", "title": "Debug symbols", "type": "boolean", "default": true},
                {"key": "target", "title": "Target name", "type": "text", "placeholder": "app", "description": "Binary target name"},
                {"key": "message", "title": "Message", "type": "text", "remember": false}
            ],
            "commands": [
                {
                    "id": "compile",
                    "title": "C++: Compile",
                    "command": "clang++",
                    "args": [
                        "${input:source}",
                        "-std=${input:std}",
                        "-I${input:include}",
                        "-o", "${input:output}",
                        "-j${input:jobs}",
                        "-DDEBUG=${input:debug}",
                        "-DTARGET=${input:target}"
                    ],
                    "in": "terminal"
                },
                {
                    "id": "compile-all",
                    "title": "C++: Compile All",
                    "command": "clang++",
                    "args": [
                        "${input:source}",
                        "-std=${input:std}",
                        "-I${input:include}",
                        "-o", "${input:output}",
                        "-j${input:jobs}",
                        "-DDEBUG=${input:debug}",
                        "-DTARGET=${input:target}",
                        "-DMSG=${input:message}"
                    ],
                    "in": "terminal"
                },
                {
                    "id": "folder-build",
                    "title": "C++: Build Folder",
                    "command": "clang++",
                    "args": ["${file:path}", "${file:name}", "${input:target}"],
                    "cwd": "${file:dir}",
                    "in": "terminal"
                }
            ],
            "menus": [
                {"command": "acme.cpp.folder-build", "where": ["folder"]}
            ],
            "buttons": [
                {"command": "acme.cpp.compile", "where": "statusBar", "title": "Compile"}
            ]
        }
    }"#
}

fn setup_cpp_app(dir: &Path, dark: bool) -> App {
    let plugins = dir.join("plugins");
    manifest(&plugins, "cpp", cpp_manifest());
    let src_dir = dir.join("src");
    let inc_dir = dir.join("include");
    winc_backend::fs::create_dir_all(&src_dir).unwrap();
    winc_backend::fs::create_dir_all(&inc_dir).unwrap();
    let main_cpp = src_dir.join("main.cpp");
    let note_txt = src_dir.join("note.txt");
    winc_backend::fs::write(&main_cpp, b"int main() { return 0; }\n").unwrap();
    winc_backend::fs::write(&note_txt, b"notes\n").unwrap();

    let mut app = app_with(dir, dark);
    app.open_path(&main_cpp);
    app.config.plugins_enabled = Some(true);
    app.config.terminal_enabled = Some(true);
    app.config.plugins_active.insert("acme.cpp".into(), true);
    app.state.approve_plugin(
        "acme.cpp",
        "1.0.0",
        &[Permission::Program("clang++".into())],
    );
    app.receive_plugins(Some(Arc::new(PluginCatalog::load(plugins, &[], || true))));
    app
}

fn set_dialog_field(app: &mut App, key: &str, value: &str) {
    let index = app
        .overlays
        .plugin_input
        .as_ref()
        .unwrap()
        .fields
        .iter()
        .position(|field| field.spec.key == key)
        .unwrap();
    let dialog = app.overlays.plugin_input.as_mut().unwrap();
    dialog.focus = PluginInputPart::Field(index);
    dialog.fields[index].text.set_text(value);
    app.plugin_input_field_changed();
}

#[test]
fn plugin_inputs_settings_palette_menu_folder_and_disable() {
    let dir = search_folder("plugin-inputs-entries");
    let mut app = setup_cpp_app(&dir, false);
    let root = app.editor.root().unwrap().to_path_buf();

    // 记住的值只在独立设置页中显示，搜索仍可命中原分组标题。
    app.open_settings();
    app.settings_show_page(SettingsPage::Plugins);
    assert!(
        app.settings_layout()
            .row(Setting::PluginRememberedEmpty(0))
            .is_none()
    );
    app.focus_settings_search();
    app.edit_field(|field| {
        field.set_text(t!("settings-plugin-remembered-title"));
        true
    });
    let empty = Setting::PluginRememberedEmpty(0);
    assert!(app.settings_layout().row(empty).is_some());
    click_part(&mut app, SettingsPart::PluginSearchHit(empty));
    assert_eq!(app.settings.listed.plugin_page, Some(0));
    let layout = app.settings_layout();
    assert!(layout.row(empty).is_some());
    assert!(layout.row(Setting::PluginEditInputs(0)).is_some());
    assert!(layout.row(Setting::PluginForgetInputs(0)).is_none());

    // 从设置页点「编辑…」打开保存模式对话框，保存不运行任何命令。
    app.settings.selected = Setting::PluginEditInputs(0);
    app.settings_scroll_into_view();
    click_part(&mut app, SettingsPart::Action(Setting::PluginEditInputs(0)));
    let dialog = app.overlays.plugin_input.as_ref().unwrap();
    assert_eq!(dialog.confirm_label(), t!("settings-plugin-input-save"));
    assert!(dialog.remember);
    // remember: false 的 message 不在保存对话框中。
    assert!(dialog.fields.iter().all(|field| field.spec.remember));
    set_dialog_field(&mut app, "include", "include");
    set_dialog_field(&mut app, "source", "src/main.cpp");
    set_dialog_field(&mut app, "target", "saved-app");
    app.submit_plugin_input();
    assert!(app.overlays.plugin_input.is_none());
    assert!(app.terminal.queued_run_configs().is_empty());
    assert!(app.settings.open);
    assert_eq!(app.settings.listed.plugin_page, Some(0));
    assert!(
        app.settings_layout()
            .row(Setting::PluginRememberedValue(0, 0))
            .is_some()
    );
    assert!(
        app.settings_layout()
            .row(Setting::PluginForgetInputs(0))
            .is_some()
    );

    // 清除当前项目的记住值时，保留另一项目和全局设置的值。
    let other = dir.join("src");
    let other_values = std::collections::BTreeMap::from([(
        "target".to_owned(),
        winc_config::Json::String("other-app".into()),
    )]);
    app.state
        .remember_plugin_inputs(Some(&other), "acme.cpp", other_values.clone(), true);
    app.config
        .plugins_settings
        .insert("acme.cpp".into(), other_values.clone());
    show_row(&mut app, Setting::PluginForgetInputs(0));
    click_part(
        &mut app,
        SettingsPart::Action(Setting::PluginForgetInputs(0)),
    );
    assert!(
        app.settings_layout()
            .row(Setting::PluginRememberedEmpty(0))
            .is_some()
    );
    assert_eq!(
        app.state.plugin_inputs(Some(&other), "acme.cpp"),
        Some(&other_values)
    );
    assert_eq!(
        app.config.plugins_settings.get("acme.cpp"),
        Some(&other_values)
    );
    app.close_settings();

    // 命令面板列出「<插件名>: Edit Remembered Values」，选中后打开保存对话框。
    app.open_palette();
    app.overlays
        .picker
        .input
        .set_text(">Edit Remembered Values");
    app.palette_refresh();
    let expected = t!("settings-plugin-remembered-palette", name = "C++ Tools");
    let pos = app
        .overlays
        .picker
        .hits
        .iter()
        .position(|&hit| {
            app.palette_plugin_row(hit)
                .is_some_and(|(title, _)| title == expected)
        })
        .unwrap();
    app.overlays.picker.selected = pos;
    app.palette_accept();
    assert!(app.overlays.plugin_input.is_some());
    assert_eq!(
        app.overlays.plugin_input.as_ref().unwrap().confirm_label(),
        t!("settings-plugin-input-save")
    );
    app.close_plugin_input();

    // 从目录右键菜单运行带输入的命令，保留点击的目录上下文。
    let folder = root.join("include");
    app.open_context_menu(MenuTarget::Tree(Some(folder.clone())), (20.0, 20.0));
    app.run_menu_command(MenuCommand::PluginContribution(0));
    assert!(app.overlays.plugin_input.is_some());
    set_dialog_field(&mut app, "target", "inc-target");
    app.submit_plugin_input();
    let runs = app.terminal.queued_run_configs();
    assert_eq!(runs.len(), 1);
    let ran = runs[0];
    assert_eq!(
        ran.args,
        [
            folder.to_string_lossy().into_owned(),
            "include".to_owned(),
            "inc-target".to_owned(),
        ]
    );
    assert_eq!(ran.cwd.as_deref(), folder.to_str());

    // 停用插件立即关闭已打开的输入对话框。
    assert!(app.run_plugin_command(1));
    assert!(app.overlays.plugin_input.is_some());
    app.config.plugins_active.insert("acme.cpp".into(), false);
    app.refresh_plugins();
    assert!(app.overlays.plugin_input.is_none());

    delete_for_test(&dir).unwrap();
}
